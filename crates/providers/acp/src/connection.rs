use std::{
    io,
    path::Path,
    process::{ExitStatus, Stdio},
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout},
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::timeout,
};

use ice::provider::failure::{FailureCode, FailureStage, ProviderFailure};
use ice::provider::instance::launch_arguments;
use ice_provider::{RequestId, command, discovery};

use super::{Config, Profile};

pub(super) const FRAME_BYTES: usize = 4 * 1024 * 1024;
pub(super) const QUEUE_SIZE: usize = 32;
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

#[cfg(windows)]
use ice_provider::process_tree::ProcessTree;

#[cfg(not(windows))]
struct ProcessTree {
    #[cfg(unix)]
    group: Option<rustix::process::Pid>,
}

#[cfg(not(windows))]
impl ProcessTree {
    fn attach(_child: &Child) -> io::Result<Self> {
        Ok(Self {
            #[cfg(unix)]
            group: _child
                .id()
                .and_then(|id| i32::try_from(id).ok())
                .and_then(rustix::process::Pid::from_raw),
        })
    }
}

#[cfg(unix)]
impl Drop for ProcessTree {
    fn drop(&mut self) {
        if let Some(group) = self.group {
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
    }
}

pub(super) enum Message {
    Response(RequestId, Result<Value, RpcError>),
    Call(RequestId, String, Value),
    Notification(String, Value),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RpcError {
    Code(i64),
    NoBrowser,
}

pub(super) fn request_stage(method: &str) -> Option<FailureStage> {
    match method {
        "initialize" | "authenticate" => Some(FailureStage::Connect),
        "session/new" => Some(FailureStage::New),
        "session/resume" | "session/load" => Some(FailureStage::Resume),
        "session/set_config_option" => Some(FailureStage::Configure),
        _ => None,
    }
}

impl RpcError {
    pub(super) fn failure(self, stage: FailureStage) -> ProviderFailure {
        let rpc_code = match self {
            Self::Code(code) => code,
            Self::NoBrowser => -32603,
        };
        let code = match rpc_code {
            -32000 => FailureCode::AuthRequired,
            -32002 if stage == FailureStage::Resume => FailureCode::SessionNotFound,
            _ => FailureCode::AgentError,
        };
        ProviderFailure {
            code,
            stage,
            rpc_code: Some(rpc_code),
        }
    }

    pub fn for_method(self, method: &str) -> io::Error {
        let code = match self {
            Self::Code(code) => code,
            Self::NoBrowser => -32603,
        };
        let (kind, explanation) = match code {
            -32000 => (io::ErrorKind::PermissionDenied, "requires authentication"),
            -32002 => (
                io::ErrorKind::NotFound,
                "could not find the requested resource",
            ),
            -32601 => (io::ErrorKind::Unsupported, "is unsupported by the agent"),
            -32602 => (
                io::ErrorKind::InvalidInput,
                "was rejected due to invalid parameters",
            ),
            -32800 => (io::ErrorKind::Interrupted, "was cancelled by the agent"),
            _ => (io::ErrorKind::Other, "failed"),
        };
        // Agent diagnostics can include credentials or user data.
        if code != -32800
            && let Some(stage) = request_stage(method)
        {
            return io::Error::new(kind, self.failure(stage));
        }
        io::Error::new(
            kind,
            format!("ACP {method} {explanation} (JSON-RPC {code})"),
        )
    }
}

pub(super) struct Connection {
    input: Option<mpsc::Sender<Vec<u8>>>,
    output: mpsc::Receiver<io::Result<Message>>,
    stop: Option<oneshot::Sender<()>>,
    process: Option<JoinHandle<io::Result<()>>>,
    stdout: Option<JoinHandle<()>>,
    stderr: Option<JoinHandle<()>>,
    outgoing_limit: usize,
    next_id: i64,
}

impl Connection {
    pub(super) async fn spawn(config: &Config, profile: &Profile, cwd: &Path) -> io::Result<Self> {
        let mut command = if let Some(extension) = &config.extension {
            extension.spawn_command()?
        } else {
            agent_command(config).await?
        };
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let tree = match ProcessTree::attach(&child) {
            Ok(tree) => tree,
            Err(error) => {
                let _ = child.kill().await;
                return Err(error);
            }
        };
        let (Some(stdin), Some(stdout), Some(mut stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            drop(tree);
            let _ = child.kill().await;
            return Err(io::Error::other("ACP requires three stdio pipes"));
        };
        let (input, outgoing) = mpsc::channel(QUEUE_SIZE);
        let (incoming, output) = mpsc::channel(QUEUE_SIZE);
        let (read_done, read_closed) = oneshot::channel();
        let (stop, stop_requested) = oneshot::channel();
        let stdout = tokio::spawn(read_output(
            stdout,
            incoming,
            read_done,
            profile.ignored_stdout_prefix,
        ));
        let stderr = tokio::spawn(async move {
            let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
        });
        let writer = tokio::spawn(write_input(stdin, outgoing));
        let process = tokio::spawn(supervise(child, tree, writer, read_closed, stop_requested));
        Ok(Self {
            input: Some(input),
            output,
            stop: Some(stop),
            process: Some(process),
            stdout: Some(stdout),
            stderr: Some(stderr),
            outgoing_limit: profile.outgoing_limit,
            next_id: 0,
        })
    }

    pub(super) fn is_open(&self) -> bool {
        self.input.as_ref().is_some_and(|input| !input.is_closed())
    }

    pub(super) fn request(&mut self, method: &str, params: Value) -> io::Result<RequestId> {
        let id = RequestId::Number(self.next_id);
        self.next_id += 1;
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))?;
        Ok(id)
    }

