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

pub(crate) mod gateway;
pub use gateway::Destination;

pub use crate::auth::{Client, SCOPES, standard_scopes};
use crate::{ServerState, auth::BrowserAuth, launch, local::Session};

const PORT_SCAN_SPAN: u16 = 100;
const PRIMARY_NETWORK_IP_KEY: &str = "primary_network_ip";
const PUBLIC_ORIGIN_KEY: &str = "trusted_public_origin";
pub use ice::sharing::{NetworkEndpoint, PairingLink, PublicOrigin};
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
        let (lan, primary_network, public_origin) = {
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
            let public_origin = settings
                .query_row(
                    "SELECT value FROM preferences WHERE key=?1",
                    [PUBLIC_ORIGIN_KEY],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .map_err(io::Error::other)?
                .and_then(|value| PublicOrigin::parse(&value));
            // Always clear legacy persisted ephemeral ports so startups prefer DEFAULT_PORT again.
            settings
                .execute("UPDATE listener SET port=0 WHERE id=1", [])
                .map_err(io::Error::other)?;
            (lan, primary_network, public_origin)
        };
        let socket = bind_local_listener()?;
        let address = socket.local_addr()?;
        let auth = BrowserAuth::open(directory, address.port(), None)?;
        auth.public_origin.send_replace(public_origin);
        let mut state = launch::state_for(
            address,
            session.0.clone(),
            auth,
            directory,
            std::env::current_dir()?,
            false,
        )?;
        state.web_dir = launch::discover_web_dir();
        state.destinations.watch_sessions(&state.auth);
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
    pub fn public_origin(&self) -> Option<PublicOrigin> {
        self.state.auth.public_origin.borrow().clone()
    }
    pub fn set_public_origin(&mut self, origin: Option<PublicOrigin>) -> io::Result<()> {
        if self.public_origin() == origin {
            return Ok(());
        }
        let auth = &self.state.auth;
        auth.set_preference(
            PUBLIC_ORIGIN_KEY,
            origin.as_ref().map_or("", PublicOrigin::as_str),
        )?;
        auth.public_origin.send_replace(origin);
        Ok(())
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
        Ok(PairingLink::new(link.id, token))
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
            .wrap(middleware::from_fn(gateway::route))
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
    async fn paired_device_names_distinguish_clients_without_overriding_link_labels()
    -> Result<(), Box<dyn std::error::Error>> {
        let home = tempfile::tempdir()?;
        let session = Session::open(home.path())?;
        let sharing = Sharing::start(&session, home.path())?;
        let address = sharing.local_address();
        let http = Client::new(Options {
            timeout: Some(Duration::from_secs(5)),
            ..Options::default()
        })?;
        for (label, device, expected) in [
            ("", Some("  工作手机  "), "工作手机 · ICE Code Mobile"),
            ("  ", Some("Tablet-2"), "Tablet-2 · ICE Code Mobile"),
            ("客厅平板", Some("Tablet-2"), "客厅平板"),
            ("", None, "ICE Code Mobile"),
            ("", Some("  "), "ICE Code Mobile"),
            ("", Some("伪造\n第二行"), "ICE Code Mobile"),
        ] {
            let link = sharing.create(label, &["orchestration:read".into()])?;
            let url = link.url(address);
            let (_, token) = url.split_once("#token=").ok_or("missing pairing token")?;
            let mut body = serde_json::json!({"credential": token});
            if let Some(device) = device {
                body["deviceName"] = device.into();
            }
            http.request(
                Method::POST,
                format!("http://{address}/api/auth/browser-session"),
            )
            .header("User-Agent", "ICE Code Mobile")
            .json(&body)
            .send()
            .await?
            .error_for_status()?;
            let client = sharing
                .clients()?
                .into_iter()
                .find(|client| client.id == link.id)
                .ok_or("missing paired client")?;
            assert_eq!(client.label, expected);
            assert_eq!(client.peer, "127.0.0.1");
            assert!(!client.pending);
        }
        Ok(())
    }

    #[actix_web::test]
    async fn scoped_usage_keeps_the_browser_on_its_current_environment()
    -> Result<(), Box<dyn std::error::Error>> {
        use serde_json::json;

        async fn pair(
            client: &Client,
            host: &Sharing,
            link: PairingLink,
        ) -> Result<(url::Url, String), Box<dyn std::error::Error>> {
            let address = host.local_address();
            let origin = url::Url::parse(&format!("http://{address}/"))?;
            let url = link.url(address);
            let (_, credential) = url.split_once("#token=").ok_or("missing token")?;
            let response = client
                .request(Method::POST, origin.join("api/auth/browser-session")?)
                .json(&json!({"credential":credential}))
                .send()
                .await?
                .error_for_status()?;
            let (cookie, _) = response.headers()["set-cookie"]
                .to_str()?
                .split_once(';')
                .ok_or("missing cookie")?;
            Ok((origin, cookie.to_owned()))
        }

        let client = Client::new(Options {
            timeout: Some(Duration::from_secs(10)),
            ..Default::default()
        })?;
        let local = tempfile::tempdir()?;
        let child = tempfile::tempdir()?;
        let open = |home: &std::path::Path| {
            Session::open_with_config(home, ice::config::ConfigFile::new(home.join("config.toml")))
        };
        let windows = open(local.path())?;
        let ubuntu = open(child.path())?;
        let gateway = Sharing::start(&windows, local.path())?;
        let remote = Sharing::start(&ubuntu, child.path())?;
        let local_id = windows.environment().id;
        let remote_id = ubuntu.environment().id;
        let scopes = vec!["diagnostics:read".to_owned()];
        let delegated = pair(&client, &remote, remote.create("WSL", &scopes)?).await?;
        gateway.set_destinations([Destination::new(
            ubuntu.environment().clone(),
            1,
            move |requested| {
                assert_eq!(requested, ["diagnostics:read"]);
                let session = delegated.clone();
                async move { Ok(session) }
            },
        )]);
        let query = json!({"sinceDay":"2026-01-01","untilDay":"2026-01-02","timeZone":"UTC","provisional":true});
        for (include_host, permission) in [(true, false), (false, true), (true, true)] {
            let scope = if permission {
                "diagnostics:read"
            } else {
                "orchestration:read"
            };
            let link = gateway.create_for("Usage", &[scope.into()], include_host, &[remote_id])?;
            let (origin, cookie) = pair(&client, &gateway, link).await?;
            let post = |id| {
                client
                    .request(
                        Method::POST,
                        format!("{origin}api/auth/environments/{id}/usage"),
                    )
                    .header("Cookie", &cookie)
                    .json(&query)
            };
            if !permission {
                assert_eq!(post(remote_id).send().await?.status(), 403);
                assert_eq!(post(local_id).send().await?.status(), 403);
                continue;
            }
            if !include_host {
                assert_eq!(post(local_id).send().await?.status(), 403);
                continue;
            }
            let response = post(remote_id).send().await?.error_for_status()?;
            let summary: serde_json::Value = serde_json::from_str(&read_text(response).await?)?;
            assert_eq!(summary["sinceDay"], query["sinceDay"]);
            let state = client
                .get(origin.join("api/auth/environments")?)
                .header("Cookie", &cookie)
                .send()
                .await?
                .error_for_status()?;
            let state: serde_json::Value = serde_json::from_str(&read_text(state).await?)?;
            assert_eq!(state["activeEnvironmentId"], json!(local_id));
            gateway.set_destinations([]);
            assert_eq!(post(remote_id).send().await?.status(), 503);
            assert_eq!(post(local_id).send().await?.status(), 200);
        }
        drop(gateway);
        drop(remote);
        windows.shutdown().await;
        ubuntu.shutdown().await;
        Ok(())
    }

    #[actix_web::test]
    async fn browser_environment_grants_survive_switches_and_never_expand()
    -> Result<(), Box<dyn std::error::Error>> {
        use ice::sharing::SessionLifetime;
        use serde_json::{Value, json};
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        use time::{OffsetDateTime, format_description::well_known::Rfc3339};

        let home = tempfile::tempdir()?;
        let session = Session::open_with_config(
            home.path(),
            ice::config::ConfigFile::new(home.path().join("config.toml")),
        )?;
        let sharing = Sharing::start(&session, home.path())?;
        let local = session.environment().id;
        let ubuntu = Uuid::new_v4();
        let address = sharing.local_address();
        let origin = format!("http://{address}");
        let client = Client::new(Options {
            timeout: Some(Duration::from_secs(5)),
            ..Default::default()
        })?;
        let scopes = vec!["orchestration:read".into(), "access:write".into()];
        let expected = scopes.clone();
        let opened = Arc::new(AtomicUsize::new(0));
        let counter = opened.clone();
        sharing.set_destinations([Destination::with_expiring_sessions(
            ice::environment::EnvironmentIdentity {
                id: ubuntu,
                name: "Ubuntu".into(),
            },
            1,
            move |requested| {
                assert_eq!(requested, expected);
                // The first upstream cookie reaches its deadline on the first switch.
                let now = OffsetDateTime::now_utc().unix_timestamp();
                let expires = if counter.fetch_add(1, Ordering::Relaxed) == 0 {
                    now
                } else {
                    now + 3600
                };
                async move {
                    Ok((
                        url::Url::parse("http://127.0.0.1:1/").map_err(io::Error::other)?,
                        "test=1".into(),
                        Some(expires),
                    ))
                }
            },
        )]);
        assert!(sharing.create_for("empty", &scopes, false, &[]).is_err());
        for (include_host, targets, lifetime) in [
            (true, vec![], SessionLifetime::ThreeDays),
            (false, vec![ubuntu], SessionLifetime::SevenDays),
            (true, vec![ubuntu], SessionLifetime::ThirtyDays),
        ] {
            let link = sharing.create_with_lifetime(
                "browser",
                &scopes,
                include_host,
                &targets,
                lifetime,
            )?;
            let url = link.url(address);
            let (_, token) = url.split_once("#token=").ok_or("missing pairing token")?;
            let exchange = client
                .request(Method::POST, format!("{origin}/api/auth/browser-session"))
                .json(&json!({"credential": token, "sessionDays": 1}))
                .send()
                .await?
                .error_for_status()?;
            let (cookie, _) = exchange.headers()["set-cookie"]
                .to_str()?
                .split_once(';')
                .ok_or("missing cookie")?;
            let cookie = cookie.to_owned();
            let set_cookie =
                actix_web::cookie::Cookie::parse(exchange.headers()["set-cookie"].to_str()?)?;
            assert_eq!(
                set_cookie.max_age(),
                Some(time::Duration::seconds(lifetime.seconds()))
            );
            let get = |path: &str| {
                client
                    .get(format!("{origin}{path}"))
                    .header("Cookie", &cookie)
            };
            let post = |path: &str, body: Value| {
                client
                    .request(Method::POST, format!("{origin}{path}"))
                    .header("Cookie", &cookie)
                    .json(&body)
            };
            let switch = |id: Uuid| post("/api/auth/environment", json!({"environmentId":id}));
            let grant = get("/api/auth/environments")
                .send()
                .await?
                .error_for_status()?;
            let state: Value = serde_json::from_str(&read_text(grant).await?)?;
            let choices = state["environments"]
                .as_array()
                .ok_or("missing environments")?;
            assert_eq!(choices.len(), usize::from(include_host) + targets.len());
            assert_eq!(
                state["activeEnvironmentId"],
                json!(if include_host { local } else { ubuntu })
            );
            let body: Value = serde_json::from_str(&read_text(exchange).await?)?;
            let client_id = body["sessionId"].as_str().ok_or("missing session id")?;
            let snapshot = sharing
                .state
                .auth
                .snapshot(client_id, session.environment())?;
            let clients = snapshot["payload"]["clientSessions"]
                .as_array()
                .ok_or("missing browser sessions")?;
            let current = clients
                .iter()
                .find(|entry| entry["sessionId"] == client_id)
                .ok_or("missing current session")?;
            let issued = OffsetDateTime::parse(
                current["issuedAt"].as_str().ok_or("missing issue time")?,
                &Rfc3339,
            )?;
            let expires = OffsetDateTime::parse(
                current["expiresAt"].as_str().ok_or("missing expiry")?,
                &Rfc3339,
            )?;
            assert_eq!(
                expires - issued,
                time::Duration::seconds(lifetime.seconds())
            );
            assert_eq!(body["expiresAt"], current["expiresAt"]);
            if choices.len() == 1 {
                assert_eq!(clients.len(), 1);
                assert_eq!(clients[0]["sessionId"], client_id);
                let revoke = post("/api/auth/clients/revoke-others", json!({}))
                    .send()
                    .await?
                    .error_for_status()?;
                let result: Value = serde_json::from_str(&read_text(revoke).await?)?;
                assert_eq!(result["revokedCount"], 0);
                let denied = if include_host { ubuntu } else { local };
                assert_eq!(switch(denied).send().await?.status(), 403);
                let child = post(
                    "/api/auth/pairing-token",
                    json!({"environmentIds":[denied],"scopes":scopes}),
                );
                assert_eq!(child.send().await?.status(), 403);
                continue;
            }
            assert_eq!(clients.len(), 3);
            for invalid in [0, 2, 31, -1] {
                let rejected = post(
                    "/api/auth/pairing-token",
                    json!({"scopes":scopes,"sessionDays":invalid}),
                );
                assert_eq!(rejected.send().await?.status(), 400);
            }
            for (request, days) in [
                (json!({"scopes":scopes}), 1),
                (json!({"scopes":scopes,"sessionDays":7}), 7),
            ] {
                let created = post("/api/auth/pairing-token", request)
                    .send()
                    .await?
                    .error_for_status()?;
                let child: Value = serde_json::from_str(&read_text(created).await?)?;
                let response = client
                    .request(Method::POST, format!("{origin}/api/auth/browser-session"))
                    .json(&json!({"credential":child["credential"], "sessionDays":30}))
                    .send()
                    .await?
                    .error_for_status()?;
                let cookie =
                    actix_web::cookie::Cookie::parse(response.headers()["set-cookie"].to_str()?)?;
                assert_eq!(cookie.max_age(), Some(time::Duration::days(days)));
            }
            assert_eq!(switch(ubuntu).send().await?.status(), 200);
            assert_eq!(opened.load(Ordering::Relaxed), 1);
            assert_eq!(switch(ubuntu).send().await?.status(), 200);
            assert_eq!(switch(ubuntu).send().await?.status(), 200);
            assert_eq!(opened.load(Ordering::Relaxed), 2);
            assert!(!sharing.state.auth.active(client_id));
            assert!(sharing.state.auth.active_in(client_id, Some(ubuntu)));
            sharing.set_destinations([]);
            assert_eq!(get("/api/orchestration/shell").send().await?.status(), 503);
            assert!(!sharing.state.auth.active(client_id));
            assert_eq!(switch(local).send().await?.status(), 200);
            assert!(sharing.state.auth.active(client_id));
            assert_eq!(switch(ubuntu).send().await?.status(), 503);
            sharing.revoke(Some(client_id))?;
            assert_eq!(get("/api/auth/environments").send().await?.status(), 401);
        }
        Ok(())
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
    async fn public_origin_is_exact_persistent_and_revocable()
    -> Result<(), Box<dyn std::error::Error>> {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

        let home = tempfile::tempdir()?;
        let session = Session::open(home.path())?;
        let mut sharing = Sharing::start(&session, home.path())?;
        let origin =
            PublicOrigin::parse("https://ice.example.org:8443").ok_or("invalid test origin")?;
        let http = Client::new(Options {
            timeout: Some(Duration::from_secs(5)),
            ..Options::default()
        })?;
        let health = format!("http://{}/health", sharing.local_address());
        let public_request = || http.get(&health).header("Host", origin.authority());
        assert_eq!(public_request().send().await?.status(), 403);
        sharing.set_public_origin(Some(origin.clone()))?;
        assert!(!sharing.network());
        assert_eq!(public_request().send().await?.status(), 200);
        for invalid in [
            "http://ice.example.org:8443",
            "https://ice.example.org",
            "null",
        ] {
            assert_eq!(
                public_request()
                    .header("Origin", invalid)
                    .send()
                    .await?
                    .status(),
                403
            );
        }
        assert_eq!(
            http.get(&health)
                .header("Host", "ice.example.org")
                .header("X-Forwarded-Host", origin.authority())
                .send()
                .await?
                .status(),
            403
        );
        assert_eq!(
            http.get(&health)
                .header("Origin", origin.as_str())
                .send()
                .await?
                .status(),
            403
        );
        drop(sharing);
        let mut sharing = Sharing::start(&session, home.path())?;
        assert_eq!(sharing.public_origin().as_ref(), Some(&origin));
        let local = sharing.local_address();
        let link = sharing.create("Reader", &["orchestration:read".into()])?;
        let public_link = link.public_url(&origin);
        let token = public_link
            .strip_prefix("https://ice.example.org:8443/pair#token=")
            .ok_or("missing public link")?;
        let exchange = http
            .request(
                Method::POST,
                format!("http://{local}/api/auth/browser-session"),
            )
            .header("Host", origin.authority())
            .header("Origin", origin.as_str())
            .json(&serde_json::json!({"credential": token}))
            .send()
            .await?
            .error_for_status()?;
        let cookie = exchange.headers()["set-cookie"].to_str()?;
        assert!(cookie.contains("Secure") && cookie.contains("HttpOnly"));
        let (session_cookie, _) = cookie.split_once(';').ok_or("missing cookie attributes")?;

        // Exercise the real upgrade. Removing the address must also stop existing sockets.
        let mut stream = BufReader::new(tokio::net::TcpStream::connect(local).await?);
        let handshake = format!(
            "GET /ws HTTP/1.1\r\nHost: {}\r\nOrigin: {}\r\nCookie: {session_cookie}\r\n\
             Connection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n",
            origin.authority(),
            origin.as_str(),
        );
        stream.write_all(handshake.as_bytes()).await?;
        tokio::time::timeout(Duration::from_secs(5), async {
            let mut lines = (&mut stream).lines();
            assert!(
                lines
                    .next_line()
                    .await?
                    .is_some_and(|s| s.starts_with("HTTP/1.1 101 "))
            );
            while lines.next_line().await?.is_some_and(|s| !s.is_empty()) {}
            sharing.set_public_origin(None)?;
            assert_eq!(stream.read_u8().await?, 0x88);
            Ok::<_, io::Error>(())
        })
        .await??;
        let health = format!("http://{local}/health");
        assert_eq!(
            http.get(&health)
                .header("Host", origin.authority())
                .send()
                .await?
                .status(),
            403
        );
        assert_eq!(http.get(&health).send().await?.status(), 200);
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
