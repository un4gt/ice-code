use std::{
    fs::File,
    io,
    process::Stdio,
    sync::{Arc, OnceLock},
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdout, Command},
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::{Instant, timeout, timeout_at},
};

#[cfg(windows)]
use ice_provider::process_tree::ProcessTree;

pub(super) const COMMAND_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_FRAME: usize = 16 * 1024 * 1024;
const EXIT_GRACE: Duration = Duration::from_millis(750);
const KILL_GRACE: Duration = Duration::from_secs(2);
const DRAIN_GRACE: Duration = Duration::from_millis(500);

pub(super) struct Rpc {
    output: mpsc::Receiver<io::Result<Vec<u8>>>,
    input: mpsc::Sender<Vec<u8>>,
    close: Option<oneshot::Sender<()>>,
    process: Option<JoinHandle<io::Result<()>>>,
    lease: Option<Arc<OnceLock<File>>>,
    next_id: u64,
}

impl Rpc {
    pub(super) async fn spawn(command: &mut Command) -> io::Result<Self> {
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        #[cfg(windows)]
        let tree = match ProcessTree::attach(&child) {
            Ok(tree) => Some(tree),
            Err(_) if child.try_wait().is_ok_and(|status| status.is_some()) => None,
            Err(error) => {
                let _ = child.start_kill();
                let _ = timeout(KILL_GRACE, child.wait()).await;
                return Err(error);
            }
        };
        let (Some(mut stdin), Some(stdout), Some(mut stderr)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            let _ = child.start_kill();
            let _ = timeout(KILL_GRACE, child.wait()).await;
            return Err(io::Error::other("Pi RPC pipes are unavailable"));
        };
        let (input, mut commands) = mpsc::channel::<Vec<u8>>(16);
        let (frames, output) = mpsc::channel(8);
        let (close, closing) = oneshot::channel();
        let mut writer = tokio::spawn(async move {
            while let Some(frame) = commands.recv().await {
                if stdin.write_all(&frame).await.is_err() {
                    break;
                }
            }
        });
        let mut reader = tokio::spawn(read_output(stdout, frames));
        let mut diagnostics = tokio::spawn(async move {
            // Stderr can include credential and provider configuration details.
            let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
        });

        let lease = Arc::new(OnceLock::new());
        let process_lease = lease.clone();
        let process = tokio::spawn(async move {
            let _lease = process_lease;
            let mut writer_exited = false;
            let status = tokio::select! {
                status = child.wait() => Some(status),
                _ = closing => None,
                _ = &mut writer => {
                    writer_exited = true;
                    None
                }
            };
            if !writer_exited {
                writer.abort();
                let _ = writer.await;
            }
            let status = match status {
                Some(status) => Some(status),
                None => timeout(EXIT_GRACE, child.wait()).await.ok(),
            };
            let forced = !matches!(status, Some(Ok(_)));
            #[cfg(windows)]
            drop(tree);
            let status = match status {
                Some(Ok(status)) => Ok(status),
                _ => {
                    kill(&mut child);
                    timeout(KILL_GRACE, child.wait())
                        .await
                        .map_err(|_| timed_out("process exit"))
                        .and_then(|result| result)
                }
            };
            // Once the leader exits, an inherited pipe can still be open in a descendant.
            if timeout(DRAIN_GRACE, async {
                tokio::join!(&mut reader, &mut diagnostics)
            })
            .await
            .is_err()
            {
                reader.abort();
                diagnostics.abort();
            }
            let status = status?;
            if status.success() || forced {
                Ok(())
            } else {
                Err(io::Error::other(format!("Pi exited with {status}")))
            }
        });
        Ok(Self {
            output,
            input,
            close: Some(close),
            process: Some(process),
            lease: Some(lease),
            next_id: 0,
        })
    }

