//! Adapter for the Codex app-server stdio protocol.

use std::{
    ffi::OsStr,
    io,
    path::{self, Path},
};

use futures_util::future::BoxFuture;
use ice::orchestration::{
    InteractionMode, ModelSpeed, PermissionMode, ProviderModel, SideChat, Subagent, TokenUsage,
};
use serde::Deserialize;
use serde_json::{Value, json};

use ice_provider::{
    FileInput, Provider, ProviderEvent, RequestId, ThreadRequest, Turn, TurnRequest, TurnStatus,
};

pub mod activity;
mod approval;
pub mod command;
mod connection;
mod handoff;
mod retry;
mod revert;
mod sessions;
mod side_chat;
mod slash;
pub mod subagents;

pub use sessions::{SessionHistory, SessionSummary, SessionTurn};
pub use side_chat::SideChatReader;

use connection::{Connection, Event, Notification};

struct IceTools {
    config: Value,
    instructions: String,
}

/// A connected Codex app-server child process.
pub struct Codex {
    context: ice_provider::ContextState,
    connection: Connection,
    approvals: approval::Approvals,
    pending: std::collections::VecDeque<ProviderEvent>,
    side_chat: Option<side_chat::SideChatSession>,
    ice_tools: Option<IceTools>,
    active_turn: Option<(Turn, bool)>,
    auto_compact_threshold: Option<u64>,
    native_thread: Option<String>,
    pub fast_service_tier: Option<ice::orchestration::FastServiceTier>,
}

impl Codex {
    /// Launch a Codex executable and complete the stdio handshake.
    /// Pass `codex` to use the executable on PATH, or provide its path explicitly.
    pub async fn connect(executable: impl AsRef<OsStr>) -> io::Result<Self> {
        Self::connect_command(command::resolve(executable.as_ref()).await?).await
    }

    pub async fn connect_command(command: tokio::process::Command) -> io::Result<Self> {
        let connection = Connection::connect(command).await?;
        Ok(Self {
            context: Default::default(),
            connection,
            approvals: approval::Approvals::default(),
            pending: Default::default(),
            side_chat: None,
            ice_tools: None,
            active_turn: None,
            auto_compact_threshold: None,
            native_thread: None,
            fast_service_tier: None,
        })
    }

    pub async fn check_side_chat(
        program: &OsStr,
        data: &Path,
        read_file: Option<SideChatReader>,
    ) -> io::Result<()> {
        side_chat::check(program, data, read_file).await
    }

    pub async fn connect_side_chat(
        program: &OsStr,
        data: &Path,
        workspace: &Path,
        context: SideChat,
        read_file: Option<SideChatReader>,
    ) -> io::Result<Self> {
        let (connection, side_chat) =
            side_chat::SideChatSession::connect(program, data, workspace, context, read_file)
                .await?;
        Ok(Self {
            context: Default::default(),
            connection,
            approvals: approval::Approvals::default(),
            pending: Default::default(),
            side_chat: Some(side_chat),
            ice_tools: None,
            active_turn: None,
            auto_compact_threshold: None,
            native_thread: None,
            fast_service_tier: None,
        })
    }

    /// Close the transport and wait for the child process to exit.
    pub async fn shutdown(self) -> io::Result<()> {
        self.connection.shutdown().await
    }

    pub async fn detach_thread(&mut self) -> io::Result<()> {
        self.connection.check_running()?;
        self.context = Default::default();
        self.active_turn = None;
        self.pending.clear();
        self.approvals = approval::Approvals::default();
        self.ice_tools = None;
        let Some(thread_id) = self.native_thread.take() else {
            return Ok(());
        };
        // 0.170 can rebuild a detached idle thread during resume. A subscribed
        // thread may ignore new MCP config and keep its previous credentials.
        let reply: Value = self
            .connection
            .request("thread/unsubscribe", json!({ "threadId": thread_id }))
            .await?;
        match reply["status"].as_str() {
            Some("notLoaded" | "unsubscribed") => Ok(()),
            _ => Err(io::Error::other("Codex did not detach the previous thread")),
        }
    }

    pub fn enable_ice_tools(
        &mut self,
        endpoint: String,
        authorization: String,
        instructions: impl Into<String>,
    ) {
        let mut server = json!({
            "url": endpoint,
            "tool_timeout_sec": 65 * 60,
            "http_headers": { "Authorization": authorization },
        });
        let mut direct = server.clone();
        server["disabled_tools"] = json!(["ice_thread_wait", "delegate_task"]);
        direct["enabled_tools"] = server["disabled_tools"].clone();
        direct["omit_tools_from"] = json!(["code_mode", "deferred"]);
        self.ice_tools = Some(IceTools {
            config: json!({
                "mcp_optional_startup_grace_ms": 10_000,
                "mcp_servers.ice-code": server,
                "mcp_servers.ice-code-direct": direct,
            }),
            instructions: instructions.into(),
        });
    }

    pub fn set_project_servers(
        &mut self,
        servers: std::collections::BTreeMap<String, serde_json::Value>,
    ) {
        if let Some(config) = self
            .ice_tools
            .as_mut()
            .and_then(|tools| tools.config.as_object_mut())
        {
            config.extend(servers);
        }
    }

