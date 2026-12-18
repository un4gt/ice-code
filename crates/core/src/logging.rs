//! Process-wide diagnostics. Only executable entry points install a subscriber.
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use tracing::{Level, Metadata};
use tracing_appender::{
    non_blocking::{ErrorCounter, NonBlockingBuilder, WorkerGuard},
    rolling::{RollingFileAppender, Rotation},
};
use tracing_subscriber::{EnvFilter, Registry, filter::filter_fn, fmt, prelude::*, reload};

#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    Eq,
    PartialEq,
    clap::ValueEnum,
    serde::Serialize,
    serde::Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    #[value(alias = "all")]
    Trace,
    Debug,
    #[default]
    Info,
    #[value(alias = "warning")]
    Warn,
    #[value(alias = "fatal")]
    Error,
    #[value(alias = "off")]
    #[serde(rename = "off", alias = "none")]
    None,
}

impl LogLevel {
    pub fn directive(self) -> &'static str {
        match self {
            Self::Trace => "trace",
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
            Self::None => "off",
        }
    }

    fn device_filter(self) -> EnvFilter {
        // Keep library verbosity independent of the desktop diagnostics setting.
        match self {
            Self::None | Self::Error | Self::Warn => EnvFilter::new(self.directive()),
            _ => EnvFilter::new(format!("warn,ice::={0},ice_={0}", self.directive())),
        }
    }
}

#[derive(Clone, Copy)]
pub enum Component {
    Desktop(LogLevel),
    Server,
    Cli,
}

impl Component {
    fn name(self) -> &'static str {
        match self {
            Self::Desktop(_) => "desktop",
            Self::Server => "server",
            Self::Cli => "cli",
        }
    }

    pub fn directory(self, userdata: &Path) -> PathBuf {
        userdata.join("logs").join(self.name())
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Override {
    CommandLine,
    Environment,
}

static DESKTOP: OnceLock<(reload::Handle<EnvFilter, Registry>, Option<Override>)> = OnceLock::new();

pub fn override_source() -> Option<Override> {
    DESKTOP.get().and_then(|(_, source)| *source)
}

pub fn set_desktop_level(level: LogLevel) -> io::Result<()> {
    if let Some((handle, None)) = DESKTOP.get() {
        handle
            .reload(level.device_filter())
            .map_err(io::Error::other)?;
        tracing::info!(?level, "desktop log level changed");
    }
    Ok(())
}

/// Keep the worker alive until the runtime and its background tasks have stopped.
#[must_use]
pub struct Guard {
    worker: Option<(ErrorCounter, WorkerGuard)>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        if let Some((counter, _)) = &self.worker {
            let dropped = counter.dropped_lines();
            if dropped > 0 {
                eprintln!("ice: dropped {dropped} log lines because the queue was full");
            }
        }
    }
}

// Third-party diagnostics can include raw HTTP headers, paths or request data.
// Keep them on stderr even when RUST_LOG enables verbose dependency tracing.
fn application_event(metadata: &Metadata<'_>) -> bool {
    let target = metadata.target();
    target == "ice" || target.starts_with("ice::") || target.starts_with("ice_")
}

fn resolve_filter(
    default: LogLevel,
    level: Option<LogLevel>,
    rust_log: Option<&str>,
) -> (EnvFilter, Option<Override>) {
    if let Some(level) = level {
        return (level.device_filter(), Some(Override::CommandLine));
    }
    if let Some(value) = rust_log.filter(|v| !v.trim().is_empty()) {
        match EnvFilter::builder().with_regex(false).parse(value) {
            Ok(filter) => return (filter, Some(Override::Environment)),
            Err(_) => eprintln!("ice: invalid RUST_LOG, using the default log filter"),
        }
    }
    (default.device_filter(), None)
}

fn open_log(userdata: &Path, component: Component) -> io::Result<RollingFileAppender> {
    let directory = component.directory(userdata);
    // Retention scans the directory before the appender opens its first file.
    fs::create_dir_all(&directory)?;
    RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(component.name())
        .filename_suffix("log")
        // Leave room for the current UTC day and a week of history.
        .max_log_files(8)
        .build(directory)
        .map_err(io::Error::other)
}

pub fn init(userdata: &Path, component: Component, level: Option<LogLevel>) -> Guard {
    let default = match component {
        Component::Desktop(saved) => saved,
        _ => LogLevel::default(),
    };
    let (filter, source) = resolve_filter(default, level, env::var("RUST_LOG").ok().as_deref());
    let (filter, handle) = reload::Layer::new(filter);
    let mut guard = Guard { worker: None };
    let file = if level == Some(LogLevel::None) {
        None
    } else {
        match open_log(userdata, component) {
            Ok(appender) => {
                let (writer, worker) = NonBlockingBuilder::default()
                    // Bound bursts without making the UI wait for disk writes.
                    .buffered_lines_limit(1024)
                    .lossy(true)
                    .finish(appender);
                guard.worker = Some((writer.error_counter(), worker));
                Some(
                    fmt::layer()
                        .with_writer(writer)
                        .with_thread_ids(true)
                        .with_filter(filter_fn(application_event)),
                )
            }
            Err(error) => {
                eprintln!("ice: file logging unavailable, using stderr: {error}");
                None
            }
        }
    };
    let console = source.is_some() || file.is_none();
    let stderr = fmt::layer()
        .with_writer(io::stderr)
        .with_filter(filter_fn(move |meta| {
            console || *meta.level() <= Level::WARN || meta.target() == "ice_code_server::rpc::ws"
        }));
    if tracing_subscriber::registry()
        .with(filter)
        .with(file)
        .with(stderr)
        .try_init()
        .is_err()
    {
        eprintln!("ice: could not install the logging subscriber");
        return Guard { worker: None };
    }
    if matches!(component, Component::Desktop(_)) {
        let _ = DESKTOP.set((handle, source));
    }
    tracing::info!(
        component = component.name(),
        version = env!("CARGO_PKG_VERSION"),
        pid = std::process::id(),
        os = env::consts::OS,
        ?source,
        "process started"
    );
    guard
}
