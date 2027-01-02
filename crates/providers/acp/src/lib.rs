//! Stable Agent Client Protocol v1 over a configured local subprocess.

use std::{
    collections::{BTreeMap, VecDeque},
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use futures_util::future::BoxFuture;
use ice::orchestration::{
    ContextUsage, InteractionMode, ModelSpeed, PermissionMode, ProviderModel,
};
use ice::provider::failure::{FailureCode, FailureStage, ProviderFailure};
use ice_provider::{
    FileInput, Provider, ProviderEvent, RequestId, ThreadRequest, Turn, TurnRequest, TurnStatus,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::{Instant, timeout, timeout_at};
use uuid::Uuid;

mod connection;
mod extension;
mod freehand;
pub mod history;
mod question;
mod session;
mod updates;
pub mod usage;

pub use connection::RpcError;
pub use extension::{Extension, Profile, TurnOutcome};

use connection::{Connection, Message, invalid};
use session::{AuthMethod, Capabilities, Initialize, Options, Session, SetupResponse};
use updates::Updates;

#[cfg(test)]
mod tests;

const PROTOCOL_VERSION: u16 = 1;
pub const AUTH_REQUIRED: i64 = -32000;
const INIT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const AUTH_TIMEOUT: Duration = Duration::from_secs(60);
const CANCEL_TIMEOUT: Duration = Duration::from_secs(4);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_PERMISSIONS: usize = connection::QUEUE_SIZE / 2;

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    #[serde(skip)]
    pub extension: Option<Arc<dyn Extension>>,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// Required exported names. Only missing values are read from the user's shell.
    #[serde(alias = "shellEnv")]
    pub shell_env: Vec<String>,
    #[serde(alias = "authMethodId")]
    pub auth_method_id: Option<String>,
    #[serde(alias = "defaultModel")]
    pub default_model: Option<String>,
}

/// Owns the agent process and one session. Keep it with the local thread to
/// continue conversations with agents that have no cross-connection recovery.
pub struct Acp {
    context: ice_provider::ContextState,
    opening_usage: BTreeMap<String, ContextUsage>,
    idle_usage_changed: bool,
    servers: Vec<Value>,
    connection: Connection,
    cwd: PathBuf,
    agent_name: Option<String>,
    capabilities: Capabilities,
    session_meta: Option<Value>,
    prompt_instructions: Option<String>,
    instructions_sent: Option<(InteractionMode, Option<PermissionMode>)>,
    auth_methods: Vec<AuthMethod>,
    auth_method_id: Option<String>,
    auth_attempted: bool,
    mcp_started: Option<std::time::SystemTime>,
    default_model: Option<String>,
    session: Option<Session>,
    active: Option<ActiveTurn>,
    idle_updates: Option<(Turn, Updates)>,
    wake_frame: Option<Message>,
    completed_tools: VecDeque<String>,
    background: std::collections::HashMap<String, (Turn, updates::Tool)>,
    events: VecDeque<ProviderEvent>,
    extension: Option<Arc<dyn Extension>>,
    profile: Profile,
    control_in_flight: bool,
    inventory: Option<ice::provider::inventory::Inventory>,
    pending_inventory_session: Option<String>,
}

struct ActiveTurn {
    request_id: Option<RequestId>,
    turn: Turn,
    plan_calls: std::collections::HashSet<String>,
    mode: PermissionMode,
    baseline: Option<Box<dyn TurnOutcome>>,
    updates: Updates,
    permissions: Vec<Permission>,
    cancel_deadline: Option<Instant>,
    settled_activity: Option<Instant>,
    reply_ended: bool,
}

impl ActiveTurn {
    fn awaiting_work(&self) -> bool {
        !self.permissions.is_empty()
            || self
                .updates
                .tools
                .values()
                .any(|tool| tool.pending_command() || tool.pending_schedule())
    }

    fn settle_deadline(&self) -> Option<Instant> {
        let last = self.settled_activity?;
        if !self.permissions.is_empty()
            || self
                .updates
                .tools
                .values()
                .any(updates::Tool::pending_schedule)
        {
            return None;
        }
        let silence = if self
            .updates
            .tools
            .values()
            .any(updates::Tool::pending_command)
        {
            Duration::from_secs(30 * 60)
        } else if self.reply_ended {
            Duration::from_secs(2)
        } else {
            Duration::from_secs(120)
        };
        Some(last + silence)
    }
}

struct Permission {
    id: RequestId,
    remote_id: RequestId,
    allow: Option<String>,
    reject: Option<String>,
    question: Option<question::Question>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PermissionOption {
    option_id: String,
    name: Option<String>,
    kind: String,
}

impl Acp {
    pub fn set_orchestration_instructions(&mut self, instructions: String) {
        if !self.capabilities.mcp_capabilities.http
            || !self
                .servers
                .iter()
                .any(|s| s["name"] == "ice-code" && s["type"] == "http")
        {
            return;
        }
        if let (Some(extension), Some(meta)) = (&self.extension, &mut self.session_meta)
            && extension.append_instructions(meta, &instructions)
        {
            return;
        }
        self.prompt_instructions = Some(history::guidance_block(&instructions));
    }

    pub fn set_servers(&mut self, servers: &BTreeMap<String, Value>) {
        let variables = |v: &Value| {
            v.as_object()
                .into_iter()
                .flatten()
                .map(|(name, value)| json!({"name":name,"value":value}))
                .collect::<Vec<_>>()
        };
        self.servers = servers
            .iter()
            .map(|(name, s)| {
                if s["url"].is_string() {
                    json!({"name":name,"type":"http","url":s["url"],"headers":variables(&s["headers"])})
                } else {
                    json!({"name":name,"command":s["command"],"args":s["args"],"env":variables(&s["env"])})
                }
            })
            .collect();
    }

    pub async fn connect(
        config: &Config,
        cwd: &Path,
        _userdata: &Path,
        _instance_id: &str,
    ) -> io::Result<Self> {
        let cwd = std::path::absolute(cwd)?;
        cwd_text(&cwd)?;
        let profile = config
            .extension
            .as_ref()
            .map_or_else(Profile::default, |ext| ext.profile());
        let mcp_started = config
            .extension
            .as_ref()
            .map(|_| std::time::SystemTime::now());
        let connection = Connection::spawn(config, &profile, &cwd).await?;
        let mut acp = Self {
            context: Default::default(),
            opening_usage: BTreeMap::new(),
            idle_usage_changed: false,
            connection,
            agent_name: None,
            cwd,
            capabilities: Capabilities::default(),
            session_meta: None,
            prompt_instructions: None,
            instructions_sent: None,
            servers: Vec::new(),
            auth_methods: Vec::new(),
            auth_method_id: config.auth_method_id.clone(),
            auth_attempted: false,
            mcp_started,
            default_model: config.default_model.clone(),
            session: None,
            active: None,
            idle_updates: None,
            wake_frame: None,
            completed_tools: VecDeque::new(),
            background: Default::default(),
            events: VecDeque::new(),
            extension: config.extension.clone(),
            profile,
            control_in_flight: false,
            inventory: None,
            pending_inventory_session: None,
        };
        if let Err(error) = acp.initialize().await {
            let _ = acp.connection.shutdown().await;
            return Err(error);
        }
        Ok(acp)
    }

    pub async fn inventory(
        config: &Config,
        cwd: &Path,
        userdata: &Path,
        id: &str,
    ) -> io::Result<ice::provider::inventory::Inventory> {
        let mut acp = Self::connect(config, cwd, userdata, id).await?;
        let result = async {
            acp.open_thread(ThreadRequest::New { cwd, model: None })
                .await?;
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
            while acp.inventory.is_none() {
                let Ok(frame) = tokio::time::timeout_at(deadline, acp.connection.receive()).await
                else {
                    break;
                };
                acp.handle_frame(frame?)?;
            }
            Ok::<_, io::Error>(acp.inventory.take().unwrap_or_default())
        }
        .await;
        let closed = acp.shutdown().await;
        let inventory = result?;
        closed?;
        Ok(inventory)
    }

    pub async fn probe(
        config: &Config,
        cwd: &Path,
        userdata: &Path,
        instance_id: &str,
    ) -> io::Result<Vec<ProviderModel>> {
        let mut acp = Self::connect(config, cwd, userdata, instance_id).await?;
        let models = match acp
            .open_thread(ThreadRequest::New { cwd, model: None })
            .await
        {
            Ok(_) => acp.probe_models(config).await,
            Err(error) => Err(error),
        };
        let shutdown = acp.shutdown().await;
        let models = models?;
        shutdown?;
        Ok(models)
    }

    async fn probe_models(&mut self, config: &Config) -> io::Result<Vec<ProviderModel>> {
        let session = self
            .session
            .as_ref()
            .ok_or_else(|| invalid("The ACP session closed before model discovery"))?;
        let mut models = session.options.catalog();
        if !self.profile.probe_model_efforts {
            if self.agent_name.as_deref() == Some("freehand")
                && session.options.current_model().is_none()
                && let [default] = models.as_mut_slice()
                && let Some(name) = freehand::session_model(config, session).await
            {
                // FreeHand selects on launch. Keep the "default" wire ID so that
                // existing threads never request an unsupported model switch.
                default.name = name;
            }
            return Ok(models);
        }
        let Some(default) = models
            .iter()
            .find(|m| m.is_default && !m.reasoning_efforts.is_empty())
            .map(|m| m.slug.clone())
        else {
            return Ok(models);
        };
        for model in models.iter_mut().filter(|m| !m.is_default) {
            match self.configure(&model.slug, Options::model_change).await {
                Ok(()) => {}
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported
                    ) =>
                {
                    continue;
                }
                Err(e) => return Err(e),
            }
            if let Some(selected) = self.session.as_ref().and_then(|s| {
                s.options
                    .catalog()
                    .into_iter()
                    .find(|m| m.slug == model.slug)
            }) {
                model.reasoning_efforts = selected.reasoning_efforts;
                model.default_reasoning_effort = selected.default_reasoning_effort;
            }
        }
        self.configure(&default, Options::model_change).await?;
        Ok(models)
    }

    pub async fn shutdown(&mut self) -> io::Result<()> {
        if let Some(turn) = self.active.as_ref().map(|active| active.turn.clone()) {
            self.cancel(&turn)?;
            while self.active.is_some() {
                self.read_event().await?;
            }
        }
        let closed = self.close_session().await;
        let reaped = self.connection.shutdown().await;
        closed.and(reaped)
    }

    pub async fn logout(&mut self) -> io::Result<()> {
        if !self.capabilities.can_logout() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                self.profile.logout_unsupported_message,
            ));
        }
        self.request("logout", json!({}), AUTH_TIMEOUT, None)
            .await?
            .map_err(|e| e.for_method("logout"))?;
        Ok(())
    }

    fn auth_error(&self, error: RpcError) -> io::Error {
        if let Some(extension) = &self.extension {
            extension.auth_error(error, self.auth_method_id.as_deref())
        } else {
            error.for_method("authenticate")
        }
    }

    async fn initialize(&mut self) -> io::Result<()> {
        let method = "initialize";
        let reply = self.request(
            method,
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "clientCapabilities": if self.profile.elicitation { json!({"elicitation":{"form":{}}}) } else { json!({}) },
                "clientInfo": {"name": "ice_code", "title": "ICE Code", "version": env!("CARGO_PKG_VERSION")},
            }),
            self.profile.init_timeout,
            None,
        ).await?.map_err(|error| error.for_method(method))?;
        self.agent_name = reply["agentInfo"]["name"].as_str().map(str::to_owned);
        self.session_meta = self
            .extension
            .as_ref()
            .and_then(|extension| extension.session_meta(&reply["agentCapabilities"]["_meta"]));
        let initialized: Initialize =
            serde_json::from_value(reply).map_err(|_| invalid("malformed initialize response"))?;
        if initialized.protocol_version != PROTOCOL_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "ACP agent negotiated protocol {}, ICE Code supports {PROTOCOL_VERSION}",
                    initialized.protocol_version
                ),
            ));
        }
        self.capabilities = initialized.agent_capabilities.unwrap_or_default();
        self.auth_methods = initialized.auth_methods.unwrap_or_default();
        Ok(())
    }

    async fn request(
        &mut self,
        method: &str,
        params: Value,
        limit: Duration,
        mut replay: Option<&mut Session>,
    ) -> io::Result<Result<Value, RpcError>> {
        let stage = connection::request_stage(method);
        let classify_disconnect = |error: io::Error| {
            if let Some(stage) = stage
                && matches!(
                    error.kind(),
                    io::ErrorKind::BrokenPipe | io::ErrorKind::UnexpectedEof
                )
            {
                return io::Error::new(
                    error.kind(),
                    ProviderFailure::new(FailureCode::AgentDisconnected, stage),
                );
            }
            error
        };
        let id = self
            .connection
            .request(method, params)
            .map_err(classify_disconnect)?;
        self.control_in_flight = true;
        let reply = timeout(limit, async {
            loop {
                match self.connection.receive().await? {
                    Message::Response(reply_id, result) if id == reply_id => return Ok(result),
                    Message::Notification(method, params) => {
                        self.notification(&method, &params, replay.as_deref_mut())?;
                    }
                    frame => self.handle_frame(frame)?,
                }
            }
        })
        .await
        .map_err(|_| {
            if let Some(stage) = stage {
                return io::Error::new(
                    io::ErrorKind::TimedOut,
                    ProviderFailure::new(FailureCode::RequestTimeout, stage),
                );
            }
            io::Error::new(
                io::ErrorKind::TimedOut,
                format!("ACP agent did not reply to {method} before the deadline"),
            )
        })
        .and_then(|result| result)
        .map_err(classify_disconnect);
        self.control_in_flight = false;
        if reply.is_err() {
            self.connection.begin_shutdown();
        }
        reply
    }

    async fn authenticate(&mut self, method: &str, error: RpcError) -> io::Result<()> {
        let Some(id) = self
            .auth_method_id
            .as_ref()
            .filter(|_| !self.auth_attempted)
        else {
            return Err(error.for_method(method));
        };
        let mut matching = self.auth_methods.iter().filter(|method| method.id == *id);
        if !matching.next().is_some_and(AuthMethod::is_agent) || matching.next().is_some() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "ACP auth_method_id does not name an advertised agent authentication method",
            ));
        }
        self.auth_attempted = true;
        let method = "authenticate";
        self.request(method, json!({"methodId": id}), AUTH_TIMEOUT, None)
            .await?
            .map_err(|error| error.for_method(method))?;
        Ok(())
    }

    async fn setup(&mut self, method: &str, session: &mut Session) -> io::Result<()> {
        if self.profile.pre_authenticate && self.auth_method_id.is_some() && !self.auth_attempted {
            self.auth_attempted = true;
            self.request(
                "authenticate",
                json!({"methodId": self.auth_method_id}),
                AUTH_TIMEOUT,
                None,
            )
            .await?
            .map_err(|e| self.auth_error(e))?;
        }
        let mcp_servers: Vec<&Value> = self
            .servers
            .iter()
            .filter(|server| {
                server["type"].as_str() != Some("http") || self.capabilities.mcp_capabilities.http
            })
            .collect();
        let mut params = json!({"cwd": cwd_text(&session.cwd)?, "mcpServers": mcp_servers});
        if session.history.is_none()
            && let Some(meta) = &self.session_meta
        {
            params["_meta"] = meta.clone();
        }
        if method != "session/new" {
            params["sessionId"] = json!(session.id);
        }
        let mut reply = self
            .request(method, params.clone(), REQUEST_TIMEOUT, Some(session))
            .await?;
        if let Err(RpcError::Code(AUTH_REQUIRED)) = &reply {
            if self.profile.pre_authenticate && self.auth_method_id.is_none() {
                return Err(self.auth_error(RpcError::Code(AUTH_REQUIRED)));
            }
            self.authenticate(method, RpcError::Code(AUTH_REQUIRED))
                .await?;
            session.options = Options::default();
            if let Some(history) = &mut session.history {
                *history = Default::default();
            }
            self.opening_usage.clear();
            reply = self
                .request(method, params, REQUEST_TIMEOUT, Some(session))
                .await?;
        }
        let response: SetupResponse =
            serde_json::from_value(reply.map_err(|error| error.for_method(method))?)
                .map_err(|_| invalid("malformed session setup response"))?;
        if method == "session/new" {
            session.id = response
                .session_id
                .filter(|id| !id.is_empty())
                .ok_or_else(|| invalid("session/new omitted sessionId"))?;
        } else if response.session_id.is_some_and(|id| id != session.id) {
            return Err(invalid("agent restored a different session"));
        }
        // An agent can announce commands before session/new returns its session ID.
        if self
            .pending_inventory_session
            .take()
            .is_some_and(|id| id != session.id)
        {
            self.inventory = None;
        }
        if let Some(options) = response.config_options {
            session.options = Options::parse(options)?;
        }
        Ok(())
    }

    async fn open(&mut self, request: ThreadRequest<'_>) -> io::Result<String> {
        self.prepare_idle()?;
        if let Some(session) = &self.session {
            if matches!(request, ThreadRequest::Resume { thread_id } if thread_id == session.id) {
                return Ok(session.id.clone());
            }
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "ACP connection owns another session",
            ));
        }
        let (method, cwd, id, model) = match request {
            ThreadRequest::New { cwd, model } => (
                "session/new",
                std::path::absolute(cwd)?,
                String::new(),
                model
                    .map(str::to_owned)
                    .or_else(|| self.default_model.clone()),
            ),
            ThreadRequest::Resume { thread_id } => {
                if thread_id.is_empty() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "ACP session ID is empty",
                    ));
                }
                (
                    match self.profile.resume_method {
                        Some(method) => method,
                        None => self.capabilities.resume_method()?,
                    },
                    self.cwd.clone(),
                    thread_id.to_owned(),
                    None,
                )
            }
        };
        let mut session = Session {
            history: None,
            id,
            cwd,
            options: Options::default(),
            options_stage: if method == "session/new" {
                FailureStage::New
            } else {
                FailureStage::Resume
            },
        };
        if let Err(error) = self.setup(method, &mut session).await {
            self.connection.begin_shutdown();
            return Err(error);
        }
        let id = session.id.clone();
        self.context.open(&id, session.options.current_model());
        if let Some(mut usage) = self.opening_usage.remove(&id) {
            usage.compact_advertised = self.compact_advertised();
            self.context.update(&id, usage);
        }
        self.opening_usage.clear();
        self.session = Some(session);
        if let Some(model) = model
            && let Err(error) = self.configure(&model, Options::model_change).await
        {
            let _ = self.shutdown().await;
            return Err(error);
        }
        Ok(id)
    }

    async fn configure(
        &mut self,
        value: &str,
        change: fn(&Options, &str) -> Result<Option<String>, FailureCode>,
    ) -> io::Result<()> {
        let session = self
            .session
            .as_ref()
            .ok_or_else(|| invalid("No ACP session is open for changing settings"))?;
        let Some(id) = change(&session.options, value).map_err(|code| {
            let kind = match code {
                FailureCode::ModelNotOffered | FailureCode::ReasoningNotOffered => {
                    io::ErrorKind::InvalidInput
                }
                _ => io::ErrorKind::Unsupported,
            };
            io::Error::new(kind, ProviderFailure::new(code, session.options_stage))
        })?
        else {
            return Ok(());
        };
        let params = json!({"sessionId": session.id, "configId": id, "value": value});
        // Usage can arrive before the configuration response. Discard the
        // previous selection before accepting samples for the new one.
        self.context.open(&session.id, None);
        let method = "session/set_config_option";
        let reply = self
            .request(method, params, REQUEST_TIMEOUT, None)
            .await?
            .map_err(|error| error.for_method(method))?;
        let response: SetupResponse = serde_json::from_value(reply)
            .map_err(|_| invalid("malformed session config response"))?;
        let unconfirmed = || {
            io::Error::new(
                io::ErrorKind::InvalidData,
                ProviderFailure::new(FailureCode::SettingNotApplied, FailureStage::Configure),
            )
        };
        let options = response.config_options.ok_or_else(unconfirmed)?;
        let session = self
            .session
            .as_mut()
            .ok_or_else(|| invalid("The ACP session closed before the setting was confirmed"))?;
        session.options = Options::parse(options)?;
        session.options_stage = FailureStage::Configure;
        if !matches!(change(&session.options, value), Ok(None)) {
            return Err(unconfirmed());
        }
        Ok(())
    }

    async fn close_session(&mut self) -> io::Result<()> {
        let session = self.session.take();
        if let Some(session) = session
            && self.connection.is_open()
            && !self.control_in_flight
            && self.capabilities.can_close()
        {
            let method = "session/close";
            let reply = self
                .request(
                    method,
                    json!({"sessionId": session.id}),
                    CLOSE_TIMEOUT,
                    None,
                )
                .await?;
            match reply {
                Ok(_) | Err(RpcError::Code(-32002)) => {}
                Err(error) => return Err(error.for_method(method)),
            }
        }
        Ok(())
    }

    fn prepare_idle(&mut self) -> io::Result<()> {
        if self.active.is_some() || (!self.events.is_empty() && self.idle_updates.is_none()) {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "ACP turn is still being delivered",
            ));
        }
        self.check_control()?;
        for _ in 0..connection::QUEUE_SIZE {
            let handled = match self.connection.try_receive() {
                Ok(Some(frame)) => self.handle_frame(frame),
                Ok(None) => break,
                Err(error) => Err(error),
            };
            if let Err(error) = handled {
                self.connection.begin_shutdown();
                return Err(error);
            }
        }
        if !self.connection.is_open() {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "ACP agent disconnected",
            ));
        }
        Ok(())
    }

    fn check_control(&mut self) -> io::Result<()> {
        if self.control_in_flight {
            self.connection.begin_shutdown();
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "ACP control request outcome is unknown",
            ));
        }
        Ok(())
    }

    async fn start(&mut self, request: TurnRequest<'_>) -> io::Result<Turn> {
        self.prepare_idle()?;
        let session = self
            .session
            .as_ref()
            .filter(|session| session.id == request.thread_id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "ACP session is not open"))?;
        if !self.profile.allow_permission_modes
            && !matches!(
                request.options.permissions,
                None | Some(PermissionMode::Supervised)
            )
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "This ACP provider requires supervised approvals. Select Supervised and send again.",
            ));
        }
        if !self.profile.allow_plan_mode
            && request.options.interaction_mode != InteractionMode::Default
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "This ACP provider does not support plan mode. Switch to the default interaction mode.",
            ));
        }
        if request.options.speed == Some(ModelSpeed::Fast) {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "This ACP provider cannot request Fast mode. Turn off Fast and send again.",
            ));
        }
        if request.output_instructions.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "ACP does not support ICE Code structured outputs",
            ));
        }
        if !self.profile.allow_context && !request.context.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "ACP does not support portable thread context",
            ));
        }
        if let Some(extension) = &self.extension {
            extension.validate_command(request.text, self.inventory.as_ref())?;
        }
        let mut prompt = Vec::new();
        if self.profile.allow_context {
            for (_, context) in request.context {
                prompt.push(json!({"type":"text","text":context}));
            }
        }
        let is_compact =
            request.files.is_empty() && request.text.split_whitespace().next() == Some("/compact");
        let rewritten = rewrite_slash_skills(request.text, self.inventory.as_ref());
        let text = if self.profile.allow_plan_mode
            && request.options.interaction_mode == InteractionMode::Plan
            && !is_compact
        {
            if rewritten.split_whitespace().next() == Some("/plan") {
                rewritten
            } else {
                format!("/plan {rewritten}")
            }
        } else {
            rewritten
        };
        prompt.push(json!({"type":"text","text":text}));
        let mode = (
            request.options.interaction_mode,
            request.options.permissions,
        );
        let guidance = self.prompt_instructions.as_ref().filter(|_| {
            self.instructions_sent != Some(mode) && !text.trim_start().starts_with('/')
        });
        let sending_instructions = guidance.is_some();
        if let Some(instructions) = guidance {
            // Plain ACP has no system role. Keep the request first and slash commands intact.
            prompt.push(json!({
                "type":"text",
                "annotations":{"audience":["assistant"]},
                "text":instructions,
            }));
        }
        let mut attached_bytes = 0;
        for file in request.files {
            if let Some(extension) = &self.extension
                && let Some(block) = extension
                    .attachment(
                        file,
                        &session.cwd,
                        &self.capabilities.prompt_capabilities,
                        &mut attached_bytes,
                    )
                    .await?
            {
                prompt.push(block);
                continue;
            }
            prompt.push(resource_link_attachment(file, &session.cwd)?);
        }
        if let Some(model) = request.model {
            self.configure(model, Options::model_change).await?;
        }
        if let Some(effort) = &request.options.reasoning_effort {
            self.configure(effort, Options::effort_change).await?;
        }
        let turn = Turn {
            thread_id: request.thread_id.to_owned(),
            turn_id: Uuid::new_v4().to_string(),
        };
        if let (Some(extension), Some(started)) = (&self.extension, self.mcp_started.take()) {
            extension.wait_for_ready(started).await;
        }
        let baseline = self
            .extension
            .as_ref()
            .and_then(|extension| extension.start_outcome(request.thread_id));
        let request_id = self.connection.request(
            "session/prompt",
            json!({"sessionId": turn.thread_id, "prompt": prompt}),
        )?;
        if sending_instructions {
            self.instructions_sent = Some(mode);
        }
        self.activate(
            turn.clone(),
            Some(request_id),
            request.options.permissions,
            baseline,
        );
        if is_compact && let Some(active) = &mut self.active {
            let event = active.updates.start_compaction(&turn);
            self.events.push_back(event);
        }
        Ok(turn)
    }

    fn activate(
        &mut self,
        turn: Turn,
        request_id: Option<RequestId>,
        mode: Option<PermissionMode>,
        baseline: Option<Box<dyn TurnOutcome>>,
    ) {
        self.context.start(&turn, None);
        if let Some(session) = &mut self.session {
            session.options_stage = FailureStage::Configure;
        }
        self.idle_usage_changed = false;
        let continuation = request_id.is_none();
        if let Some((owner, updates)) = self.idle_updates.take() {
            for (id, tool) in updates.tools {
                if tool.item.status == ice::orchestration::ActivityStatus::Running {
                    self.background.insert(id, (owner.clone(), tool));
                } else {
                    self.remember_completed_tool(id);
                }
            }
        }
        self.active = Some(ActiveTurn {
            request_id,
            turn,
            plan_calls: Default::default(),
            mode: mode.unwrap_or(PermissionMode::Supervised),
            baseline,
            updates: Updates::new(self.profile.rich_tool_fields),
            permissions: Vec::new(),
            cancel_deadline: None,
            settled_activity: continuation.then(Instant::now),
            reply_ended: false,
        });
    }

    /// A wake starts a new Ice run without sending another prompt to the CLI.
    /// Already-announced tools keep updating the run that owns them.
    pub async fn idle_event(&mut self) -> io::Result<Option<ProviderEvent>> {
        loop {
            if let Some(event) = self.events.pop_front() {
                return Ok(Some(event));
            }
            if std::mem::take(&mut self.idle_usage_changed)
                && let Some(session) = &self.session
                && let Some(usage) = self.context.get(&session.id)
            {
                return Ok(Some(ProviderEvent::SessionContextUsage {
                    thread_id: session.id.clone(),
                    model: session.options.current_model().map(str::to_owned),
                    usage: usage.clone(),
                }));
            }
            let frame = self.connection.receive().await?;
            let candidate = match &frame {
                Message::Call(_, method, params)
                    if matches!(
                        method.as_str(),
                        "session/request_permission"
                            | "elicitation/create"
                            | "session/elicitation"
                            | "_session/elicitation"
                    ) =>
                {
                    Some(params)
                }
                Message::Notification(method, params)
                    if method == "session/update"
                        && matches!(
                            params["update"]["sessionUpdate"].as_str(),
                            Some(
                                "agent_message_chunk"
                                    | "agent_thought_chunk"
                                    | "tool_call"
                                    | "plan"
                                    | "compaction_update"
                            )
                        ) =>
                {
                    Some(params)
                }
                _ => None,
            };
            if let Some((owner, _)) = &self.idle_updates
                && candidate.is_some_and(|params| params["sessionId"] == owner.thread_id)
            {
                self.wake_frame = Some(frame);
                return Ok(None);
            }
            self.handle_frame(frame)?;
        }
    }

    pub fn dismiss_wake(&mut self) -> io::Result<()> {
        if let Some(frame) = self.wake_frame.take() {
            self.handle_frame(frame)?;
        }
        Ok(())
    }

    pub fn continue_wake(&mut self, mode: Option<PermissionMode>) -> io::Result<Turn> {
        let (owner, _) = self
            .idle_updates
            .as_ref()
            .ok_or_else(|| invalid("Background session ended"))?;
        let turn = Turn {
            thread_id: owner.thread_id.clone(),
            turn_id: Uuid::new_v4().to_string(),
        };
        let frame = self
            .wake_frame
            .take()
            .ok_or_else(|| invalid("Background wake expired"))?;
        self.activate(turn.clone(), None, mode, None);
        self.handle_frame(frame)?;
        Ok(turn)
    }

    fn cancel(&mut self, turn: &Turn) -> io::Result<()> {
        let Some(active) = self.active.as_mut().filter(|active| &active.turn == turn) else {
            if self.events.iter().any(|event| {
                matches!(event, ProviderEvent::TurnFinished { turn: finished, .. } if finished == turn)
            }) {
                return Ok(());
            }
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "ACP turn is not active",
            ));
        };
        if active.cancel_deadline.is_some() {
            return Ok(());
        }
        active.cancel_deadline = Some(Instant::now() + CANCEL_TIMEOUT);
        let prompt_settled = active.settled_activity.is_some();
        let result = self
            .connection
            .notify("session/cancel", json!({"sessionId": turn.thread_id}))
            .and_then(|()| self.resolve_permissions(true));
        if let Err(error) = result {
            self.fail(error);
        } else if prompt_settled {
            self.finish(TurnStatus::Interrupted);
        }
        Ok(())
    }

    fn resolve_permissions(&mut self, reply: bool) -> io::Result<()> {
        let Some(active) = self.active.as_mut() else {
            return Ok(());
        };
        let mut result = Ok(());
        for pending in active.permissions.drain(..) {
            self.events
                .push_back(ProviderEvent::ApprovalResolved(pending.id));
            if reply && result.is_ok() {
                result = self.connection.reply(
                    &pending.remote_id,
                    pending
                        .question
                        .as_ref()
                        .map_or_else(|| permission_outcome(None), question::Question::cancel),
                );
            }
        }
        result
    }

    fn decide(&mut self, id: &RequestId, approved: bool) {
        let permission = self.active.as_mut().and_then(|active| {
            let index = active
                .permissions
                .iter()
                .position(|permission| &permission.id == id)?;
            Some(active.permissions.remove(index))
        });
        if let Some(permission) = permission {
            let choice = if approved {
                permission.allow.as_deref()
            } else {
                permission.reject.as_deref()
            };
            self.events
                .push_back(ProviderEvent::ApprovalResolved(permission.id));
            if let Err(error) = self
                .connection
                .reply(&permission.remote_id, permission_outcome(choice))
            {
                self.fail(error);
            }
        }
    }

    async fn read_event(&mut self) -> io::Result<ProviderEvent> {
        self.check_control()?;
        loop {
            if let Some(event) = self.events.pop_front() {
                return Ok(self.context.observe(event));
            }
            let deadline = self
                .active
                .as_ref()
                .and_then(|active| active.cancel_deadline);
            let received = match deadline {
                Some(deadline) if Instant::now() >= deadline => Err(cancel_timed_out()),
                Some(deadline) => timeout_at(deadline, self.connection.receive())
                    .await
                    .unwrap_or_else(|_| Err(cancel_timed_out())),
                None => {
                    if let Some(end) = self.active.as_ref().and_then(ActiveTurn::settle_deadline) {
                        match timeout_at(end, self.connection.receive()).await {
                            Ok(frame) => frame,
                            Err(_) => {
                                if let Some(active) = &mut self.active {
                                    for tool in active
                                        .updates
                                        .tools
                                        .values_mut()
                                        .filter(|tool| tool.pending_command())
                                    {
                                        tool.item.status =
                                            ice::orchestration::ActivityStatus::Completed;
                                        self.events.push_back(ProviderEvent::Activity {
                                            turn: active.turn.clone(),
                                            item: tool.item.clone(),
                                        });
                                    }
                                }
                                self.finish(TurnStatus::Completed);
                                continue;
                            }
                        }
                    } else {
                        self.connection.receive().await
                    }
                }
            };
            // There are no awaits between taking a frame and committing its effects.
            if let Err(error) = received.and_then(|frame| self.handle_frame(frame)) {
                if self.active.is_none() {
                    self.connection.begin_shutdown();
                    return Err(error);
                }
                self.fail(error);
            }
        }
    }

    fn handle_frame(&mut self, frame: Message) -> io::Result<()> {
        match frame {
            Message::Response(id, outcome) => {
                if self
                    .active
                    .as_ref()
                    .is_some_and(|active| active.request_id.as_ref() == Some(&id))
                {
                    if let (Some(active), Ok(response)) = (&self.active, &outcome)
                        && let Some(last) = usage::prompt_usage(&response["usage"])
                    {
                        self.events.push_back(ProviderEvent::Usage {
                            turn: active.turn.clone(),
                            total: last,
                            last,
                        });
                    }
                    let mut status = prompt_status(outcome)?;
                    if matches!(status, TurnStatus::Completed)
                        && let Some(failure) = self
                            .active
                            .as_ref()
                            .and_then(|a| a.baseline.as_ref())
                            .and_then(|b| b.failure())
                    {
                        status = failure;
                    }
                    if self.profile.settle_background_work
                        && status == TurnStatus::Completed
                        && let Some(active) = &mut self.active
                        && active.cancel_deadline.is_none()
                        && active.awaiting_work()
                    {
                        active.settled_activity = Some(Instant::now());
                        return Ok(());
                    }
                    if self.resolve_permissions(true).is_err() {
                        self.connection.begin_shutdown();
                    }
                    self.finish(status);
                }
                Ok(())
            }
            Message::Notification(method, params) => self.notification(&method, &params, None),
            Message::Call(id, method, params) if method == "session/request_permission" => {
                self.permission(id, &params)
            }
            Message::Call(id, method, params)
                if self.profile.elicitation
                    && matches!(
                        method.as_str(),
                        "elicitation/create" | "session/elicitation" | "_session/elicitation"
                    ) =>
            {
                let question = question::Question::Form {
                    schema: params["requestedSchema"].clone(),
                    legacy: method != "elicitation/create",
                };
                let title = params["message"].as_str().unwrap_or("Question");
                self.ask(id, &params, question, title)
            }
            Message::Call(id, _, _) => self.connection.reject(&id, -32601, "Method not found"),
        }
    }

    fn compact_advertised(&self) -> bool {
        self.inventory.as_ref().is_some_and(|inventory| {
            inventory
                .slash_commands
                .iter()
                .any(|cmd| cmd.name.trim_start_matches('/') == "compact")
        })
    }

    fn publish_context(&mut self, id: &str, usage: ContextUsage) {
        if let Some(active) = &self.active {
            self.events.push_back(ProviderEvent::ContextUsage {
                turn: active.turn.clone(),
                usage,
            });
        } else if self.context.update(id, usage) {
            self.idle_usage_changed = true;
        }
    }

    fn receive_context(&mut self, id: &str, update: &Value, opening: Option<&Session>) {
        let Some(used_tokens) = update["used"].as_u64() else {
            return;
        };
        let mut usage = ContextUsage {
            used_tokens,
            max_tokens: update["size"].as_u64().filter(|size| *size > 0),
            compact_advertised: self.compact_advertised(),
            cost: serde_json::from_value::<ice::orchestration::ContextCost>(update["cost"].clone())
                .ok()
                .filter(|cost| {
                    cost.amount.as_f64().is_some_and(|v| v >= 0.0)
                        && !cost.currency.trim().is_empty()
                        && cost.currency.len() <= 32
                }),
            ..Default::default()
        };
        if let Some(opening) = opening {
            // session/new has no ID until its reply. Only the confirmed
            // session will retain samples received during this handshake.
            if !opening.id.is_empty() && opening.id != id {
                return;
            }
            let previous = self.opening_usage.get(id);
            if previous.is_some() || self.opening_usage.len() < connection::QUEUE_SIZE {
                usage.retain_window(previous);
                self.opening_usage.insert(id.to_owned(), usage);
            }
        } else if self
            .session
            .as_ref()
            .is_some_and(|session| session.id == id)
        {
            self.publish_context(id, usage);
        }
    }

    fn notification(
        &mut self,
        method: &str,
        params: &Value,
        replay: Option<&mut Session>,
    ) -> io::Result<()> {
        match method {
            "$/cancel_request" => {
                let Ok(id) = serde_json::from_value::<RequestId>(params["requestId"].clone())
                else {
                    return Ok(());
                };
                if let Some(active) = &mut self.active
                    && let Some(index) = active
                        .permissions
                        .iter()
                        .position(|permission| permission.remote_id == id)
                {
                    let permission = active.permissions.remove(index);
                    self.events
                        .push_back(ProviderEvent::ApprovalResolved(permission.id));
                    self.connection.reply(
                        &id,
                        permission
                            .question
                            .as_ref()
                            .map_or_else(|| permission_outcome(None), question::Question::cancel),
                    )?;
                }
            }
            "session/update" => {
                if params["update"]["sessionUpdate"] == "available_commands_update" {
                    let Some(session) = replay.as_deref().or(self.session.as_ref()) else {
                        return Ok(());
                    };
                    let Some(id) = params["sessionId"].as_str() else {
                        return Ok(());
                    };
                    if session.id.is_empty() {
                        self.pending_inventory_session = Some(id.to_owned());
                    } else if id != session.id {
                        return Ok(());
                    }
                    let mut inventory = ice::provider::inventory::Inventory::default();
                    for command in params["update"]["availableCommands"]
                        .as_array()
                        .into_iter()
                        .flatten()
                    {
                        if let Some(name) = command["name"].as_str() {
                            if let Some(skill) = name.strip_prefix('$').filter(|s| !s.is_empty()) {
                                inventory.skills.push(ice::provider::inventory::Skill {
                                    scope: command["scope"].as_str().map(str::to_owned),
                                    name: skill.into(),
                                    path: format!("acp://skill/{skill}"),
                                    enabled: true,
                                    description: command["description"].as_str().map(str::to_owned),
                                    short_description: None,
                                    display_name: None,
                                    user_invocable: None,
                                });
                                continue;
                            }
                            inventory.add_command(
                                name,
                                command["description"].as_str().unwrap_or_default(),
                                command["input"]["hint"].as_str(),
                            );
                        }
                    }
                    self.inventory = Some(inventory);
                    if let Some(mut usage) = self.context.get(id).cloned()
                        && usage.compact_advertised != self.compact_advertised()
                    {
                        usage.compact_advertised = self.compact_advertised();
                        self.publish_context(id, usage);
                    }
                    return Ok(());
                }
                let update = &params["update"];
                if update["sessionUpdate"] == "usage_update"
                    && let Some(id) = params["sessionId"].as_str().filter(|id| !id.is_empty())
                {
                    self.receive_context(id, update, replay.as_deref());
                }
                let is_replay = replay.is_some();
                let Some(session) = replay.or(self.session.as_mut()) else {
                    return Ok(());
                };
                if params["sessionId"].as_str() != Some(&session.id) {
                    return Ok(());
                }
                if let Some(history) = &mut session.history {
                    history.record(update)?;
                }
                if update["sessionUpdate"] == "usage_update"
                    && let Some(active) = &self.active
                    && let Some(last) = usage::prompt_usage(&update["usage"])
                        .or_else(|| usage::prompt_usage(update))
                {
                    self.events.push_back(ProviderEvent::Usage {
                        turn: active.turn.clone(),
                        total: last,
                        last,
                    });
                }
                if let Some(active) = &mut self.active
                    && active.settled_activity.is_some()
                {
                    active.settled_activity = Some(Instant::now());
                    active.reply_ended = update["sessionUpdate"] == "usage_update";
                }
                if let Some(id) = update["toolCallId"].as_str() {
                    if update["sessionUpdate"] == "tool_call" {
                        self.completed_tools.retain(|known| known != id);
                        self.background.remove(id);
                    } else if update["sessionUpdate"] == "tool_call_update"
                        && self.completed_tools.iter().any(|known| known == id)
                    {
                        return Ok(());
                    }
                }
                if update["sessionUpdate"].as_str() == Some("config_option_update") {
                    let options = update["configOptions"]
                        .as_array()
                        .ok_or_else(|| invalid("config_option_update omitted configOptions"))?;
                    let prev_model = session.options.current_model().map(str::to_owned);
                    let prev_effort = session.options.current_effort().map(str::to_owned);
                    session.options = Options::parse(options.clone())?;
                    if !is_replay {
                        session.options_stage = FailureStage::Configure;
                    }
                    let new_model = session.options.current_model().map(str::to_owned);
                    let new_effort = session.options.current_effort().map(str::to_owned);
                    if !is_replay
                        && self.active.is_none()
                        && new_model != prev_model
                        && !self.control_in_flight
                    {
                        self.context.open(&session.id, new_model.as_deref());
                    }
                    if !is_replay
                        && let Some(active) = &self.active
                        && (new_model != prev_model || new_effort != prev_effort)
                    {
                        self.events.push_back(ProviderEvent::ModelChanged {
                            turn: active.turn.clone(),
                            model: (new_model != prev_model).then_some(new_model).flatten(),
                            reasoning_effort: (new_effort != prev_effort).then_some(new_effort),
                        });
                    }
                } else if update["sessionUpdate"] == "tool_call_update"
                    && let Some(id) = update["toolCallId"].as_str()
                    && let Some((turn, tool)) = self.background.get_mut(id)
                {
                    tool.update(update);
                    self.events.push_back(ProviderEvent::Activity {
                        turn: turn.clone(),
                        item: tool.item.clone(),
                    });
                    if tool.item.status != ice::orchestration::ActivityStatus::Running {
                        self.background.remove(id);
                        self.remember_completed_tool(id.to_owned());
                    }
                } else if let Some(active) = &mut self.active {
                    if self.profile.settle_background_work
                        && let Some(id) = update["toolCallId"].as_str()
                    {
                        if update["title"] == "Run update_steps" {
                            active.plan_calls.insert(id.to_owned());
                        }
                        if active.plan_calls.contains(id) {
                            if update["status"] == "completed" || update["status"] == "failed" {
                                active.plan_calls.remove(id);
                            }
                            if let Some(steps) = update["rawInput"]["steps"].as_array() {
                                let entries: Vec<_> = steps
                                    .iter()
                                    .filter_map(|step| {
                                        let title = step["title"].as_str()?;
                                        let status = match step["status"].as_str() {
                                            Some("done") => "completed",
                                            Some(other) => other,
                                            None => "pending",
                                        };
                                        Some(json!({"content":title, "status":status}))
                                    })
                                    .collect();
                                self.events.extend(active.updates.event(
                                    &active.turn,
                                    &json!({"sessionUpdate":"plan","entries":entries}),
                                ));
                            }
                            return Ok(());
                        }
                    }
                    self.events
                        .extend(active.updates.event(&active.turn, update));
                } else if let Some((owner, updates)) = &mut self.idle_updates {
                    self.events.extend(updates.event(owner, update));
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn ask(
        &mut self,
        remote_id: RequestId,
        params: &Value,
        question: question::Question,
        title: &str,
    ) -> io::Result<()> {
        let Some(active) = self.active.as_mut().filter(|a| {
            params["sessionId"] == a.turn.thread_id
                && a.cancel_deadline.is_none()
                && a.permissions.len() < MAX_PERMISSIONS
                && !a.permissions.iter().any(|p| p.remote_id == remote_id)
        }) else {
            return self.connection.reply(&remote_id, question.cancel());
        };
        let questions = match question.questions(title) {
            Ok(items) => items,
            Err(_) => return self.connection.reject(&remote_id, -32602, "Invalid form"),
        };
        let id = RequestId::String(Uuid::new_v4().to_string());
        self.events.push_back(ProviderEvent::Questions {
            turn: active.turn.clone(),
            id: id.clone(),
            questions,
        });
        active.permissions.push(Permission {
            id,
            remote_id,
            allow: None,
            reject: None,
            question: Some(question),
        });
        Ok(())
    }

    fn permission(&mut self, remote_id: RequestId, params: &Value) -> io::Result<()> {
        let Some(active) = self.active.as_mut() else {
            return self.connection.reply(&remote_id, permission_outcome(None));
        };
        if active
            .permissions
            .iter()
            .any(|pending| pending.remote_id == remote_id)
        {
            return Err(invalid("agent reused a pending permission request ID"));
        }
        if params["sessionId"].as_str() != Some(&active.turn.thread_id)
            || active.cancel_deadline.is_some()
            || active.permissions.len() >= MAX_PERMISSIONS
        {
            return self.connection.reply(&remote_id, permission_outcome(None));
        }
        let tool = &params["toolCall"];
        let options = serde_json::from_value::<Vec<PermissionOption>>(params["options"].clone());
        let Ok(options) = options else {
            return self
                .connection
                .reject(&remote_id, -32602, "Invalid permission options");
        };
        if tool["toolCallId"].as_str().is_none() {
            return self
                .connection
                .reject(&remote_id, -32602, "Invalid tool call");
        }
        let allow = once(&options, "allow_once");
        let reject = once(&options, "reject_once");
        if self.profile.elicitation
            && tool["toolCallId"]
                .as_str()
                .is_some_and(|s| s.starts_with("interaction_"))
        {
            let question = question::Question::choice(tool, &options)?;
            return self.ask(
                remote_id,
                params,
                question,
                tool["title"].as_str().unwrap_or("Choose an option"),
            );
        }
        if self.profile.allow_permission_modes
            && allow.is_some()
            && (active.mode == PermissionMode::FullAccess
                || (active.mode == PermissionMode::AutoAcceptEdits && tool["kind"] == "edit"))
        {
            return self
                .connection
                .reply(&remote_id, permission_outcome(allow.as_deref()));
        }
        let id = RequestId::String(Uuid::new_v4().to_string());
        self.events.push_back(ProviderEvent::ApprovalRequested {
            turn: active.turn.clone(),
            id: id.clone(),
            prompt: updates::approval_prompt(tool, allow.is_some(), self.profile.rich_tool_fields),
        });
        active.permissions.push(Permission {
            id,
            remote_id,
            question: None,
            allow,
            reject,
        });
        Ok(())
    }

    fn remember_completed_tool(&mut self, id: String) {
        if self.completed_tools.len() >= 2048 {
            self.completed_tools.pop_front();
        }
        self.completed_tools.push_back(id);
    }

    fn finish(&mut self, status: TurnStatus) {
        if let Some(mut active) = self.active.take() {
            if let Some(event) = active.updates.finish_compaction(&active.turn, &status) {
                self.events.push_back(event);
            } else if status == TurnStatus::Completed
                && !active.updates.saw_compaction
                && let Some(detail) = active
                    .baseline
                    .as_ref()
                    .and_then(|baseline| baseline.compacted())
            {
                let event = active
                    .updates
                    .record_completed_compaction(&active.turn, detail);
                self.events.push_back(event);
            }
            if let Some(extension) = &self.extension
                && let Ok(agents) = extension.subagents(&active.turn.thread_id)
                && !agents.is_empty()
            {
                self.events.push_back(ProviderEvent::Subagents {
                    parent: active.turn.thread_id.clone(),
                    parent_turn_id: Some(active.turn.turn_id.clone()),
                    agents,
                    discover: true,
                });
            }
            if active.updates.saw_compaction || status != TurnStatus::Completed {
                self.instructions_sent = None;
            }
            if self.profile.settle_background_work && status == TurnStatus::Completed {
                self.idle_updates = Some((active.turn.clone(), active.updates));
            } else if status == TurnStatus::Completed {
                // Plain ACP agents can also flag a daemon without supporting wakes.
                // Keep only those commands and route late updates to the original turn.
                for (id, tool) in active.updates.tools {
                    if tool.running_daemon() {
                        self.background.insert(id, (active.turn.clone(), tool));
                    }
                }
            }
            self.events.push_back(ProviderEvent::TurnFinished {
                turn: active.turn,
                status,
            });
        }
    }

    fn fail(&mut self, error: io::Error) {
        self.connection.begin_shutdown();
        let _ = self.resolve_permissions(false);
        self.finish(TurnStatus::Failed {
            message: Some(error.to_string()),
        });
    }
}

impl Provider for Acp {
    fn has_running_background_commands(&self) -> bool {
        let current = self
            .active
            .as_ref()
            .map(|active| &active.updates)
            .or_else(|| self.idle_updates.as_ref().map(|(_, updates)| updates));
        self.background
            .values()
            .any(|(_, tool)| tool.running_daemon())
            || current
                .is_some_and(|updates| updates.tools.values().any(updates::Tool::running_daemon))
    }

    fn context_usage(&self, thread_id: &str) -> Option<&ice::orchestration::ContextUsage> {
        self.context.get(thread_id)
    }

    fn open_thread<'a>(
        &'a mut self,
        request: ThreadRequest<'a>,
    ) -> BoxFuture<'a, io::Result<String>> {
        Box::pin(self.open(request))
    }

    fn start_turn<'a>(&'a mut self, request: TurnRequest<'a>) -> BoxFuture<'a, io::Result<Turn>> {
        Box::pin(self.start(request))
    }

    fn steer_turn<'a>(
        &'a mut self,
        turn: &'a Turn,
        _message_id: &'a str,
        text: &'a str,
        files: &'a [FileInput],
    ) -> BoxFuture<'a, io::Result<()>> {
        Box::pin(async move {
            if !self.profile.allow_steering {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "ACP v1 cannot steer an active turn",
                ));
            }
            let active = self
                .active
                .as_mut()
                .filter(|a| &a.turn == turn && a.cancel_deadline.is_none())
                .ok_or_else(|| invalid("turn is no longer steerable"))?;
            if let Some(extension) = &self.extension {
                extension.validate_command(text, self.inventory.as_ref())?;
            }
            let mut prompt = vec![json!({"type":"text","text":text})];
            let mut size = 0;
            for file in files {
                if let Some(extension) = &self.extension
                    && let Some(block) = extension
                        .attachment(
                            file,
                            &self.cwd,
                            &self.capabilities.prompt_capabilities,
                            &mut size,
                        )
                        .await?
                {
                    prompt.push(block);
                    continue;
                }
                prompt.push(resource_link_attachment(file, &self.cwd)?);
            }
            // A steering prompt supersedes the pending prompt response, keeping the native session and tools.
            active.request_id = Some(self.connection.request(
                "session/prompt",
                json!({"sessionId":turn.thread_id,"prompt":prompt}),
            )?);
            active.settled_activity = None;
            active.reply_ended = false;
            Ok(())
        })
    }

    fn interrupt_turn<'a>(&'a mut self, turn: &'a Turn) -> BoxFuture<'a, io::Result<()>> {
        Box::pin(async move { self.cancel(turn) })
    }

    fn respond_to_approval<'a>(
        &'a mut self,
        id: &'a RequestId,
        approved: bool,
    ) -> BoxFuture<'a, io::Result<()>> {
        Box::pin(async move {
            self.decide(id, approved);
            Ok(())
        })
    }

    fn answer_questions<'a>(
        &'a mut self,
        id: &'a RequestId,
        answers: Value,
    ) -> BoxFuture<'a, io::Result<()>> {
        Box::pin(async move {
            let permissions = &mut self
                .active
                .as_mut()
                .ok_or_else(|| invalid("No active question"))?
                .permissions;
            let index = permissions
                .iter()
                .position(|p| &p.id == id && p.question.is_some())
                .ok_or_else(|| invalid("Question expired"))?;
            let pending = permissions.remove(index);
            let reply = pending
                .question
                .ok_or_else(|| invalid("Missing question"))?
                .reply(&answers)?;
            self.connection.reply(&pending.remote_id, reply)
        })
    }

    fn next_event(&mut self) -> BoxFuture<'_, io::Result<ProviderEvent>> {
        Box::pin(self.read_event())
    }
}

