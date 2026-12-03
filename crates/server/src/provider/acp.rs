//! Stable Agent Client Protocol v1 over a configured local subprocess.

use std::{
    collections::{BTreeMap, VecDeque},
    io,
    path::{Path, PathBuf},
    time::Duration,
};

use futures_util::future::BoxFuture;
use serde::Deserialize;
use serde_json::{Value, json};
use t3coder_core::orchestration::{InteractionMode, ModelSpeed, PermissionMode, ProviderModel};
use tokio::time::{Instant, timeout, timeout_at};
use uuid::Uuid;

use super::{
    FileInput, Provider, ProviderEvent, RequestId, ThreadRequest, Turn, TurnRequest, TurnStatus,
};

mod connection;
mod session;
mod updates;

use connection::{Connection, Message, RpcError, invalid};
use session::{AuthMethod, Capabilities, Initialize, Options, Session, SetupResponse};
use updates::Updates;

#[cfg(test)]
mod tests;

const PROTOCOL_VERSION: u16 = 1;
const AUTH_REQUIRED: i64 = -32000;
const INIT_TIMEOUT: Duration = Duration::from_secs(10);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const AUTH_TIMEOUT: Duration = Duration::from_secs(60);
const CANCEL_TIMEOUT: Duration = Duration::from_secs(4);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_PERMISSIONS: usize = connection::QUEUE_SIZE / 2;

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Config {
    pub(crate) command: Option<String>,
    pub(crate) args: Vec<String>,
    pub(crate) env: BTreeMap<String, String>,
    #[serde(alias = "authMethodId")]
    pub(crate) auth_method_id: Option<String>,
    #[serde(alias = "defaultModel")]
    pub(crate) default_model: Option<String>,
}

/// Owns the agent process and one session. Keep it with the local thread to
/// continue conversations with agents that have no cross-connection recovery.
pub(crate) struct Acp {
    servers: Vec<Value>,
    connection: Connection,
    cwd: PathBuf,
    capabilities: Capabilities,
    auth_methods: Vec<AuthMethod>,
    auth_method_id: Option<String>,
    auth_attempted: bool,
    default_model: Option<String>,
    session: Option<Session>,
    active: Option<ActiveTurn>,
    events: VecDeque<ProviderEvent>,
    control_in_flight: bool,
    inventory: Option<t3coder_core::provider::inventory::Inventory>,
}

struct ActiveTurn {
    request_id: RequestId,
    turn: Turn,
    updates: Updates,
    permissions: Vec<Permission>,
    cancel_deadline: Option<Instant>,
}

struct Permission {
    id: RequestId,
    remote_id: RequestId,
    allow: Option<String>,
    reject: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PermissionOption {
    option_id: String,
    kind: String,
}

impl Acp {
    pub(crate) fn set_servers(&mut self, servers: &BTreeMap<String, Value>) {
        let variables = |v: &Value| {
            v.as_object()
                .into_iter()
                .flatten()
                .map(|(name, value)| json!({"name":name,"value":value}))
                .collect::<Vec<_>>()
        };
        self.servers=servers.iter().map(|(name,s)|if s["url"].is_string(){
            json!({"name":name,"type":"http","url":s["url"],"headers":variables(&s["headers"])})
        }else{json!({"name":name,"command":s["command"],"args":s["args"],"env":variables(&s["env"])})}).collect();
    }
    pub(crate) async fn connect(
        config: &Config,
        cwd: &Path,
        _userdata: &Path,
        _instance_id: &str,
    ) -> io::Result<Self> {
        let cwd = std::path::absolute(cwd)?;
        cwd_text(&cwd)?;
        let connection = Connection::spawn(config, &cwd).await?;
        let mut acp = Self {
            connection,
            cwd,
            capabilities: Capabilities::default(),
            servers: Vec::new(),
            auth_methods: Vec::new(),
            auth_method_id: config.auth_method_id.clone(),
            auth_attempted: false,
            default_model: config.default_model.clone(),
            session: None,
            active: None,
            events: VecDeque::new(),
            control_in_flight: false,
            inventory: None,
        };
        if let Err(error) = acp.initialize().await {
            let _ = acp.connection.shutdown().await;
            return Err(error);
        }
        Ok(acp)
    }