    pub(super) fn notify(&mut self, method: &str, params: Value) -> io::Result<()> {
        self.send(json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    pub(super) fn reply(&mut self, id: &RequestId, result: Value) -> io::Result<()> {
        self.send(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }

    pub(super) fn reject(&mut self, id: &RequestId, code: i64, message: &str) -> io::Result<()> {
        self.send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}))
    }

    fn send(&mut self, message: Value) -> io::Result<()> {
        let mut bytes = serde_json::to_vec(&message).map_err(io::Error::other)?;
        if bytes.len() >= self.outgoing_limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "ACP outgoing frame exceeds {} MiB",
                    self.outgoing_limit / (1024 * 1024)
                ),
            ));
        }
        bytes.push(b'\n');
        let input = self.input.as_ref().ok_or_else(disconnected)?;
        if let Err(error) = input.try_send(bytes) {
            self.begin_shutdown();
            return Err(match error {
                mpsc::error::TrySendError::Closed(_) => disconnected(),
                mpsc::error::TrySendError::Full(_) => {
                    io::Error::other("ACP outgoing queue is full")
                }
            });
        }
        Ok(())
    }

    pub(super) async fn receive(&mut self) -> io::Result<Message> {
        match self.output.recv().await {
            Some(message) => message,
            None => {
                self.wait_for_exit().await?;
                Err(disconnected())
            }
        }
    }

    pub(super) fn try_receive(&mut self) -> io::Result<Option<Message>> {
        match self.output.try_recv() {
            Ok(result) => result.map(Some),
            Err(mpsc::error::TryRecvError::Empty) => Ok(None),
            Err(mpsc::error::TryRecvError::Disconnected) => Err(disconnected()),
        }
    }

    pub(super) fn begin_shutdown(&mut self) {
        self.input.take();
        self.output.close();
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
    }

    pub(super) async fn shutdown(&mut self) -> io::Result<()> {
        self.begin_shutdown();
        let exit = self.wait_for_exit().await;
        let (stdout, stderr) = tokio::join!(drain(&mut self.stdout), drain(&mut self.stderr));
        exit.and(stdout).and(stderr)
    }

    async fn wait_for_exit(&mut self) -> io::Result<()> {
        if let Some(process) = &mut self.process {
            let result = process.await;
            self.process = None;
            result.map_err(io::Error::other)?
        } else {
            Ok(())
        }
    }
}