fn prompt_status(reply: Result<Value, RpcError>) -> io::Result<TurnStatus> {
    let response = match reply {
        Ok(response) => response,
        Err(RpcError::Code(-32800)) => return Ok(TurnStatus::Interrupted),
        Err(error) => {
            return Ok(TurnStatus::ProviderFailed(
                error.failure(FailureStage::Prompt),
            ));
        }
    };
    let failure = match response["stopReason"].as_str() {
        Some("end_turn") => return Ok(TurnStatus::Completed),
        Some("cancelled") => return Ok(TurnStatus::Interrupted),
        Some("refusal") => "ACP agent refused the prompt",
        Some("max_tokens") => "ACP agent reached the token limit",
        Some("max_turn_requests") => "ACP agent reached the turn request limit",
        _ => return Err(invalid("unknown or missing prompt stop reason")),
    };
    Ok(TurnStatus::Failed {
        message: Some(failure.into()),
    })
}

fn resource_link_attachment(file: &FileInput, cwd: &Path) -> io::Result<Value> {
    let path = if file.path.is_absolute() {
        file.path.clone()
    } else {
        cwd.join(&file.path)
    };
    let url = url::Url::from_file_path(&path).map_err(|()| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "ACP attachment path cannot be encoded as a file URL",
        )
    })?;
    let name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "ACP attachment requires a filename",
        )
    })?;
    Ok(json!({"type":"resource_link", "uri":url.as_str(), "name":name.to_string_lossy()}))
}

