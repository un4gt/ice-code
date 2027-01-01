mod chat;
mod delta;
mod files;
mod saved;
mod sessions;
mod ssh;
pub use saved::SavedConnections;
pub mod terminal;
pub mod usage;

use std::{collections::BTreeMap, fmt, io, time::Duration};

use ice::http::{Client, Method, Options, header};
use ice::{
    environment::Preferences,
    orchestration::ProviderModel,
    provider::{ProviderCatalog, ProviderCatalogs, ProviderDriver, ProviderRuntime},
};
use iced::futures::{SinkExt, Stream, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};
use url::Url;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[derive(Clone)]
pub struct Remote {
    origin: std::sync::Arc<Url>,
    ssh: Option<ssh::Route>,
    cookie: std::sync::Arc<str>,
    expires_at: Option<i64>,
    permissions: std::sync::Arc<[String]>,
    display_label: Option<String>,
    offline: std::sync::Arc<std::sync::atomic::AtomicBool>,
    project_edits: std::sync::Arc<tokio::sync::Mutex<()>>,
    browser_previews: ice_desktop_platform::file_actions::BrowserPreviews,
}

impl fmt::Debug for Remote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Remote")
            .field("origin", &self.origin.origin().ascii_serialization())
            .finish()
    }
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub environment_id: Option<uuid::Uuid>,
    pub notification_threads:
        Option<BTreeMap<String, ice_desktop_platform::notifications::Observation>>,
    pub label: String,
    pub project_provider_mutation: bool,
    pub thread_fork: bool,
    pub edit_from_here: bool,
    pub conversation_rollback: bool,
    pub thread_export: bool,
    pub native_session_handoff: bool,
    pub agent_sessions: bool,
    pub agent_session_migration_preflight: bool,
    pub worktree_launch: bool,
    pub preferences: Preferences,
    pub providers: ProviderCatalogs,
    pub workspace: ice::orchestration::Workspace,
    pub instances: Value,
}

/// Actions available to this connection, after applying the link's scopes to
/// the server's advertised features. An offline workspace has no access.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WorkspaceAccess {
    pub fork: bool,
    pub edit_from_here: bool,
    pub rollback: bool,
    pub worktree: bool,
    pub exports: ice::provider::SessionExports,
    pub agent_sessions: bool,
    pub import_session: bool,
    pub migrate_session: bool,
    pub native_handoff: bool,
}

impl Remote {
    pub fn allows(&self, scope: &str) -> bool {
        self.permissions
            .iter()
            .any(|permission| permission == scope)
    }

    pub fn workspace_access(&self, snapshot: &Snapshot) -> WorkspaceAccess {
        let read = self.allows("orchestration:read");
        let operate = self.allows("orchestration:operate");
        let fork = operate && snapshot.thread_fork;
        let export = read && snapshot.thread_export;
        let agent_sessions = read && operate && snapshot.agent_sessions;
        let import_session =
            agent_sessions && self.allows("providers:manage") && self.allows("filesystem:read");

        WorkspaceAccess {
            fork,
            edit_from_here: fork && snapshot.edit_from_here,
            rollback: operate && snapshot.conversation_rollback,
            worktree: operate && snapshot.worktree_launch && self.allows("source-control:write"),
            exports: ice::provider::SessionExports {
                markdown: export,
                codex_copy: export && operate,
            },
            agent_sessions,
            import_session,
            // Both endpoints need migration preflight. Older servers can still import.
            migrate_session: agent_sessions && snapshot.agent_session_migration_preflight,
            native_handoff: import_session && snapshot.native_session_handoff,
        }
    }

    pub fn host(&self) -> String {
        if let Some(route) = &self.ssh {
            return format!("SSH · {}", route.target);
        }
        self.origin.authority().to_owned()
    }

    /// All handles issued to this workbench share its connection lifetime.
    /// Keep the subscription handle independent so it can reconnect.
    pub fn workspace_handle(&self) -> Self {
        Self {
            offline: Default::default(),
            browser_previews: Default::default(),
            ..self.clone()
        }
    }

    pub fn offline(&self) {
        self.offline
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }

    fn ensure_online(&self) -> io::Result<()> {
        if self.offline.load(std::sync::atomic::Ordering::Relaxed)
            || self.ssh.as_ref().is_some_and(|route| !route.alive())
        {
            return Err(io::Error::new(
                io::ErrorKind::NotConnected,
                "Remote environment is offline",
            ));
        }
        Ok(())
    }

    pub fn same_session(&self, other: &Self) -> bool {
        self.origin == other.origin
            && self.cookie == other.cookie
            && self.ssh_target() == other.ssh_target()
    }