async fn agent_command(config: &Config) -> io::Result<tokio::process::Command> {
    let input = config.command.as_deref().unwrap_or_default().trim();
    let mut tokens = launch_arguments(input);
    // Preserve existing unquoted paths with spaces. Only check explicit paths,
    // never resolve a bare name against the current directory.
    if let Some(first) = tokens.first()
        && first != input
        && Path::new(first).components().count() > 1
        && !input.starts_with(['"', '\''])
    {
        let path = Path::new(input);
        if path.is_file()
            || (cfg!(windows) && path.extension().is_none() && path.with_extension("exe").is_file())
        {
            tokens = vec![input.to_owned()];
        }
    }
    let (name, inline) = tokens
        .split_first()
        .filter(|(name, _)| !name.is_empty())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "Configure a command for this ACP provider",
            )
        })?;
    let program = Path::new(name);
    #[cfg(windows)]
    {
        if program
            .extension()
            .is_some_and(|ext| !ext.eq_ignore_ascii_case("exe"))
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "ACP on Windows requires a native .exe command. Pass scripts as arguments to their interpreter.",
            ));
        }
        // A missing C:\Program Files\... must never silently launch C:\Program.exe.
        if !inline.is_empty()
            && program.components().count() > 1
            && program.extension().is_none()
            && !input.starts_with(['"', '\''])
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Quote the ACP executable path or include its .exe extension before arguments",
            ));
        }
    }
    let mut program = program.to_owned();
    #[cfg(windows)]
    if program.components().count() > 1 && program.extension().is_none() {
        program.set_extension("exe");
    }
    if let Ok(relative) = program.strip_prefix("~")
        && let Some(home) = std::env::home_dir()
    {
        program = home.join(relative);
    }
    // Resolve before applying the project cwd or the agent's environment.
    let executable = discovery::resolve(&program, None, &["exe"]).await?;
    // A pasted command line is complete. Only fall back to the separate args
    // for a program-only command, so an existing "acp" isn't passed twice.
    let args = if inline.is_empty() {
        &config.args[..]
    } else {
        inline
    };
    let mut command = command::new(&executable.program);
    #[cfg(unix)]
    if let Some(bridge) = super::freehand::acp_command(&executable.program, args) {
        command = bridge;
    }
    executable.apply(&mut command);
    command.args(args).envs(&config.env);
    discovery::apply_shell_env(&mut command, &config.shell_env).await?;
    Ok(command)
}

fn disconnected() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "ACP agent disconnected")
}

async fn write_input(
    mut stdin: ChildStdin,
    mut outgoing: mpsc::Receiver<Vec<u8>>,
) -> io::Result<()> {
    while let Some(bytes) = outgoing.recv().await {
        timeout(WRITE_TIMEOUT, stdin.write_all(&bytes))
            .await
            .map_err(|_| {
                io::Error::new(io::ErrorKind::TimedOut, "ACP agent stopped reading stdin")
            })??;
    }
    stdin.shutdown().await
}

async fn read_output(
    stdout: ChildStdout,
    output: mpsc::Sender<io::Result<Message>>,
    read_done: oneshot::Sender<()>,
    ignored_stdout_prefix: Option<&'static [u8]>,
) {
    let mut reader = BufReader::new(stdout);
    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        let message = match (&mut reader)
            .take((FRAME_BYTES + 1) as u64)
            .read_until(b'\n', &mut bytes)
            .await
        {
            Ok(0) => break,
            Ok(n) if n > FRAME_BYTES => Err(invalid("incoming frame exceeds 4 MiB")),
            Ok(_) if bytes.last() != Some(&b'\n') => Err(invalid("stdout ended mid-frame")),
            Ok(_) if ignored_stdout_prefix.is_some_and(|prefix| bytes.starts_with(prefix)) => {
                continue;
            }
            Ok(_) => decode(&bytes),
            Err(error) => Err(error),
        };
        let failed = message.is_err();
        if output.send(message).await.is_err() || failed {
            break;
        }
    }
    drop(output);
    drop(read_done);
    // Once protocol delivery stops, keep the pipe draining during shutdown.
    let _ = tokio::io::copy(&mut reader, &mut tokio::io::sink()).await;
}