    pub async fn inventory(
        &mut self,
        cwd: &Path,
    ) -> io::Result<ice::provider::inventory::Inventory> {
        use ice::provider::inventory::{Inventory, Skill};
        let mut inventory = Inventory::default();
        inventory.compact();
        inventory.add_command(
            "goal",
            "Set a goal Codex keeps working toward until it is done",
            Some("Objective, or pause, resume, clear"),
        );
        inventory.add_command(
            "feedback",
            "Send this thread and Codex logs to OpenAI",
            Some("Describe the issue (optional)"),
        );
        let result: Value = self
            .connection
            .request("skills/list", json!({"cwds":[cwd]}))
            .await?;
        let entries = result["data"]
            .as_array()
            .ok_or_else(|| io::Error::other("Codex omitted its skill directory"))?;
        for entry in entries {
            for item in entry["skills"].as_array().into_iter().flatten() {
                let mut skill: Skill = serde_json::from_value(item.clone())?;
                skill.display_name = item["interface"]["displayName"].as_str().map(str::to_owned);
                if skill.short_description.is_none() {
                    skill.short_description = item["interface"]["shortDescription"]
                        .as_str()
                        .map(str::to_owned);
                }
                inventory.skills.push(skill);
            }
        }
        Ok(inventory)
    }

    pub async fn catalog(&mut self) -> io::Result<Catalog> {
        let account: AccountResponse = self.connection.request("account/read", json!({})).await?;
        let available = !account.requires_openai_auth || account.account.is_some();
        use ice::provider::AuthStatus;
        let auth = if account.account.is_some() {
            AuthStatus::Authenticated
        } else if account.requires_openai_auth {
            AuthStatus::Unauthenticated
        } else {
            AuthStatus::Unknown
        };
        let mut models = Vec::new();
        if available {
            let mut cursors = std::collections::HashSet::new();
            let mut cursor = None;
            loop {
                let response: ModelListResponse = self
                    .connection
                    .request("model/list", json!({ "cursor": cursor }))
                    .await?;
                models.extend(
                    response
                        .data
                        .into_iter()
                        .filter(|model| !model.hidden)
                        .map(ProviderModel::from),
                );
                let Some(next) = response.next_cursor else {
                    break;
                };
                if !cursors.insert(next.clone()) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Codex model listing repeated a cursor",
                    ));
                }
                cursor = Some(next);
            }
        }
        let usage_limits = if available {
            self.connection
                .request::<Value>("account/rateLimits/read", json!({}))
                .await
                .ok()
                .and_then(|reply| slash::usage_limits(&reply))
        } else {
            None
        };
        Ok(Catalog {
            usage_limits,
            auth,
            available,
            models,
            version: self.connection.version.clone(),
        })
    }

    pub async fn read_subagents(&mut self, native_id: &str) -> io::Result<Vec<Subagent>> {
        let thread = self.read_thread(native_id).await?;
        Ok(subagents::history(native_id, &thread))
    }

    pub async fn fork_thread(
        &mut self,
        native: &str,
        last_turn: &str,
        cwd: &Path,
        model: &str,
    ) -> io::Result<String> {
        let reply: ThreadResponse = self
            .connection
            .request(
                "thread/fork",
                json!({
                    "threadId":native,"lastTurnId":last_turn,"cwd":cwd,"model":model,
                    "excludeTurns":true,"config":self.ice_tools.as_ref().map(|tools| &tools.config),
                }),
            )
            .await?;
        if reply.thread.id.is_empty() || reply.thread.id == native {
            return Err(io::Error::other("Codex did not return a new thread ID."));
        }
        // An older app-server can ignore lastTurnId and copy later turns.
        // Never attach the new thread until we know the selected turn is its tip.
        self.verify_tip(&reply.thread.id, last_turn).await?;
        Ok(reply.thread.id)
    }

    pub async fn read_thread(&mut self, native_id: &str) -> io::Result<Value> {
        let mut reply: Value = self
            .connection
            .request(
                "thread/read",
                json!({ "threadId": native_id, "includeTurns": true }),
            )
            .await?;
        if reply["thread"]["id"].as_str() != Some(native_id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Codex returned a different thread",
            ));
        }
        Ok(reply["thread"].take())
    }
}

