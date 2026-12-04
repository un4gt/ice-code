//! Desktop-owned HTTP listeners for the existing local environment.
use std::{
    io,
    net::{Ipv4Addr, SocketAddr, TcpListener},
    path::Path,
};

use actix_web::{App, HttpServer, dev::ServerHandle, middleware, web};
use tokio::sync::watch;
use uuid::Uuid;

pub use crate::auth::{Client, SCOPES, standard_scopes};
use crate::{ServerState, auth::BrowserAuth, launch, local::Session};

pub struct PairingLink {
    pub id: String,
    token: Uuid,
}

impl PairingLink {
    pub fn url(&self, address: SocketAddr) -> String {
        format!("http://{address}/pair#token={}", self.token)
    }
}

struct Listener {
    address: SocketAddr,
    handle: ServerHandle,
}

impl Drop for Listener {
    fn drop(&mut self) {
        drop(self.handle.stop(false));
    }
}

pub struct Sharing {
    runtime: tokio::runtime::Handle,
    state: ServerState,
    local: Listener,
    network: Vec<Listener>,
    restore_error: Option<String>,
}

impl std::fmt::Debug for Sharing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sharing")
            .field("address", &self.address())
            .finish_non_exhaustive()
    }
}

impl Sharing {
    pub fn start(session: &Session, directory: &Path) -> io::Result<Self> {
        let settings = rusqlite::Connection::open(directory.join("sharing.sqlite3"))
            .map_err(io::Error::other)?;
        settings.execute_batch(
            "CREATE TABLE IF NOT EXISTS listener (id INTEGER PRIMARY KEY, port INTEGER NOT NULL, lan INTEGER NOT NULL);
             INSERT OR IGNORE INTO listener VALUES(1,0,0);"
        ).map_err(io::Error::other)?;
        let (port, lan): (u16, bool) = settings
            .query_row("SELECT port,lan FROM listener WHERE id=1", [], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .map_err(io::Error::other)?;
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .or_else(|_| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)))?;
        let address = socket.local_addr()?;
        settings
            .execute("UPDATE listener SET port=?1 WHERE id=1", [address.port()])
            .map_err(io::Error::other)?;
        let auth = BrowserAuth::open(directory, address.port(), None)?;
        let state = launch::state_for(
            address,
            session.0.clone(),
            auth,
            directory,
            std::env::current_dir()?,
            false,
        )?;
        let local = listen(socket, &state)?;
        let mut sharing = Self {
            runtime: tokio::runtime::Handle::current(),
            state,
            local,
            network: Vec::new(),
            restore_error: None,
        };
        if lan && let Err(error) = sharing.set_network(true) {
            sharing.restore_error =
                Some(format!("Could not restore local network access: {error}"));
        }
        Ok(sharing)
    }
    pub fn label(&self) -> &str {
        &self.state.orchestration.environment().name
    }
    pub fn network(&self) -> bool {
        !self.network.is_empty()
    }
    pub fn restore_error(&self) -> Option<&str> {
        self.restore_error.as_deref()
    }
    pub fn local_address(&self) -> SocketAddr {
        self.local.address
    }
    pub fn address(&self) -> SocketAddr {
        self.network.first().unwrap_or(&self.local).address
    }
    pub fn set_network(&mut self, enabled: bool) -> io::Result<()> {
        if self.network() == enabled && self.restore_error.is_none() {
            return Ok(());
        }
        let _guard = self.runtime.enter();
        let mut listeners = Vec::new();
        if enabled {
            let mut ips = if_addrs::get_if_addrs()?
                .into_iter()
                .filter_map(|iface| match iface.ip() {
                    std::net::IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_unspecified() => {
                        Some(ip)
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            ips.sort();
            ips.dedup();
            // Prefer the interface selected by the default route for links.
            if let Ok(socket) = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
                && socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).is_ok()
                && let Ok(preferred) = socket.local_addr()
            {
                ips.sort_by_key(|ip| std::net::IpAddr::V4(*ip) != preferred.ip());
            }
            for ip in ips {
                listeners.push(listen(
                    TcpListener::bind((ip, self.local.address.port()))?,
                    &self.state,
                )?);
            }
            if listeners.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::AddrNotAvailable,
                    "No local network interface is available",
                ));
            }
        }
        self.state.auth.set_lan(enabled)?;
        self.network = listeners;
        self.restore_error = None;
        Ok(())
    }
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.state.auth.changes.subscribe()
    }
    pub fn clients(&self) -> io::Result<Vec<Client>> {
        self.state.auth.clients()
    }
    pub fn create(&self, label: &str, scopes: &[String]) -> io::Result<PairingLink> {
        let token = Uuid::new_v4();
        let link = self.state.auth.issue(token, label, scopes)?;
        Ok(PairingLink { id: link.id, token })
    }
    pub fn revoke(&self, id: Option<&str>) -> io::Result<()> {
        self.state
            .auth
            .revoke(id, id.is_none().then_some(false), None)
            .map(|_| ())
    }
}

fn listen(socket: TcpListener, state: &ServerState) -> io::Result<Listener> {
    let address = socket.local_addr()?;
    let state = web::Data::new(ServerState {
        address,
        ..state.clone()
    });
    let server = HttpServer::new(move || {
        App::new()
            .app_data(state.clone())
            .app_data(web::JsonConfig::default().limit(4096))
            .wrap(middleware::from_fn(launch::check_origin))
            .configure(launch::routes)
    })
    .workers(1)
    .disable_signals()
    .listen(socket)?
    .run();
    let handle = server.handle();
    tokio::runtime::Handle::try_current()
        .map_err(io::Error::other)?
        .spawn(server);
    Ok(Listener { address, handle })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use t3coder_core::http::{Client, Method, Options};

    #[actix_web::test]
    #[ignore = "binds a real LAN interface"]
    async fn switch_lan_listener() -> Result<(), Box<dyn std::error::Error>> {
        let home = tempfile::tempdir()?;
        let session = Session::open(home.path())?;
        let mut sharing = Sharing::start(&session, home.path())?;
        let local = sharing.local_address();
        assert!(local.ip().is_loopback());
        assert!(!sharing.network());

        sharing.set_network(true)?;
        let lan = sharing.address();
        assert!(!lan.ip().is_loopback());
        let http = Client::new(Options {
            timeout: Some(Duration::from_secs(5)),
            ..Options::default()
        })?;
        let link = sharing.create("Reader", &["orchestration:read".into()])?;
        let url = url::Url::parse(&link.url(lan))?;
        assert_eq!(url.origin().ascii_serialization(), format!("http://{lan}"));
        let credential = url
            .fragment()
            .and_then(|part| part.strip_prefix("token="))
            .ok_or_else(|| io::Error::other("Missing pairing credential"))?;
        http.request(
            Method::POST,
            format!("http://{lan}/api/auth/browser-session"),
        )
        .json(&serde_json::json!({"credential":credential}))
        .send()
        .await?
        .error_for_status()?;
        assert!(
            sharing
                .clients()?
                .iter()
                .any(|client| client.id == link.id && !client.pending)
        );

        sharing.set_network(false)?;
        tokio::time::timeout(Duration::from_secs(5), async {
            while tokio::net::TcpStream::connect(lan).await.is_ok() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await?;
        http.get(format!("http://{local}/health"))
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }
}
