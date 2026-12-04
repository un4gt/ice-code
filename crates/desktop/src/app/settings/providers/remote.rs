mod chat;

use std::{collections::BTreeMap, fmt, io, time::Duration};

use iced::futures::{SinkExt, Stream, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use t3coder_core::http::{Client, Method, Options, header};
use t3coder_core::{
    environment::Preferences,
    orchestration::ProviderModel,
    provider::{ProviderCatalog, ProviderCatalogs, ProviderDriver, ProviderRuntime},
};
use tokio::{net::TcpStream, time::timeout};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{Message, client::IntoClientRequest},
};
use url::Url;

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;

#[derive(Clone)]
pub(in crate::app) struct Remote {
    origin: Url,
    cookie: String,
    project_edits: std::sync::Arc<tokio::sync::Mutex<()>>,
}

impl fmt::Debug for Remote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Remote")
            .field("origin", &self.origin.origin().ascii_serialization())
            .finish()
    }
}

#[derive(Clone, Debug, Default)]
pub(in crate::app) struct Snapshot {
    pub notification_threads: Option<BTreeMap<String, crate::app::notifications::Observation>>,
    pub label: String,
    pub(super) project_provider_mutation: bool,
    pub preferences: Preferences,
    pub providers: ProviderCatalogs,
    pub workspace: t3coder_core::orchestration::Workspace,
    instances: Value,
}

impl Remote {
    pub(in crate::app) async fn pair(link: String) -> io::Result<Self> {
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
        let client = Client::new(Options {
            use_env_proxy: true,
            timeout: Some(Duration::from_secs(12)),
            ..Options::default()
        })?;
        let res = client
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
        Ok(Self {
            origin,
            cookie,
            project_edits: Default::default(),
        })
    }

    async fn socket(&self) -> io::Result<Socket> {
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
        request
            .headers_mut()
            .insert("Cookie", self.cookie.parse().map_err(io::Error::other)?);
        timeout(Duration::from_secs(12), connect_async(request))
            .await
            .map_err(io::Error::other)?
            .map(|(socket, _)| socket)
            .map_err(io::Error::other)
    }

