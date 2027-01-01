use std::{
    env, fs, io,
    net::{IpAddr, SocketAddr, TcpListener},
    path::{Path, PathBuf},
    sync::Arc,
    task::Poll,
};

use actix_web::{
    App, Error, HttpMessage, HttpResponse, HttpServer,
    body::MessageBody,
    dev::{ServiceRequest, ServiceResponse},
    http::header,
    middleware::{self, Next},
    web,
};
use ice::{
    config::ConfigFile,
    runtime::{RuntimeBinding, RuntimeMode, RuntimePaths, resolve_path},
};
use serde_json::json;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use url::{Host, Position, Url};
use uuid::Uuid;

use crate::{ServerState, auth, orchestration::Orchestration, rpc, web_app};

pub use ice::runtime::DEFAULT_PORT;

/// Locate an on-disk built web frontend when assets are not embedded in the binary.
pub(crate) fn discover_web_dir() -> Option<PathBuf> {
    if !web_app::BUNDLED.is_empty() {
        return None;
    }
    let env_dir = env::var_os("ICE_WEB_DIST")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let exe_dir = env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let cwd = env::current_dir().ok();
    discover_web_dir_from(
        env_dir,
        exe_dir.as_deref(),
        cwd.as_deref(),
        Some(Path::new(env!("CARGO_MANIFEST_DIR"))),
    )
}

pub(crate) fn discover_web_dir_from(
    env_dir: Option<PathBuf>,
    exe_dir: Option<&Path>,
    cwd: Option<&Path>,
    manifest_dir: Option<&Path>,
) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(dir) = env_dir {
        candidates.push(dir);
    }
    if let Some(parent) = exe_dir {
        candidates.push(parent.join("web-dist"));
        if let Some(grandparent) = parent.parent() {
            candidates.push(grandparent.join("web-dist"));
        }
        candidates.push(parent.join("apps/web/dist"));
    }
    if let Some(cwd) = cwd {
        candidates.push(cwd.join("apps/web/dist"));
    }
    if let Some(manifest) = manifest_dir {
        candidates.push(manifest.join("../../apps/web/dist"));
    }
    candidates.into_iter().find_map(|candidate| {
        let canonical = candidate.canonicalize().ok()?;
        canonical.join("index.html").is_file().then_some(canonical)
    })
}

/// The standalone server historically serves this path relative to its working directory.
pub fn standalone_web_dir() -> Option<PathBuf> {
    discover_web_dir()
}

#[derive(Default)]
pub struct LaunchOptions {
    pub mode: RuntimeMode,
    pub parent_stdin: bool,
    pub host: Option<IpAddr>,
    pub port: Option<u16>,
    pub lan: bool,
    pub base_dir: Option<PathBuf>,
    pub web_dir: Option<PathBuf>,
    pub dev_url: Option<Url>,
    pub cwd: Option<PathBuf>,
    pub open_browser: bool,
    pub log_websocket_events: bool,
    pub log_level: Option<ice::logging::LogLevel>,
}

/// Run the local HTTP/WebSocket service on the calling thread until shutdown.
pub fn run(options: LaunchOptions) -> io::Result<()> {
    let state_dir = RuntimePaths::resolve(options.base_dir.clone())?.userdata_dir();
    fs::create_dir_all(&state_dir)?;
    let _logs = ice::logging::init(
        &state_dir,
        ice::logging::Component::Server,
        options.log_level,
    );
    let result = actix_web::rt::System::new().block_on(run_server(options, state_dir));
    match &result {
        Ok(()) => tracing::info!("server stopped"),
        Err(error) => tracing::error!(kind = ?error.kind(), "server failed"),
    }
    result
}

