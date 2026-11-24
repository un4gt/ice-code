use std::{io, path::Path};

use tokio::io::DuplexStream;

pub(super) struct Listener;

impl Listener {
    pub(super) fn bind(_endpoint: &Path) -> io::Result<Self> {
        Err(unsupported())
    }

    pub(super) async fn accept(&mut self) -> io::Result<DuplexStream> {
        Err(unsupported())
    }
}

pub(super) async fn connect(_endpoint: &Path) -> io::Result<DuplexStream> {
    Err(unsupported())
}

fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!(
            "Desktop IPC is not yet supported on {}",
            std::env::consts::OS
        ),
    )
}
