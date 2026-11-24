use std::{io, net::IpAddr, path::PathBuf};

use clap::Parser;
use t3coder_server::launch::{DEFAULT_PORT, LaunchOptions, run};
use url::Url;

#[derive(Parser)]
#[command(name = "ice-server", version, about = "Run the local ice code server.")]
struct Options {
    /// Loopback address to bind.
    #[arg(long, default_value = "127.0.0.1")]
    host: IpAddr,

    /// HTTP and WebSocket port. Use 0 to have the OS select a free port.
    #[arg(long, default_value_t = DEFAULT_PORT)]
    port: u16,

    /// ice code data directory. Defaults to ICE_HOME or ~/.ice.
    #[arg(long)]
    base_dir: Option<PathBuf>,

    /// Directory containing the built React frontend.
    #[arg(long, default_value = "apps/web/dist")]
    web_dir: PathBuf,

    /// Loopback Vite origin serving the React app in development.
    #[arg(long, env = "VITE_DEV_SERVER_URL")]
    dev_url: Option<Url>,

    /// Working directory. Defaults to the current directory.
    cwd: Option<PathBuf>,
}

fn main() -> io::Result<()> {
    let options = Options::parse();
    run(LaunchOptions {
        host: Some(options.host),
        port: Some(options.port),
        base_dir: options.base_dir,
        web_dir: Some(options.web_dir),
        dev_url: options.dev_url,
        cwd: options.cwd,
        ..LaunchOptions::default()
    })
}
