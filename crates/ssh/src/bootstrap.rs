use crate::Target;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{io, path::PathBuf, time::Duration};
use tokio::io::AsyncReadExt;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Endpoint {
    pub environment_id: Uuid,
    pub port: u16,
    pub credential: Option<Uuid>,
}

const BOOTSTRAP: &str = include_str!("bootstrap.sh");
const INSTALL: &str = include_str!("install.sh");
const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug)]
pub enum Pairing<T> {
    Ready(T),
    InstallRequired(InstallRequest),
}

/// An offer is bound to the host and architecture that requested a server.
#[derive(Clone, Debug)]
pub struct InstallRequest {
    target: Target,
    arch: &'static str,
    machine: u8,
    file: PathBuf,
}

impl Target {
    pub(crate) async fn bootstrap(&self, expected: Option<Uuid>) -> io::Result<Pairing<Endpoint>> {
        let mode = if expected.is_some() { "probe" } else { "pair" };
        let command = format!("sh -s -- {mode} {VERSION}");
        let script = BOOTSTRAP.replace("\r\n", "\n");
        let stdout = self
            .run(&command, script.as_bytes(), Duration::from_secs(35))
            .await?;
        let output = String::from_utf8_lossy(&stdout);
        let line = output.lines().last().unwrap_or_default();
        if let Some(arch) = line.strip_prefix("ICE_INSTALL ") {
            let request = InstallRequest::new(self.clone(), arch)?;
            return Ok(Pairing::InstallRequired(request));
        }
        let endpoint: Endpoint = line
            .strip_prefix("ICE_ENV ")
            .and_then(|s| serde_json::from_str(s).ok())
            .ok_or_else(|| io::Error::other("Invalid ICE Code SSH bootstrap response"))?;
        if expected.is_some_and(|id| id != endpoint.environment_id) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "SSH target now points to a different ICE Code environment",
            ));
        }
        if endpoint.port == 0 || endpoint.credential.is_some() != expected.is_none() {
            return Err(io::Error::other(
                "Incomplete ICE Code SSH bootstrap response",
            ));
        }
        Ok(Pairing::Ready(endpoint))
    }
}

impl InstallRequest {
    fn new(target: Target, arch: &str) -> io::Result<Self> {
        let (arch, machine) = match arch {
            "x86_64" => ("x86_64", 62),
            "aarch64" => ("aarch64", 183),
            _ => {
                return Err(io::Error::other(
                    "Unsupported remote architecture. Install ICE Code on the Linux host manually.",
                ));
            }
        };
        Ok(Self {
            target,
            arch,
            machine,
            file: server_binary()?,
        })
    }

    pub fn target(&self) -> &Target {
        &self.target
    }

    pub fn architecture(&self) -> &'static str {
        self.arch
    }

    pub fn remote_path(&self) -> String {
        format!("~/.cache/ice-code/ssh/{VERSION}/ice-server")
    }

    fn read_error(&self, error: io::Error) -> io::Error {
        io::Error::new(
            error.kind(),
            format!(
                "Cannot read the local Linux {} server at {} ({error}). Use a Desktop build with this file or install ICE Code on {}.",
                self.arch,
                self.file.display(),
                self.target
            ),
        )
    }

    fn verify(&self, bytes: &[u8]) -> io::Result<()> {
        if !bytes.starts_with(b"\x7fELF\x02\x01") || bytes.get(18..20) != Some(&[self.machine, 0]) {
            return Err(io::Error::other(format!(
                "The bundled server does not match Linux {} on {}. Install a matching ICE Code Server on that host.",
                self.arch, self.target
            )));
        }
        Ok(())
    }

    pub(crate) async fn check_bundle(&self) -> io::Result<()> {
        let mut file = tokio::fs::File::open(&self.file)
            .await
            .map_err(|e| self.read_error(e))?;
        let mut header = [0; 20];
        file.read_exact(&mut header)
            .await
            .map_err(|e| self.read_error(e))?;
        self.verify(&header)
    }

    /// Called only after the user accepts this host's installation prompt.
    pub async fn install(self) -> io::Result<Target> {
        let bytes = tokio::fs::read(&self.file)
            .await
            .map_err(|e| self.read_error(e))?;
        self.verify(&bytes)?;
        let (digest, bytes) =
            tokio::task::spawn_blocking(move || (format!("{:x}", Sha256::digest(&bytes)), bytes))
                .await
                .map_err(io::Error::other)?;
        // Only allowlisted architecture, package version and hex digest enter the command.
        let script = INSTALL.replace("\r\n", "\n");
        let command = format!(
            "sh -c {} ice-install {} {VERSION} {digest}",
            shell_words::quote(&script),
            self.arch
        );
        tracing::info!(
            version = VERSION,
            "installing bundled Linux ICE Code Server in remote user cache"
        );
        self.target
            .run(&command, &bytes, Duration::from_secs(180))
            .await?;
        Ok(self.target)
    }
}

fn server_binary() -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    if cfg!(windows) {
        Ok(exe.with_file_name("wsl").join("ice-server"))
    } else {
        Ok(exe.with_file_name("ice-server"))
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
        process::Command,
    };

    #[test]
    fn desktop_cli_is_discovered_and_only_an_active_lock_blocks_legacy_install() -> io::Result<()> {
        let home = tempfile::tempdir()?;
        let bin = home.path().join(".local/bin");
        let bundle = home.path().join("ICE Code");
        let data = home.path().join(".ice/userdata");
        fs::create_dir_all(&bin)?;
        fs::create_dir(&bundle)?;
        fs::create_dir_all(&data)?;
        for name in ["uname", "readlink", "flock"] {
            symlink(PathBuf::from("/usr/bin").join(name), bin.join(name))?;
        }
        let desktop = bundle.join("ice-desktop");
        fs::write(&desktop, "")?;
        fs::set_permissions(&desktop, fs::Permissions::from_mode(0o700))?;
        symlink(desktop, bin.join("ice-desktop"))?;
        let cli = bundle.join("ice");
        fs::write(&cli, "#!/bin/sh\necho 'Usage: ice pair [OPTIONS]'\n")?;
        fs::set_permissions(&cli, fs::Permissions::from_mode(0o700))?;
        let probe = || {
            Command::new("/bin/sh")
                .env_clear()
                .env("HOME", home.path())
                .env("PATH", &bin)
                .args(["-c", BOOTSTRAP, "bootstrap", "probe", VERSION])
                .output()
        };
        let lock = fs::File::create(data.join("workspace.lock"))?;
        lock.lock()?;
        assert_eq!(probe()?.status.code(), Some(48));
        lock.unlock()?;
        assert!(probe()?.stdout.starts_with(b"ICE_INSTALL "));
        lock.lock()?;
        fs::write(
            cli,
            r#"#!/bin/sh
case "$*" in
    "pair --help") echo "--json --probe" ;;
    "pair --json --probe") echo '{"running":true}' ;;
    *) exit 1 ;;
esac
"#,
        )?;
        assert_eq!(probe()?.stdout, b"ICE_ENV {\"running\":true}\n");
        Ok(())
    }
}