    pub(super) async fn set_project_provider(
        &self,
        project: String,
        id: String,
        enabled: Option<bool>,
    ) -> io::Result<()> {
        // This wire format replaces the entire project record. Read it under the same
        // lock as the write so a second pending switch preserves the first one.
        let _edit = self.project_edits.lock().await;
        let settings = self.request("server.getSettings", json!({})).await?;
        let mut record: t3coder_core::provider::ProjectProviderSettings = serde_json::from_value(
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

    pub(in crate::app) async fn call(&self, method: &str, payload: Value) -> io::Result<()> {
        self.request(method, payload).await.map(|_| ())
    }

    pub(in crate::app) async fn request(&self, method: &str, payload: Value) -> io::Result<Value> {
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
                let message = result["exit"]["cause"][0]["defect"]
                    .as_str()
                    .unwrap_or("Remote server rejected the operation");
                return Err(io::Error::other(message.to_owned()));
            }
            Ok(result["exit"]["value"].clone())
        })
        .await
        .map_err(io::Error::other)?
    }

    pub(super) fn watch(self) -> impl Stream<Item = Result<Snapshot, String>> {
        iced::stream::channel(4, async move |mut output| {
            let result: io::Result<()> = async {
                let mut socket = self.socket().await?;
                request(&mut socket, 1, "subscribeServerConfig", json!({})).await?;
                request(
                    &mut socket,
                    2,
                    "orchestration.subscribeShell",
                    json!({"includeReviewGuideStatuses":true}),
                )
                .await?;
                let mut state = Snapshot::default();
                loop {
                    let received = receive(&mut socket).await?;
                    let values = received["values"]
                        .as_array()
                        .ok_or_else(|| io::Error::other("Remote subscription ended"))?;
                    for event in values {
                        if received["requestId"] == 2 {
                            state.workspace = chat::shell(&event["snapshot"])?;
                            if let Some(statuses) = event.get("reviewGuideStatuses") {
                                state.workspace.pull_request_guides =
                                    serde_json::from_value(statuses.clone())?;
                            }
                            state.notification_threads =
                                event["snapshot"]["threads"].as_array().map(|rows| {
                                    rows.iter()
                                        .filter_map(|row| {
                                            Some((
                                                row["id"].as_str()?.into(),
                                                crate::app::notifications::Observation::shell(row),
                                            ))
                                        })
                                        .collect()
                                });
                        } else if event["type"] == "snapshot" {
                            let config = &event["config"];
                            state.project_provider_mutation = config["environment"]["capabilities"]
                                ["projectProviderMutation"]
                                == true;
                            state.label = config["environment"]["label"]
                                .as_str()
                                .unwrap_or("Remote environment")
                                .to_owned();
                            state.preferences = serde_json::from_value(config["settings"].clone())?;
                            state.instances = config["settings"]["providerInstances"].clone();
                            state.catalogs(&config["providers"])?;
                        } else if event["type"] == "providerStatuses" {
                            state.catalogs(&event["payload"]["providers"])?;
                        }
                    }
                    if !state.label.is_empty() && output.send(Ok(state.clone())).await.is_err() {
                        return Ok(());
                    }
                }
            }
            .await;
            if let Err(error) = result {
                let _ = output.send(Err(error.to_string())).await;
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
                    let descriptors = model["capabilities"]["optionDescriptors"].as_array();
                    let effort = descriptors.and_then(|options| {
                        options.iter().find(|item| item["id"] == "reasoningEffort")
                    });
                    let tier = descriptors
                        .and_then(|items| items.iter().find(|d| d["id"] == "serviceTier"));
                    let fast_service_tier = tier.and_then(|tier| {
                        let choices = tier["options"].as_array()?;
                        let default = tier["currentValue"].as_str().or_else(|| {
                            choices.iter().find(|c| c["isDefault"] == true)?["id"].as_str()
                        });
                        t3coder_core::orchestration::FastServiceTier::from_catalog(
                            choices.iter().filter_map(|c| c["id"].as_str()),
                            default,
                        )
                    });
                    Some(ProviderModel {
                        slug: model["slug"].as_str()?.into(),
                        name: model["name"].as_str()?.into(),
                        is_default: model["isDefault"].as_bool().unwrap_or(false),
                        reasoning_efforts: effort
                            .and_then(|e| e["options"].as_array())
                            .into_iter()
                            .flatten()
                            .filter_map(|e| Some(e["id"].as_str()?.into()))
                            .collect(),
                        default_reasoning_effort: effort
                            .and_then(|e| e["currentValue"].as_str())
                            .map(str::to_owned),
                        supports_fast: fast_service_tier.is_some()
                            || descriptors
                                .into_iter()
                                .flatten()
                                .any(|item| item["id"] == "fastMode" && item["type"] == "boolean"),
                        fast_service_tier,
                    })
                })
                .collect();
            catalogs.insert(
                id.clone(),
                ProviderCatalog {
                    instance_settings: driver
                        .has_launch_settings()
                        .then(|| {
                            t3coder_core::provider::instance::Settings::default()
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
    pub(super) fn patch(&self, change: super::Change) -> io::Result<Value> {
        use super::Change;
        match change {
            Change::InstallClaudeRuntime(id) => Ok(
                json!({"patch": {}, "providerInstanceMutation": {"operation": "installClaudeRuntime", "instanceId": id}}),
            ),
            Change::Preferences(patch) => Ok(json!({"patch":patch})),
            Change::Project(..) => Err(io::Error::other(
                "Project edits require the latest settings",
            )),
            other => {
                let id = match &other {
                    Change::NameCustom(id, ..) | Change::Toggle(id, _) | Change::Custom(id, ..) => {
                        id
                    }
                    Change::Configure(d) => &d.id,
                    _ => unreachable!(),
                };
                let create = matches!(&other,Change::Configure(d) if d.create);
                let mut instance = if let Change::Configure(draft) = &other
                    && draft.create
                {
                    json!({"driver":draft.driver.driver_kind(),"config":{}})
                } else {
                    self.instances[id].clone()
                };
                if !instance.is_object() {
                    return Err(io::Error::other("Unknown remote provider"));
                }
                match &other {
                    Change::Toggle(_, enabled) => {
                        instance["enabled"] = json!(enabled);
                        instance["config"]["enabled"] = json!(enabled);
                    }
                    Change::Configure(d) => {
                        if let Some(settings) = &d.instance_settings {
                            settings.write_instance(&mut instance);
                        }
                        instance["displayName"] = json!(d.display_name);
                        instance["config"]["binaryPath"] = json!(d.command);
                        instance["enabled"] = json!(d.enabled);
                    }
                    Change::NameCustom(_, slug, name) => {
                        let mut models = self
                            .providers
                            .get(id)
                            .ok_or_else(|| io::Error::other("Unknown provider"))?
                            .custom_models
                            .clone();
                        let model = models
                            .iter_mut()
                            .find(|m| m.slug() == slug)
                            .ok_or_else(|| io::Error::other("Custom model was removed"))?;
                        model.set_display_name(name);
                        instance["config"]["customModels"] = json!(models);
                    }
                    Change::Custom(_, slug, add) => {
                        let mut models = self
                            .providers
                            .get(id)
                            .ok_or_else(|| io::Error::other("Unknown provider"))?
                            .custom_models
                            .clone();
                        if *add && !models.iter().any(|entry| entry.slug() == slug) {
                            models.push(t3coder_core::provider::CustomModel::Slug(
                                slug.trim().into(),
                            ));
                        }
                        if !add {
                            models.retain(|entry| entry.slug() != slug);
                        }
                        instance["config"]["customModels"] = json!(models);
                    }
                    _ => unreachable!(),
                }
                let mut mutation =
                    json!({"operation":"upsert","instanceId":id,"instance":instance});
                if create {
                    mutation["create"] = json!(true);
                }
                Ok(json!({"patch":{},"providerInstanceMutation":mutation}))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::settings::providers::Change;
    use std::{env, fs, path::Path, process::Stdio};
    use tokio::io::{AsyncBufReadExt, BufReader};

    #[tokio::test]
    #[ignore = "set ICE_TEST_SERVER_BINARY to a built ice CLI"]
    async fn paired_server_publishes_saved_preferences_and_model_catalogs() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let settings = root.path().join(".config/ice");
        fs::create_dir_all(&settings)?;
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../server/src/provider/claude/fixtures/sidecar.mjs");
        let fixture = serde_json::to_string(&fixture)?;
        fs::write(
            settings.join("config.toml"),
            format!(
                "[providers.codex]\ndriver='codex'\nenabled=false\n[providers.claude]\ndriver='claude'\nsidecar_path={fixture}\nclaude_path={fixture}\n"
            ),
        )?;
        let binary = env::var_os("ICE_TEST_SERVER_BINARY")
            .ok_or_else(|| io::Error::other("Set ICE_TEST_SERVER_BINARY"))?;
        let mut child = tokio::process::Command::new(binary)
            .args([
                "--port",
                "0",
                "--no-browser",
                "--dev-url",
                "http://localhost:5737",
                "--base-dir",
            ])
            .arg(root.path().join("data"))
            .arg(root.path())
            .current_dir(root.path())
            .env("USERPROFILE", root.path())
            .env("HOME", root.path())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let outcome = timeout(Duration::from_secs(60), async {
            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| io::Error::other("Missing server output"))?;
            let mut lines = BufReader::new(stdout).lines();
            let mut origin = None;
            let url = loop {
                let line = lines
                    .next_line()
                    .await?
                    .ok_or_else(|| io::Error::other("Server stopped during startup"))?;
                if let Some(address) = line.strip_prefix("ice code listening on ") {
                    origin = Some(address.to_owned());
                }
                if let Some((_, token)) = line
                    .strip_prefix("pairingUrl: ")
                    .and_then(|line| line.split_once("#token="))
                {
                    break format!(
                        "{}/pair#token={token}",
                        origin
                            .as_deref()
                            .ok_or_else(|| io::Error::other("Missing server address"))?
                    );
                }
            };
            let remote = Remote::pair(url).await?;
            let opened = remote.open_project(".").await?;
            assert_eq!(opened.root.canonicalize()?, root.path().canonicalize()?);
            let mut events = Box::pin(remote.clone().watch());
            let first = events
                .next()
                .await
                .ok_or_else(|| io::Error::other("Missing snapshot"))?
                .map_err(io::Error::other)?;
            let patch =
                first.patch(Change::Custom("claude".into(), "remote-model".into(), true))?;
            remote.call("server.updateSettings", patch).await?;
            let project_id = loop {
                let snapshot = events
                    .next()
                    .await
                    .ok_or_else(|| io::Error::other("Lost subscription"))?
                    .map_err(io::Error::other)?;
                if let Some(claude) = snapshot.providers.get("claude")
                    && claude
                        .custom_models
                        .iter()
                        .any(|item| item.slug() == "remote-model")
                    && claude.models.iter().any(|item| item.slug == "remote-model")
                {
                    assert_eq!(claude.runtime.version.as_deref(), Some("2.1.321"));
                    if let Some(project) = snapshot.workspace.projects.keys().next() {
                        break project.clone();
                    }
                }
            };
            let model = t3coder_core::orchestration::ModelSelection {
                instance_id: "claude".into(),
                model: "remote-model".into(),
            };
            let target = ice_code_server::local::MessageTarget {
                project_id: project_id.clone(),
                thread_id: None,
                draft_id: Some(uuid::Uuid::new_v4().to_string()),
            };
            let options = t3coder_core::orchestration::TurnOptions {
                permissions: Some(t3coder_core::orchestration::PermissionMode::Supervised),
                ..Default::default()
            };
            let selection =
                t3coder_core::provider::catalog_model_config(&first.providers, &model, &options);
            use ice_code_server::local::OutgoingMessage;
            let first_message = OutgoingMessage::new("remote first turn".into(), options.clone());
            let mut expected_id = first_message.id.to_string();
            let thread_id = remote
                .send(
                    target,
                    selection.clone(),
                    first_message,
                    t3coder_core::provider::DispatchMode::StartImmediately,
                    false,
                    &[],
                )
                .await?;
            let mut thread_events = Box::pin(remote.clone().thread(thread_id.clone()));
            for (count, expected) in [
                (1, "remote first turn"),
                (2, "remote first turn / remote follow-up"),
            ] {
                loop {
                    let snapshot = thread_events
                        .next()
                        .await
                        .ok_or_else(|| io::Error::other("Remote conversation closed"))?
                        .map_err(io::Error::other)?;
                    if snapshot.runs.len() == count
                        && let Some(run) = snapshot.runs.last()
                        && !run.status.is_active()
                    {
                        assert_eq!(run.options.permissions, options.permissions);
                        assert_eq!(run.message_id, expected_id);
                        assert_eq!(run.model, model);
                        assert!(
                            run.replies.iter().any(|reply| reply.text == expected),
                            "{:?}",
                            run.error
                        );
                        break;
                    }
                }
                if count == 1 {
                    let message = OutgoingMessage::new("remote follow-up".into(), options.clone());
                    expected_id = message.id.to_string();
                    let target = ice_code_server::local::MessageTarget {
                        project_id: project_id.clone(),
                        thread_id: Some(thread_id.clone()),
                        draft_id: None,
                    };
                    remote
                        .send(
                            target,
                            selection.clone(),
                            message,
                            t3coder_core::provider::DispatchMode::StartImmediately,
                            false,
                            &[],
                        )
                        .await?;
                }
            }
            Ok::<_, io::Error>(())
        })
        .await;
        child.kill().await?;
        outcome.map_err(io::Error::other)?
    }
}
