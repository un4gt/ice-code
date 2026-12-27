use std::{
    io,
    path::{Path, PathBuf},
};

#[cfg(any(target_os = "windows", target_os = "linux"))]
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::{desktop_ipc, runtime::RuntimePaths};

#[cfg(target_os = "linux")]
mod linux;

/// Owns the activation endpoint for one ice data directory.
pub struct Listener {
    transport: desktop_ipc::Listener,
    #[cfg(target_os = "linux")]
    _socket: linux::Socket,
}

impl Listener {
    /// Publish the address from inside a Tokio runtime with I/O enabled.
    pub fn bind(paths: &RuntimePaths) -> io::Result<Self> {
        let userdata = paths.userdata_dir();
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        std::fs::create_dir_all(&userdata)?;
        Self::bind_at(address(&userdata)?)
    }

    /// The local backend can run without a desktop window or HTTP sharing.
    pub fn bind_thread_cli(userdata: &Path) -> io::Result<Self> {
        Self::bind_at(thread_address(userdata)?)
    }

    fn bind_at(endpoint: PathBuf) -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        let (transport, socket) = linux::bind(endpoint)?;
        #[cfg(not(target_os = "linux"))]
        let transport = desktop_ipc::Listener::bind(&endpoint)?;

        Ok(Self {
            transport,
            #[cfg(target_os = "linux")]
            _socket: socket,
        })
    }

    pub async fn accept(
        &mut self,
    ) -> io::Result<impl AsyncRead + AsyncWrite + Unpin + Send + use<>> {
        self.transport.accept().await
    }
}

pub(super) async fn connect(
    paths: &RuntimePaths,
) -> io::Result<impl AsyncRead + AsyncWrite + Unpin + Send + use<>> {
    connect_at(address(&paths.userdata_dir())?).await
}

fn thread_address(userdata: &Path) -> io::Result<PathBuf> {
    Ok(address(userdata)?.with_extension("threads-v1.sock"))
}

pub async fn connect_thread_cli(
    userdata: &Path,
) -> io::Result<impl AsyncRead + AsyncWrite + Unpin + Send + use<>> {
    connect_at(thread_address(userdata)?).await
}

async fn connect_at(
    endpoint: PathBuf,
) -> io::Result<impl AsyncRead + AsyncWrite + Unpin + Send + use<>> {
    #[cfg(target_os = "linux")]
    linux::check_directory(endpoint.parent().expect("socket has a parent directory"))?;

    #[cfg(target_os = "windows")]
    loop {
        use std::time::Duration;
        use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;

        match desktop_ipc::connect(&endpoint).await {
            Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            result => return result,
        }
    }

    #[cfg(not(target_os = "windows"))]
    desktop_ipc::connect(&endpoint).await
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn address(userdata: &Path) -> io::Result<PathBuf> {
    use std::fmt::Write;

    let canonical = userdata.canonicalize()?;
    // Use the platform's path representation, including paths that cannot be displayed as UTF-8.
    #[cfg(target_os = "windows")]
    let digest = {
        use std::os::windows::ffi::OsStrExt;
        let bytes: Vec<_> = canonical
            .as_os_str()
            .encode_wide()
            .flat_map(u16::to_le_bytes)
            .collect();
        Sha256::digest(bytes)
    };
    #[cfg(target_os = "linux")]
    let digest = {
        use std::os::unix::ffi::OsStrExt;
        Sha256::digest(canonical.as_os_str().as_bytes())
    };
    let mut key = String::with_capacity(24);
    for byte in &digest[..12] {
        write!(key, "{byte:02x}").expect("writing to a String cannot fail");
    }

    #[cfg(target_os = "windows")]
    let endpoint = PathBuf::from(format!(r"\\.\pipe\ice-app-{key}"));
    #[cfg(target_os = "linux")]
    let endpoint = linux::directory().join(format!("{key}.sock"));
    Ok(endpoint)
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn address(_userdata: &Path) -> io::Result<PathBuf> {
    Err(super::unsupported())
}
