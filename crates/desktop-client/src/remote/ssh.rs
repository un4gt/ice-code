use std::{io, sync::Arc, time::Duration};

use ice::http::{Client, Options};
use ice_ssh::{InstallRequest, Pairing, Target, Tunnel};
use url::Url;
use uuid::Uuid;

use super::Remote;

#[derive(Clone)]
pub(super) struct Route {
    pub target: Target,
    pub tunnel: Option<Arc<Tunnel>>,
}

impl Route {
    pub fn alive(&self) -> bool {
        self.tunnel.as_ref().is_some_and(|tunnel| tunnel.alive())
    }
}

pub(super) fn http(route: Option<&Route>, timeout: Duration) -> io::Result<Client> {
    match route {
        None => Client::new(Options {
            use_env_proxy: true,
            timeout: Some(timeout),
            ..Default::default()
        }),
        Some(route) => {
            let tunnel = route
                .tunnel
                .as_ref()
                .filter(|t| t.alive())
                .ok_or(io::ErrorKind::NotConnected)?;
            Client::loopback(timeout, tunnel.remote_port())
        }
    }
}

fn origin(tunnel: &Tunnel) -> io::Result<Url> {
    Url::parse(&format!("http://127.0.0.1:{}/", tunnel.local_port())).map_err(io::Error::other)
}

impl Remote {
    pub fn ssh_target(&self) -> Option<&Target> {
        self.ssh.as_ref().map(|route| &route.target)
    }

    pub fn close_tunnel(&self) {
        if let Some(tunnel) = self.ssh.as_ref().and_then(|route| route.tunnel.as_ref()) {
            tunnel.close();
        }
    }

    pub fn forwarded_port(&self) -> Option<u16> {
        self.ssh
            .as_ref()?
            .tunnel
            .as_ref()
            .map(|tunnel| tunnel.remote_port())
    }

    pub(super) fn http(&self, timeout: Duration) -> io::Result<Client> {
        self.ensure_online()?;
        http(self.ssh.as_ref(), timeout)
    }

    pub async fn pair_ssh(target: Target) -> io::Result<Pairing<Self>> {
        let (tunnel, expected, credential) = match Tunnel::pair(&target).await? {
            Pairing::Ready(connection) => connection,
            Pairing::InstallRequired(request) => return Ok(Pairing::InstallRequired(request)),
        };
        let origin = origin(&tunnel)?;
        let route = Route {
            target,
            tunnel: Some(Arc::new(tunnel)),
        };
        let client = http(Some(&route), Duration::from_secs(12))?;
        Self::verify_descriptor(&client, &origin, expected).await?;
        let remote = Self::exchange(origin, &credential.to_string(), Some(route)).await?;
        tracing::info!(environment = %expected, "paired ICE Code over SSH");
        Ok(Pairing::Ready(remote))
    }

    pub async fn install_and_pair_ssh(request: InstallRequest) -> io::Result<Self> {
        let target = request.install().await?;
        match Self::pair_ssh(target).await? {
            Pairing::Ready(remote) => Ok(remote),
            Pairing::InstallRequired(_) => Err(io::Error::other(
                "The uploaded ICE Code Server could not be found. Check the remote user cache.",
            )),
        }
    }

    /// Probe the alias and verify the environment again over HTTP in
    /// watch_environment before sending the original device cookie.
    pub async fn reopen_ssh(mut self, expected: Uuid) -> io::Result<Self> {
        let route = self.ssh.as_mut().ok_or(io::ErrorKind::InvalidInput)?;
        let tunnel = Tunnel::reconnect(&route.target, expected).await?;
        self.origin = Arc::new(origin(&tunnel)?);
        // Ice namespaces cookies by the actual server port. The secret and
        // grant are unchanged when the server restarts on a new port.
        let (_, secret) = self
            .cookie
            .split_once('=')
            .ok_or(io::ErrorKind::InvalidData)?;
        let name = ice::sharing::session_cookie_name(tunnel.remote_port());
        self.cookie = format!("{name}={secret}").into();
        route.tunnel = Some(Arc::new(tunnel));
        tracing::debug!(environment = %expected, "restored ICE Code SSH tunnel");
        Ok(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::SavedConnections;
    use iced::futures::StreamExt;

    #[tokio::test]
    #[ignore = "requires ICE_TEST_SSH_TARGET pointing to an isolated Linux ICE Code Server"]
    async fn reconnects_over_another_forward_with_the_original_grant() -> io::Result<()> {
        let target = std::env::var("ICE_TEST_SSH_TARGET")
            .map_err(io::Error::other)?
            .parse()?;
        let dir = tempfile::tempdir()?;
        let store = SavedConnections::new(dir.path());
        let Pairing::Ready(first) = Remote::pair_ssh(target).await? else {
            return Err(io::Error::other("Expected an existing ICE Code Server"));
        };
        let snapshot = first
            .clone()
            .watch_environment(None)
            .boxed()
            .next()
            .await
            .ok_or(io::ErrorKind::UnexpectedEof)??;
        let id = snapshot.environment_id.ok_or(io::ErrorKind::InvalidData)?;
        store.remember(id, &first)?;
        let (saved_id, saved) = store.load()?.pop().ok_or(io::ErrorKind::NotFound)?;
        assert_eq!(saved_id, id);
        assert_eq!(saved.ssh_target(), first.ssh_target());
        assert_eq!(
            saved.ensure_online().expect_err("dormant route").kind(),
            io::ErrorKind::NotConnected
        );
        let second = saved.reopen_ssh(id).await?;
        assert_ne!(first.origin, second.origin);
        assert!(first.cookie == second.cookie);
        first.close_tunnel();
        assert!(first.ensure_online().is_err());
        drop(first);
        let snapshot = second
            .clone()
            .watch_environment(Some(id))
            .boxed()
            .next()
            .await
            .ok_or(io::ErrorKind::UnexpectedEof)??;
        assert_eq!(snapshot.environment_id, Some(id));
        let error = second
            .clone()
            .reopen_ssh(Uuid::new_v4())
            .await
            .expect_err("unexpected environment");
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        let client = second.http(Duration::from_secs(8))?;
        let url = |path| second.origin.join(path).map_err(io::Error::other);
        let mut session = client
            .get(url("/api/auth/session")?)
            .header("Cookie", second.cookie.as_ref())
            .send()
            .await?
            .error_for_status()?;
        let mut data = Vec::new();
        while let Some(chunk) = session.chunk().await? {
            data.extend_from_slice(&chunk);
        }
        let session: serde_json::Value = serde_json::from_slice(&data)?;
        assert_eq!(session["authenticated"], true);
        let (_, admin) = second
            .delegated_session(vec!["access:write".into(), "orchestration:read".into()])
            .await?;
        client
            .request(ice::http::Method::POST, url("/api/auth/clients/revoke")?)
            .header("Cookie", admin)
            .json(&serde_json::json!({"sessionId":session["sessionId"]}))
            .send()
            .await?
            .error_for_status()?;
        let restored = store
            .load()?
            .pop()
            .ok_or(io::ErrorKind::NotFound)?
            .1
            .reopen_ssh(id)
            .await?;
        let denied = restored
            .watch_environment(Some(id))
            .boxed()
            .next()
            .await
            .ok_or(io::ErrorKind::UnexpectedEof)?
            .expect_err("revoked session must stay revoked");
        assert_eq!(denied.kind(), io::ErrorKind::PermissionDenied);
        Ok(())
    }
}