    pub(crate) async fn inventory(
        config: &Config,
        cwd: &Path,
        userdata: &Path,
        id: &str,
    ) -> io::Result<t3coder_core::provider::inventory::Inventory> {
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

    pub(crate) async fn probe(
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
            Ok(_) => acp
                .session
                .as_ref()
                .map(|session| session.options.catalog())
                .ok_or_else(|| invalid("session is unavailable")),
            Err(error) => Err(error),
        };
        let shutdown = acp.shutdown().await;
        let models = models?;
        shutdown?;
        Ok(models)
    }

    pub(crate) async fn shutdown(&mut self) -> io::Result<()> {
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

    async fn initialize(&mut self) -> io::Result<()> {
        let method = "initialize";
        let reply = self.request(
            method,
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "clientCapabilities": {},
                "clientInfo": {"name": "ice_code", "title": "Ice Code", "version": env!("CARGO_PKG_VERSION")},
            }),
            INIT_TIMEOUT,
            None,
        ).await?.map_err(|error| error.for_method(method))?;
        let initialized: Initialize =
            serde_json::from_value(reply).map_err(|_| invalid("malformed initialize response"))?;
        if initialized.protocol_version != PROTOCOL_VERSION {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "ACP agent negotiated protocol {}, Ice Code supports {PROTOCOL_VERSION}",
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
        let id = self.connection.request(method, params)?;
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
            io::Error::new(
                io::ErrorKind::TimedOut,
                format!("ACP agent did not reply to {method} before the deadline"),
            )
        })
        .and_then(|result| result);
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
        let mut params = json!({"cwd": cwd_text(&session.cwd)?, "mcpServers": self.servers});
        if method != "session/new" {
            params["sessionId"] = json!(session.id);
        }
        let mut reply = self
            .request(method, params.clone(), REQUEST_TIMEOUT, Some(session))
            .await?;
        if let Err(RpcError(AUTH_REQUIRED)) = &reply {
            self.authenticate(method, RpcError(AUTH_REQUIRED)).await?;
            session.options = Options::default();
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
                    self.capabilities.resume_method()?,
                    self.cwd.clone(),
                    thread_id.to_owned(),
                    None,
                )
            }
        };
        let mut session = Session {
            id,
            cwd,
            options: Options::default(),
        };
        if let Err(error) = self.setup(method, &mut session).await {
            self.connection.begin_shutdown();
            return Err(error);
        }
        let id = session.id.clone();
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
        change: fn(&Options, &str) -> io::Result<Option<String>>,
    ) -> io::Result<()> {
        let session = self
            .session
            .as_ref()
            .ok_or_else(|| invalid("session is unavailable"))?;
        let Some(id) = change(&session.options, value)? else {
            return Ok(());
        };
        let params = json!({"sessionId": session.id, "configId": id, "value": value});
        let method = "session/set_config_option";
        let reply = self
            .request(method, params, REQUEST_TIMEOUT, None)
            .await?
            .map_err(|error| error.for_method(method))?;
        let response: SetupResponse = serde_json::from_value(reply)
            .map_err(|_| invalid("malformed session config response"))?;
        let options = response
            .config_options
            .ok_or_else(|| invalid("config response omitted configOptions"))?;
        let session = self
            .session
            .as_mut()
            .ok_or_else(|| invalid("session is unavailable"))?;
        session.options = Options::parse(options)?;
        if !matches!(change(&session.options, value), Ok(None)) {
            return Err(invalid("agent did not apply the requested session setting"));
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
                Ok(_) | Err(RpcError(-32002)) => {}
                Err(error) => return Err(error.for_method(method)),
            }
        }
        Ok(())
    }

    fn prepare_idle(&mut self) -> io::Result<()> {
        if self.active.is_some() || !self.events.is_empty() {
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
        if !matches!(
            request.options.permissions,
            None | Some(PermissionMode::Supervised)
        ) || request.options.interaction_mode != InteractionMode::Default
            || request.options.speed == Some(ModelSpeed::Fast)
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "ACP supports supervised approvals, default interaction and agent-selected speed",
            ));
        }
        if request.output_instructions.is_some() || !request.context.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "ACP does not support Ice Code structured outputs or portable thread context",
            ));
        }
        let mut prompt = vec![json!({"type":"text", "text": request.text})];
        for file in request.files {
            let path = if file.path.is_absolute() {
                file.path.clone()
            } else {
                session.cwd.join(&file.path)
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
            prompt.push(
                json!({"type":"resource_link", "uri":url.as_str(), "name":name.to_string_lossy()}),
            );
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
        let request_id = self.connection.request(
            "session/prompt",
            json!({"sessionId": turn.thread_id, "prompt": prompt}),
        )?;
        self.active = Some(ActiveTurn {
            request_id,
            turn: turn.clone(),
            updates: Updates::default(),
            permissions: Vec::new(),
            cancel_deadline: None,
        });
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
        let result = self
            .connection
            .notify("session/cancel", json!({"sessionId": turn.thread_id}))
            .and_then(|()| self.resolve_permissions(true));
        if let Err(error) = result {
            self.fail(error);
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
                result = self
                    .connection
                    .reply(&pending.remote_id, permission_outcome(None));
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
                return Ok(event);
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
                None => self.connection.receive().await,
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
                    .is_some_and(|active| active.request_id == id)
                {
                    let status = prompt_status(outcome)?;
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
            Message::Call(id, _, _) => self.connection.reject(&id, -32601, "Method not found"),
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
                    self.connection.reply(&id, permission_outcome(None))?;
                }
            }
            "session/update" => {
                if params["update"]["sessionUpdate"] == "available_commands_update" {
                    let mut inventory = t3coder_core::provider::inventory::Inventory::default();
                    for command in params["update"]["availableCommands"]
                        .as_array()
                        .into_iter()
                        .flatten()
                    {
                        if let Some(name) = command["name"].as_str() {
                            if let Some(skill) = name.strip_prefix('$').filter(|s| !s.is_empty()) {
                                inventory
                                    .skills
                                    .push(t3coder_core::provider::inventory::Skill {
                                        scope: command["scope"].as_str().map(str::to_owned),
                                        name: skill.into(),
                                        path: format!("acp://skill/{skill}"),
                                        enabled: true,
                                        description: command["description"]
                                            .as_str()
                                            .map(str::to_owned),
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
                    return Ok(());
                }
                let Some(session) = replay.or(self.session.as_mut()) else {
                    return Ok(());
                };
                if params["sessionId"].as_str() != Some(&session.id) {
                    return Ok(());
                }
                let update = &params["update"];
                if update["sessionUpdate"].as_str() == Some("config_option_update") {
                    let options = update["configOptions"]
                        .as_array()
                        .ok_or_else(|| invalid("config_option_update omitted configOptions"))?;
                    session.options = Options::parse(options.clone())?;
                } else if let Some(active) = &mut self.active {
                    self.events
                        .extend(active.updates.event(&active.turn, update));
                }
            }
            _ => {}
        }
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
        let id = RequestId::String(Uuid::new_v4().to_string());
        self.events.push_back(ProviderEvent::ApprovalRequested {
            turn: active.turn.clone(),
            id: id.clone(),
            prompt: updates::approval_prompt(tool, allow.is_some()),
        });
        active.permissions.push(Permission {
            id,
            remote_id,
            allow,
            reject,
        });
        Ok(())
    }

    fn finish(&mut self, status: TurnStatus) {
        if let Some(active) = self.active.take() {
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
        _turn: &'a Turn,
        _message_id: &'a str,
        _text: &'a str,
        _files: &'a [FileInput],
    ) -> BoxFuture<'a, io::Result<()>> {
        Box::pin(async {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "ACP v1 cannot steer an active turn",
            ))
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
        _id: &'a RequestId,
        _answers: Value,
    ) -> BoxFuture<'a, io::Result<()>> {
        Box::pin(async {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "ACP form elicitation is unavailable",
            ))
        })
    }

    fn next_event(&mut self) -> BoxFuture<'_, io::Result<ProviderEvent>> {
        Box::pin(self.read_event())
    }
}

fn prompt_status(reply: Result<Value, RpcError>) -> io::Result<TurnStatus> {
    let response = match reply {
        Ok(response) => response,
        Err(RpcError(-32800)) => return Ok(TurnStatus::Interrupted),
        Err(error) => {
            return Ok(TurnStatus::Failed {
                message: Some(error.for_method("session/prompt").to_string()),
            });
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
