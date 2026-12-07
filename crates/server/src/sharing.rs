//! Desktop-owned HTTP listeners for the existing local environment.
use std::{
    io,
    net::{Ipv4Addr, SocketAddr, TcpListener},
    path::Path,
    time::Duration,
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
    handle: Option<ServerHandle>,
}

impl Listener {
    fn take_handle(&mut self) -> Option<ServerHandle> {
        self.handle.take()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            drop(handle.stop(false));
        }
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
        let preferred_port = if port == 0 {
            launch::DEFAULT_PORT
        } else {
            port
        };
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, preferred_port))
            .or_else(|_| TcpListener::bind((Ipv4Addr::LOCALHOST, launch::DEFAULT_PORT)))
            .or_else(|_| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)))?;
        let address = socket.local_addr()?;
        settings
            .execute("UPDATE listener SET port=?1 WHERE id=1", [address.port()])
            .map_err(io::Error::other)?;
        let auth = BrowserAuth::open(directory, address.port(), None)?;
        let mut state = launch::state_for(
            address,
            session.0.clone(),
            auth,
            directory,
            std::env::current_dir()?,
            false,
        )?;
        state.web_dir = launch::discover_web_dir();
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
        if !enabled {
            self.state.auth.set_lan(false)?;
            let old = std::mem::take(&mut self.network);
            stop_listeners(&self.runtime, old);
            self.restore_error = None;
            return Ok(());
        }
        let _guard = self.runtime.enter();
        let ips = ranked_lan_ips()?;
        let port = self.local.address.port();
        let mut listeners = Vec::new();
        let mut last_error: Option<io::Error> = None;
        for ip in ips {
            match bind_with_retry(ip, port) {
                Ok(socket) => match listen(socket, &self.state) {
                    Ok(listener) => listeners.push(listener),
                    Err(error) => last_error = Some(error),
                },
                Err(error) => last_error = Some(error),
            }
        }
        if listeners.is_empty() {
            return Err(last_error.unwrap_or_else(|| {
                io::Error::new(
                    io::ErrorKind::AddrNotAvailable,
                    "No local network interface is available",
                )
            }));
        }
        self.state.auth.set_lan(true)?;
        let old = std::mem::replace(&mut self.network, listeners);
        if !old.is_empty() {
            stop_listeners(&self.runtime, old);
        }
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

pub(crate) fn preferred_lan_ip() -> Option<Ipv4Addr> {
    ranked_lan_ips().ok()?.into_iter().next()
}

fn ranked_lan_ips() -> io::Result<Vec<Ipv4Addr>> {
    let entries = if_addrs::get_if_addrs()?
        .into_iter()
        .filter_map(|iface| match iface.ip() {
            std::net::IpAddr::V4(ip) => Some((iface.name, ip)),
            _ => None,
        })
        .collect::<Vec<_>>();
    Ok(rank_lan_candidates(entries, default_route_ip()))
}

fn default_route_ip() -> Option<Ipv4Addr> {
    let socket = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) => Some(ip),
        _ => None,
    }
}

fn is_usable_lan_ipv4(ip: Ipv4Addr) -> bool {
    !ip.is_loopback()
        && !ip.is_unspecified()
        && !ip.is_link_local()
        && !ip.is_multicast()
        && !ip.is_broadcast()
        && !ip.is_documentation()
}

fn is_tailscale_cgnat(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 100 && (64..=127).contains(&b)
}

fn is_benchmark_tun(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 198 && (18..=19).contains(&b)
}

fn is_virtual_interface(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.starts_with("br-") || lower.starts_with("bridge") {
        return true;
    }
    lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .any(|token| {
            matches!(
                token,
                "vethernet"
                    | "wsl"
                    | "hyper"
                    | "docker"
                    | "vmware"
                    | "virtualbox"
                    | "mihomo"
                    | "clash"
                    | "meta"
                    | "metacubex"
                    | "wintun"
                    | "tailscale"
                    | "zerotier"
                    | "nordlynx"
                    | "hamachi"
                    | "loopback"
                    | "npcap"
                    | "singbox"
                    | "ipsec"
                    | "ppp"
                    | "tun"
                    | "tap"
                    | "wg"
                    | "veth"
                    | "virbr"
            ) || token.starts_with("utun")
                || token.starts_with("tun")
                || token.starts_with("tap")
                || token.starts_with("wg")
                || token.starts_with("vmnet")
                || token.starts_with("vboxnet")
                || token.starts_with("veth")
                || token.starts_with("virbr")
                || token.starts_with("docker")
                || token.starts_with("bridge")
        })
}

