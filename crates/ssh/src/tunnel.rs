use crate::{
    Pairing, Target,
    command::{failure, missing_pipe, read, spawn_error},
};
use std::{
    io,
    net::{Ipv4Addr, TcpListener},
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    sync::watch,
    time::timeout,
};
use uuid::Uuid;

/// The last owner releases just the local forward. The remote workspace can
/// have running tasks or other clients, including another Desktop instance.
pub struct Tunnel {
    local_port: u16,
    remote_port: u16,
    stop: watch::Sender<bool>,
}

impl Tunnel {
    pub fn local_port(&self) -> u16 {
        self.local_port
    }
    pub fn remote_port(&self) -> u16 {
        self.remote_port
    }
    pub fn alive(&self) -> bool {
        !self.stop.is_closed() && !*self.stop.borrow()
    }

    /// End this forward even if an in-flight request still owns a client handle.
    pub fn close(&self) {
        self.stop.send_replace(true);
    }

    pub async fn pair(target: &Target) -> io::Result<Pairing<(Self, Uuid, Uuid)>> {
        let endpoint = match target.bootstrap(None).await? {
            Pairing::Ready(endpoint) => endpoint,
            Pairing::InstallRequired(request) => {
                request.check_bundle().await?;
                return Ok(Pairing::InstallRequired(request));
            }
        };
        let credential = endpoint
            .credential
            .ok_or_else(|| io::Error::other("Missing pairing credential"))?;
        let tunnel = Self::open(target, endpoint.port).await?;
        Ok(Pairing::Ready((
            tunnel,
            endpoint.environment_id,
            credential,
        )))
    }

    pub async fn reconnect(target: &Target, environment: Uuid) -> io::Result<Self> {
        let Pairing::Ready(endpoint) = target.bootstrap(Some(environment)).await? else {
            return Err(io::Error::other(
                "ICE Code Server is missing. Connect manually to review installation.",
            ));
        };
        Self::open(target, endpoint.port).await
    }

    async fn open(target: &Target, remote_port: u16) -> io::Result<Self> {
        for _ in 0..3 {
            let local_port = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?
                .local_addr()?
                .port();
            match Self::forward(target, local_port, remote_port).await {
                Err(e) if e.kind() == io::ErrorKind::AddrInUse => continue,
                result => return result,
            }
        }
        Err(io::ErrorKind::AddrInUse.into())
    }

    async fn forward(target: &Target, local_port: u16, remote_port: u16) -> io::Result<Self> {
        // A remote acknowledgement after ExitOnForwardFailure avoids treating a
        // different process winning the local bind race as a ready SSH tunnel.
        let forward = format!("127.0.0.1:{local_port}:127.0.0.1:{remote_port}");
        let mut child = target
            .command()
            .args([
                "-o",
                "ExitOnForwardFailure=yes",
                "-L",
                &forward,
                "--",
                &target.destination,
                "printf 'ICE_READY\\n'; exec cat >/dev/null",
            ])
            .spawn()
            .map_err(spawn_error)?;
        let stdin = child.stdin.take().ok_or_else(missing_pipe)?;
        let stdout = child.stdout.take().ok_or_else(missing_pipe)?;
        let stderr = child.stderr.take().ok_or_else(missing_pipe)?;
        let diagnostics = tokio::spawn(read(stderr));
        let mut lines = BufReader::new(stdout.take(8192)).lines();
        let ready = timeout(Duration::from_secs(18), async {
            while let Some(line) = lines.next_line().await? {
                if line == "ICE_READY" {
                    return Ok(true);
                }
            }
            Ok::<_, io::Error>(false)
        })
        .await;
        if !matches!(ready, Ok(Ok(true))) {
            drop(stdin);
            let _ = child.start_kill();
            let status = child.wait().await?;
            let stderr = diagnostics.await.map_err(io::Error::other)??;
            if ready.is_err() {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "SSH forwarding timed out",
                ));
            }
            return Err(failure(&stderr, status.code()));
        }
        let (stop, mut stopped) = watch::channel(false);
        tokio::spawn(async move {
            let mut output = lines.into_inner().into_inner().into_inner();
            tokio::select! {
                _ = child.wait() => {},
                _ = stopped.changed() => {
                    drop(stdin);
                    let _ = child.kill().await;
                },
                _ = async { let _ = tokio::io::copy(&mut output, &mut tokio::io::sink()).await; } => {
                    let _ = child.kill().await;
                }
            }
            let _ = diagnostics.await;
        });
        Ok(Self {
            local_port,
            remote_port,
            stop,
        })
    }
}
