use std::{error::Error, io, path::PathBuf, process::ExitCode};

use clap::{Parser, ValueHint};
use t3coder_core::runtime::{RuntimePaths, resolve_path};

#[cfg(any(target_os = "windows", target_os = "linux"))]
mod activation;
#[cfg(any(target_os = "windows", target_os = "linux"))]
mod app;

#[derive(Parser)]
#[command(version, about = "Open the ice code desktop.")]
struct Options {
    /// ice code data directory. Defaults to ICE_HOME or ~/.ice.
    #[arg(long, value_hint = ValueHint::DirPath)]
    base_dir: Option<PathBuf>,

    /// Existing workspace directory to open on startup.
    #[arg(value_name = "WORKSPACE", value_hint = ValueHint::DirPath)]
    workspace: Option<PathBuf>,
}

fn main() -> ExitCode {
    match start(Options::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("ice code desktop: {error}");
            ExitCode::FAILURE
        }
    }
}

fn start(options: Options) -> Result<(), Box<dyn Error>> {
    let paths = RuntimePaths::resolve(options.base_dir)?;
    let workspace = options.workspace.as_deref().map(resolve_path).transpose()?;
    if let Some(path) = &workspace
        && !path.metadata()?.is_dir()
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Workspace must be a directory: {}", path.display()),
        )
        .into());
    }
    launch(paths, workspace)
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn launch(paths: RuntimePaths, workspace: Option<PathBuf>) -> Result<(), Box<dyn Error>> {
    app::run(paths, workspace)
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn launch(_paths: RuntimePaths, _workspace: Option<PathBuf>) -> Result<(), Box<dyn Error>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Desktop startup is not supported on this platform yet",
    )
    .into())
}
