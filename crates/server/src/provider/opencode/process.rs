use std::{
    env,
    fs::File,
    io,
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    sync::Arc,
    time::Duration,
};

use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::{Child, Command},
    sync::{oneshot, watch},
    time::timeout,
};

use crate::provider::codex::command;

#[cfg(windows)]
use crate::provider::codex::process_tree::ProcessTree;

pub(super) const STARTUP_TIMEOUT: Duration = Duration::from_secs(20);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);
const PIPE_DRAIN_TIMEOUT: Duration = Duration::from_secs(1);
const MAX_STARTUP_LINE: u64 = 8 * 1024;

type Exit = Result<ExitStatus, Arc<io::Error>>;
type StartupLine = oneshot::Receiver<io::Result<String>>;

pub(super) struct Process {
    pub(super) pid: u32,
    stop: watch::Sender<()>,
    exit: watch::Receiver<Option<Exit>>,
}

impl Process {
    pub(super) fn spawn(
        command: &mut Command,
        instance_lock: Option<File>,
    ) -> io::Result<(Self, StartupLine)> {
        #[cfg(unix)]
        command.process_group(0);
        let child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let pid = child
            .id()
            .ok_or_else(|| io::Error::other("OpenCode process has no PID"))?;
        let tree = ProcessTree::attach(&child);
        let (stop, stopped) = watch::channel(());
        let (report_exit, exit) = watch::channel(None);
        let (report_line, line) = oneshot::channel();
        // Keeping the child in this task also reaps it if connect/probe is cancelled.
        tokio::spawn(async move {
            let result = supervise(child, tree, stopped, report_line).await;
            drop(instance_lock);
            report_exit.send_replace(Some(result.map_err(Arc::new)));
        });
        Ok((Self { pid, stop, exit }, line))
    }

    pub(super) fn exited(&self) -> bool {
        self.exit.borrow().is_some()
    }

    pub(super) async fn wait(&self) -> io::Result<ExitStatus> {
        let mut exit = self.exit.clone();
        let result = exit
            .wait_for(Option::is_some)
            .await
            .map_err(|_| io::Error::other("OpenCode process supervisor stopped"))?;
        match result.as_ref() {
            Some(Ok(status)) => Ok(*status),
            Some(Err(error)) => Err(io::Error::new(error.kind(), error.clone())),
            None => Err(io::Error::other("OpenCode process exit was not reported")),
        }
    }

    pub(super) async fn shutdown(&self) -> io::Result<()> {
        self.stop.send_replace(());
        self.wait().await.map(|_| ())
    }
}

pub(super) async fn startup_line(line: StartupLine) -> io::Result<String> {
    timeout(STARTUP_TIMEOUT, line)
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "OpenCode startup timed out"))?
        .map_err(|_| io::Error::other("OpenCode startup output was lost"))?
}

pub(super) async fn launch_command(program: &Path, cwd: &Path, data: &Path) -> io::Result<Command> {
    let mut command = command::resolve(program.as_os_str()).await?;
    command
        .current_dir(cwd)
        .env("XDG_CONFIG_HOME", data.join("config"))
        .env("XDG_DATA_HOME", data.join("data"))
        .env("XDG_CACHE_HOME", data.join("cache"))
        .env("XDG_STATE_HOME", data.join("state"))
        .env("OPENCODE_DB", data.join("opencode.db"))
        .env("OPENCODE_DISABLE_AUTOUPDATE", "true")
        .env_remove("OPENCODE_CONFIG")
        .env_remove("OPENCODE_CONFIG_DIR")
        .env_remove("OPENCODE_SERVER_PASSWORD")
        .env_remove("OPENCODE_PASSWORD")
        .env_remove("OPENCODE_PTY_HANDOFF");
    Ok(command)
}

pub(super) fn executable(command: &Path) -> io::Result<PathBuf> {
    #[cfg(windows)]
    let mut command = command.to_owned();
    #[cfg(not(windows))]
    let command = command.to_owned();
    if command.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "OpenCode command is empty",
        ));
    }
    #[cfg(windows)]
    match command.extension().and_then(|ext| ext.to_str()) {
        None if command.extension().is_none() => {
            command.set_extension("exe");
        }
        Some(ext) if ext.eq_ignore_ascii_case("exe") => {}
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "OpenCode requires the native Windows executable (.exe)",
            ));
        }
    }
    if command.components().count() != 1 {
        return std::path::absolute(&command);
    }
    env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(&command))
        .find(|program| {
            let Ok(metadata) = program.metadata() else {
                return false;
            };
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
            }
            #[cfg(not(unix))]
            metadata.is_file()
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "OpenCode was not found on PATH. Configure the path to OpenCode 2.4.2.",
            )
        })
}

async fn supervise(
    mut child: Child,
    tree: io::Result<ProcessTree>,
    mut stop: watch::Receiver<()>,
    ready: oneshot::Sender<io::Result<String>>,
) -> io::Result<ExitStatus> {
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let mut drain = tokio::spawn(async move {
        let stdout = async {
            let Some(stdout) = stdout else {
                let _ = ready.send(Err(io::Error::other("OpenCode stdout is unavailable")));
                return;
            };
            let mut stdout = BufReader::new(stdout);
            let _ = ready.send(read_startup_line(&mut stdout).await);
            let _ = tokio::io::copy(&mut stdout, &mut tokio::io::sink()).await;
        };
        let stderr = async {
            if let Some(mut stderr) = stderr {
                let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
            }
        };
        tokio::join!(stdout, stderr);
    });

    let result = match tree {
        Ok(tree) => {
            let mut tree = Some(tree);
            let mut stdin = stdin;
            let status = tokio::select! {
                result = child.wait() => result,
                _ = stop.changed() => {
                    drop(stdin.take());
                    match timeout(SHUTDOWN_TIMEOUT, child.wait()).await {
                        Ok(result) => result,
                        Err(_) => {
                            drop(tree.take());
                            let _ = child.start_kill();
                            child.wait().await
                        }
                    }
                }
            };
            // Reap descendants even when the server itself left cleanly.
            drop(tree);
            status
        }
        Err(error) => {
            drop(stdin);
            let _ = child.start_kill();
            child.wait().await.and(Err(error))
        }
    };
    if timeout(PIPE_DRAIN_TIMEOUT, &mut drain).await.is_err() {
        drain.abort();
        let _ = drain.await;
    }
    result
}

async fn read_startup_line(
    stdout: &mut BufReader<tokio::process::ChildStdout>,
) -> io::Result<String> {
    let mut line = Vec::new();
    let read = stdout
        .take(MAX_STARTUP_LINE + 1)
        .read_until(b'\n', &mut line)
        .await?;
    if read == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "OpenCode exited before writing startup output",
        ));
    }
    if read as u64 > MAX_STARTUP_LINE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "OpenCode startup line is too long",
        ));
    }
    String::from_utf8(line).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

#[cfg(unix)]
struct ProcessTree(rustix::process::Pid);

#[cfg(unix)]
impl ProcessTree {
    fn attach(child: &Child) -> io::Result<Self> {
        child
            .id()
            .and_then(|pid| i32::try_from(pid).ok())
            .and_then(rustix::process::Pid::from_raw)
            .map(Self)
            .ok_or_else(|| io::Error::other("OpenCode process group has no PID"))
    }
}

#[cfg(unix)]
impl Drop for ProcessTree {
    fn drop(&mut self) {
        let _ = rustix::process::kill_process_group(self.0, rustix::process::Signal::KILL);
    }
}
