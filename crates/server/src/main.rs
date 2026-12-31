use std::{io, net::IpAddr, path::PathBuf};

use clap::Parser;
use ice_code_server::{
    api_schema,
    launch::{DEFAULT_PORT, LaunchOptions, run, standalone_web_dir},
};
use url::Url;

#[derive(Parser)]
#[command(name = "ice-server", version, about = "Run ICE Code Server locally.")]
struct Options {
    /// Return the running environment and a one-time pairing credential over local IPC.
    #[arg(long)]
    pair_json: bool,

    /// Inspect the running environment without creating a credential.
    #[arg(long, requires = "pair_json")]
    probe: bool,

    /// Show how to update ice-server.
    #[arg(long, exclusive = true)]
    update: bool,

    /// Export the server OpenAPI 3.1 schema JSON to a file path (or `-` for stdout).
    #[arg(long, exclusive = true, value_name = "PATH")]
    export_openapi: Option<PathBuf>,

    /// Shut down when the parent closes standard input.
    #[arg(long)]
    parent_stdin: bool,

    /// Loopback address to bind.
    #[arg(long, default_value = "127.0.0.1")]
    host: IpAddr,

    /// HTTP and WebSocket port. Use 0 to have the OS select a free port.
    #[arg(long, default_value_t = DEFAULT_PORT)]
    port: u16,

    /// ICE Code data directory. Defaults to ICE_HOME or ~/.ice.
    #[arg(long)]
    base_dir: Option<PathBuf>,

    /// Override the RUST_LOG filter.
    #[arg(long, value_enum)]
    log_level: Option<ice::logging::LogLevel>,

    /// Directory containing the built React frontend.
    #[arg(long)]
    web_dir: Option<PathBuf>,

    /// Loopback Vite origin serving the React app in development.
    #[arg(long, env = "VITE_DEV_SERVER_URL")]
    dev_url: Option<Url>,

    /// Working directory. Defaults to the current directory.
    cwd: Option<PathBuf>,
}

fn main() -> io::Result<()> {
    let options = Options::parse();
    if options.pair_json {
        return ice_code_server::launch::pair(options.base_dir, options.probe, true);
    }
    if options.update {
        return ice::update::run(env!("CARGO_PKG_NAME"), env!("CARGO_PKG_VERSION"));
    }
    if let Some(path) = options.export_openapi {
        return api_schema::write_openapi(&path);
    }
    run(LaunchOptions {
        parent_stdin: options.parent_stdin,
        host: Some(options.host),
        port: Some(options.port),
        base_dir: options.base_dir,
        log_level: options.log_level,
        web_dir: options.web_dir.or_else(standalone_web_dir),
        dev_url: options.dev_url,
        cwd: options.cwd,
        ..LaunchOptions::default()
    })
}
