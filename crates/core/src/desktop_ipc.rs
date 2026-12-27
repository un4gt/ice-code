//! Local byte streams for the CLI and the desktop application.

use std::{io, path::Path};

use serde::{Serialize, de::DeserializeOwned};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

#[cfg(windows)]
pub(crate) use platform::transform;

#[cfg(target_os = "windows")]
#[path = "desktop_ipc/windows.rs"]
mod platform;

#[cfg(target_os = "linux")]
#[path = "desktop_ipc/linux.rs"]
mod platform;

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
#[path = "desktop_ipc/unsupported.rs"]
mod platform;

/// Accepts local connections to a platform-specific endpoint.
pub struct Listener(platform::Listener);

impl Listener {
    /// Bind a local named pipe on Windows or a filesystem socket on Linux.
    /// Use a Tokio runtime with I/O enabled. The caller manages the Linux
    /// parent directory and socket file cleanup.
    pub fn bind(endpoint: &Path) -> io::Result<Self> {
        platform::Listener::bind(endpoint).map(Self)
    }

    /// Accept one connection. The returned stream can outlive the listener.
    pub async fn accept(
        &mut self,
    ) -> io::Result<impl AsyncRead + AsyncWrite + Unpin + Send + use<>> {
        self.0.accept().await
    }
}

/// Open a connection to the same endpoint used by [`Listener::bind`].
/// Use a Tokio runtime with I/O enabled.
pub async fn connect(
    endpoint: &Path,
) -> io::Result<impl AsyncRead + AsyncWrite + Unpin + Send + use<>> {
    platform::connect(endpoint).await
}

/// Private endpoints use owner-only socket directories on Linux and
/// current-user DPAPI envelopes on Windows. Bound the frame before allocation.
pub async fn read_private<T: DeserializeOwned>(
    stream: &mut (impl AsyncRead + Unpin),
    limit: usize,
) -> io::Result<T> {
    let size = stream.read_u32().await? as usize;
    if size == 0 || size > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid local IPC frame size",
        ));
    }
    let mut bytes = vec![0; size];
    stream.read_exact(&mut bytes).await?;
    #[cfg(windows)]
    let bytes = transform(bytes, false)?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub async fn write_private(
    stream: &mut (impl AsyncWrite + Unpin),
    value: &impl Serialize,
    limit: usize,
) -> io::Result<()> {
    let bytes = serde_json::to_vec(value)?;
    #[cfg(windows)]
    let bytes = transform(bytes, true)?;
    if bytes.len() > limit || bytes.len() > u32::MAX as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Local IPC message too large",
        ));
    }
    stream.write_u32(bytes.len() as u32).await?;
    stream.write_all(&bytes).await?;
    stream.flush().await
}