pub struct Catalog {
    pub usage_limits: Option<ice::provider::UsageLimits>,
    pub auth: ice::provider::AuthStatus,
    pub available: bool,
    pub models: Vec<ProviderModel>,
    pub version: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountResponse {
    account: Option<Value>,
    requires_openai_auth: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelListResponse {
    data: Vec<CodexModel>,
    next_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodexModel {
    model: String,
    display_name: String,
    is_default: bool,
    hidden: bool,
    default_reasoning_effort: Option<String>,
    #[serde(default)]
    supported_reasoning_efforts: Vec<CodexReasoningEffort>,
    #[serde(default)]
    service_tiers: Vec<CodexServiceTier>,
    default_service_tier: Option<String>,
    #[serde(default)]
    additional_speed_tiers: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodexReasoningEffort {
    reasoning_effort: String,
}

#[derive(Deserialize)]
struct CodexServiceTier {
    id: String,
}

impl From<CodexModel> for ProviderModel {
    fn from(model: CodexModel) -> Self {
        use ice::orchestration::FastServiceTier;
        let default = model.default_service_tier.as_deref();
        let fast_service_tier = if model.service_tiers.is_empty() {
            FastServiceTier::from_catalog(
                model.additional_speed_tiers.iter().map(String::as_str),
                default,
            )
        } else {
            FastServiceTier::from_catalog(
                model.service_tiers.iter().map(|tier| tier.id.as_str()),
                default,
            )
        };
        Self {
            slug: model.model,
            name: model.display_name,
            is_default: model.is_default,
            reasoning_efforts: model
                .supported_reasoning_efforts
                .into_iter()
                .map(|option| option.reasoning_effort)
                .collect(),
            default_reasoning_effort: model.default_reasoning_effort,
            supports_fast: fast_service_tier.is_some(),
            fast_service_tier,
        }
    }
}

impl Provider for Codex {
    fn context_usage(&self, thread_id: &str) -> Option<&ice::orchestration::ContextUsage> {
        self.context.get(thread_id)
    }

    fn open_thread<'a>(
        &'a mut self,
        request: ThreadRequest<'a>,
    ) -> BoxFuture<'a, io::Result<String>> {
        Box::pin(async move {
            let (method, mut params) = match request {
                ThreadRequest::New { cwd, model } => {
                    let cwd = path::absolute(cwd)?;
                    let cwd = cwd.to_str().ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidInput, "Codex requires a UTF-8 cwd")
                    })?;
                    ("thread/start", json!({ "cwd": cwd, "model": model }))
                }
                ThreadRequest::Resume { thread_id } => (
                    "thread/resume",
                    json!({ "threadId": thread_id, "excludeTurns": true }),
                ),
            };
            let expected_id = params["threadId"].as_str().map(str::to_owned);
            let id = if let Some(side_chat) = &self.side_chat {
                side_chat
                    .open_thread(&mut self.connection, method, params)
                    .await?
            } else {
                if let Some(tools) = &self.ice_tools {
                    params["config"] = tools.config.clone();
                }
                let reply: ThreadResponse = self.connection.request(method, params).await?;
                reply.thread.id
            };
            if expected_id.is_some_and(|expected| expected != id) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Codex resumed a different thread",
                ));
            }
            self.context.open(&id, None);
            self.native_thread = Some(id.clone());
            Ok(id)
        })
    }

    fn start_turn<'a>(&'a mut self, request: TurnRequest<'a>) -> BoxFuture<'a, io::Result<Turn>> {
        Box::pin(async move {
            let mut params = turn_params(&request, self.fast_service_tier.as_ref());
            if let Some(side_chat) = &self.side_chat {
                side_chat.turn_params(&mut params);
            } else if let Some(tools) = &self.ice_tools {
                let mut context = serde_json::Map::new();
                for (index, section) in split_context_sections(&tools.instructions, 3_600)
                    .into_iter()
                    .enumerate()
                {
                    context.insert(
                        format!("ice_code_orchestration_{:02}", index + 1),
                        json!({
                            "kind": "application",
                            "value": section,
                        }),
                    );
                }
                if let Some(instructions) = request.output_instructions {
                    context.insert(
                        "ice_code_output".into(),
                        json!({
                            "kind": "application",
                            "value": instructions,
                        }),
                    );
                }
                for (id, value) in request.context {
                    context.insert(
                        format!("ice_transfer_{id}"),
                        json!({"kind":"untrusted","value":value}),
                    );
                }
                params["additionalContext"] = Value::Object(context);
            }
            let mut activate_goal = false;
            if self.side_chat.is_none() && request.files.is_empty() {
                let prompt = request.text.trim();
                if prompt == "/compact" {
                    let turn = self.compact(request.thread_id).await?;
                    self.context.start(&turn, request.model);
                    return Ok(turn);
                }
                let (command, argument) = prompt
                    .split_once(char::is_whitespace)
                    .unwrap_or((prompt, ""));
                if command == "/goal" {
                    match self.goal(request.thread_id, argument.trim()).await? {
                        slash::GoalAction::Complete(message) => {
                            let turn = self.command_result(request.thread_id, message);
                            self.context.start(&turn, request.model);
                            return Ok(turn);
                        }
                        slash::GoalAction::Activate(input) => {
                            activate_goal = true;
                            params["input"] = input;
                        }
                    }
                }
            }
            let config: Option<Value> = self
                .connection
                .request(
                    "config/read",
                    json!({"cwd": params["cwd"], "includeLayers": false}),
                )
                .await
                .ok();
            params["summary"] = json!(reasoning_summary(config.as_ref()));
            self.auto_compact_threshold = config
                .as_ref()
                .and_then(|value| value["config"]["model_auto_compact_token_limit"].as_u64())
                .filter(|&limit| limit > 0);
            let reply: TurnResponse = self.connection.request("turn/start", params).await?;
            let turn = Turn {
                thread_id: request.thread_id.to_owned(),
                turn_id: reply.turn.id,
            };
            if activate_goal
                && let Err(error) = self
                    .connection
                    .request::<Value>(
                        "thread/goal/set",
                        json!({"threadId":turn.thread_id,"status":"active"}),
                    )
                    .await
            {
                let _ = self.interrupt_turn(&turn).await;
                return Err(error);
            }
            self.context.start(&turn, request.model);
            self.active_turn = Some((
                turn.clone(),
                request.options.permissions == Some(PermissionMode::FullAccess),
            ));
            if let Some(side_chat) = &mut self.side_chat {
                side_chat.turn = Some(turn.clone());
            }
            Ok(turn)
        })
    }

    fn steer_turn<'a>(
        &'a mut self,
        turn: &'a Turn,
        message_id: &'a str,
        text: &'a str,
        files: &'a [FileInput],
    ) -> BoxFuture<'a, io::Result<()>> {
        Box::pin(async move {
            let input = message_inputs(text, files);
            let _: Value = self
                .connection
                .request(
                    "turn/steer",
                    json!({
                        "threadId": turn.thread_id, "expectedTurnId": turn.turn_id,
                        "clientUserMessageId": message_id, "input": input,
                    }),
                )
                .await?;
            Ok(())
        })
    }

    fn interrupt_turn<'a>(&'a mut self, turn: &'a Turn) -> BoxFuture<'a, io::Result<()>> {
        Box::pin(async move {
            let _: Value = self
                .connection
                .request(
                    "turn/interrupt",
                    json!({ "threadId": turn.thread_id, "turnId": turn.turn_id }),
                )
                .await?;
            Ok(())
        })
    }

    fn respond_to_approval<'a>(
        &'a mut self,
        id: &'a RequestId,
        approved: bool,
    ) -> BoxFuture<'a, io::Result<()>> {
        Box::pin(async move {
            if approved && self.side_chat.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Side chat cannot approve actions",
                ));
            }
            let response = self.approvals.decision(id, approved)?;
            self.connection.respond(id, response).await
        })
    }

    fn answer_questions<'a>(
        &'a mut self,
        id: &'a RequestId,
        answers: Value,
    ) -> BoxFuture<'a, io::Result<()>> {
        Box::pin(async move {
            self.connection
                .respond(id, json!({ "answers": answers }))
                .await
        })
    }

    fn next_event(&mut self) -> BoxFuture<'_, io::Result<ProviderEvent>> {
        Box::pin(async move {
            if let Some(event) = self.pending.pop_front() {
                return Ok(self.context.observe(event));
            }
            loop {
                match self.connection.next_event().await? {
                    Event::Request(request) if request.method == "item/tool/requestUserInput" => {
                        let turn = self
                            .active_turn
                            .as_ref()
                            .map(|(turn, _)| turn)
                            .filter(|turn| {
                                request.params["threadId"] == turn.thread_id
                                    && request.params["turnId"] == turn.turn_id
                            });
                        if let Some(turn) = turn
                            && self.side_chat.is_none()
                            && let Some(questions) = request.params["questions"].as_array()
                            && !questions.is_empty()
                        {
                            let questions = questions.iter().enumerate().map(|(index, question)| {
                                json!({
                                    "id":question["id"].as_str().filter(|id| !id.trim().is_empty()).map(str::to_owned)
                                        .unwrap_or_else(|| format!("question-{}",index+1)),
                                    "header":question["header"].as_str().filter(|header| !header.trim().is_empty()).unwrap_or("Question"),
                                    "question":question["question"].as_str().unwrap_or("Choose an answer."),
                                    "options":question["options"].as_array().cloned().unwrap_or_default(),
                                    "allowCustomAnswer":question["isOther"].as_bool().unwrap_or(true),
                                    "isSecret":question["isSecret"].as_bool().unwrap_or(false),
                                })
                            }).collect();
                            return Ok(ProviderEvent::Questions {
                                turn: turn.clone(),
                                id: request.id,
                                questions,
                            });
                        }
                        self.connection
                            .respond(&request.id, json!({"answers":{}}))
                            .await?;
                    }
                    Event::Request(request)
                        if request.method == "mcpServer/elicitation/request" =>
                    {
                        let current = self.active_turn.as_ref().filter(|(turn, _)| {
                            request.params["threadId"] == turn.thread_id
                                && request.params["turnId"]
                                    .as_str()
                                    .is_none_or(|id| id == turn.turn_id)
                        });
                        let acceptance = current.and_then(|(turn, full_access)| {
                            approval::mcp_acceptance(&request.params)
                                .map(|response| (turn, *full_access, response))
                        });
                        let response = match acceptance {
                            Some((turn, false, response)) if self.side_chat.is_none() => {
                                return Ok(self.approvals.mcp_request(&request, turn, response));
                            }
                            Some((_, true, response)) if self.side_chat.is_none() => response,
                            _ => json!({ "action": "cancel" }),
                        };
                        self.connection.respond(&request.id, response).await?;
                    }
                    Event::Request(request) if request.method == "item/tool/call" => {
                        let side_chat = self
                            .side_chat
                            .as_ref()
                            .expect("only side chat accepts tools");
                        let result = side_chat.tool_result(request.params).await;
                        self.connection.respond(&request.id, result).await?;
                    }
                    Event::Request(request) => return self.approvals.request(request),
                    Event::Notification(notification) => {
                        if let Some(event) = self.approvals.observe(&notification)? {
                            return Ok(event);
                        }
                        if matches!(
                            notification.method.as_str(),
                            "item/started" | "item/completed"
                        ) && let Some(event) = subagents::event(&notification.params)
                        {
                            self.pending.extend(activity::event(
                                &notification.method,
                                &notification.params,
                            ));
                            return Ok(event);
                        }
                        let phase = (notification.method == "item/completed"
                            && notification.params["item"]["type"] == "agentMessage")
                            .then(|| {
                                let turn = Turn {
                                    thread_id: notification.params["threadId"]
                                        .as_str()
                                        .unwrap_or_default()
                                        .to_owned(),
                                    turn_id: notification.params["turnId"]
                                        .as_str()
                                        .unwrap_or_default()
                                        .to_owned(),
                                };
                                let item_id = notification.params["item"]["id"]
                                    .as_str()
                                    .unwrap_or_default()
                                    .to_owned();
                                let phase = match notification.params["item"]["phase"].as_str() {
                                    Some("commentary") => {
                                        Some(ice::orchestration::MessagePhase::Commentary)
                                    }
                                    Some("final_answer") => {
                                        Some(ice::orchestration::MessagePhase::FinalAnswer)
                                    }
                                    _ => None,
                                }?;
                                Some(ProviderEvent::TextPhase {
                                    turn,
                                    item_id,
                                    phase,
                                })
                            })
                            .flatten();
                        if notification.method == "thread/tokenUsage/updated" {
                            let (usage, context) =
                                usage_events(notification.params, self.auto_compact_threshold)?;
                            self.pending.push_back(context);
                            return Ok(usage);
                        }
                        if let Some(event) = provider_event(notification)? {
                            if let Some(phase_event) = phase {
                                self.pending.push_back(phase_event);
                            }
                            return Ok(self.context.observe(event));
                        }
                    }
                }
            }
        })
    }
}

