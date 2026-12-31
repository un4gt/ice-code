//! Versioned requests and acknowledgements for the running desktop window.

use std::{
    error::Error,
    fmt, io,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    time::{Instant, sleep, timeout},
};
use uuid::Uuid;

use crate::runtime::RuntimePaths;

mod endpoint;
#[cfg(windows)]
mod environment;
pub use endpoint::{Listener, connect_thread_cli};

const PROTOCOL_VERSION: u32 = 1;
const MAX_FRAME_BYTES: usize = 64 * 1024;
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(17);
const STARTUP_GRACE: Duration = Duration::from_secs(1);

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    version: u32,
    request_id: Uuid,
    #[serde(rename = "type")]
    kind: RequestKind,
    pub workspace_root: PathBuf,
    platform: Platform,
    #[cfg(windows)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    protected_environment: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
enum RequestKind {
    OpenWorkspace,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Platform {
    #[serde(rename = "win32")]
    Windows,
    Linux,
    Darwin,
}

impl Platform {
    fn current() -> io::Result<Self> {
        match std::env::consts::OS {
            "windows" => Ok(Self::Windows),
            "linux" => Ok(Self::Linux),
            _ => Err(unsupported()),
        }
    }
}

impl Request {
    /// Check the request before looking up the workspace on the desktop host.
    pub fn validate(&self) -> Result<(), Response> {
        if self.version != PROTOCOL_VERSION && !(cfg!(windows) && self.version == 2) {
            return Err(self.reject(
                FailureCode::InvalidRequest,
                "Unsupported activation version",
            ));
        }
        if !Platform::current().is_ok_and(|platform| platform == self.platform) {
            return Err(self.reject(FailureCode::PlatformMismatch, "Desktop platform mismatch"));
        }
        if !self.workspace_root.is_absolute() {
            return Err(self.reject(
                FailureCode::InvalidWorkspace,
                "Expected an absolute workspace path",
            ));
        }
        Ok(())
    }

    pub fn opened(&self) -> Response {
        Response {
            version: self.version,
            request_id: self.request_id,
            ok: true,
            code: None,
            message: None,
        }
    }

    pub fn reject(&self, code: FailureCode, message: impl Into<String>) -> Response {
        Response {
            version: self.version,
            ..Response::failure(self.request_id, code, message.into())
        }
    }

    #[cfg(windows)]
    pub fn mcp_environment(&self) -> io::Result<crate::provider::mcp_environment::McpEnvironment> {
        self.protected_environment
            .as_deref()
            .map(environment::decode)
            .transpose()
            .map(Option::unwrap_or_default)
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Response {
    version: u32,
    request_id: Uuid,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<FailureCode>,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum FailureCode {
    InvalidRequest,
    InvalidWorkspace,
    PlatformMismatch,
    WindowUnavailable,
    RequestTimeout,
}

impl Response {
    pub fn invalid_request(message: impl Into<String>) -> Self {
        Self::failure(Uuid::nil(), FailureCode::InvalidRequest, message.into())
    }

    fn failure(request_id: Uuid, code: FailureCode, message: String) -> Self {
        Self {
            version: PROTOCOL_VERSION,
            request_id,
            ok: false,
            code: Some(code),
            message: Some(message),
        }
    }

    fn confirm(self, version: u32, request_id: Uuid) -> io::Result<()> {
        if self.version != version || self.request_id != request_id {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Desktop acknowledgement did not match this request",
            ));
        }
        match (self.ok, self.code, self.message) {
            (true, None, None) => Ok(()),
            (false, Some(code), Some(message)) if !message.trim().is_empty() => {
                let kind = match code {
                    FailureCode::InvalidRequest | FailureCode::InvalidWorkspace => {
                        io::ErrorKind::InvalidInput
                    }
                    FailureCode::PlatformMismatch => io::ErrorKind::Unsupported,
                    FailureCode::WindowUnavailable => io::ErrorKind::BrokenPipe,
                    FailureCode::RequestTimeout => io::ErrorKind::TimedOut,
                };
                Err(io::Error::new(kind, message))
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Invalid desktop acknowledgement",
            )),
        }
    }
}

/// Ask the running desktop to open an absolute path and await its acknowledgement.
pub async fn open_workspace(paths: &RuntimePaths, workspace_root: &Path) -> io::Result<()> {
    #[cfg(windows)]
    let protected_environment =
        environment::encode(&crate::provider::mcp_environment::McpEnvironment::from_process())?;
    let request = Request {
        #[cfg(not(windows))]
        version: PROTOCOL_VERSION,
        #[cfg(windows)]
        version: if protected_environment.is_some() {
            2
        } else {
            PROTOCOL_VERSION
        },
        #[cfg(windows)]
        protected_environment,
        request_id: Uuid::new_v4(),
        kind: RequestKind::OpenWorkspace,
        workspace_root: workspace_root.to_owned(),
        platform: Platform::current()?,
    };
    timeout(RESPONSE_TIMEOUT, async {
        let startup_deadline = Instant::now() + STARTUP_GRACE;
        let mut stream = loop {
            match endpoint::connect(paths).await {
                Ok(stream) => break stream,
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                    ) =>
                {
                    if Instant::now() >= startup_deadline {
                        return Err(io::Error::new(error.kind(), DesktopUnavailable(error)));
                    }
                    sleep(Duration::from_millis(50)).await;
                }
                Err(error) => return Err(error),
            }
        };
        write_frame(&mut stream, &request).await?;
        let response: Response = read_frame(&mut stream).await?;
        response.confirm(request.version, request.request_id)
    })
    .await
    .map_err(|_| {
        io::Error::new(
            io::ErrorKind::TimedOut,
            "The ICE Code Desktop did not respond in time",
        )
    })?
}

pub async fn read_request(stream: &mut (impl AsyncRead + Unpin)) -> io::Result<Request> {
    read_frame(stream).await
}

pub async fn write_response(
    stream: &mut (impl AsyncWrite + Unpin),
    response: &Response,
) -> io::Result<()> {
    write_frame(stream, response).await
}

async fn read_frame<T: DeserializeOwned>(stream: &mut (impl AsyncRead + Unpin)) -> io::Result<T> {
    let mut bytes = Vec::new();
    let mut reader = BufReader::new(stream.take((MAX_FRAME_BYTES + 1) as u64));
    reader.read_until(b'\n', &mut bytes).await?;
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Desktop IPC frame is too large",
        ));
    }
    if bytes.last() != Some(&b'\n') {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "Desktop IPC closed before a complete frame",
        ));
    }
    serde_json::from_slice(&bytes)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

async fn write_frame<T: Serialize>(
    stream: &mut (impl AsyncWrite + Unpin),
    frame: &T,
) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(frame)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
    if bytes.len() >= MAX_FRAME_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Desktop IPC frame is too large",
        ));
    }
    bytes.push(b'\n');
    stream.write_all(&bytes).await?;
    stream.flush().await
}

fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!(
            "Desktop activation is not yet supported on {}",
            std::env::consts::OS
        ),
    )
}

#[derive(Debug)]
struct DesktopUnavailable(io::Error);

impl fmt::Display for DesktopUnavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Could not reach the ICE Code Desktop. Start it with the same --base-dir or ICE_HOME and try again: {}",
            self.0
        )
    }
}

impl Error for DesktopUnavailable {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.0)
    }
}
