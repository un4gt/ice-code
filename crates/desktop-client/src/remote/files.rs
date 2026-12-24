use std::{io, time::Duration};

use ice::http::{Client, Options};
use serde_json::json;

use super::Remote;

impl Remote {
    pub fn same_workspace(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.offline, &other.offline)
    }

    pub async fn workspace_image(&self, thread: &str, path: &str) -> io::Result<Vec<u8>> {
        self.workspace_asset("workspace-file", thread, path, crate::images::IMAGE_BYTES)
            .await
    }

    pub async fn workspace_download(&self, thread: &str, path: &str) -> io::Result<Vec<u8>> {
        self.workspace_asset("workspace-download", thread, path, 64 * 1024 * 1024)
            .await
    }

    pub async fn open_html(&self, thread: &str, path: &std::path::Path) -> Result<(), String> {
        if !ice_desktop_platform::file_actions::is_html(path) {
            return Err("Expected an HTML file".into());
        }
        let path = path.to_string_lossy().replace('\\', "/");
        let bytes = self
            .workspace_download(thread, &path)
            .await
            .map_err(|error| error.to_string())?;
        self.ensure_online().map_err(|error| error.to_string())?;
        let previews = self.browser_previews.clone();
        ice_desktop_platform::blocking(move || previews.open(&bytes)).await
    }

    async fn workspace_asset(
        &self,
        kind: &str,
        thread: &str,
        path: &str,
        limit: usize,
    ) -> io::Result<Vec<u8>> {
        let grant = tokio::time::timeout(
            Duration::from_secs(20),
            self.request(
                "assets.createUrl",
                json!({
                    "resource": {"_tag":kind, "threadId":thread, "path":path}
                }),
            ),
        )
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Remote file request timed out"))??;
        let invalid = || io::Error::other("Invalid remote asset URL");
        let relative = grant["relativeUrl"].as_str().ok_or_else(invalid)?;
        let url = self.origin.join(relative).map_err(|_| invalid())?;
        if !relative.starts_with("/api/assets/")
            || !url.path().starts_with("/api/assets/")
            || url.origin() != self.origin.origin()
        {
            return Err(invalid());
        }
        self.ensure_online()?;
        // A shared host needs its own session cookie to route the grant.
        // Only send it to the validated origin, with redirects disabled.
        let client = Client::new(Options {
            use_env_proxy: true,
            follow_redirects: false,
            timeout: Some(Duration::from_secs(30)),
            ..Options::default()
        })?;
        let unavailable = || io::Error::other("Could not read the file from this environment");
        let mut response = client
            .get(url)
            .header(ice::http::header::COOKIE, self.cookie.as_ref())
            .send()
            .await
            .map_err(|_| unavailable())?;
        if !response.status().is_success() {
            return Err(unavailable());
        }
        let too_large = || {
            io::Error::other(format!(
                "The remote file exceeds {} MiB",
                limit / 1024 / 1024
            ))
        };
        if response
            .content_length()
            .is_some_and(|size| size > limit as u64)
        {
            return Err(too_large());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| unavailable())? {
            if chunk.len() > limit - bytes.len() {
                return Err(too_large());
            }
            bytes.extend_from_slice(&chunk);
        }
        self.ensure_online()?;
        Ok(bytes)
    }
}