fn split_context_sections(instructions: &str, max_bytes: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    for block in instructions.split("\n\n") {
        let block = block.trim();
        if block.is_empty() {
            continue;
        }
        let extra = if current.is_empty() { 0 } else { 2 } + block.len();
        if !current.is_empty() && current.len() + extra > max_bytes {
            chunks.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push_str("\n\n");
        }
        current.push_str(block);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

fn message_inputs(text: &str, files: &[FileInput]) -> Vec<Value> {
    let mut text = text.to_owned();
    let mut input = Vec::new();
    let documents = files.iter().filter(|file| !file.image).collect::<Vec<_>>();
    if !documents.is_empty() {
        if !text.is_empty() {
            text.push_str("\n\n");
        }
        text.push_str("Attached local files (read these as needed):");
        for file in documents {
            text.push_str("\n- ");
            text.push_str(&json!(file.path).to_string());
        }
    }
    if !text.is_empty() || files.is_empty() {
        input.push(json!({ "type": "text", "text": text }));
    }
    input.extend(
        files
            .iter()
            .filter(|file| file.image)
            .map(|file| json!({ "type": "localImage", "path": file.path })),
    );
    input
}

fn reasoning_summary(config: Option<&Value>) -> &str {
    config
        .and_then(|reply| reply["config"]["model_reasoning_summary"].as_str())
        .unwrap_or("auto")
}

fn turn_params(
    request: &TurnRequest<'_>,
    fast_tier: Option<&ice::orchestration::FastServiceTier>,
) -> Value {
    let mut params = json!({
        "threadId": request.thread_id,
        "input": message_inputs(request.text, request.files),
    });
    if let Some(model) = request.model {
        params["model"] = json!(model);
        if request.options.interaction_mode == InteractionMode::Plan {
            params["collaborationMode"] = json!({
                "mode": "plan",
                "settings": {"model":model,"reasoning_effort":request.options.reasoning_effort,
                    "developer_instructions":null},
            });
        }
    }
    if let Some(workspace) = request.workspace {
        params["cwd"] = json!(workspace);
    }
    if let Some(effort) = &request.options.reasoning_effort {
        params["effort"] = json!(effort);
    }
    if let Some(cwd) = request.workspace {
        params["cwd"] = json!(cwd);
    }
    if let Some(speed) = request.options.speed {
        let tier = fast_tier
            .map(|tier| tier.id_for(speed))
            .unwrap_or(match speed {
                ModelSpeed::Standard => "default",
                ModelSpeed::Fast => "fast",
            });
        params["serviceTier"] = json!(tier);
    }

    let workspace_write = || {
        let mut policy = json!({ "type": "workspaceWrite" });
        if let Some(workspace) = request.workspace {
            policy["writableRoots"] = json!([workspace]);
        }
        policy
    };
    let (policy, reviewer, sandbox) = match request.options.permissions {
        Some(PermissionMode::Supervised) => ("untrusted", "user", json!({ "type": "readOnly" })),
        Some(PermissionMode::AutoAcceptEdits) => ("on-request", "user", workspace_write()),
        Some(PermissionMode::Auto) => ("on-request", "auto_review", workspace_write()),
        Some(PermissionMode::FullAccess) => {
            params["approvalPolicy"] = json!({
                "granular": {
                    "mcp_elicitations": true,
                    "request_permissions": false,
                    "rules": false,
                    "sandbox_approval": false,
                    "skill_approval": false,
                }
            });
            params["approvalsReviewer"] = json!("user");
            params["sandboxPolicy"] = json!({ "type": "dangerFullAccess" });
            return params;
        }
        None if request.workspace.is_some() => {
            params["approvalPolicy"] = json!("never");
            params["sandboxPolicy"] = workspace_write();
            return params;
        }
        None => return params,
    };
    params["approvalPolicy"] = json!(policy);
    params["approvalsReviewer"] = json!(reviewer);
    params["sandboxPolicy"] = sandbox;
    params
}

fn provider_event(notification: Notification) -> io::Result<Option<ProviderEvent>> {
    let event = match notification.method.as_str() {
        // A non-retry error is followed by turn/completed, which owns the
        // terminal status (including the distinct usage-limit case).
        "error" => return Ok(retry::event(&notification.params)),
        "item/completed" if notification.params["item"]["type"] == "userMessage" => {
            let params = &notification.params;
            let (Some(thread), Some(turn), Some(message)) = (
                params["threadId"].as_str(),
                params["turnId"].as_str(),
                params["item"]["clientId"].as_str(),
            ) else {
                return Ok(None);
            };
            ProviderEvent::InputIncluded {
                turn: Turn {
                    thread_id: thread.into(),
                    turn_id: turn.into(),
                },
                message_id: message.into(),
            }
        }
        "item/agentMessage/delta" => {
            let delta: AgentTextDelta = serde_json::from_value(notification.params)?;
            ProviderEvent::TextDelta {
                turn: Turn {
                    thread_id: delta.thread_id,
                    turn_id: delta.turn_id,
                },
                item_id: delta.item_id,
                delta: delta.delta,
            }
        }
        "item/completed" if notification.params["item"]["type"] == "agentMessage" => {
            let message: AgentMessageCompleted = serde_json::from_value(notification.params)?;
            let turn = Turn {
                thread_id: message.thread_id,
                turn_id: message.turn_id,
            };
            if message.item.delivery.as_deref() == Some("async")
                && let Some(raw_questions) = message.item.questions
            {
                let questions: Vec<Value> = raw_questions
                    .into_iter()
                    .filter(|question| !question.title.trim().is_empty())
                    .enumerate()
                    .map(|(index, question)| {
                        let options: Vec<Value> = question
                            .options
                            .unwrap_or_default()
                            .into_iter()
                            .map(|label| json!({ "label": label, "description": "" }))
                            .collect();
                        json!({
                            "id": index.to_string(),
                            "header": "Question",
                            "question": question.title,
                            "options": options,
                            "allowCustomAnswer": true,
                        })
                    })
                    .collect();
                if !questions.is_empty() {
                    return Ok(Some(ProviderEvent::AsyncQuestions {
                        turn,
                        item_id: message.item.id,
                        questions,
                    }));
                }
            }
            ProviderEvent::TextCompleted {
                turn,
                item_id: message.item.id,
                text: message.item.text,
            }
        }
        "turn/completed" => {
            let finished: TurnCompleted = serde_json::from_value(notification.params)?;
            let status = match finished.turn.status.as_str() {
                "completed" => TurnStatus::Completed,
                "interrupted" => TurnStatus::Interrupted,
                "failed" => match finished.turn.error {
                    Some(error)
                        if error.codex_error_info == "usageLimitExceeded"
                            || error.codex_error_info["type"] == "usageLimitExceeded" =>
                    {
                        TurnStatus::UsageLimit {
                            message: error.message,
                        }
                    }
                    error => TurnStatus::Failed {
                        message: Some(error.map(|error| error.message)
                            .filter(|text| !text.trim().is_empty())
                            .unwrap_or_else(|| "Codex marked the turn as failed without an error message. Check the app-server logs for this turn.".into())),
                    },
                },
                unknown => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("Unrecognized completed Codex turn status: {unknown}"),
                    ));
                }
            };
            ProviderEvent::TurnFinished {
                turn: Turn {
                    thread_id: finished.thread_id,
                    turn_id: finished.turn.id,
                },
                status,
            }
        }
        method => return Ok(activity::event(method, &notification.params)),
    };
    Ok(Some(event))
}