fn cwd_text(cwd: &Path) -> io::Result<&str> {
    cwd.to_str()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "ACP cwd must be UTF-8"))
}

fn cancel_timed_out() -> io::Error {
    io::Error::new(
        io::ErrorKind::TimedOut,
        "ACP agent did not finish the cancelled turn before the deadline",
    )
}

fn once(options: &[PermissionOption], kind: &str) -> Option<String> {
    let mut matching = options.iter().filter(|option| option.kind == kind);
    let option = matching.next()?;
    if option.option_id.is_empty()
        || matching.next().is_some()
        || options
            .iter()
            .filter(|candidate| candidate.option_id == option.option_id)
            .count()
            != 1
    {
        return None;
    }
    Some(option.option_id.clone())
}

fn permission_outcome(choice: Option<&str>) -> Value {
    match choice {
        Some(id) => json!({"outcome":{"outcome":"selected","optionId":id}}),
        None => json!({"outcome":{"outcome":"cancelled"}}),
    }
}

fn rewrite_slash_skills(
    text: &str,
    inventory: Option<&ice::provider::inventory::Inventory>,
) -> String {
    let Some(inventory) = inventory else {
        return text.to_owned();
    };
    if !text.contains('$') || inventory.slash_commands.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut at_boundary = true;
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if at_boundary && bytes[index] == b'$' {
            let name_start = index + 1;
            let mut name_end = name_start;
            while name_end < bytes.len() {
                let byte = bytes[name_end];
                if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':') {
                    name_end += 1;
                } else {
                    break;
                }
            }
            if name_end > name_start {
                let name = &text[name_start..name_end];
                let end_ok = name_end == bytes.len()
                    || text[name_end..]
                        .chars()
                        .next()
                        .is_some_and(char::is_whitespace);
                let advertised_as_slash = end_ok
                    && inventory
                        .slash_commands
                        .iter()
                        .any(|cmd| cmd.name.trim_start_matches('/').eq_ignore_ascii_case(name))
                    && !inventory
                        .skills
                        .iter()
                        .any(|skill| skill.name.eq_ignore_ascii_case(name));
                if advertised_as_slash {
                    out.push('/');
                    out.push_str(name);
                    index = name_end;
                    at_boundary = false;
                    continue;
                }
            }
        }
        let Some(ch) = text[index..].chars().next() else {
            break;
        };
        out.push(ch);
        at_boundary = ch.is_whitespace();
        index += ch.len_utf8();
    }
    out
}

#[cfg(test)]
mod slash_skill_tests {
    use super::*;
    use ice::provider::inventory::{Inventory, Skill};

    #[test]
    fn rewrites_skill_chips_advertised_as_slash_commands() {
        let mut inventory = Inventory::default();
        inventory.add_command("git-commit", "Commit changes", None);
        inventory.skills.push(Skill {
            name: "native-skill".into(),
            path: "acp://skill/native-skill".into(),
            scope: None,
            enabled: true,
            description: None,
            short_description: None,
            display_name: None,
            user_invocable: None,
        });

        assert_eq!(
            rewrite_slash_skills("$git-commit fix bug", Some(&inventory)),
            "/git-commit fix bug"
        );
        assert_eq!(
            rewrite_slash_skills("$native-skill keep dollar", Some(&inventory)),
            "$native-skill keep dollar"
        );
        assert_eq!(
            rewrite_slash_skills("price is $100 and foo$git-commit", Some(&inventory)),
            "price is $100 and foo$git-commit"
        );
    }
}
