//! Local byte streams for the CLI and the desktop application.

use std::{io, path::Path};

use tokio::io::{AsyncRead, AsyncWrite};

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
