use crate::Target;
use std::{io, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command,
    time::timeout,
};

impl Target {
    pub(crate) fn command(&self) -> Command {
        let mut cmd = Command::new(if cfg!(windows) { "ssh.exe" } else { "ssh" });
        #[cfg(windows)]
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        cmd.kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .args([
                "-T",
                "-o",
                "BatchMode=yes",
                "-o",
                "StrictHostKeyChecking=yes",
                "-o",
                "UpdateHostKeys=no",
                "-o",
                "ConnectTimeout=10",
                "-o",
                "ConnectionAttempts=1",
                "-o",
                "RemoteCommand=none",
                "-o",
                "RequestTTY=no",
                "-o",
                "ControlPath=none",
                "-o",
                "ControlMaster=no",
                "-o",
                "ForwardAgent=no",
                "-o",
                "ForwardX11=no",
                "-o",
                "GatewayPorts=no",
                "-o",
                "PermitLocalCommand=no",
                "-o",
                "ServerAliveInterval=15",
                "-o",
                "ServerAliveCountMax=3",
            ]);
        if let Some(port) = self.port {
            cmd.arg("-p").arg(port.to_string());
        }
        cmd
    }

    pub(crate) async fn run(
        &self,
        script: &str,
        data: &[u8],
        limit: Duration,
    ) -> io::Result<Vec<u8>> {
        let mut child = self
            .command()
            .args([
                "-o",
                "ClearAllForwardings=yes",
                "--",
                &self.destination,
                script,
            ])
            .spawn()
            .map_err(spawn_error)?;
        let mut input = child.stdin.take().ok_or_else(missing_pipe)?;
        let output = child.stdout.take().ok_or_else(missing_pipe)?;
        let diagnostics = child.stderr.take().ok_or_else(missing_pipe)?;
        let work = async {
            let send = async move {
                input.write_all(data).await?;
                input.shutdown().await
            };
            let (sent, stdout, stderr, status) =
                tokio::join!(send, read(output), read(diagnostics), child.wait());
            let status = status?;
            if !status.success() {
                return Err(failure(&stderr?, status.code()));
            }
            sent?;
            stdout
        };
        match timeout(limit, work).await {
            Ok(result) => result,
            Err(_) => {
                let _ = child.kill().await;
                Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "SSH command timed out",
                ))
            }
        }
    }
}

pub(crate) fn spawn_error(error: io::Error) -> io::Error {
    if error.kind() == io::ErrorKind::NotFound {
        io::Error::new(
            error.kind(),
            "OpenSSH client not found. Install ssh and add it to PATH.",
        )
    } else {
        error
    }
}

pub(crate) fn missing_pipe() -> io::Error {
    io::Error::other("SSH pipe unavailable")
}

// Always drain both pipes. Never log remote stdout, which can contain a credential.
pub(crate) async fn read(mut pipe: impl AsyncRead + Unpin) -> io::Result<Vec<u8>> {
    let mut result = Vec::new();
    let mut buf = [0; 4096];
    loop {
        let size = pipe.read(&mut buf).await?;
        if size == 0 {
            return Ok(result);
        }
        result.extend_from_slice(&buf[..size.min(65536 - result.len())]);
    }
}

pub(crate) fn failure(stderr: &[u8], code: Option<i32>) -> io::Error {
    let diagnostic = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    // A remote script can also report "permission denied" after SSH has authenticated.
    let message = match code {
        Some(41) => "The remote host must run Linux.",
        Some(42) => "Remote ICE Code did not become ready. Check the server logs on the host.",
        Some(43) => "The uploaded ICE Code Server failed SHA-256 verification. Retry the upload.",
        Some(44) => "Could not query the remote ICE Code service. Check its version and try again.",
        Some(45) => {
            "Cannot write to ~/.cache/ice-code/ssh. Check remote permissions and free space."
        }
        Some(46) => "Install sha256sum on the remote host to verify the ICE Code Server.",
        Some(47) if diagnostic.contains("glibc_") => {
            "The remote glibc is incompatible with the uploaded ICE Code Server. Use a compatible Linux build."
        }
        Some(47) => {
            "The uploaded ICE Code Server could not run. Check Linux dependencies and execute permissions on the remote cache."
        }
        Some(48) => {
            "Remote ICE Code is using this workspace but cannot pair over SSH. Update and restart the remote Desktop or server, or quit it and retry."
        }
        Some(49) => "The remote CPU architecture changed. Reconnect before installing ICE Code.",
        _ if diagnostic.contains("host key verification failed")
            || diagnostic.contains("host identification has changed") =>
        {
            "Verify the host fingerprint with ssh in a terminal before connecting."
        }
        _ if diagnostic.contains("permission denied") => {
            "SSH authentication failed. Check the SSH user, key and ssh-agent in a terminal."
        }
        _ if diagnostic.contains("could not resolve hostname") => {
            "SSH host not found. Check the alias in your SSH config."
        }
        _ if diagnostic.contains("connection refused") => {
            "SSH connection refused. Check the SSH service and port."
        }
        _ if diagnostic.contains("timed out") => {
            "SSH connection timed out. Check the host and network."
        }
        _ if diagnostic.contains("address already in use") => {
            return io::ErrorKind::AddrInUse.into();
        }
        _ => "SSH failed. Check the connection in a terminal and allow local TCP forwarding.",
    };
    io::Error::other(message)
}
