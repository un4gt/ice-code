use std::{
    env,
    ffi::OsString,
    io,
    net::{IpAddr, Ipv4Addr},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use clap::{Args, Parser, Subcommand, ValueEnum, ValueHint, builder::BoolishValueParser};
use ice::{
    desktop_activation,
    logging::{self, LogLevel},
    runtime::{RuntimeMode, RuntimePaths, resolve_path},
};
use ice_code_server::launch::LaunchOptions;
use url::Url;

#[derive(Parser)]
#[command(
    name = "ice",
    bin_name = "ice",
    about = "Run ICE Code in this terminal and open it in your browser. To use it from your other devices, run `ice up`.",
    override_usage = "ice [OPTIONS] [CWD]\n       ice [GLOBAL OPTIONS] <COMMAND>",
    subcommand_precedence_over_arg = true
)]
pub(crate) struct Cli {
    #[command(flatten)]
    pub(crate) server: ServerArgs,

    /// Create a project for the working directory on startup when missing.
    #[arg(long)]
    pub(crate) auto_bootstrap_project_from_cwd: bool,

    #[command(flatten)]
    pub(crate) global: GlobalArgs,

    #[command(subcommand)]
    pub(crate) command: Option<Commands>,
}

#[derive(Args)]
#[command(next_help_heading = "Global Options")]
pub(crate) struct GlobalArgs {
    /// Show version information.
    #[arg(short = 'v', long, global = true)]
    pub(crate) version: bool,

    /// Start wizard mode for a command.
    #[arg(long, global = true)]
    pub(crate) wizard: bool,

    /// Print a shell completion script.
    #[arg(long, global = true, value_enum, value_name = "SHELL")]
    pub(crate) completions: Option<CompletionShell>,

    /// Set the minimum log level. "warning" is an alias for "warn".
    #[arg(long, global = true, value_enum, value_name = "LEVEL")]
    pub(crate) log_level: Option<LogLevel>,
}

#[derive(Args)]
pub(crate) struct ServerArgs {
    /// Working directory for provider sessions (defaults to the current directory).
    #[arg(value_name = "CWD", value_hint = ValueHint::DirPath)]
    pub(crate) cwd: Option<PathBuf>,

    /// Runtime mode. Desktop keeps a fixed default port and opens no browser.
    #[arg(long, value_enum)]
    mode: Option<RuntimeModeArg>,

    /// Port for the HTTP/WebSocket server. Use 0 to let the OS choose.
    #[arg(long)]
    port: Option<u16>,

    /// Loopback host to bind (for example, 127.0.0.1 or ::1).
    #[arg(long)]
    host: Option<String>,

    #[command(flatten)]
    data: DataArgs,

    /// Development web URL to proxy or redirect to.
    #[arg(long, env = "VITE_DEV_SERVER_URL", value_hint = ValueHint::Url)]
    dev_url: Option<Url>,

    /// Disable automatic browser opening.
    #[arg(long)]
    no_browser: bool,

    /// Read one-time bootstrap secrets from the given file descriptor.
    #[arg(long, value_parser = clap::value_parser!(i32).range(0..))]
    bootstrap_fd: Option<i32>,

    /// Emit server-side logs for outbound WebSocket events.
    #[arg(long, visible_alias = "log-ws-events", env = "ICE_LOG_WS_EVENTS", value_parser = BoolishValueParser::new())]
    log_websocket_events: bool,

    /// Expose this backend over HTTPS on the tailnet using Tailscale Serve.
    #[arg(long)]
    tailscale_serve: bool,

    /// HTTPS port when Tailscale Serve is enabled.
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..))]
    tailscale_serve_port: Option<u16>,

    /// Accept connections from the local network and tailnet.
    #[arg(long)]
    lan: bool,
}

impl ServerArgs {
    pub(crate) fn launch_options(
        self,
        headless: bool,
        auto_bootstrap_project_from_cwd: bool,
        log_level: Option<LogLevel>,
    ) -> io::Result<LaunchOptions> {
        let unavailable = [
            (self.tailscale_serve, "--tailscale-serve"),
            (
                self.tailscale_serve_port.is_some(),
                "--tailscale-serve-port",
            ),
            (self.bootstrap_fd.is_some(), "--bootstrap-fd"),
            (
                auto_bootstrap_project_from_cwd,
                "--auto-bootstrap-project-from-cwd",
            ),
        ];
        if let Some((_, flag)) = unavailable.into_iter().find(|(requested, _)| *requested) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("{flag} is not supported by the current server"),
            ));
        }

        let mode = match self.mode.unwrap_or(RuntimeModeArg::Web) {
            RuntimeModeArg::Web => RuntimeMode::Web,
            RuntimeModeArg::Desktop => RuntimeMode::Desktop,
        };
        let host = self.host.as_deref().map(parse_host).transpose()?;
        if self.lan && host.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Cannot combine --lan with an explicit --host",
            ));
        }
        let log_websocket_events = self.log_websocket_events
            && matches!(
                log_level.unwrap_or(LogLevel::Info),
                LogLevel::Trace | LogLevel::Debug | LogLevel::Info
            );
        Ok(LaunchOptions {
            mode,
            host,
            port: self.port,
            lan: self.lan,
            base_dir: self.data.base_dir,
            cwd: self.cwd,
            dev_url: self.dev_url,
            open_browser: mode == RuntimeMode::Web && !headless && !self.no_browser,
            log_websocket_events,
            log_level,
            ..LaunchOptions::default()
        })
    }
}

fn parse_host(host: &str) -> io::Result<IpAddr> {
    if host.eq_ignore_ascii_case("localhost") {
        return Ok(Ipv4Addr::LOCALHOST.into());
    }
    host.parse()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))
}

