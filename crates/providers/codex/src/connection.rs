use std::{collections::VecDeque, io, process::Stdio, time::Duration};

use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout},
    time::timeout,
};

use ice_provider::RequestId;

use super::approval;
#[cfg(windows)]
use ice_provider::process_tree::ProcessTree;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_QUEUED_EVENTS: usize = 1024;

pub(super) struct Connection {
    child: Child,
    #[cfg(windows)]
    process_tree: ProcessTree,
    stdin: ChildStdin,
    stdout: Lines<BufReader<ChildStdout>>,
    pending_write: Option<io::Cursor<Vec<u8>>>,
    events: VecDeque<Event>,
    next_id: i64,
    incomplete_request: bool,
    dynamic_tools: bool,
    pub(super) version: Option<String>,
    #[cfg(target_os = "windows")]
    pub(super) codex_home: Option<std::path::PathBuf>,
}

#[derive(Deserialize)]
pub(super) struct Notification {
    pub(super) method: String,
    #[serde(default)]
    pub(super) params: Value,
}

#[derive(Deserialize)]
pub(super) struct ServerRequest {
    pub(super) id: RequestId,
    pub(super) method: String,
    #[serde(default)]
    pub(super) params: Value,
}

pub(super) enum Event {
    Notification(Notification),
    Request(ServerRequest),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Message {
    ServerRequest(ServerRequest),
    Success { id: RequestId, result: Value },
    Failure { id: RequestId, error: ResponseError },
    Notification(Notification),
}

impl Message {
    fn into_event(self) -> Option<Event> {
        match self {
            Self::Notification(notification) => Some(Event::Notification(notification)),
            Self::ServerRequest(request) => Some(Event::Request(request)),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
struct ResponseError {
    code: i64,
    message: String,
}

impl Connection {
    pub(super) async fn connect(mut command: tokio::process::Command) -> io::Result<Self> {
        let child = command
            .args(["app-server", "--listen", "stdio://"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()?;
        Self::from_child(child, false).await
    }

    pub(super) async fn from_child(mut child: Child, dynamic_tools: bool) -> io::Result<Self> {
        #[cfg(windows)]
        let process_tree = match ProcessTree::attach(&child) {
            Ok(tree) => tree,
            Err(error) => {
                let _ = child.kill().await;
                return Err(error);
            }
        };
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill().await;
            return Err(io::Error::other(
                "Codex app-server requires piped stdin and stdout",
            ));
        };
        let mut connection = Self {
            child,
            #[cfg(windows)]
            process_tree,
            stdin,
            stdout: BufReader::new(stdout).lines(),
            pending_write: None,
            events: VecDeque::new(),
            next_id: 1,
            incomplete_request: false,
            dynamic_tools,
            version: None,
            #[cfg(target_os = "windows")]
            codex_home: None,
        };

        if let Err(error) = connection.initialize().await {
            let _ = connection.shutdown().await;
            return Err(error);
        }
        Ok(connection)
    }

    async fn initialize(&mut self) -> io::Result<()> {
        let reply: Value = self
            .request(
                "initialize",
                json!({"clientInfo": {
                    "name": "ice_code",
                    "title": "ICE Code",
                    "version": env!("CARGO_PKG_VERSION")
                }, "capabilities": {"experimentalApi": true}}),
            )
            .await?;
        self.version = reply["userAgent"]
            .as_str()
            .and_then(|agent| agent.split_once('/'))
            .and_then(|(_, version)| version.split_whitespace().next())
            .filter(|version| version.starts_with(|ch: char| ch.is_ascii_digit()))
            .map(str::to_owned);
        #[cfg(target_os = "windows")]
        {
            self.codex_home = reply["codexHome"].as_str().map(Into::into);
        }
        self.write_message(json!({"method": "initialized"})).await
    }

    pub(super) async fn request<T: DeserializeOwned>(
        &mut self,
        method: &str,
        params: Value,
    ) -> io::Result<T> {
        self.ensure_usable()?;
        let id = RequestId::Number(self.next_id);
        self.next_id += 1;
        // A timed-out or dropped request can already have changed the native thread.
        self.incomplete_request = true;
        let reply = timeout(REQUEST_TIMEOUT, self.exchange(&id, method, params))
            .await
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("Codex app-server did not reply to {method}. The request outcome is unknown."),
                )
            })??;
        let result = match reply {
            Ok(result) => Ok(serde_json::from_value(result)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?),
            Err(error) => Err(io::Error::other(format!(
                "Codex app-server {method} failed ({}): {}",
                error.code, error.message
            ))),
        };
        self.incomplete_request = false;
        result
    }

    async fn exchange(
        &mut self,
        id: &RequestId,
        method: &str,
        params: Value,
    ) -> io::Result<Result<Value, ResponseError>> {
        self.write_message(json!({"id": id, "method": method, "params": params}))
            .await?;
        loop {
            match self.read_message().await? {
                Message::Success { id: reply, result } if reply == *id => return Ok(Ok(result)),
                Message::Failure { id: reply, error } if reply == *id => return Ok(Err(error)),
                message => {
                    if let Some(event) = message.into_event() {
                        if self.events.len() == MAX_QUEUED_EVENTS {
                            return Err(io::Error::new(
                                io::ErrorKind::InvalidData,
                                "Codex app-server sent too many events before replying",
                            ));
                        }
                        self.events.push_back(event);
                    }
                }
            }
        }
    }

    pub(super) async fn next_event(&mut self) -> io::Result<Event> {
        self.ensure_usable()?;
        if let Some(event) = self.events.pop_front() {
            return Ok(event);
        }
        loop {
            if let Some(event) = self.read_message().await?.into_event() {
                return Ok(event);
            }
        }
    }

    async fn read_message(&mut self) -> io::Result<Message> {
        self.flush_pending_write().await?;
        loop {
            let line = self.stdout.next_line().await?.ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Codex app-server closed stdout",
                )
            })?;
            let message = serde_json::from_str(&line)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            if let Message::ServerRequest(request) = &message
                && approval::kind(&request.method).is_none()
                && !(self.dynamic_tools && request.method == "item/tool/call")
                && request.method != "item/tool/requestUserInput"
            {
                self.write_message(json!({
                    "id": request.id,
                    "error": {"code": -32601, "message": format!("Unsupported client method: {}", request.method)}
                }))
                .await?;
            } else {
                return Ok(message);
            }
        }
    }

    pub(super) async fn respond(&mut self, id: &RequestId, result: Value) -> io::Result<()> {
        self.ensure_usable()?;
        self.write_message(json!({"id": id, "result": result}))
            .await
    }

    pub(super) fn check_running(&mut self) -> io::Result<()> {
        self.ensure_usable()?;
        if let Some(status) = self.child.try_wait()? {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                format!("Codex app-server exited with {status}"),
            ));
        }
        Ok(())
    }

    async fn write_message(&mut self, message: Value) -> io::Result<()> {
        self.flush_pending_write().await?;
        let mut line = serde_json::to_vec(&message)?;
        line.push(b'\n');
        self.pending_write = Some(io::Cursor::new(line));
        self.flush_pending_write().await
    }

    async fn flush_pending_write(&mut self) -> io::Result<()> {
        if let Some(line) = &mut self.pending_write {
            // Keep the write position if the caller stops waiting for events to interrupt a turn.
            timeout(REQUEST_TIMEOUT, self.stdin.write_all_buf(line))
                .await
                .map_err(|_| {
                    io::Error::new(io::ErrorKind::TimedOut, "Codex app-server stdin stalled")
                })??;
            self.pending_write = None;
        }
        Ok(())
    }

    fn ensure_usable(&self) -> io::Result<()> {
        if self.incomplete_request {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "Reconnect to Codex app-server after an incomplete request",
            ));
        }
        Ok(())
    }

    pub(super) async fn shutdown(self) -> io::Result<()> {
        let Self {
            mut child,
            stdin,
            stdout,
            #[cfg(windows)]
                process_tree: _process_tree,
            ..
        } = self;
        let root_pid = child.id();
        drop(stdin);
        drop(stdout);
        let (status, forced) = match timeout(SHUTDOWN_TIMEOUT, child.wait()).await {
            Ok(status) => (status?, false),
            Err(_) => {
                tracing::warn!(
                    root_pid,
                    timeout_ms = SHUTDOWN_TIMEOUT.as_millis() as u64,
                    "Codex app-server shutdown timed out, requesting termination"
                );
                child.start_kill()?;
                (child.wait().await?, true)
            }
        };
        if !tracing::Span::current().is_none() || forced {
            tracing::info!(root_pid, %status, forced, "observed Codex app-server exit");
        }
        if status.success() || forced {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "Codex app-server exited with {status}"
            )))
        }
    }
}
