use std::{
    io, mem,
    path::{Path, PathBuf},
};

use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};

pub(super) struct Listener {
    endpoint: PathBuf,
    pending: NamedPipeServer,
}

impl Listener {
    pub(super) fn bind(endpoint: &Path) -> io::Result<Self> {
        let pending = create_instance(endpoint, true)?;
        Ok(Self {
            endpoint: endpoint.to_owned(),
            pending,
        })
    }

    pub(super) async fn accept(&mut self) -> io::Result<NamedPipeServer> {
        self.pending.connect().await?;
        // Keep the pipe available while the caller handles this connection.
        let next = create_instance(&self.endpoint, false)?;
        Ok(mem::replace(&mut self.pending, next))
    }
}

fn create_instance(endpoint: &Path, first: bool) -> io::Result<NamedPipeServer> {
    ServerOptions::new()
        .first_pipe_instance(first)
        .reject_remote_clients(true)
        .create(endpoint)
}

pub(super) async fn connect(endpoint: &Path) -> io::Result<NamedPipeClient> {
    ClientOptions::new().open(endpoint)
}