#[derive(Args)]
struct DataArgs {
    /// ICE Code data directory. Runtime state lives under userdata.
    #[arg(long, value_hint = ValueHint::DirPath)]
    base_dir: Option<PathBuf>,
}

#[derive(Args)]
pub(crate) struct AppArgs {
    /// Project directory (defaults to the current directory).
    #[arg(value_name = "PATH", value_hint = ValueHint::DirPath)]
    path: Option<PathBuf>,

    #[command(flatten)]
    data: DataArgs,
}

impl AppArgs {
    pub(crate) fn run(self, level: Option<LogLevel>) -> io::Result<()> {
        let workspace = resolve_path(self.path.as_deref().unwrap_or(Path::new(".")))?;
        let paths = RuntimePaths::resolve(self.data.base_dir)?;
        let _logs = logging::init(&paths.userdata_dir(), logging::Component::Cli, level);
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(desktop_activation::open_workspace(&paths, &workspace))
            .inspect_err(
                |error| tracing::error!(kind = ?error.kind(), "desktop activation failed"),
            )?;
        tracing::info!("desktop workspace activation sent");
        println!("Opened {} in ICE Code Desktop.", workspace.display());
        Ok(())
    }
}

#[derive(Args)]
pub(crate) struct DesktopArgs {
    /// Existing workspace directory to open on startup.
    #[arg(value_name = "WORKSPACE", value_hint = ValueHint::DirPath)]
    workspace: Option<PathBuf>,

    #[command(flatten)]
    data: DataArgs,
}

impl DesktopArgs {
    pub(crate) fn run(self, level: Option<LogLevel>) -> io::Result<()> {
        let executable = match env::var_os("ICE_DESKTOP_EXE").filter(|value| !value.is_empty()) {
            Some(path) => PathBuf::from(path),
            None => env::current_exe()?
                .with_file_name(format!("ice-desktop{}", env::consts::EXE_SUFFIX)),
        };
        if !executable.try_exists()? {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!(
                    "Could not find {}. Run `cargo build -p ice-desktop` or install both executables together.",
                    executable.display()
                ),
            ));
        }

        let mut command = Command::new(executable);
        if let Some(level) = level {
            command.arg("--log-level").arg(level.directive());
        }
        if let Some(base_dir) = self.data.base_dir {
            let mut option = OsString::from("--base-dir=");
            option.push(base_dir);
            command.arg(option);
        }
        if let Some(workspace) = self.workspace {
            let workspace = resolve_path(&workspace)?;
            if !workspace.metadata()?.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("Workspace must be a directory: {}", workspace.display()),
                ));
            }
            command.arg("--").arg(workspace);
        }
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::{io::AsRawHandle, process::CommandExt};
            use windows_sys::Win32::{
                Foundation::{HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation},
                System::Threading::DETACHED_PROCESS,
            };

            // Command assigns NUL to the child's streams, but Windows also copies
            // other inheritable handles, including the launcher's original pipes.
            for handle in [
                io::stdin().as_raw_handle(),
                io::stdout().as_raw_handle(),
                io::stderr().as_raw_handle(),
            ] {
                if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
                    // SAFETY: These standard handles belong to this short-lived launcher.
                    if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) } == 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
            }
            command.creation_flags(DETACHED_PROCESS);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        command.spawn().map(|_| ())
    }
}

#[derive(Subcommand)]
pub(crate) enum Commands {
    /// Run ICE Code in this terminal without opening a browser.
    Serve(ServerArgs),
    /// Start ICE Code Desktop.
    Desktop(DesktopArgs),
    /// Open a project in the running ICE Code Desktop app.
    App(AppArgs),
    /// Print a one-time pairing link for the running Desktop or server.
    Pair {
        /// Return machine-readable connection details.
        #[arg(long)]
        json: bool,
        /// Inspect the environment without minting a credential.
        #[arg(long)]
        probe: bool,
        /// Use the same ICE Code data directory as the running server.
        #[arg(long, value_hint = ValueHint::DirPath)]
        base_dir: Option<PathBuf>,
    },
    /// Manage local authentication for headless deployments.
    Auth,
    /// Link other ICE Code environments so agents here can work there.
    Environment,
    /// Manage the headless browser on this host.
    Browser,
    /// Manage projects.
    Project,
    /// Start, message, and read threads on the running server.
    Thread(crate::thread::Args),
    /// Set up remote access and the ICE Code background service.
    Up,
    /// Show service setup and remote access settings.
    Status,
    /// Manage the ICE Code background service.
    Service,
    /// Show how to update ice.
    Update,
    /// Install this version as the ice command.
    Install,
    /// Remove ice, its background service, launcher, and downloaded versions.
    #[command(
        long_about = "Remove ice, its background service, launcher, and downloaded versions. Keep projects and threads."
    )]
    Uninstall,
    /// Inspect and set environment-wide theme defaults.
    Theme,
    /// Inspect the local server trace file.
    Trace,
    /// Inspect and repair the ICE Code data directory.
    #[command(
        long_about = "Inspect and repair the ICE Code data directory. Pause and restart the background service as needed."
    )]
    Doctor,
}

#[derive(Clone, Copy, ValueEnum)]
enum RuntimeModeArg {
    Web,
    Desktop,
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum CompletionShell {
    Bash,
    Zsh,
    Fish,
    #[value(name = "powershell")]
    PowerShell,
    Sh,
    Pwsh,
}

impl From<CompletionShell> for clap_complete::Shell {
    fn from(shell: CompletionShell) -> Self {
        match shell {
            CompletionShell::Bash | CompletionShell::Sh => Self::Bash,
            CompletionShell::Zsh => Self::Zsh,
            CompletionShell::Fish => Self::Fish,
            CompletionShell::PowerShell | CompletionShell::Pwsh => Self::PowerShell,
        }
    }
}
