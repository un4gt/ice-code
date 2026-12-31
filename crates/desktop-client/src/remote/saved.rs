//! Persist only paired device sessions. A pairing URL is a single-use credential.
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use ice::http::{Client, Method};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use url::Url;
use uuid::Uuid;

use super::Remote;

const MAX_RECORD_BYTES: u64 = 64 * 1024;

#[derive(Clone)]
pub struct SavedConnections(PathBuf);

// Keep credentials out of Debug, desktop-state.json and settings exports.
#[derive(Serialize, Deserialize)]
struct Session {
    environment: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ssh: Option<ice_ssh::Target>,
    cookie: String,
    expires_at: i64,
    permissions: Vec<String>,
}

impl SavedConnections {
    pub fn new(userdata: &Path) -> Self {
        Self(userdata.join("remote-sessions"))
    }

    fn path(&self, id: Uuid) -> PathBuf {
        self.0.join(format!("{id}.session"))
    }

    fn directory(&self) -> io::Result<()> {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(true).create(&self.0)?;
        let metadata = fs::symlink_metadata(&self.0)?;
        if !metadata.is_dir() || metadata.is_symlink() {
            return Err(io::Error::other("Invalid remote session directory"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if metadata.permissions().mode() & 0o077 != 0 {
                fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700))?;
            }
        }
        Ok(())
    }

    pub fn remember(&self, id: Uuid, remote: &Remote) -> io::Result<()> {
        let Some(expires_at) = remote.expires_at else {
            return Err(io::Error::other("Missing session expiry"));
        };
        let bytes = serde_json::to_vec(&Session {
            environment: id,
            origin: remote
                .ssh
                .is_none()
                .then(|| remote.origin.origin().ascii_serialization()),
            ssh: remote.ssh_target().cloned(),
            cookie: remote.cookie.to_string(),
            expires_at,
            permissions: remote.permissions.to_vec(),
        })?;
        #[cfg(windows)]
        let bytes = ice_desktop_platform::private_data::protect(&bytes)?;
        if bytes.len() as u64 > MAX_RECORD_BYTES {
            return Err(io::Error::other("Remote session too large"));
        }
        self.directory()?;
        // NamedTempFile is owner-only (0600) on Unix. Never replace a good file
        // until the new credential has been completely written.
        let mut file = tempfile::NamedTempFile::new_in(&self.0)?;
        file.write_all(&bytes)?;
        file.as_file().sync_all()?;
        file.persist(self.path(id)).map_err(|error| error.error)?;
        Ok(())
    }

