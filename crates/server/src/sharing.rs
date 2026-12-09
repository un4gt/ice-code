//! Desktop-owned HTTP listeners for the existing local environment.
use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener},
    path::Path,
    time::Duration,
};

use actix_web::{App, HttpServer, dev::ServerHandle, middleware, web};
use rusqlite::OptionalExtension;
use tokio::sync::watch;
use uuid::Uuid;

pub use crate::auth::{Client, SCOPES, standard_scopes};
use crate::{ServerState, auth::BrowserAuth, launch, local::Session};

const PORT_SCAN_SPAN: u16 = 100;
const PRIMARY_NETWORK_IP_KEY: &str = "primary_network_ip";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkEndpoint {
    pub label: String,
    pub address: SocketAddr,
}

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
    label: String,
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
    primary_network: Option<Ipv4Addr>,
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
        let (lan, primary_network) = {
            let settings = rusqlite::Connection::open(directory.join("sharing.sqlite3"))
                .map_err(io::Error::other)?;
            settings
                .execute_batch(
                    "CREATE TABLE IF NOT EXISTS listener (id INTEGER PRIMARY KEY, port INTEGER NOT NULL, lan INTEGER NOT NULL);
                     INSERT OR IGNORE INTO listener VALUES(1,0,0);
                     CREATE TABLE IF NOT EXISTS preferences (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
                )
                .map_err(io::Error::other)?;
            let lan: bool = settings
                .query_row("SELECT lan FROM listener WHERE id=1", [], |row| row.get(0))
                .map_err(io::Error::other)?;
            let primary_network = settings
                .query_row(
                    "SELECT value FROM preferences WHERE key=?1",
                    [PRIMARY_NETWORK_IP_KEY],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .map_err(io::Error::other)?
                .and_then(|value| value.parse::<Ipv4Addr>().ok());
            // Always clear legacy persisted ephemeral ports so startups prefer DEFAULT_PORT again.
            settings
                .execute("UPDATE listener SET port=0 WHERE id=1", [])
                .map_err(io::Error::other)?;
            (lan, primary_network)
        };
        let socket = bind_local_listener()?;
        let address = socket.local_addr()?;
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
        let local = listen(socket, String::new(), &state)?;
        let mut sharing = Self {
            runtime: tokio::runtime::Handle::current(),
            state,
            local,
            network: Vec::new(),
            primary_network,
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
    pub fn network_count(&self) -> usize {
        self.network.len()
    }
    pub fn network_endpoints(&self) -> Vec<NetworkEndpoint> {
        if self.network.is_empty() {
            return Vec::new();
        }
        let mut endpoints: Vec<NetworkEndpoint> = self
            .network
            .iter()
            .map(|listener| NetworkEndpoint {
                label: listener.label.clone(),
                address: listener.address,
            })
            .collect();
        endpoints.push(NetworkEndpoint {
            label: String::new(),
            address: self.local.address,
        });
        endpoints
    }
    pub fn set_primary_network_address(&mut self, address: SocketAddr) -> io::Result<()> {
        let IpAddr::V4(ip) = address.ip() else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Default network address must be an IPv4 endpoint",
            ));
        };
        let active = (!self.network.is_empty() && address == self.local.address)
            || self
                .network
                .iter()
                .any(|listener| listener.address == address);
        if !active {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Selected network address is not active",
            ));
        }
        self.state
            .auth
            .set_preference(PRIMARY_NETWORK_IP_KEY, &ip.to_string())?;
        self.primary_network = Some(ip);
        Ok(())
    }
    pub fn restore_error(&self) -> Option<&str> {
        self.restore_error.as_deref()
    }
    pub fn local_address(&self) -> SocketAddr {
        self.local.address
    }
    pub fn address(&self) -> SocketAddr {
        if self.network.is_empty() {
            return self.local.address;
        }
        if let Some(preferred) = self.primary_network {
            if IpAddr::V4(preferred) == self.local.address.ip() {
                return self.local.address;
            }
            if let Some(listener) = self
                .network
                .iter()
                .find(|listener| listener.address.ip() == IpAddr::V4(preferred))
            {
                return listener.address;
            }
        }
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
        let interfaces = ranked_lan_interfaces()?;
        let port = self.local.address.port();
        let mut listeners = Vec::new();
        let mut last_error: Option<io::Error> = None;
        for (label, ip) in interfaces {
            match bind_with_retry(ip, port) {
                Ok(socket) => match listen(socket, label, &self.state) {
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

fn bind_local_listener() -> io::Result<TcpListener> {
    for offset in 0..PORT_SCAN_SPAN {
        let port = launch::DEFAULT_PORT.saturating_add(offset);
        match TcpListener::bind((Ipv4Addr::LOCALHOST, port)) {
            Ok(socket) => return Ok(socket),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::AddrInUse | io::ErrorKind::PermissionDenied
                ) =>
            {
                continue;
            }
            Err(_) => break,
        }
    }
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
}

pub(crate) fn preferred_lan_ip() -> Option<Ipv4Addr> {
    ranked_lan_interfaces()
        .ok()?
        .into_iter()
        .next()
        .map(|(_, ip)| ip)
}

fn ranked_lan_interfaces() -> io::Result<Vec<(String, Ipv4Addr)>> {
    let entries = if_addrs::get_if_addrs()?
        .into_iter()
        .filter(|iface| iface.oper_status != if_addrs::IfOperStatus::Down)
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
) -> Vec<(String, Ipv4Addr)> {
    let mut ranked = entries
        .into_iter()
        .filter(|(_, ip)| is_usable_lan_ipv4(*ip))
        .map(|(name, ip)| {
            let tier = candidate_tier(&name, ip);
            let preferred_route = default_route != Some(ip);
            (tier, preferred_route, ip, name)
        })
        .collect::<Vec<_>>();
    ranked.sort_unstable();
    let mut interfaces: Vec<(String, Ipv4Addr)> = Vec::with_capacity(ranked.len());
    for (_, _, ip, name) in ranked {
        if !interfaces.iter().any(|(_, existing)| *existing == ip) {
            interfaces.push((name.trim().to_owned(), ip));
        }
    }
    interfaces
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

fn listen(socket: TcpListener, label: String, state: &ServerState) -> io::Result<Listener> {
    let address = socket.local_addr()?;
    let state = web::Data::new(ServerState {
        address,
        ..state.clone()
    });
    let server = HttpServer::new(move || {
        App::new()
            .app_data(state.clone())
            .app_data(web::JsonConfig::default().limit(4096))
            .wrap(middleware::Compress::default())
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
        label,
        address,
        handle: Some(handle),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ice::http::{Client, Method, Options};

    async fn read_text(mut response: ice::http::Response) -> io::Result<String> {
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            body.extend_from_slice(&chunk);
        }
        String::from_utf8(body).map_err(io::Error::other)
    }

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
            ranked.first(),
            Some(&("Ethernet".to_owned(), Ipv4Addr::new(192, 168, 1, 42)))
        );
        assert!(
            !ranked
                .iter()
                .any(|(_, ip)| *ip == Ipv4Addr::new(169, 254, 12, 34))
        );
        assert!(
            !ranked
                .iter()
                .any(|(_, ip)| *ip == Ipv4Addr::new(127, 0, 0, 1))
        );
        assert_eq!(
            ranked.get(1),
            Some(&("Tailscale".to_owned(), Ipv4Addr::new(100, 88, 12, 5)))
        );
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
    async fn legacy_persisted_ephemeral_port_resets_to_default_port()
    -> Result<(), Box<dyn std::error::Error>> {
        let home = tempfile::tempdir()?;
        let db_path = home.path().join("sharing.sqlite3");
        {
            let db = rusqlite::Connection::open(&db_path)?;
            db.execute_batch(
                "CREATE TABLE listener (id INTEGER PRIMARY KEY, port INTEGER NOT NULL, lan INTEGER NOT NULL);
                 INSERT INTO listener VALUES(1, 10499, 0);",
            )?;
        }
        let session = Session::open(home.path())?;
        let sharing = Sharing::start(&session, home.path())?;
        let bound_port = sharing.local_address().port();
        assert_ne!(bound_port, 10499);
        assert!(
            (launch::DEFAULT_PORT..launch::DEFAULT_PORT.saturating_add(PORT_SCAN_SPAN))
                .contains(&bound_port)
        );
        let stored_port: u16 = rusqlite::Connection::open(&db_path)?.query_row(
            "SELECT port FROM listener WHERE id=1",
            [],
            |row| row.get(0),
        )?;
        assert_eq!(stored_port, 0);
        Ok(())
    }

    #[actix_web::test]
    async fn discover_web_dir_prefers_exe_web_dist_and_serves_spa()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let exe_dir = root.path().join("install");
        let exe_web = exe_dir.join("web-dist");
        let cwd_dir = root.path().join("project");
        let cwd_web = cwd_dir.join("apps/web/dist");
        std::fs::create_dir_all(exe_web.join("assets"))?;
        std::fs::create_dir_all(&cwd_web)?;
        let expected_index =
            r#"<!doctype html><script type="module" src="/assets/app.js"></script>"#;
        std::fs::write(exe_web.join("index.html"), expected_index)?;
        std::fs::write(exe_web.join("assets/app.js"), "console.log('ice');")?;
        std::fs::write(cwd_web.join("index.html"), "<!doctype html>other")?;

        let discovered = launch::discover_web_dir_from(None, Some(&exe_dir), Some(&cwd_dir), None);
        assert_eq!(discovered, Some(exe_web.canonicalize()?));

        let home = tempfile::tempdir()?;
        let session = Session::open(home.path())?;
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let address = socket.local_addr()?;
        let auth = BrowserAuth::open(home.path(), address.port(), None)?;
        let mut state = launch::state_for(
            address,
            session.0.clone(),
            auth,
            home.path(),
            std::env::current_dir()?,
            false,
        )?;
        state.web_dir = discovered;
        let _listener = listen(socket, String::new(), &state)?;

        let http = Client::new(Options {
            timeout: Some(Duration::from_secs(5)),
            ..Options::default()
        })?;
        let root_resp = http.get(format!("http://{address}/")).send().await?;
        assert_eq!(root_resp.status(), 200);
        assert_eq!(read_text(root_resp).await?, expected_index);

        let pair_resp = http
            .get(format!("http://{address}/pair"))
            .header("Accept", "text/html")
            .send()
            .await?;
        assert_eq!(pair_resp.status(), 200);
        assert_eq!(read_text(pair_resp).await?, expected_index);

        let asset_resp = http
            .get(format!("http://{address}/assets/app.js"))
            .send()
            .await?;
        assert_eq!(asset_resp.status(), 200);
        assert_eq!(read_text(asset_resp).await?, "console.log('ice');");
        Ok(())
    }

    #[actix_web::test]
    async fn primary_network_endpoint_switches_and_persists()
    -> Result<(), Box<dyn std::error::Error>> {
        let home = tempfile::tempdir()?;
        let session = Session::open(home.path())?;
        let mut sharing = Sharing::start(&session, home.path())?;
        let port = sharing.local_address().port();
        let first = SocketAddr::from((Ipv4Addr::new(192, 168, 1, 20), port));
        let second = SocketAddr::from((Ipv4Addr::new(100, 88, 12, 5), port));
        sharing.network = vec![
            Listener {
                label: "Ethernet".into(),
                address: first,
                handle: None,
            },
            Listener {
                label: "Tailscale".into(),
                address: second,
                handle: None,
            },
        ];

        assert_eq!(sharing.address(), first);
        assert_eq!(sharing.network_count(), 2);
        assert_eq!(
            sharing.network_endpoints(),
            vec![
                NetworkEndpoint {
                    label: "Ethernet".into(),
                    address: first,
                },
                NetworkEndpoint {
                    label: "Tailscale".into(),
                    address: second,
                },
                NetworkEndpoint {
                    label: String::new(),
                    address: sharing.local_address(),
                },
            ]
        );

        sharing.set_primary_network_address(second)?;
        assert_eq!(sharing.address(), second);
        let persisted: String = rusqlite::Connection::open(home.path().join("sharing.sqlite3"))?
            .query_row(
                "SELECT value FROM preferences WHERE key=?1",
                [PRIMARY_NETWORK_IP_KEY],
                |row| row.get(0),
            )?;
        assert_eq!(persisted, "100.88.12.5");

        let local = sharing.local_address();
        sharing.set_primary_network_address(local)?;
        assert_eq!(sharing.address(), local);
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

        let session_lan: serde_json::Value = serde_json::from_str(
            &read_text(
                http.get(format!("http://{lan}/api/auth/session"))
                    .send()
                    .await?,
            )
            .await?,
        )?;
        assert_eq!(session_lan["auth"]["policy"], "remote-reachable");

        sharing.set_network(false)?;
        tokio::time::timeout(Duration::from_secs(5), async {
            while tokio::net::TcpStream::connect(lan).await.is_ok() {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await?;
        let session_local: serde_json::Value = serde_json::from_str(
            &read_text(
                http.get(format!("http://{local}/api/auth/session"))
                    .send()
                    .await?,
            )
            .await?,
        )?;
        assert_eq!(session_local["auth"]["policy"], "loopback-browser");
        http.get(format!("http://{local}/health"))
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }
}
