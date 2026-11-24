use std::{io, path::Path};

use tokio::net::{UnixListener, UnixStream};

pub(super) struct Listener(UnixListener);

impl Listener {
    pub(super) fn bind(endpoint: &Path) -> io::Result<Self> {
        UnixListener::bind(endpoint).map(Self)
    }

    pub(super) async fn accept(&mut self) -> io::Result<UnixStream> {
        let (stream, _) = self.0.accept().await?;
        Ok(stream)
    }
}

pub(super) async fn connect(endpoint: &Path) -> io::Result<UnixStream> {
    UnixStream::connect(endpoint).await
}