async fn run_server(options: LaunchOptions, state_dir: PathBuf) -> io::Result<()> {
    let binding = if options.lan && options.host.is_none() {
        RuntimeBinding::resolve_lan(options.mode, options.port)?
    } else {
        RuntimeBinding::resolve(options.mode, options.host, options.port)?
    };

    let dev_url = options.dev_url.map(validate_dev_url).transpose()?;
    let web_dir = if dev_url.is_none() {
        match options.web_dir {
            Some(path) => Some(resolve_web_dir(path)?),
            None => discover_web_dir(),
        }
    } else {
        None
    };

    let cwd = match options.cwd {
        Some(path) => resolve_path(&path)?,
        None => env::current_dir()?,
    };

    let listener = bind_listener(binding)?;
    let address = listener.local_addr()?;

    fs::create_dir_all(&cwd)?;
    let orchestration = Orchestration::open_with_config(&state_dir, ConfigFile::user()?)?;
    if let Some(error) = &orchestration.configuration_error {
        tracing::warn!("server configuration could not be loaded");
        eprintln!("{error}");
    }
    let startup_credential = Uuid::new_v4();
    let auth = auth::BrowserAuth::open(&state_dir, address.port(), None)?;
    // Only the private, parent-owned WSL control connection needs to cover the
    // longest device grant. A normal server launch uses the pairing default.
    let managed = options.parent_stdin && options.port == Some(0) && address.ip().is_loopback();
    let startup = auth.issue_startup(
        startup_credential,
        if managed {
            ice::sharing::SessionLifetime::ThirtyDays
        } else {
            ice::sharing::SessionLifetime::default()
        },
    )?;
    auth.set_remote_reachable(!address.ip().is_loopback());
    let state = state_for(
        address,
        orchestration.clone(),
        auth.clone(),
        &state_dir,
        cwd,
        options.log_websocket_events,
    )?;
    let state = web::Data::new(ServerState {
        web_dir,
        dev_url: dev_url.clone(),
        ..state
    });
    let mut server = HttpServer::new(move || {
        App::new()
            .app_data(state.clone())
            .app_data(web::JsonConfig::default().limit(4096))
            .wrap(middleware::Compress::default())
            .wrap(middleware::from_fn(check_origin))
            .configure(routes)
    })
    .listen(listener)?
    .run();
    // Actix starts the accept loop and installs its signal handlers on the first poll.
    if let Poll::Ready(result) = futures_util::poll!(&mut server) {
        return result;
    }
    orchestration.listen_for_thread_commands();
    orchestration.probe();
    let display_address = if address.ip().is_unspecified() {
        SocketAddr::new(std::net::Ipv4Addr::LOCALHOST.into(), address.port())
    } else {
        address
    };
    let browser_origin = dev_url.as_ref().map_or_else(
        || format!("http://{display_address}"),
        |url| url.origin().ascii_serialization(),
    );
    let pairing_url = format!("{browser_origin}/pair#token={startup_credential}");
    tracing::info!(
        port = address.port(),
        loopback = address.ip().is_loopback(),
        "server listening"
    );
    println!("ICE Code listening on http://{address}");
    if address.ip().is_unspecified()
        && let Some(lan_ip) = crate::sharing::preferred_lan_ip()
    {
        println!("lan: http://{lan_ip}:{}", address.port());
    }
    println!("pairingUrl: {pairing_url}");
    if options.open_browser
        && let Err(error) = open_browser(&pairing_url)
    {
        eprintln!("Could not open the browser. Open the pairingUrl above: {error}");
    }
    if options.parent_stdin {
        let handle = server.handle();
        std::thread::Builder::new()
            .name("ice-parent-stdin".into())
            .spawn(move || {
                let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
                actix_web::rt::System::new().block_on(handle.stop(true));
            })?;
    }
    let result = server.await;
    if managed && let Err(error) = auth.revoke(Some(&startup.id), None, None) {
        tracing::warn!(kind = ?error.kind(), "failed to revoke managed server session");
    }
    orchestration.shutdown().await;
    result
}

/// The protected local CLI socket serves both Desktop and standalone instances.
/// A weak reference prevents the CLI from extending the HTTP listener's lifetime.
pub(super) struct PairingEndpoint {
    port: u16,
    auth: std::sync::Weak<auth::BrowserAuth>,
}