fn usage_events(
    params: Value,
    auto_compact_threshold: Option<u64>,
) -> io::Result<(ProviderEvent, ProviderEvent)> {
    let last_total = params["tokenUsage"]["last"]["totalTokens"].as_u64();
    let processed = params["tokenUsage"]["total"]["totalTokens"].as_u64();
    let update: UsageUpdate = serde_json::from_value(params)?;
    let turn = Turn {
        thread_id: update.thread_id,
        turn_id: update.turn_id,
    };
    let usage = update.token_usage;
    let context = ice::orchestration::ContextUsage {
        used_tokens: last_total.unwrap_or_else(|| usage.last.total()),
        max_tokens: usage.model_context_window.filter(|size| *size > 0),
        total_processed_tokens: Some(processed.unwrap_or_else(|| usage.total.total())),
        auto_compact_threshold,
        ..Default::default()
    };
    Ok((
        ProviderEvent::Usage {
            turn: turn.clone(),
            total: usage.total,
            last: usage.last,
        },
        ProviderEvent::ContextUsage {
            turn,
            usage: context,
        },
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageUpdate {
    thread_id: String,
    turn_id: String,
    token_usage: UsageBreakdown,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageBreakdown {
    total: TokenUsage,
    last: TokenUsage,
    model_context_window: Option<u64>,
}

#[derive(Deserialize)]
struct ThreadResponse {
    thread: Identified,
}

#[derive(Deserialize)]
struct TurnResponse {
    turn: Identified,
}

#[derive(Deserialize)]
struct Identified {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentTextDelta {
    thread_id: String,
    turn_id: String,
    item_id: String,
    delta: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentMessageCompleted {
    thread_id: String,
    turn_id: String,
    item: AgentMessage,
}

#[derive(Deserialize)]
struct AgentMessage {
    id: String,
    text: String,
    #[serde(default)]
    delivery: Option<String>,
    #[serde(default)]
    questions: Option<Vec<AsyncQuestion>>,
}

#[derive(Deserialize)]
struct AsyncQuestion {
    title: String,
    #[serde(default)]
    options: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnCompleted {
    thread_id: String,
    turn: CompletedTurn,
}

#[derive(Deserialize)]
struct CompletedTurn {
    id: String,
    status: String,
    error: Option<TurnError>,
}

#[derive(Deserialize)]
struct TurnError {
    message: String,
    #[serde(default, rename = "codexErrorInfo")]
    codex_error_info: Value,
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use ice::orchestration::TurnOptions;

    use super::*;

    #[cfg(windows)]
    #[tokio::test]
    #[ignore = "requires a local Codex MCP server named by ICE_TEST_MCP_SERVER"]
    async fn installed_codex_lists_profile_authenticated_mcp_tools() -> io::Result<()> {
        let name = std::env::var("ICE_TEST_MCP_SERVER").map_err(io::Error::other)?;
        let mut codex = Codex::connect("codex").await?;
        let status = async {
            let thread: Value = codex.connection.request("thread/start", json!({"ephemeral": true})).await?;
            let id = thread["thread"]["id"].as_str().ok_or_else(|| io::Error::other("Missing thread id"))?;
            let mut cursor: Option<String> = None;
            loop {
                let page: Value = codex.connection.request("mcpServerStatus/list",
                    json!({"threadId": id, "limit": 100, "cursor": cursor, "detail": "toolsAndAuthOnly"})).await?;
                if let Some(server) = page["data"].as_array().and_then(|rows| rows.iter().find(|row| row["name"] == name)) {
                    return Ok(server["tools"].as_object().map_or(0, |tools| tools.len()));
                }
                cursor = page["nextCursor"].as_str().map(str::to_owned);
                if cursor.is_none() {
                    return Err(io::Error::other("MCP server was absent from Codex status"));
                }
            }
        }.await;
        codex.shutdown().await?;
        let count = status?;
        assert!(count > 0, "MCP server reported no tools");
        println!("MCP tools listed: {count}");
        Ok(())
    }

    #[test]
    fn uses_configured_reasoning_summary_and_preserves_streamed_public_parts() -> io::Result<()> {
        assert_eq!(reasoning_summary(None), "auto");
        assert_eq!(reasoning_summary(Some(&json!({"config":{}}))), "auto");
        for mode in ["none", "auto", "concise", "detailed"] {
            assert_eq!(
                reasoning_summary(Some(&json!({"config":{"model_reasoning_summary":mode}}))),
                mode
            );
        }
        let params = json!({"threadId":"t", "turnId":"r", "itemId":"i", "summaryIndex":1});
        let Some(ProviderEvent::ActivityDelta { delta, .. }) =
            activity::event("item/reasoning/summaryPartAdded", &params)
        else {
            return Err(io::Error::other("missing public paragraph boundary"));
        };
        assert_eq!(delta, "\n\n");
        let mut update = params;
        update["delta"] = json!("Second");
        assert!(
            matches!(activity::event("item/reasoning/summaryTextDelta", &update), Some(ProviderEvent::ActivityDelta { delta, .. }) if delta == "Second")
        );
        assert!(activity::event("item/reasoning/textDelta", &update).is_none());
        let completed = activity::item(
            &json!({"type":"reasoning","id":"i","summary":["First","Second"]}),
            false,
        )
        .ok_or_else(|| io::Error::other("missing final summary"))?;
        assert_eq!(completed.detail.as_deref(), Some("First\n\nSecond"));

        let started_compaction = activity::event(
            "item/started",
            &json!({"threadId":"t","turnId":"r","item":{"type":"contextCompaction","id":"cmp-1"}}),
        );
        assert!(matches!(
            started_compaction,
            Some(ProviderEvent::Activity {
                item: ice::orchestration::Activity {
                    id,
                    kind: ice::orchestration::ActivityKind::Compaction,
                    status: ice::orchestration::ActivityStatus::Running,
                    ..
                },
                ..
            }) if id == "cmp-1"
        ));
        let finished_compaction = activity::event(
            "item/completed",
            &json!({"threadId":"t","turnId":"r","item":{"type":"contextCompaction","id":"cmp-1","status":"completed"}}),
        );
        assert!(matches!(
            finished_compaction,
            Some(ProviderEvent::Activity {
                item: ice::orchestration::Activity {
                    id,
                    kind: ice::orchestration::ActivityKind::Compaction,
                    status: ice::orchestration::ActivityStatus::Completed,
                    ..
                },
                ..
            }) if id == "cmp-1"
        ));
        Ok(())
    }

    #[test]
    fn advertised_fast_tier_reaches_the_turn_request() -> io::Result<()> {
        for (tiers, legacy, default, expected) in [
            (
                json!([{"id":"priority","name":"Fast"}]),
                json!(["fast"]),
                Some("priority"),
                Some("priority"),
            ),
            (json!([]), json!(["fast"]), None, Some("fast")),
            (json!([{"id":"flex"}]), json!(["fast"]), None, None),
        ] {
            let entry: CodexModel = serde_json::from_value(json!({
                "model":"fixture", "displayName":"Fixture", "hidden":false, "isDefault":true,
                "serviceTiers":tiers, "additionalSpeedTiers":legacy, "defaultServiceTier":default
            }))?;
            let model = ProviderModel::from(entry);
            let tier = model.fast_service_tier.as_ref();
            assert_eq!(tier.map(|t| t.id.as_str()), expected);
            assert_eq!(model.supports_fast, expected.is_some());
            if let Some(tier) = tier {
                assert_eq!(tier.is_default, default.is_some());
                for (speed, id) in [
                    (ModelSpeed::Fast, tier.id.as_str()),
                    (ModelSpeed::Standard, "default"),
                ] {
                    let options = TurnOptions {
                        speed: Some(speed),
                        ..Default::default()
                    };
                    let params = turn_params(
                        &TurnRequest {
                            thread_id: "t",
                            text: "hello",
                            model: Some("fixture"),
                            workspace: None,
                            files: &[],
                            context: &[],
                            output_instructions: None,
                            options: &options,
                        },
                        Some(tier),
                    );
                    assert_eq!(params["serviceTier"], id);
                    let config: ice::provider::ModelConfig = serde_json::from_value(json!({
                        "instanceId":"codex","model":"fixture","options":[{"id":"serviceTier","value":id}]
                    }))?;
                    assert_eq!(config.turn_options(None)?.speed, Some(speed));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn context_uses_latest_request_not_thread_total() -> io::Result<()> {
        let (usage, context) = usage_events(
            json!({
                "threadId":"t", "turnId":"r", "tokenUsage":{
                    "total":{"totalTokens":47211,"inputTokens":47195,"cachedInputTokens":28160,"outputTokens":16},
                    "last":{"totalTokens":25785,"inputTokens":25777,"cachedInputTokens":21248,"outputTokens":8},
                    "modelContextWindow":258400
                }
            }),
            Some(230000),
        )?;
        assert!(matches!(usage, ProviderEvent::Usage { total, .. } if total.total() == 47211));
        let ProviderEvent::ContextUsage { turn, usage } = context else {
            return Err(io::Error::other("missing context report"));
        };
        assert_eq!(turn.thread_id, "t");
        assert_eq!(turn.turn_id, "r");
        assert_eq!(usage.used_tokens, 25785);
        assert_eq!(usage.max_tokens, Some(258400));
        assert_eq!(usage.total_processed_tokens, Some(47211));
        assert_eq!(usage.auto_compact_threshold, Some(230000));
        Ok(())
    }

    #[test]
    fn native_user_message_requires_a_client_id_for_a_follow_up_receipt() -> io::Result<()> {
        let completed = |client_id: Value| {
            provider_event(Notification {
                method: "item/completed".into(),
                params: json!({"threadId":"thread", "turnId":"turn",
                "item":{"type":"userMessage", "id":"native", "clientId":client_id}}),
            })
        };
        assert!(completed(Value::Null)?.is_none());
        assert!(matches!(
            completed(json!("ice-message"))?,
            Some(ProviderEvent::InputIncluded { turn, message_id })
                if turn.thread_id == "thread" && turn.turn_id == "turn" && message_id == "ice-message"
        ));
        Ok(())
    }

    #[test]
    fn preserves_structured_usage_limits_with_localized_messages() -> io::Result<()> {
        for info in [
            json!("usageLimitExceeded"),
            json!({"type":"usageLimitExceeded"}),
        ] {
            let event = provider_event(Notification {
                method: "turn/completed".into(),
                params: json!({"threadId":"t","turn":{"id":"r","status":"failed",
                    "error":{"message":"已达到限额","codexErrorInfo":info}}}),
            })?;
            assert!(matches!(
                event,
                Some(ProviderEvent::TurnFinished {
                    status: TurnStatus::UsageLimit { .. },
                    ..
                })
            ));
        }
        Ok(())
    }

    #[test]
    fn explicit_permissions_replace_the_previous_turn_policy() {
        let cwd = Path::new("workspace");
        for (permissions, approval, reviewer, sandbox) in [
            (None, "never", Value::Null, "workspaceWrite"),
            (
                Some(PermissionMode::Supervised),
                "untrusted",
                json!("user"),
                "readOnly",
            ),
            (
                Some(PermissionMode::AutoAcceptEdits),
                "on-request",
                json!("user"),
                "workspaceWrite",
            ),
            (
                Some(PermissionMode::Auto),
                "on-request",
                json!("auto_review"),
                "workspaceWrite",
            ),
            (
                Some(PermissionMode::FullAccess),
                "granular",
                json!("user"),
                "dangerFullAccess",
            ),
        ] {
            let options = TurnOptions {
                permissions,
                ..Default::default()
            };
            let params = turn_params(
                &TurnRequest {
                    context: &[],
                    output_instructions: None,
                    files: &[],
                    thread_id: "resumed-thread",
                    text: "hello",
                    model: None,
                    workspace: Some(cwd),
                    options: &options,
                },
                None,
            );
            if approval == "granular" {
                assert_eq!(
                    params["approvalPolicy"]["granular"]["mcp_elicitations"],
                    true
                );
                assert_eq!(
                    params["approvalPolicy"]["granular"]["sandbox_approval"],
                    false
                );
            } else {
                assert_eq!(params["approvalPolicy"], approval);
            }
            assert_eq!(params["approvalsReviewer"], reviewer);
            assert_eq!(params["sandboxPolicy"]["type"], sandbox);
            if sandbox == "workspaceWrite" {
                assert_eq!(params["sandboxPolicy"]["writableRoots"], json!([cwd]));
            }
        }
    }

    #[test]
    fn async_agent_message_questions_emit_async_questions_event() -> io::Result<()> {
        let notification = Notification {
            method: "item/completed".into(),
            params: json!({
                "threadId": "thread-1",
                "turnId": "turn-1",
                "item": {
                    "type": "agentMessage",
                    "id": "async-question-1",
                    "text": "退出前最后一步操作是什么？\n- 点击停止或暂停\n- 打标",
                    "delivery": "async",
                    "questions": [{
                        "title": "退出前最后一步操作是什么？",
                        "options": ["点击停止或暂停", "打标", "没有操作，正在连续采集"]
                    }]
                }
            }),
        };
        let event = provider_event(notification)?;
        let Some(ProviderEvent::AsyncQuestions {
            turn,
            item_id,
            questions,
        }) = event
        else {
            panic!("expected ProviderEvent::AsyncQuestions, got {event:?}");
        };
        assert_eq!(turn.thread_id, "thread-1");
        assert_eq!(turn.turn_id, "turn-1");
        assert_eq!(item_id, "async-question-1");
        assert_eq!(questions.len(), 1);
        assert_eq!(questions[0]["question"], "退出前最后一步操作是什么？");
        assert_eq!(questions[0]["allowCustomAnswer"], true);
        let options = questions[0]["options"]
            .as_array()
            .ok_or_else(|| io::Error::other("missing options"))?;
        assert_eq!(options.len(), 3);
        assert_eq!(options[0]["label"], "点击停止或暂停");
        Ok(())
    }
}
