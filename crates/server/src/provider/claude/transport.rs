use std::{
    io,
    process::{ExitStatus, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::timeout,
};

use super::protocol::{self, Frame};

const CLOSE_GRACE: Duration = Duration::from_secs(1);
const DRAIN_GRACE: Duration = Duration::from_secs(1);
const DIAGNOSTIC_BYTES: usize = 8 * 1024;

pub(super) struct Transport {
    pub(super) bridge: Option<tempfile::TempDir>,
    input: Option<mpsc::Sender<Vec<u8>>>,
    output: mpsc::Receiver<io::Result<Frame>>,
    closing: Option<oneshot::Sender<()>>,
    worker: Option<JoinHandle<io::Result<ExitStatus>>>,
    stderr: Arc<Mutex<Vec<u8>>>,
}

impl Transport {
    pub(super) async fn spawn(mut command: Command) -> io::Result<Self> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);

        let mut child = command.spawn()?;
        // The sidecar waits for Boot on stdin before it loads the SDK or starts Claude.
        let tree = match ProcessTree::attach(&child) {
            Ok(tree) => tree,
            Err(error) => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                return Err(error);
            }
        };
        let pipes = child
            .stdin
            .take()
            .zip(child.stdout.take())
            .zip(child.stderr.take());
        let Some(((mut stdin, stdout), stderr)) = pipes else {
            drop(tree);
            let _ = child.start_kill();
            child.wait().await?;
            return Err(io::Error::other("Failed to open Claude sidecar pipes"));
        };

        let (input, mut requests) = mpsc::channel::<Vec<u8>>(8);
        let (frames, output) = mpsc::channel(16);
        let (closing, close) = oneshot::channel();
        let diagnostics = Arc::new(Mutex::new(Vec::new()));
        let writer = tokio::spawn(async move {
            while let Some(request) = requests.recv().await {
                if stdin.write_all(&request).await.is_err() {
                    break;
                }
            }
            let _ = stdin.shutdown().await;
        });
        let reader = tokio::spawn(read_frames(stdout, frames));
        let stderr = tokio::spawn(read_stderr(stderr, diagnostics.clone()));
        let worker = tokio::spawn(supervise(child, tree, close, [writer, reader, stderr]));

        Ok(Self {
            bridge: None,
            input: Some(input),
            output,
            closing: Some(closing),
            worker: Some(worker),
            stderr: diagnostics,
        })
    }

    pub(super) fn send(&self, command: protocol::Command<'_>) -> io::Result<()> {
        let input = self.input.as_ref().ok_or_else(closed)?;
        let mut frame = serde_json::to_vec(&protocol::Request {
            v: protocol::VERSION,
            command,
        })?;
        if frame.len() >= protocol::MAX_FRAME_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Claude sidecar request exceeds the frame limit",
            ));
        }
        frame.push(b'\n');
        input.try_send(frame).map_err(|error| match error {
            mpsc::error::TrySendError::Closed(_) => closed(),
            mpsc::error::TrySendError::Full(_) => {
                io::Error::new(io::ErrorKind::WouldBlock, "Claude sidecar input is busy")
            }
        })
    }

    pub(super) async fn receive(&mut self) -> io::Result<Frame> {
        self.output.recv().await.unwrap_or_else(|| {
            Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Claude sidecar closed its output",
            ))
        })
    }

    pub(super) async fn shutdown(&mut self) -> io::Result<Option<ExitStatus>> {
        self.input.take();
        self.output.close();
        while self.output.try_recv().is_ok() {}
        if let Some(closing) = self.closing.take() {
            let _ = closing.send(());
        }
        let Some(worker) = self.worker.as_mut() else {
            return Ok(None);
        };
        let result = worker.await;
        self.worker.take();
        result?.map(Some)
    }

    pub(super) fn diagnostic(&self) -> String {
        self.stderr
            .lock()
            .map(|bytes| String::from_utf8_lossy(&bytes).trim().to_owned())
            .unwrap_or_default()
    }
}

fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "Claude sidecar input is closed")
}

async fn read_frames(stdout: impl AsyncRead + Unpin, frames: mpsc::Sender<io::Result<Frame>>) {
    let mut stdout = BufReader::new(stdout);
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = (&mut stdout)
            .take(protocol::MAX_FRAME_BYTES as u64)
            .read_until(b'\n', &mut line)
            .await;
        let frame = match read {
            Ok(0) => return,
            Ok(_) if line.ends_with(b"\n") => decode(&line),
            Ok(_) => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Incomplete or oversized Claude sidecar frame",
            )),
            Err(error) => Err(error),
        };
        let malformed = frame.is_err();
        if frames.send(frame).await.is_err() || malformed {
            let _ = tokio::io::copy(&mut stdout, &mut tokio::io::sink()).await;
            return;
        }
    }
}

fn decode(line: &[u8]) -> io::Result<Frame> {
    let response: protocol::Response = serde_json::from_slice(line)?;
    if response.v != protocol::VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Unsupported Claude sidecar protocol version {}", response.v),
        ));
    }
    Ok(response.frame)
}

async fn read_stderr(mut stderr: impl AsyncRead + Unpin, tail: Arc<Mutex<Vec<u8>>>) {
    let mut chunk = [0; 4096];
    while let Ok(size @ 1..) = stderr.read(&mut chunk).await {
        if let Ok(mut tail) = tail.lock() {
            let discard = (tail.len() + size).saturating_sub(DIAGNOSTIC_BYTES);
            tail.drain(..discard);
            tail.extend_from_slice(&chunk[..size]);
        }
    }
}

async fn supervise(
    mut child: Child,
    tree: ProcessTree,
    mut close: oneshot::Receiver<()>,
    mut pipes: [JoinHandle<()>; 3],
) -> io::Result<ExitStatus> {
    let mut tree = Some(tree);
    let status = tokio::select! {
        status = child.wait() => status,
        _ = &mut close => match timeout(CLOSE_GRACE, child.wait()).await {
            Ok(status) => status,
            Err(_) => {
                drop(tree.take());
                let _ = child.start_kill();
                child.wait().await
            }
        }
    };
    drop(tree);
    let deadline = tokio::time::Instant::now() + DRAIN_GRACE;
    for pipe in &mut pipes {
        if tokio::time::timeout_at(deadline, &mut *pipe).await.is_err() {
            pipe.abort();
            let _ = pipe.await;
        }
    }
    status
}

#[cfg(windows)]
use crate::provider::codex::process_tree::ProcessTree;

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
            .ok_or_else(|| io::Error::other("Claude sidecar has already exited"))
    }
}

#[cfg(unix)]
impl Drop for ProcessTree {
    fn drop(&mut self) {
        let _ = rustix::process::kill_process_group(self.0, rustix::process::Signal::KILL);
    }
}