impl PairingEndpoint {
    pub(super) fn describe(&self, id: Uuid, probe: bool) -> io::Result<serde_json::Value> {
        let auth = self
            .auth
            .upgrade()
            .ok_or_else(|| io::Error::other("ICE Code is shutting down"))?;
        let mut info = json!({
            "running": true, "environmentId": id, "port": self.port,
            "serverVersion": env!("CARGO_PKG_VERSION"),
        });
        if !probe {
            let credential = Uuid::new_v4();
            auth.issue_for(
                credential,
                "ICE Code CLI",
                &auth::standard_scopes(),
                &[],
                None,
                ice::sharing::SessionLifetime::default(),
            )?;
            info["credential"] = json!(credential);
        }
        Ok(info)
    }
}

/// Print a one-use link only to the invoking user's stdout. Probes never mint a token.
pub fn pair(base_dir: Option<PathBuf>, probe: bool, json: bool) -> io::Result<()> {
    let directory = RuntimePaths::resolve(base_dir)?.userdata_dir();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let result = runtime.block_on(crate::thread_cli::request(
        &directory,
        crate::thread_cli::Request::Pair { probe },
    ));
    let info = match result {
        Ok(info) => info,
        Err(error)
            if json
                && matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) =>
        {
            json!({"running":false})
        }
        Err(error) => return Err(error),
    };
    if json || probe {
        println!("{info}");
    } else {
        let credential = info["credential"]
            .as_str()
            .ok_or_else(|| io::Error::other("Missing pairing credential"))?;
        println!("http://127.0.0.1:{}/pair#token={credential}", info["port"]);
    }
    Ok(())
}

