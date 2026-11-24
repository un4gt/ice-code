use std::{
    env, fs,
    io::{self, Write},
    net::{IpAddr, TcpListener},
    path::{Path, PathBuf},
    task::Poll,
};

use actix_web::{
    App, Error, HttpResponse, HttpServer,
    body::MessageBody,
    dev::{ServiceRequest, ServiceResponse},
    http::header,
    middleware::{self, Next},
    web,
};
use serde_json::json;
use t3coder_core::runtime::{RuntimeBinding, RuntimeMode, RuntimePaths, resolve_path};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use url::{Host, Position, Url};
use uuid::Uuid;

use crate::{ServerState, auth, orchestration::Orchestration, rpc, web_app};

pub use t3coder_core::runtime::DEFAULT_PORT;

#[derive(Default)]
pub struct LaunchOptions {
    pub mode: RuntimeMode,
    pub host: Option<IpAddr>,
    pub port: Option<u16>,
    pub base_dir: Option<PathBuf>,
    pub web_dir: Option<PathBuf>,
    pub dev_url: Option<Url>,
    pub cwd: Option<PathBuf>,
    pub open_browser: bool,
    pub log_websocket_events: bool,
}

/// Run the local HTTP/WebSocket service on the calling thread until shutdown.
pub fn run(options: LaunchOptions) -> io::Result<()> {
    actix_web::rt::System::new().block_on(run_server(options))
}

async fn run_server(options: LaunchOptions) -> io::Result<()> {
    let binding = RuntimeBinding::resolve(options.mode, options.host, options.port)?;

    let dev_url = options.dev_url.map(validate_dev_url).transpose()?;
    let web_dir = if dev_url.is_none() {
        Some(resolve_web_dir(options.web_dir)?)
    } else {
        None
    };

    let cwd = match options.cwd {
        Some(path) => resolve_path(&path)?,
        None => env::current_dir()?,
    };

    let state_dir = RuntimePaths::resolve(options.base_dir)?.userdata_dir();
    let listener = bind_listener(binding)?;
    let address = listener.local_addr()?;

    fs::create_dir_all(&cwd)?;
    let logs_dir = state_dir.join("logs");
    fs::create_dir_all(&logs_dir)?;
    let orchestration = Orchestration::open(&state_dir)?;
    let environment_id = load_environment_id(&state_dir)?;
    let environment = json!({
        "environmentId": environment_id.to_string(),
        "label": "ice code",
        "platform": { "os": environment_os(), "arch": environment_arch(), "machine": "desktop" },
        "serverVersion": env!("CARGO_PKG_VERSION"),
        "orchestrationProtocolVersion": 2,
        "capabilities": { "repositoryIdentity": false, "connectionProbe": true }
    });
    let startup_credential = Uuid::new_v4();
    let auth = auth::BrowserAuth::new(address.port(), startup_credential);
    let project_name = cwd
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("ice code");
    let now = OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .map_err(io::Error::other)?;
    let config = json!({
        "environment": environment,
        "auth": auth.descriptor(),
        "cwd": cwd.to_string_lossy(),
        "keybindingsConfigPath": state_dir.join("keybindings.json").to_string_lossy(),
        "keybindings": [],
        "issues": [],
        "providers": [],
        "availableEditors": [],
        "shellResumeCompletionMarker": true,
        "observability": {
            "logsDirectoryPath": logs_dir.to_string_lossy(),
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
    let state = web::Data::new(ServerState {
        address,
        web_dir,
        dev_url: dev_url.clone(),
        auth,
        environment,
        config,
        lifecycle,
        log_websocket_events: options.log_websocket_events,
        cwd,
        orchestration: orchestration.clone(),
    });

    let mut server = HttpServer::new(move || {
        App::new()
            .app_data(state.clone())
            .app_data(web::JsonConfig::default().limit(4096))
            .wrap(middleware::Compress::default())
            .wrap(middleware::from_fn(check_origin))
            .route("/health", web::get().to(health))
            .route("/.well-known/t3/environment", web::get().to(descriptor))
            .route("/api/auth/session", web::get().to(auth::session_state))
            .route("/api/auth/browser-session", web::post().to(auth::exchange))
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
            )
    })
    .listen(listener)?
    .run();
    // Actix starts the accept loop and installs its signal handlers on the first poll.
    if let Poll::Ready(result) = futures_util::poll!(&mut server) {
        return result;
    }
    orchestration.probe();
    let browser_origin = dev_url.as_ref().map_or_else(
        || format!("http://{address}"),
        |url| url.origin().ascii_serialization(),
    );
    let pairing_url = format!("{browser_origin}/pair#token={startup_credential}");
    println!("ice code listening on http://{address}");
    println!("pairingUrl: {pairing_url}");
    if options.open_browser
        && let Err(error) = open_browser(&pairing_url)
    {
        eprintln!("Could not open the browser. Open the pairingUrl above: {error}");
    }
    let result = server.await;
    orchestration.shutdown().await;
    result
}

fn resolve_web_dir(path: Option<PathBuf>) -> io::Result<PathBuf> {
    let path =
        path.unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/web/dist"));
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

async fn check_origin(
    request: ServiceRequest,
    next: Next<impl MessageBody>,
) -> Result<ServiceResponse<impl MessageBody>, Error> {
    let state = request
        .app_data::<web::Data<ServerState>>()
        .ok_or_else(|| actix_web::error::ErrorInternalServerError("Server state is unavailable"))?;
    let headers = request.headers();
    let host = headers
        .get(header::HOST)
        .and_then(|value| value.to_str().ok());
    let allowed_host = host.filter(|host| {
        *host == state.address.to_string()
            || host.eq_ignore_ascii_case(&format!("localhost:{}", state.address.port()))
            || state.dev_url.as_ref().is_some_and(|url| {
                host.eq_ignore_ascii_case(&url[Position::BeforeHost..Position::AfterPort])
            })
    });
    let same_origin = allowed_host.is_some_and(|host| {
        headers.get(header::ORIGIN).is_none_or(|origin| {
            origin.as_bytes() == format!("http://{host}").as_bytes()
                || state.dev_url.as_ref().is_some_and(|url| {
                    origin.as_bytes() == url.origin().ascii_serialization().as_bytes()
                })
        })
    });
    if !same_origin {
        return Err(actix_web::error::ErrorForbidden(
            "Only the local ice code origin is allowed",
        ));
    }
    next.call(request).await
}

fn load_environment_id(state_dir: &Path) -> io::Result<Uuid> {
    let path = state_dir.join("environment-id");
    let contents = match fs::read_to_string(&path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let identity = Uuid::new_v4();
            let mut file = tempfile::NamedTempFile::new_in(state_dir)?;
            writeln!(file, "{identity}")?;
            file.as_file().sync_all()?;
            match file.persist_noclobber(&path) {
                Ok(_) => return Ok(identity),
                Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                    fs::read_to_string(&path)?
                }
                Err(error) => return Err(error.error),
            }
        }
        Err(error) => return Err(error),
    };
    Uuid::parse_str(contents.trim())
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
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