fn candidate_tier(name: &str, ip: Ipv4Addr) -> u8 {
    let virtual_iface = is_virtual_interface(name);
    if ip.is_private() && !virtual_iface {
        0
    } else if !virtual_iface && !is_tailscale_cgnat(ip) && !is_benchmark_tun(ip) {
        1
    } else if is_tailscale_cgnat(ip) {
        2
    } else {
        3
    }
}

fn rank_lan_candidates(
    entries: Vec<(String, Ipv4Addr)>,
    default_route: Option<Ipv4Addr>,
) -> Vec<Ipv4Addr> {
    let mut ranked = entries
        .into_iter()
        .filter(|(_, ip)| is_usable_lan_ipv4(*ip))
        .map(|(name, ip)| {
            let tier = candidate_tier(&name, ip);
            let preferred_route = default_route != Some(ip);
            (tier, preferred_route, ip)
        })
        .collect::<Vec<_>>();
    ranked.sort_unstable();
    let mut ips = Vec::with_capacity(ranked.len());
    for (_, _, ip) in ranked {
        if !ips.contains(&ip) {
            ips.push(ip);
        }
    }
    ips
}

fn bind_with_retry(ip: Ipv4Addr, port: u16) -> io::Result<TcpListener> {
    let mut attempts = 0;
    loop {
        match TcpListener::bind((ip, port)) {
            Ok(socket) => return Ok(socket),
            Err(error) if error.kind() == io::ErrorKind::AddrInUse && attempts < 16 => {
                attempts += 1;
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(error) => return Err(error),
        }
    }
}

fn stop_listeners(runtime: &tokio::runtime::Handle, mut listeners: Vec<Listener>) {
    let handles = listeners
        .iter_mut()
        .filter_map(Listener::take_handle)
        .collect::<Vec<_>>();
    if handles.is_empty() {
        return;
    }
    if tokio::runtime::Handle::try_current().is_err() {
        let _ = runtime.block_on(tokio::time::timeout(Duration::from_secs(2), async {
            for handle in handles {
                handle.stop(false).await;
            }
        }));
    } else {
        for handle in handles {
            runtime.spawn(async move {
                handle.stop(false).await;
            });
        }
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
    Ok(Listener {
        address,
        handle: Some(handle),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ice::http::{Client, Method, Options};

    #[test]
    fn rank_lan_candidates_prefers_physical_private_lan_over_vpn_and_apipa() {
        let candidates = vec![
            ("vEthernet (WSL)".into(), Ipv4Addr::new(172, 24, 16, 1)),
            ("Meta".into(), Ipv4Addr::new(198, 18, 0, 1)),
            ("Wi-Fi".into(), Ipv4Addr::new(169, 254, 12, 34)),
            ("Tailscale".into(), Ipv4Addr::new(100, 88, 12, 5)),
            ("Ethernet".into(), Ipv4Addr::new(192, 168, 1, 42)),
            ("Loopback".into(), Ipv4Addr::new(127, 0, 0, 1)),
        ];
        // Even when a TUN adapter owns the default route, real private LAN must come first.
        let ranked = rank_lan_candidates(candidates, Some(Ipv4Addr::new(198, 18, 0, 1)));
        assert_eq!(
            ranked.first().copied(),
            Some(Ipv4Addr::new(192, 168, 1, 42))
        );
        assert!(!ranked.contains(&Ipv4Addr::new(169, 254, 12, 34)));
        assert!(!ranked.contains(&Ipv4Addr::new(127, 0, 0, 1)));
        assert_eq!(ranked.get(1).copied(), Some(Ipv4Addr::new(100, 88, 12, 5)));
    }

    #[actix_web::test]
    async fn sharing_serves_root_and_enforces_origin_checks()
    -> Result<(), Box<dyn std::error::Error>> {
        let home = tempfile::tempdir()?;
        let session = Session::open(home.path())?;
        let sharing = Sharing::start(&session, home.path())?;
        let local = sharing.local_address();
        let http = Client::new(Options {
            timeout: Some(Duration::from_secs(5)),
            ..Options::default()
        })?;
        let root = http.get(format!("http://{local}/")).send().await?;
        assert_eq!(root.status(), 200);
        let localhost_health = http
            .get(format!("http://localhost:{}/health", local.port()))
            .send()
            .await?;
        assert_eq!(localhost_health.status(), 200);
        let rejected = http
            .get(format!("http://{local}/health"))
            .header("Origin", "https://evil.example")
            .send()
            .await?;
        assert_eq!(rejected.status(), 403);
        Ok(())
    }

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