pub(crate) fn state_for(
    address: SocketAddr,
    orchestration: Arc<Orchestration>,
    auth: Arc<auth::BrowserAuth>,
    state_dir: &Path,
    cwd: PathBuf,
    log_websocket_events: bool,
) -> io::Result<ServerState> {
    if address.is_ipv4() && (address.ip().is_loopback() || address.ip().is_unspecified()) {
        orchestration.pairing.get_or_init(|| PairingEndpoint {
            port: address.port(),
            auth: Arc::downgrade(&auth),
        });
    }
    let identity = orchestration.environment();
    let environment = json!({
        "environmentId": identity.id.to_string(),
        "label": identity.name,
        "platform": { "os": environment_os(), "arch": environment_arch(), "machine": "desktop" },
        "serverVersion": env!("CARGO_PKG_VERSION"),
        "orchestrationProtocolVersion": 2,
        "capabilities": {
            "repositoryIdentity": false,
            "connectionProbe": true,
            "fileAttachments": { "maxUploadBytes": crate::local::MAX_ATTACHMENT_BYTES },
            "freshContext": true,
            "threadFork": true,
            "editFromHere": true,
            "conversationRollback": true,
            "threadExport": true,
            "nativeSessionHandoff": true,
            "agentSessions": true,
            "agentSessionMigrationPreflight": true,
            "worktreeLaunch": true,
            "sideChats": true,
            "providerWorkspaceSnapshotsOnDemand": true,
            "vcsBranchStatus": true
        }
    });
    let project_name = cwd
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("ICE Code");
    let now = OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .map_err(io::Error::other)?;
    let config = json!({
        "environment": environment,
        "auth": auth.descriptor(),
        "cwd": cwd.to_string_lossy(),
        "keybindingsConfigPath": state_dir.join("keybindings.json").to_string_lossy(),
        "keybindings": [{
            "command": "terminal.toggle",
            "shortcut": { "key": "j", "metaKey": false, "ctrlKey": false, "shiftKey": false, "altKey": false, "modKey": true }
        }],
        "issues": [],
        "providers": [],
        "availableEditors": [],
        "shellResumeCompletionMarker": true,
        "observability": {
            "logsDirectoryPath": state_dir.join("logs").to_string_lossy(),
            "localTracingEnabled": false,
            "otlpTracesEnabled": false,
            "otlpMetricsEnabled": false,
            "otlpLogsEnabled": false
        },
        "settings": {}
    });
    let lifecycle = vec![
        json!({"version": 1, "sequence": 1, "type": "welcome", "payload": {
            "environment": environment, "cwd": cwd.to_string_lossy(), "projectName": project_name,
            "bootstrapStatus": "complete"
        }}),
        json!({"version": 1, "sequence": 2, "type": "ready", "payload": {
            "environment": environment, "at": now
        }}),
    ];
    Ok(ServerState {
        destinations: Default::default(),
        address,
        web_dir: None,
        dev_url: None,
        auth,
        assets: Arc::new(rpc::assets::AssetRegistry::default()),
        environment,
        config,
        lifecycle,
        log_websocket_events,
        cwd,
        orchestration: orchestration.clone(),
    })
}
pub(crate) fn routes(config: &mut web::ServiceConfig) {
    crate::sharing::gateway::routes(config);
    auth::access::routes(config);
    crate::mcp::shared::configure(config);
    config.service(
        web::resource("/api/orchestration/workspace/save")
            .app_data(web::JsonConfig::default().limit(rpc::FILE_SAVE_BYTES))
            .route(web::post().to(rpc::save_file)),
    );
    config.service(
        web::resource("/api/orchestration/session-migrations")
            .app_data(
                web::JsonConfig::default().limit(crate::agent_sessions::MIGRATION_REQUEST_BYTES),
            )
            .route(web::post().to(rpc::accept_migration)),
    );
    config.service(
        web::resource("/api/workflow-hooks/{token}")
            .app_data(web::PayloadConfig::new(1024 * 1024))
            .route(web::post().to(crate::workflows::receive)),
    );
    config
        .route("/health", web::get().to(health))
        .route("/.well-known/t3/environment", web::get().to(descriptor))
        .route("/api/auth/session", web::get().to(auth::session_state))
        .route(
            "/api/orchestration/attachments",
            web::post().to(crate::mcp::attachments::upload_from_client),
        )
        .route("/api/auth/browser-session", web::post().to(auth::exchange))
        .route("/api/auth/logout", web::post().to(auth::logout))
        .route(
            "/api/assets/{token}/{name}",
            web::get().to(rpc::assets::serve),
        )
        .route(
            "/api/orchestration/threads/{thread}/visualizations/{reply}",
            web::get().to(rpc::visualization_document),
        )
        .route(
            "/api/orchestration/shell",
            web::get().to(rpc::shell_snapshot),
        )
        .route(
            "/api/orchestration/threads/{thread_id}",
            web::get().to(rpc::thread_snapshot),
        )
        .route(
            "/api/orchestration/threads/{thread_id}/bounded",
            web::get().to(rpc::bounded_thread_snapshot),
        )
        .route(
            "/api/orchestration/threads/{thread_id}/history",
            web::get().to(rpc::thread_history),
        )
        .route(
            "/api/orchestration/threads/{thread_id}/export.md",
            web::get().to(rpc::thread_markdown),
        )
        // The bundled client sends local traces even when no trace exporter is configured.
        .route(
            "/api/observability/v1/traces",
            web::post().to(|| async { HttpResponse::NoContent().finish() }),
        )
        .route("/ws", web::get().to(rpc::upgrade))
        .service(
            web::resource("/{path:.*}")
                .route(web::get().to(web_app::file))
                .route(web::head().to(web_app::file)),
        );
}
fn resolve_web_dir(path: PathBuf) -> io::Result<PathBuf> {
    let path = path.canonicalize().map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "Cannot open frontend directory {} ({error}). Pass --dev-url or use ice-server --web-dir.",
                path.display()
            ),
        )
    })?;
    if !path.join("index.html").is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("Missing index.html in {}", path.display()),
        ));
    }
    Ok(path)
}

fn validate_dev_url(url: Url) -> io::Result<Url> {
    let loopback = match url.host() {
        Some(Host::Domain(host)) => host == "localhost",
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    if loopback
        && matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && url.path() == "/"
        && url.query().is_none()
        && url.fragment().is_none()
    {
        Ok(url)
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "--dev-url must be a loopback HTTP(S) origin",
        ))
    }
}