    pub fn forget(&self, id: Uuid) -> io::Result<()> {
        self.directory()?;
        match fs::remove_file(self.path(id)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    pub fn load(&self) -> io::Result<Vec<(Uuid, Remote)>> {
        if !self.0.try_exists()? {
            return Ok(Vec::new());
        }
        self.directory()?;
        let mut sessions = Vec::new();
        for entry in fs::read_dir(&self.0)? {
            let path = entry?.path();
            let Some(id) = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_suffix(".session"))
                .and_then(|name| Uuid::parse_str(name).ok())
            else {
                continue;
            };
            match self.load_one(id) {
                Ok(Some(remote)) => sessions.push((id, remote)),
                Ok(None) => {
                    if let Err(error) = self.forget(id) {
                        tracing::warn!(environment = %id, kind = ?error.kind(), "could not remove expired remote session");
                    }
                }
                Err(error) => {
                    tracing::warn!(environment = %id, kind = ?error.kind(), "skipping unreadable remote session")
                }
            }
        }
        Ok(sessions)
    }

    fn load_one(&self, id: Uuid) -> io::Result<Option<Remote>> {
        let path = self.path(id);
        let metadata = fs::symlink_metadata(&path)?;
        if !metadata.is_file() || metadata.len() > MAX_RECORD_BYTES {
            return Err(io::Error::other("Invalid remote session file"));
        }
        let bytes = fs::read(path)?;
        #[cfg(windows)]
        let bytes = ice_desktop_platform::private_data::unprotect(&bytes)?;
        let session: Session = serde_json::from_slice(&bytes)?;
        if session.expires_at <= OffsetDateTime::now_utc().unix_timestamp() {
            return Ok(None);
        }
        // An SSH route has no durable local port. Until the tunnel is rebuilt
        // every request on this dormant Remote is rejected by ensure_online.
        let address = match (&session.origin, &session.ssh) {
            (Some(origin), None) => origin.as_str(),
            (None, Some(_)) => "http://127.0.0.1",
            _ => return Err(io::Error::other("Invalid remote connection route")),
        };
        let origin = Url::parse(address).map_err(io::Error::other)?;
        if session.environment != id
            || !matches!(origin.scheme(), "http" | "https")
            || origin.origin().ascii_serialization() != address
            || !session
                .permissions
                .iter()
                .any(|p| p == "orchestration:read")
        {
            return Err(io::Error::other("Invalid remote session"));
        }
        let mut remote = Remote::session(
            origin,
            session.cookie,
            Some(session.expires_at),
            session.permissions,
        );
        remote.ssh = session.ssh.map(|target| super::ssh::Route {
            target,
            tunnel: None,
        });
        Ok(Some(remote))
    }
}

impl Remote {
    /// A LAN address or forwarded port may now belong to a different environment.
    /// Probe the public descriptor before sending a saved cookie.
    pub(super) async fn verify_environment(&self, expected: Uuid) -> io::Result<()> {
        if self
            .expires_at
            .is_some_and(|expires| expires <= OffsetDateTime::now_utc().unix_timestamp())
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Remote session expired",
            ));
        }
        let client = self.http(Duration::from_secs(12))?;
        Self::verify_descriptor(&client, &self.origin, expected).await
    }

    pub(super) async fn verify_descriptor(
        client: &Client,
        origin: &Url,
        expected: Uuid,
    ) -> io::Result<()> {
        let url = origin
            .join(".well-known/t3/environment")
            .map_err(io::Error::other)?;
        let mut response = client
            .request(Method::GET, url)
            .send()
            .await?
            .error_for_status()?;
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if body.len() + chunk.len() > MAX_RECORD_BYTES as usize {
                return Err(io::Error::other("Invalid environment descriptor"));
            }
            body.extend_from_slice(&chunk);
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Descriptor {
            environment_id: Uuid,
        }
        let descriptor: Descriptor = serde_json::from_slice(&body)?;
        if descriptor.environment_id != expected {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Remote environment identity changed",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_isolates_bad_records_and_removes_expired_sessions() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let store = SavedConnections::new(dir.path());
        let active = Uuid::new_v4();
        let expired = Uuid::new_v4();
        let broken = Uuid::new_v4();
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let mut remote = Remote::session(
            Url::parse("https://example.test/").map_err(io::Error::other)?,
            format!("ice_session_123={}", Uuid::new_v4()),
            Some(now + 600),
            vec!["orchestration:read".into()],
        );
        store.remember(active, &remote)?;
        #[cfg(windows)]
        assert!(
            !fs::read(store.path(active))?
                .windows(remote.cookie.len())
                .any(|window| window == remote.cookie.as_bytes())
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&store.0)?.permissions().mode() & 0o777, 0o700);
            assert_eq!(
                fs::metadata(store.path(active))?.permissions().mode() & 0o777,
                0o600
            );
        }
        remote.expires_at = Some(now - 1);
        store.remember(expired, &remote)?;
        fs::write(store.path(broken), b"invalid")?;
        let sessions = store.load()?;
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].0, active);
        assert!(sessions[0].1.same_session(&remote));
        assert_eq!(sessions[0].1.expires_at, Some(now + 600));
        assert!(!store.path(expired).exists());
        store.forget(active)?;
        assert!(store.load()?.is_empty());
        Ok(())
    }
}