    pub(super) fn send(&self, message: Value) -> io::Result<()> {
        if self.close.is_none() {
            return Err(closed());
        }
        let mut frame = serde_json::to_vec(&message)?;
        if frame.len() >= MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Pi RPC request is too large",
            ));
        }
        frame.push(b'\n');
        self.input.try_send(frame).map_err(|error| match error {
            mpsc::error::TrySendError::Closed(_) => closed(),
            mpsc::error::TrySendError::Full(_) => {
                io::Error::new(io::ErrorKind::WouldBlock, "Pi RPC input queue is full")
            }
        })
    }

    pub(super) fn submit(&mut self, mut message: Value) -> io::Result<String> {
        self.next_id += 1;
        let id = self.next_id.to_string();
        message["id"] = json!(id);
        self.send(message)?;
        Ok(id)
    }

    pub(super) async fn line(&mut self) -> io::Result<Option<Vec<u8>>> {
        self.output.recv().await.transpose()
    }

    pub(super) fn hold_session(&self, lease: File) -> io::Result<()> {
        self.lease
            .as_ref()
            .ok_or_else(closed)?
            .set(lease)
            .map_err(|_| io::Error::other("This Pi connection already owns a session"))
    }

    pub(super) async fn next(&mut self) -> io::Result<Value> {
        while let Some(line) = self.line().await? {
            // Startup messages and logging from extensions can share stdout.
            if let Ok(frame) = serde_json::from_slice::<Value>(&line)
                && frame["type"].is_string()
            {
                return Ok(frame);
            }
        }
        Err(closed())
    }

    pub(super) async fn receive_reply(&mut self, id: &str, command: &str) -> io::Result<Reply> {
        loop {
            let frame = self.next().await?;
            if frame["type"] == "response" && frame["id"] == id {
                return Reply::parse(frame, command);
            }
            if super::ui::is_dialog(&frame)
                && let Some(id) = frame["id"].as_str()
            {
                self.send(super::ui::cancel(id))?;
            }
        }
    }

    pub(super) async fn call(&mut self, request: Value) -> io::Result<Reply> {
        let command = request["type"]
            .as_str()
            .ok_or_else(|| invalid("Missing Pi RPC command"))?
            .to_owned();
        let id = self.submit(request)?;
        let result = timeout_at(
            Instant::now() + COMMAND_TIMEOUT,
            self.receive_reply(&id, &command),
        )
        .await;
        match result {
            Ok(Ok(reply)) => Ok(reply),
            Ok(Err(error)) => {
                self.close();
                Err(error)
            }
            Err(_) => {
                self.close();
                Err(timed_out(&command))
            }
        }
    }

    pub(super) fn close(&mut self) {
        self.output.close();
        while self.output.try_recv().is_ok() {}
        if let Some(close) = self.close.take() {
            let _ = close.send(());
        }
    }

    pub(super) async fn shutdown(&mut self) -> io::Result<()> {
        self.close();
        if let Some(process) = &mut self.process {
            let result = process.await;
            self.process = None;
            self.lease.take();
            result.map_err(io::Error::other)??;
        }
        Ok(())
    }
}

pub(super) enum Reply {
    Accepted(Value),
    Rejected,
}

impl Reply {
    pub(super) fn parse(mut frame: Value, command: &str) -> io::Result<Self> {
        if frame["command"] != command {
            return Err(invalid(
                "Pi RPC response command does not match its request",
            ));
        }
        match frame["success"].as_bool() {
            Some(true) => Ok(Self::Accepted(frame["data"].take())),
            Some(false) => Ok(Self::Rejected),
            None => Err(invalid("Pi RPC response is missing its success flag")),
        }
    }

    pub(super) fn data(self, command: &str) -> io::Result<Value> {
        match self {
            Self::Accepted(data) => Ok(data),
            Self::Rejected => Err(io::Error::other(format!("Pi rejected {command}"))),
        }
    }
}

async fn read_output(stdout: ChildStdout, frames: mpsc::Sender<io::Result<Vec<u8>>>) {
    let mut stdout = BufReader::new(stdout);
    loop {
        let mut line = Vec::new();
        let read = (&mut stdout)
            .take(MAX_FRAME as u64)
            .read_until(b'\n', &mut line)
            .await;
        let frame = match read {
            Ok(0) => break,
            Ok(_) if line.len() == MAX_FRAME && line.last() != Some(&b'\n') => {
                Err(invalid("Pi RPC output frame exceeds the size limit"))
            }
            Ok(_) => Ok(line),
            Err(error) => Err(error),
        };
        let failed = frame.is_err();
        if frames.send(frame).await.is_err() || failed {
            let _ = tokio::io::copy(&mut stdout, &mut tokio::io::sink()).await;
            break;
        }
    }
}

fn kill(child: &mut Child) {
    #[cfg(unix)]
    if let Some(pid) = child
        .id()
        .and_then(|id| i32::try_from(id).ok())
        .and_then(rustix::process::Pid::from_raw)
    {
        let _ = rustix::process::kill_process_group(pid, rustix::process::Signal::KILL);
    }
    let _ = child.start_kill();
}

fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "Pi RPC connection closed")
}

pub(super) fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub(super) fn timed_out(operation: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        format!("Pi timed out waiting for {operation}"),
    )
}