    pub async fn pair(link: String) -> io::Result<Self> {
        let mut origin =
            Url::parse(link.trim()).map_err(|_| io::Error::other("Invalid pairing URL"))?;
        if !matches!(origin.scheme(), "https" | "http")
            || origin.host().is_none()
            || !origin.username().is_empty()
            || origin.password().is_some()
        {
            return Err(io::Error::other(
                "Use the HTTP or HTTPS pairing URL from ice-server",
            ));
        }
        let token = origin
            .fragment()
            .and_then(|fragment| fragment.strip_prefix("token="))
            .filter(|value| !value.is_empty())
            .ok_or_else(|| io::Error::other("The pairing URL needs a token"))?
            .to_owned();
        origin.set_fragment(None);
        origin.set_query(None);
        origin.set_path("/");
        Self::exchange(origin, &token, None).await
    }

    async fn exchange(origin: Url, token: &str, ssh: Option<ssh::Route>) -> io::Result<Self> {
        let client = ssh::http(ssh.as_ref(), Duration::from_secs(12))?;
        let mut res = client
            .request(
                Method::POST,
                origin
                    .join("api/auth/browser-session")
                    .map_err(io::Error::other)?,
            )
            .json(&json!({"credential":token}))
            .send()
            .await?
            .error_for_status()?;
        let cookie = res
            .headers()
            .get(header::SET_COOKIE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .filter(|value| value.contains('='))
            .ok_or_else(|| io::Error::other("Remote server did not issue a session cookie"))?
            .to_owned();
        let mut body = Vec::new();
        while let Some(chunk) = res.chunk().await? {
            if body.len() + chunk.len() > 64 * 1024 {
                return Err(io::Error::other("Invalid session response"));
            }
            body.extend_from_slice(&chunk);
        }
        let session: Value = serde_json::from_slice(&body)?;
        let expires_at = session["expiresAt"]
            .as_str()
            .and_then(|expiry| {
                time::OffsetDateTime::parse(expiry, &time::format_description::well_known::Rfc3339)
                    .ok()
            })
            .map(|expiry| expiry.unix_timestamp());
        let permissions: Vec<String> = serde_json::from_value(
            session
                .get("permissions")
                .unwrap_or(&session["scopes"])
                .clone(),
        )?;
        let mut remote = Self::session(origin, cookie, expires_at, permissions);
        remote.ssh = ssh;
        Ok(remote)
    }

    fn session(
        origin: Url,
        cookie: String,
        expires_at: Option<i64>,
        permissions: Vec<String>,
    ) -> Self {
        Self {
            origin: origin.into(),
            ssh: None,
            cookie: cookie.into(),
            expires_at,
            permissions: permissions.into(),
            display_label: None,
            offline: Default::default(),
            project_edits: Default::default(),
            browser_previews: Default::default(),
        }
    }

    /// Exchange a single-use credential for a separate session with only the
    /// permissions granted by the sharing host. Never forward our own cookie.
    pub async fn delegated_session(&self, scopes: Vec<String>) -> io::Result<(Url, String)> {
        let (origin, cookie, _) = self.delegated_session_with_expiry(scopes).await?;
        Ok((origin, cookie))
    }

    pub async fn delegated_session_with_expiry(
        &self,
        scopes: Vec<String>,
    ) -> io::Result<(Url, String, Option<i64>)> {
        self.ensure_online()?;
        let client = match self.forwarded_port() {
            Some(port) => Client::loopback(Duration::from_secs(12), port)?,
            None => Client::new(Options {
                timeout: Some(Duration::from_secs(12)),
                ..Options::default()
            })?,
        };
        let url = self
            .origin
            .join("api/auth/pairing-token")
            .map_err(io::Error::other)?;
        let mut response = client
            .request(Method::POST, url)
            .header(header::COOKIE, self.cookie.as_ref())
            .json(&json!({"label":"ICE Code Web","scopes":scopes}))
            .send()
            .await?
            .error_for_status()?;
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if body.len() + chunk.len() > 8192 {
                return Err(io::Error::other("Invalid browser pairing response"));
            }
            body.extend_from_slice(&chunk);
        }
        #[derive(Deserialize)]
        struct Credential {
            credential: uuid::Uuid,
        }
        let link: Credential = serde_json::from_slice(&body)
            .map_err(|_| io::Error::other("The server did not issue a browser pairing link"))?;
        self.ensure_online()?;
        let guest = Self::exchange(
            self.origin.as_ref().clone(),
            &link.credential.to_string(),
            self.ssh.clone(),
        )
        .await?;
        Ok((
            guest.origin.as_ref().clone(),
            guest.cookie.to_string(),
            guest.expires_at,
        ))
    }

