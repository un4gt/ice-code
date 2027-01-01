use std::{io, time::Duration};

use serde_json::json;

use super::Remote;

impl Remote {
    pub(super) async fn save_large_file(&self, body: Vec<u8>) -> io::Result<serde_json::Value> {
        use ice::http::{Method, header};

        self.ensure_online()?;
        let url = self
            .origin
            .join("/api/orchestration/workspace/save")
            .map_err(io::Error::other)?;
        let response = self
            .http(Duration::from_secs(60))?
            .request(Method::POST, url)
            .header(header::COOKIE, self.cookie.as_ref())
            .header("x-t3-orchestration-protocol", "2")
            .header(header::CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await?;
        let status = response.status();
        if matches!(status.as_u16(), 404 | 405) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Update the remote ICE Code server to save large files. Your changes are still open.",
            ));
        }
        let bytes = self.download_bytes(response, 8192).await?;
        if !status.is_success() {
            let message = serde_json::from_slice::<serde_json::Value>(&bytes)
                .ok()
                .and_then(|body| body["error"].as_str().map(str::to_owned))
                .unwrap_or_else(|| format!("File save failed (HTTP {status})"));
            return Err(io::Error::other(message));
        }
        Ok(serde_json::from_slice(&bytes)?)
    }

    pub async fn current_branch(&self, checkout: &std::path::Path) -> io::Result<Option<String>> {
        // The refs API orders the current local branch first. A detached
        // checkout can still return a row, so always check its current flag.
        let refs = self
            .request(
                "vcs.listRefs",
                json!({
                    "cwd": checkout, "refKind": "local", "limit": 1
                }),
            )
            .await?;
        let first = &refs["refs"][0];
        Ok(first["name"]
            .as_str()
            .filter(|_| first["current"] == true)
            .map(str::to_owned))
    }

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
        self.asset(json!({"_tag":kind, "threadId":thread, "path":path}), limit)
            .await
    }

    pub async fn attachment_bytes(&self, id: uuid::Uuid) -> io::Result<Vec<u8>> {
        self.asset(
            json!({"_tag":"attachment","attachmentId":id,"disposition":"attachment"}),
            ice::client::MAX_ATTACHMENT_BYTES as usize,
        )
        .await
    }

    async fn asset(&self, resource: serde_json::Value, limit: usize) -> io::Result<Vec<u8>> {
        let grant = tokio::time::timeout(
            Duration::from_secs(20),
            self.request("assets.createUrl", json!({"resource":resource})),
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
        let client = self.http(Duration::from_secs(30))?;
        let unavailable = || io::Error::other("Could not read the file from this environment");
        let response = client
            .get(url)
            .header(ice::http::header::COOKIE, self.cookie.as_ref())
            .send()
            .await
            .map_err(|_| unavailable())?;
        if !response.status().is_success() {
            return Err(unavailable());
        }
        self.download_bytes(response, limit).await
    }

    pub async fn export_thread_markdown(&self, thread_id: &str) -> io::Result<String> {
        self.ensure_online()?;
        let mut url = self.origin.as_ref().clone();
        url.path_segments_mut()
            .map_err(|_| io::Error::other("Invalid server URL"))?
            .clear()
            .extend(["api", "orchestration", "threads", thread_id, "export.md"]);
        let response = self
            .http(Duration::from_secs(60))?
            .get(url)
            .header(ice::http::header::COOKIE, self.cookie.as_ref())
            .header("x-t3-orchestration-protocol", "2")
            .send()
            .await?;
        let content_type = response
            .headers()
            .get(ice::http::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next());
        match response.status().as_u16() {
            200 if content_type == Some("text/markdown") => {}
            401 | 403 => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Reading this conversation requires orchestration:read.",
                ));
            }
            404 => {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "Conversation not found in this environment.",
                ));
            }
            409 => {
                return Err(io::Error::other(
                    "This conversation has no saved messages from finished turns to export.",
                ));
            }
            422 => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "This provider does not support Markdown export.",
                ));
            }
            _ => {
                return Err(io::Error::other(format!(
                    "The environment did not return a Markdown transcript (HTTP {}).",
                    response.status()
                )));
            }
        }
        let bytes = self.download_bytes(response, 64 * 1024 * 1024).await?;
        String::from_utf8(bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
    }

    pub(super) async fn download_bytes(
        &self,
        mut response: ice::http::Response,
        limit: usize,
    ) -> io::Result<Vec<u8>> {
        let unavailable = || io::Error::other("Could not read the file from this environment");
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