fn decode(bytes: &[u8]) -> io::Result<Message> {
    let mut value: Value =
        serde_json::from_slice(bytes).map_err(|_| invalid("invalid JSON on stdout"))?;
    let object = value
        .as_object_mut()
        .ok_or_else(|| invalid("expected a JSON-RPC object"))?;
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(invalid("missing JSON-RPC 2.0 version"));
    }
    let id = object
        .remove("id")
        .map(serde_json::from_value::<RequestId>)
        .transpose()
        .map_err(|_| invalid("invalid JSON-RPC id"))?;
    let result = object.remove("result");
    let error = object.remove("error");
    match (object.remove("method"), id, result, error) {
        (Some(Value::String(method)), id, None, None) => {
            let params = object.remove("params").unwrap_or(Value::Null);
            Ok(match id {
                Some(id) => Message::Call(id, method, params),
                None => Message::Notification(method, params),
            })
        }
        (None, Some(id), Some(result), None) => Ok(Message::Response(id, Ok(result))),
        (None, Some(id), None, Some(error)) => {
            let (Some(code), Some(message)) = (error["code"].as_i64(), error["message"].as_str())
            else {
                return Err(invalid("malformed JSON-RPC error"));
            };
            // Retain only the known CLI diagnostic. Raw messages may contain credentials.
            let error = if code == -32603 && message.starts_with("No browser is available here") {
                RpcError::NoBrowser
            } else {
                RpcError::Code(code)
            };
            Ok(Message::Response(id, Err(error)))
        }
        _ => Err(invalid("malformed JSON-RPC message")),
    }
}

pub(super) fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("ACP {message}"))
}

async fn supervise(
    mut child: Child,
    tree: ProcessTree,
    mut writer: JoinHandle<io::Result<()>>,
    read_closed: oneshot::Receiver<()>,
    stop: oneshot::Receiver<()>,
) -> io::Result<()> {
    let mut write_result = None;
    let exited = tokio::select! {
        result = child.wait() => Some(result),
        _ = stop => None,
        _ = read_closed => {
            writer.abort();
            None
        }
        result = &mut writer => {
            write_result = Some(result);
            None
        }
    };
    let exit: io::Result<ExitStatus> = match exited {
        Some(result) => result,
        None => match timeout(SHUTDOWN_TIMEOUT, child.wait()).await {
            Ok(result) => result,
            Err(_) => {
                drop(tree);
                writer.abort();
                child.kill().await?;
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "ACP agent had to be terminated",
                ));
            }
        },
    };
    // Descendants may keep stdout or stderr open after the launcher exits.
    drop(tree);
    writer.abort();
    if exit.is_err() {
        let _ = child.kill().await;
    }
    if let Some(result) = write_result {
        result.map_err(io::Error::other)??;
    }
    let status = exit?;
    if !status.success() {
        return Err(io::Error::other(format!("ACP agent exited with {status}")));
    }
    Ok(())
}

async fn drain(task: &mut Option<JoinHandle<()>>) -> io::Result<()> {
    let Some(running) = task else {
        return Ok(());
    };
    let result = timeout(SHUTDOWN_TIMEOUT, &mut *running).await;
    if result.is_err() {
        running.abort();
    }
    *task = None;
    result
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "ACP output pipes did not close"))?
        .map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_classifies_no_browser_without_retaining_raw_error_details() -> io::Result<()> {
        for (message, expected) in [
            (
                "No browser is available here: private-detail",
                RpcError::NoBrowser,
            ),
            (
                "Internal server failure: private-detail",
                RpcError::Code(-32603),
            ),
        ] {
            let frame = json!({"jsonrpc":"2.0","id":1,"error":{"code":-32603,"message":message}});
            let Message::Response(_, Err(error)) = decode(&serde_json::to_vec(&frame)?)? else {
                return Err(io::Error::other("Expected an ACP error response"));
            };
            assert_eq!(error, expected);
            assert!(
                !error
                    .for_method("authenticate")
                    .to_string()
                    .contains("private-detail")
            );
        }
        Ok(())
    }
}
