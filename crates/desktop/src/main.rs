#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::{error::Error, io, path::PathBuf, process::ExitCode};

use clap::{Parser, ValueHint};
use ice::runtime::{RuntimePaths, resolve_path};
#[cfg(all(windows, not(debug_assertions)))]
use windows_sys::Win32::{
    Foundation::INVALID_HANDLE_VALUE,
    System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE,
        STD_OUTPUT_HANDLE,
    },
};

#[cfg(any(target_os = "windows", target_os = "linux"))]
use ice_desktop_app as app;

#[derive(Parser)]
#[command(version, about = "Open ICE Code Desktop.")]
struct Options {
    /// ICE Code data directory. Defaults to ICE_HOME or ~/.ice.
    #[arg(long, value_hint = ValueHint::DirPath)]
    base_dir: Option<PathBuf>,

    /// Override the RUST_LOG filter.
    #[arg(long, value_enum)]
    log_level: Option<ice::logging::LogLevel>,

    /// Check that the installed language resources can be loaded.
    #[arg(long)]
    check_grammars: bool,

    /// Existing workspace directory to open on startup.
    #[arg(value_name = "WORKSPACE", value_hint = ValueHint::DirPath)]
    workspace: Option<PathBuf>,
}

fn main() -> ExitCode {
    #[cfg(target_os = "windows")]
    if std::env::var_os("WGPU_BACKEND").is_none() {
        // SAFETY: Called at process startup on the main thread before any other threads exist.
        unsafe { std::env::set_var("WGPU_BACKEND", "dx12") };
    }

    #[cfg(any(windows, target_os = "linux"))]
    let restarted = ice_desktop_updater::initialize(
        #[cfg(windows)]
        app::cleanup_cli_on_uninstall,
    );
    #[cfg(not(any(windows, target_os = "linux")))]
    let restarted = false;

    #[cfg(all(windows, not(debug_assertions)))]
    if !has_standard_handle(STD_OUTPUT_HANDLE) && !has_standard_handle(STD_ERROR_HANDLE) {
        // SAFETY: This can only attach to a console already owned by the parent process.
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }

    match start(Options::parse(), restarted) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            report_startup_error(error.as_ref());
            ExitCode::FAILURE
        }
    }
}

#[cfg(all(windows, not(debug_assertions)))]
fn has_standard_handle(kind: STD_HANDLE) -> bool {
    // SAFETY: The caller passes a standard handle identifier. We only inspect the result.
    let handle = unsafe { GetStdHandle(kind) };
    !handle.is_null() && handle != INVALID_HANDLE_VALUE
}

fn report_startup_error(error: &dyn Error) {
    #[cfg(all(windows, not(debug_assertions)))]
    if !has_standard_handle(STD_ERROR_HANDLE) {
        rfd::MessageDialog::new()
            .set_title("ICE Code Desktop")
            .set_description(error.to_string())
            .set_level(rfd::MessageLevel::Error)
            .show();
        return;
    }

    eprintln!("ICE Code Desktop: {error}");
}

fn start(options: Options, restarted: bool) -> Result<(), Box<dyn Error>> {
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    if options.check_grammars {
        return Ok(app::check_grammars()?);
    }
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
    #[cfg(any(windows, target_os = "linux"))]
    if !restarted {
        match ice_desktop_updater::apply_pending(&paths.userdata_dir()) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(error) => eprintln!("Could not apply the pending desktop update: {error}"),
        }
    }
    launch(paths, workspace, options.log_level)
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn launch(
    paths: RuntimePaths,
    workspace: Option<PathBuf>,
    level: Option<ice::logging::LogLevel>,
) -> Result<(), Box<dyn Error>> {
    app::run_with_log_level(paths, workspace, level)
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn launch(
    _paths: RuntimePaths,
    _workspace: Option<PathBuf>,
    _level: Option<ice::logging::LogLevel>,
) -> Result<(), Box<dyn Error>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Desktop startup is not supported on this platform yet",
    )
    .into())
}