    /// Use a connection-specific name without changing the server's identity.
    pub fn with_display_label(mut self, label: String) -> Self {
        self.display_label = Some(label);
        self
    }

    pub async fn visualization(
        &self,
        thread: &str,
        reply: uuid::Uuid,
        path: &str,
    ) -> io::Result<String> {
        self.ensure_online()?;
        let mut url = self.origin.as_ref().clone();
        url.path_segments_mut()
            .map_err(|_| io::Error::other("Invalid server URL"))?
            .clear()
            .extend([
                "api",
                "orchestration",
                "threads",
                thread,
                "visualizations",
                &reply.to_string(),
            ]);
        url.query_pairs_mut().append_pair("path", path);
        let client = self.http(Duration::from_secs(15))?;
        let mut response = client
            .get(url)
            .header(header::COOKIE, self.cookie.as_ref())
            .send()
            .await?
            .error_for_status()?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if bytes.len() + chunk.len() > 52 * 1024 * 1024 {
                return Err(io::Error::other("HTML response too large"));
            }
            bytes.extend_from_slice(&chunk);
        }
        let source: String = serde_json::from_slice(&bytes)?;
        if source.len() > 25 * 1024 * 1024 + 2048 {
            return Err(io::Error::other("HTML document too large"));
        }
        Ok(source)
    }

    async fn socket(&self) -> io::Result<Socket> {
        self.ensure_online()?;
        let mut url = self.origin.join("ws").map_err(io::Error::other)?;
        url.set_scheme(if self.origin.scheme() == "https" {
            "wss"
        } else {
            "ws"
        })
        .map_err(|_| io::Error::other("Invalid WebSocket URL"))?;
        let mut request = url
            .as_str()
            .into_client_request()
            .map_err(io::Error::other)?;
        if let Some(port) = self.forwarded_port() {
            request.headers_mut().insert(
                "host",
                format!("127.0.0.1:{port}")
                    .parse()
                    .map_err(io::Error::other)?,
            );
        }
        request
            .headers_mut()
            .insert("Cookie", self.cookie.parse().map_err(io::Error::other)?);
        timeout(Duration::from_secs(12), connect_async(request))
            .await
            .map_err(io::Error::other)?
            .map(|(socket, _)| socket)
            .map_err(|error| match &error {
                tokio_tungstenite::tungstenite::Error::Http(response)
                    if matches!(response.status().as_u16(), 401 | 403) =>
                {
                    io::Error::new(io::ErrorKind::PermissionDenied, error)
                }
                _ => io::Error::other(error),
            })
    }

    pub async fn set_project_provider(
        &self,
        project: String,
        id: String,
        enabled: Option<bool>,
    ) -> io::Result<()> {
        // This wire format replaces the entire project record. Read it under the same
        // lock as the write so a second pending switch preserves the first one.
        let _edit = self.project_edits.lock().await;
        let settings = self.request("server.getSettings", json!({})).await?;
        let mut record: ice::provider::ProjectProviderSettings = serde_json::from_value(
            settings["projectSettingsOverrides"]
                .get(&project)
                .cloned()
                .unwrap_or_else(|| json!({})),
        )?;
        record.set_enabled(&id, enabled);
        let entry = (!record.is_empty()).then_some(record);
        self.call(
            "server.updateSettings",
            json!({"patch":{"projectSettingsOverrides":{project:entry}}}),
        )
        .await
    }

    pub async fn call(&self, method: &str, payload: Value) -> io::Result<()> {
        self.request(method, payload).await.map(|_| ())
    }

    pub async fn request(&self, method: &str, payload: Value) -> io::Result<Value> {
        if method == "workspace.saveFile" {
            let bytes = serde_json::to_vec(&payload)?;
            // Reserve space for the fixed RPC envelope, including the method and request ID.
            if bytes.len() + 128 > ice::client::MAX_RPC_MESSAGE_BYTES {
                return self.save_large_file(bytes).await;
            }
        }
        let mut socket = self.socket().await?;
        let limit = if method == "server.antigravityAction" {
            900
        } else {
            150
        };
        timeout(Duration::from_secs(limit), async {
            request(&mut socket, 1, method, payload).await?;
            let result = receive(&mut socket).await?;
            if result["exit"]["_tag"] != "Success" {
                let cause = &result["exit"]["cause"][0];
                let message = cause["error"]["message"]
                    .as_str()
                    .or_else(|| cause["defect"].as_str())
                    .unwrap_or("Remote server rejected the operation");
                let kind = if !method.starts_with("agentSessions.") {
                    io::ErrorKind::Other
                } else if cause["error"]["retryable"] == true || cause["retryable"] == true {
                    io::ErrorKind::WouldBlock
                } else if message.starts_with("Permission required:") {
                    io::ErrorKind::PermissionDenied
                } else {
                    // A valid failure response is a server rejection. Lost
                    // responses and transport errors must remain retryable.
                    io::ErrorKind::InvalidInput
                };
                return Err(io::Error::new(kind, message.to_owned()));
            }
            Ok(result["exit"]["value"].clone())
        })
        .await
        .map_err(io::Error::other)?
    }

    pub fn watch(self) -> impl Stream<Item = Result<Snapshot, String>> {
        self.watch_environment(None)
            .map(|result| result.map_err(|error| error.to_string()))
    }

    pub fn watch_environment(
        self,
        expected: Option<uuid::Uuid>,
    ) -> impl Stream<Item = io::Result<Snapshot>> {
        iced::stream::channel(4, async move |mut output| {
            let result: io::Result<()> = async {
                if let Some(id) = expected {
                    self.verify_environment(id).await?;
                }
                let mut socket = self.socket().await?;
                request(&mut socket, 1, "subscribeServerConfig", json!({})).await?;
                request(
                    &mut socket,
                    2,
                    "orchestration.subscribeShell",
                    json!({"includeReviewGuideStatuses":true,"acceptDeltaV1":true,"requestCompletionMarker":true}),
                )
                .await?;
                let mut state = Snapshot::default();
                let mut shell = delta::Model::default();
                let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
                loop {
                    let awaiting_restore = expected.is_some()
                        && (state.label.is_empty() || state.notification_threads.is_none());
                    let received = if awaiting_restore {
                        tokio::time::timeout_at(deadline, receive(&mut socket))
                            .await
                            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Remote snapshot timed out"))??
                    } else {
                        receive(&mut socket).await?
                    };
                    let values = received["values"]
                        .as_array()
                        .ok_or_else(|| io::Error::other("Remote subscription ended"))?;
                    for event in values {
                        if received["requestId"] == 2 {
                            if !shell.apply(event, None)? { continue; }
                            let mut workspace = chat::shell(&shell.data)?;
                            workspace.sequence = shell.data["snapshotSequence"].as_u64().unwrap_or(0);
                            workspace.pull_request_guides = match event.get("reviewGuideStatuses") {
                                Some(statuses) => serde_json::from_value(statuses.clone())?,
                                None => std::mem::take(&mut state.workspace.pull_request_guides),
                            };
                            state.workspace = workspace;
                            state.notification_threads =
                                shell.data["threads"].as_array().map(|rows| {
                                    rows.iter()
                                        .filter_map(|row| {
                                            Some((
                                                row["id"].as_str()?.into(),
                                                ice_desktop_platform::notifications::Observation::shell(row),
                                            ))
                                        })
                                        .collect()
                                });
                        } else if event["type"] == "snapshot" {
                            let config = &event["config"];
                            state.environment_id = config["environment"]["environmentId"]
                                .as_str()
                                .and_then(|id| uuid::Uuid::parse_str(id).ok());
                            let capabilities = &config["environment"]["capabilities"];
                            state.project_provider_mutation = capabilities["projectProviderMutation"] == true;
                            state.thread_fork = capabilities["threadFork"] == true;
                            state.edit_from_here = capabilities["editFromHere"] == true;
                            state.conversation_rollback = capabilities["conversationRollback"] == true;
                            state.thread_export = capabilities["threadExport"] == true;
                            state.native_session_handoff = capabilities["nativeSessionHandoff"] == true;
                            state.agent_sessions = capabilities["agentSessions"] == true;
                            state.agent_session_migration_preflight = capabilities["agentSessionMigrationPreflight"] == true;
                            state.worktree_launch = capabilities["worktreeLaunch"] == true;
                            state.label = self.display_label.as_deref()
                                .or_else(|| config["environment"]["label"].as_str())
                                .unwrap_or("Remote environment")
                                .to_owned();
                            state.preferences = serde_json::from_value(config["settings"].clone())?;
                            state.instances = config["settings"]["providerInstances"].clone();
                            state.catalogs(&config["providers"])?;
                        } else if event["type"] == "providerStatuses" {
                            state.catalogs(&event["payload"]["providers"])?;
                        }
                    }
                    if !state.label.is_empty() && state.notification_threads.is_some() && output.send(Ok(state.clone())).await.is_err() {
                        return Ok(());
                    }
                }
            }
            .await;
            if let Err(error) = result {
                let _ = output.send(Err(error)).await;
            }
        })
    }
}