fn bind_listener(binding: RuntimeBinding) -> io::Result<TcpListener> {
    let result = TcpListener::bind(binding.address());
    if let Err(error) = &result
        && error.kind() == io::ErrorKind::AddrInUse
        && let Some(address) = binding.fallback_address()
    {
        return TcpListener::bind(address);
    }
    result
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn open_browser(url: &str) -> io::Result<()> {
    open::that_detached(url)
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn open_browser(_url: &str) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Automatic browser opening is not supported on this platform yet",
    ))
}

async fn health() -> HttpResponse {
    HttpResponse::Ok().json(json!({ "status": "ok" }))
}

async fn descriptor(state: web::Data<ServerState>) -> HttpResponse {
    HttpResponse::Ok()
        .insert_header((header::CACHE_CONTROL, "no-store"))
        .json(&state.environment)
}

fn host_port(host: &str) -> Option<(&str, u16)> {
    if let Some(rest) = host.strip_prefix('[') {
        let (addr, tail) = rest.split_once(']')?;
        let port = tail.strip_prefix(':')?.parse::<u16>().ok()?;
        Some((addr, port))
    } else {
        let (addr, port) = host.rsplit_once(':')?;
        let port = port.parse::<u16>().ok()?;
        Some((addr, port))
    }
}

fn is_allowed_host(host: &str, state: &ServerState) -> bool {
    if host.eq_ignore_ascii_case(&state.address.to_string()) {
        return true;
    }
    if state.dev_url.as_ref().is_some_and(|url| {
        host.eq_ignore_ascii_case(&url[Position::BeforeHost..Position::AfterPort])
    }) {
        return true;
    }
    let Some((name, port)) = host_port(host) else {
        return false;
    };
    if port != state.address.port() || name.is_empty() {
        return false;
    }
    if state.address.ip().is_loopback() {
        return name.eq_ignore_ascii_case("localhost") || name == "127.0.0.1" || name == "::1";
    }
    !name
        .chars()
        .any(|c| c.is_whitespace() || c == '/' || c == '\\')
}

pub(crate) async fn check_origin(
    request: ServiceRequest,
    next: Next<impl MessageBody>,
) -> Result<ServiceResponse<impl MessageBody>, Error> {
    let state = request
        .app_data::<web::Data<ServerState>>()
        .ok_or_else(|| actix_web::error::ErrorInternalServerError("Server state is unavailable"))?;
    let headers = request.headers();
    if headers.get_all(header::HOST).count() != 1 || headers.get_all(header::ORIGIN).count() > 1 {
        return Err(actix_web::error::ErrorForbidden("Invalid Host or Origin"));
    }
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| actix_web::error::ErrorForbidden("Invalid Host"))?;
    let origin = headers
        .get(header::ORIGIN)
        .map(|value| value.to_str())
        .transpose()
        .map_err(|_| actix_web::error::ErrorForbidden("Invalid Origin"))?;
    if is_allowed_host(host, state) {
        let same_origin = origin.is_none_or(|origin| {
            origin.eq_ignore_ascii_case(&format!("http://{host}"))
                || origin.eq_ignore_ascii_case(&format!("https://{host}"))
                || state.dev_url.as_ref().is_some_and(|url| {
                    origin.eq_ignore_ascii_case(&url.origin().ascii_serialization())
                })
        });
        if same_origin {
            return next.call(request).await;
        }
    } else if state.address.ip().is_loopback() {
        // Only a local proxy preserving the public Host can use this path.
        // Subscribe before checking so removal also closes an in-flight upgrade.
        let access = state.auth.public_origin.subscribe();
        let trusted = access.borrow().as_ref().is_some_and(|public| {
            host.eq_ignore_ascii_case(public.authority())
                && origin.is_none_or(|value| value.eq_ignore_ascii_case(public.as_str()))
        });
        if trusted {
            request.extensions_mut().insert(auth::PublicAccess(access));
            return next.call(request).await;
        }
    }
    Err(actix_web::error::ErrorForbidden(
        "Only the local ICE Code origin is allowed",
    ))
}

fn environment_os() -> &'static str {
    match env::consts::OS {
        "macos" => "darwin",
        "linux" => "linux",
        "windows" => "windows",
        _ => "unknown",
    }
}

fn environment_arch() -> &'static str {
    match env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        _ => "other",
    }
}