async fn request(socket: &mut Socket, id: u32, method: &str, payload: Value) -> io::Result<()> {
    socket
        .send(Message::text(
            json!({"_tag":"Request","id":id,"tag":method,"payload":payload}).to_string(),
        ))
        .await
        .map_err(io::Error::other)
}

async fn receive(socket: &mut Socket) -> io::Result<Value> {
    while let Some(frame) = socket.next().await {
        match frame.map_err(io::Error::other)? {
            Message::Text(text) => return Ok(serde_json::from_str(&text)?),
            Message::Close(_) => break,
            Message::Ping(_) => socket.flush().await.map_err(io::Error::other)?,
            _ => {}
        }
    }
    Err(io::Error::new(
        io::ErrorKind::UnexpectedEof,
        "Remote connection closed",
    ))
}

impl Snapshot {
    fn catalogs(&mut self, providers: &Value) -> io::Result<()> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Status {
            instance_id: String,
            display_name: Option<String>,
            enabled: bool,
            installed: bool,
            version: Option<String>,
            resolved_path: Option<std::path::PathBuf>,
            discovery_source: Option<String>,
            availability: String,
            checked_at: String,
            message: Option<String>,
            models: Vec<Value>,
        }
        let mut catalogs = BTreeMap::new();
        for raw in providers
            .as_array()
            .ok_or_else(|| io::Error::other("Missing provider catalog"))?
        {
            let Ok(driver) = serde_json::from_value::<ProviderDriver>(raw["driver"].clone()) else {
                continue;
            };
            let status: Status = serde_json::from_value(raw.clone())?;
            let environment_enabled = self.instances[&status.instance_id]["enabled"]
                .as_bool()
                .unwrap_or(status.enabled);
            let id = status.instance_id;
            let config = &self.instances[&id]["config"];
            let project_enabled = self
                .preferences
                .project_settings_overrides
                .iter()
                .filter_map(|(project, prefs)| {
                    Some((project.clone(), prefs.provider_instances.get(&id)?.enabled?))
                })
                .collect();
            let models = status
                .models
                .iter()
                .filter_map(|model| {
                    let mut entry = ProviderModel {
                        slug: model["slug"].as_str()?.into(),
                        name: model["name"].as_str()?.into(),
                        is_default: model["isDefault"].as_bool().unwrap_or(false),
                        reasoning_efforts: Vec::new(),
                        default_reasoning_effort: None,
                        supports_fast: false,
                        fast_service_tier: None,
                    };
                    ice::provider::apply_option_descriptors(&model["capabilities"], &mut entry);
                    Some(entry)
                })
                .collect();
            catalogs.insert(
                id.clone(),
                ProviderCatalog {
                    instance_settings: driver
                        .has_launch_settings()
                        .then(|| {
                            ice::provider::instance::Settings::default()
                                .read_instance(&self.instances[&id])
                        })
                        .transpose()?,
                    instance_id: id,
                    display_name: status.display_name.unwrap_or_else(|| driver.label().into()),
                    driver,
                    enabled: environment_enabled,
                    project_enabled,
                    command: config["binaryPath"].as_str().map(str::to_owned),
                    runtime: ProviderRuntime {
                        inventory: serde_json::from_value(raw.clone()).unwrap_or_default(),
                        usage_limits: serde_json::from_value(raw["usageLimits"].clone()).ok(),
                        install_bytes: raw["installBytes"].as_u64(),
                        managed_runtime: raw["managedRuntime"].as_bool().unwrap_or_default(),
                        runtime_missing: raw["runtimeMissing"].as_bool().unwrap_or_default(),
                        usage_status: raw["usageStatus"].as_str().map(str::to_owned),
                        version: status.version,
                        resolved_path: status.resolved_path,
                        discovery_source: status.discovery_source,
                        claude_model_routes: Default::default(),
                        auth_label: raw["auth"]["label"].as_str().map(str::to_owned),
                        environment_auth: raw["auth"]["fromEnvironment"]
                            .as_bool()
                            .unwrap_or_default(),
                        auth: serde_json::from_value(raw["auth"]["status"].clone())
                            .unwrap_or_default(),
                    },
                    custom_models: config
                        .get("customModels")
                        .map(|value| serde_json::from_value(value.clone()))
                        .transpose()?
                        .unwrap_or_default(),
                    models,
                    installed: status.installed,
                    available: status.availability == "available",
                    checked_at: status.checked_at,
                    error: status.message,
                },
            );
        }
        self.providers = catalogs;
        Ok(())
    }
}
