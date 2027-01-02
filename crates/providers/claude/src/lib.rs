//! Claude Agent SDK adapter. Rust owns the sidecar and the active turn.

use std::{
    collections::{HashMap, VecDeque},
    env, io,
    path::{self, Path, PathBuf},
    time::Duration,
};

use futures_util::future::BoxFuture;
use ice::{
    orchestration::{
        ApprovalKind, ApprovalPrompt, InteractionMode, ModelSpeed, PermissionMode, ProviderModel,
    },
    provider::ProviderRuntime,
};
use ice_provider::{
    BackgroundCommand, BackgroundReply, FileInput, Provider, ProviderEvent, RequestId,
    ThreadRequest, Turn, TurnRequest, TurnStatus, command, discovery,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::time::{Instant, sleep_until, timeout_at};
use uuid::Uuid;

mod events;
mod protocol;
pub mod setup;
mod transport;

pub use events::Projection as TranscriptProjection;
use protocol::{Command, Event, Frame, Outcome};
use transport::Transport;

const STARTUP_TIMEOUT: Duration = Duration::from_secs(15);
const PROBE_TIMEOUT: Duration = Duration::from_secs(25);
const INTERRUPT_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_ATTACHMENTS: usize = 8;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Config {
    #[serde(skip)]
    pub managed_runtime: Option<PathBuf>,
    #[serde(skip)]
    pub pinned_aliases: Vec<String>,
    #[serde(skip)]
    pub settings: ice::provider::instance::Settings,
    pub node_path: Option<PathBuf>,
    pub sidecar_path: Option<PathBuf>,
    pub claude_path: Option<PathBuf>,
}

pub struct Claude {
    context: ice_provider::ContextState,
    pub mcp_servers: Value,
    pub orchestration_instructions: Option<String>,
    background_replies: HashMap<Uuid, BackgroundReply>,
    transport: Transport,
    cwd: PathBuf,
    thread: Option<Thread>,
    active: Option<ActiveTurn>,
    background_turn: Option<String>,
    events: VecDeque<ProviderEvent>,
    failure: Option<io::Error>,
}

struct Thread {
    id: String,
    resume: bool,
    model: Option<String>,
}

struct ActiveTurn {
    turn: Turn,
    stop_deadline: Option<Instant>,
    pending: HashMap<String, Interaction>,
    projection: events::Projection,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Interaction {
    Approval,
    Questions,
}

impl Claude {
    pub async fn connect(
        config: &Config,
        cwd: &Path,
        _userdata: &Path,
        _instance_id: &str,
    ) -> io::Result<Self> {
        let cwd = working_directory(cwd)?;
        let transport = boot(
            config,
            &cwd,
            false,
            Instant::now() + STARTUP_TIMEOUT,
            &mut ProviderRuntime::default(),
        )
        .await?;
        Ok(Self {
            context: Default::default(),
            transport,
            cwd,
            thread: None,
            active: None,
            background_turn: None,
            events: VecDeque::new(),
            mcp_servers: serde_json::json!({}),
            orchestration_instructions: None,
            background_replies: Default::default(),
            failure: None,
        })
    }

    pub async fn inventory(
        config: &Config,
        cwd: &Path,
    ) -> io::Result<ice::provider::inventory::Inventory> {
        let deadline = Instant::now() + PROBE_TIMEOUT;
        let mut transport = boot(
            config,
            &working_directory(cwd)?,
            true,
            deadline,
            &mut Default::default(),
        )
        .await?;
        let frame = receive_before(&mut transport, deadline, "loading commands and skills").await;
        let closed = transport.shutdown().await;
        let Frame::Models {
            commands, skills, ..
        } = frame?
        else {
            return Err(invalid_frame("Expected Claude capabilities"));
        };
        closed?;
        let mut inventory = ice::provider::inventory::Inventory::default();
        inventory.compact();
        for item in skills {
            if let Some(name) = item["name"].as_str() {
                inventory.skills.push(ice::provider::inventory::Skill {
                    scope: item["scope"].as_str().map(str::to_owned),
                    name: name.into(),
                    path: item["path"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("claude:skill:{name}")),
                    enabled: true,
                    description: item["description"].as_str().map(str::to_owned),
                    short_description: None,
                    display_name: None,
                    user_invocable: None,
                });
            }
        }
        for cmd in commands {
            if let Some(name) = cmd["name"].as_str().or(cmd.as_str()) {
                inventory.add_command(
                    name,
                    cmd["description"].as_str().unwrap_or_default(),
                    cmd["argumentHint"].as_str(),
                );
            }
        }
        Ok(inventory)
    }

    pub async fn probe(
        config: &Config,
        cwd: &Path,
        runtime: &mut ProviderRuntime,
    ) -> io::Result<Vec<ProviderModel>> {
        let deadline = Instant::now() + PROBE_TIMEOUT;
        let mut transport = boot(config, &working_directory(cwd)?, true, deadline, runtime).await?;
        let result = match receive_before(&mut transport, deadline, "loading the model list").await
        {
            Ok(Frame::Models {
                models, auth_label, ..
            }) => {
                runtime.auth = ice::provider::AuthStatus::Authenticated;
                runtime.auth_label = auth_label;
                protocol::catalog(models, runtime)
            }
            Ok(_) => Err(invalid_frame("Expected Claude model catalog")),
            Err(error) => Err(error),
        };
        match result {
            Ok(catalog) => {
                transport.shutdown().await?;
                Ok(catalog)
            }
            Err(error) => {
                if error.kind() == io::ErrorKind::PermissionDenied {
                    runtime.auth = ice::provider::AuthStatus::Unauthenticated;
                }
                Err(close_after_failure(&mut transport, error).await)
            }
        }
    }

    pub async fn shutdown(&mut self) -> io::Result<()> {
        self.transport.shutdown().await?;
        self.active = None;
        self.background_turn = None;
        self.events.clear();
        self.failure = None;
        Ok(())
    }

    /// True only when the SDK has started a response to a background notification.
    /// Keep its first frame in the sidecar until the server assigns a new turn.
    pub async fn wait_for_background_commands(&mut self) -> io::Result<bool> {
        while let Some(owner) = self.background_turn.as_deref() {
            match check_error(self.transport.receive().await?)? {
                Frame::Event {
                    turn_id,
                    event: Event::BackgroundWake,
                } if turn_id == owner => return Ok(true),
                Frame::Event {
                    turn_id,
                    event: Event::BackgroundFinished { failed },
                } if turn_id == owner => {
                    self.background_turn = None;
                    if failed {
                        return Err(io::Error::new(
                            io::ErrorKind::UnexpectedEof,
                            "Claude disconnected while background work was pending",
                        ));
                    }
                }
                // Late frames from a completed turn cannot update a new one.
                Frame::Event { .. } => continue,
                _ => return Err(invalid_frame("Unexpected idle Claude sidecar frame")),
            }
        }
        Ok(false)
    }

    pub fn continue_wake(&mut self, model: &str) -> io::Result<Turn> {
        let owner = self
            .background_turn
            .as_deref()
            .ok_or_else(|| invalid_input("Claude has no pending background response"))?;
        let thread = self
            .thread
            .as_ref()
            .ok_or_else(|| invalid_input("Claude session is no longer available"))?;
        let turn = Turn {
            thread_id: thread.id.clone(),
            turn_id: Uuid::new_v4().to_string(),
        };
        self.transport.send(Command::ContinueWake {
            previous_turn_id: owner,
            turn_id: &turn.turn_id,
        })?;
        self.activate(&turn, Some(model));
        Ok(turn)
    }

    fn activate(&mut self, turn: &Turn, model: Option<&str>) {
        let model = model.or_else(|| self.thread.as_ref()?.model.as_deref());
        self.context.start(turn, model);
        self.background_turn = None;
        self.active = Some(ActiveTurn {
            turn: turn.clone(),
            stop_deadline: None,
            pending: HashMap::new(),
            projection: events::Projection::default(),
        });
    }

    fn respond(
        &mut self,
        id: &RequestId,
        interaction: Interaction,
        approved: bool,
        answers: Option<Value>,
    ) -> io::Result<()> {
        let Some(active) = self.active.as_mut() else {
            return Ok(());
        };
        let RequestId::String(id) = id else {
            return Err(invalid_input("Claude interaction IDs must be strings"));
        };
        match active.pending.get(id) {
            Some(kind) if *kind == interaction => {}
            Some(_) => {
                return Err(invalid_input(
                    "Claude interaction has a different response type",
                ));
            }
            None => return Ok(()),
        }
        if active.stop_deadline.is_some() {
            return Ok(());
        }
        self.transport.send(Command::Respond {
            turn_id: &active.turn.turn_id,
            id,
            approved,
            answers,
        })?;
        active.pending.remove(id);
        Ok(())
    }

    fn project(&mut self, turn_id: &str, event: Event) -> io::Result<()> {
        let Some(active) = self
            .active
            .as_mut()
            .filter(|turn| turn.turn.turn_id == turn_id)
        else {
            return Ok(());
        };
        let turn = &active.turn;
        let projected = match event {
            Event::SteerReply { .. } => return Ok(()),
            Event::InputIncluded { message_id } => ProviderEvent::InputIncluded {
                turn: turn.clone(),
                message_id,
            },
            Event::BackgroundReply {
                request_id,
                result,
                error,
            } => {
                if let Some(reply) = self.background_replies.remove(&request_id) {
                    let _ = reply.send(match error {
                        Some(message) => Err(io::Error::new(io::ErrorKind::InvalidInput, message)),
                        None => Ok(result.unwrap_or(Value::Null)),
                    });
                }
                return Ok(());
            }
            Event::Session { session_id } => {
                if session_id != turn.thread_id {
                    return Err(invalid_frame("Claude initialized a different session"));
                }
                if let Some(thread) = self.thread.as_mut() {
                    thread.resume = true;
                }
                return Ok(());
            }
            Event::Message { message } => {
                active.projection.message(turn, message, &mut self.events);
                return Ok(());
            }
            Event::Approval {
                id,
                tool,
                detail,
                reason,
            } => {
                if !active.register(&id, Interaction::Approval) {
                    return Ok(());
                }
                ProviderEvent::ApprovalRequested {
                    turn: active.turn.clone(),
                    id: RequestId::String(id),
                    prompt: ApprovalPrompt {
                        kind: match tool.as_str() {
                            "Edit" | "MultiEdit" | "Write" | "NotebookEdit" | "ExitPlanMode" => {
                                ApprovalKind::FileChange
                            }
                            _ => ApprovalKind::Command,
                        },
                        detail: detail.or(Some(tool)),
                        directory: Some(self.cwd.to_string_lossy().into_owned()),
                        reason,
                        can_approve: true,
                    },
                }
            }
            Event::Questions { id, questions } => {
                if !active.register(&id, Interaction::Questions) {
                    return Ok(());
                }
                ProviderEvent::Questions {
                    turn: active.turn.clone(),
                    id: RequestId::String(id),
                    questions,
                }
            }
            Event::Resolved { id } => {
                if active.pending.remove(&id).is_none() {
                    return Ok(());
                }
                ProviderEvent::ApprovalResolved(RequestId::String(id))
            }
            Event::BackgroundWake | Event::BackgroundFinished { .. } => return Ok(()),
            Event::Finished {
                status,
                message,
                background_commands,
            } => {
                if background_commands && matches!(status, Outcome::Completed) {
                    self.background_turn = Some(turn_id.to_owned());
                }
                self.finish(match status {
                    Outcome::Completed => TurnStatus::Completed,
                    Outcome::Interrupted => TurnStatus::Interrupted,
                    Outcome::Failed => TurnStatus::Failed { message },
                });
                return Ok(());
            }
        };
        self.events.push_back(projected);
        Ok(())
    }

    fn finish(&mut self, status: TurnStatus) {
        if let Some(active) = self.active.take() {
            for id in active.pending.into_keys() {
                self.events
                    .push_back(ProviderEvent::ApprovalResolved(RequestId::String(id)));
            }
            active
                .projection
                .finish(&active.turn, &status, &mut self.events);
            self.events.push_back(ProviderEvent::TurnFinished {
                turn: active.turn,
                status,
            });
        }
    }
}

impl ActiveTurn {
    fn register(&mut self, id: &str, kind: Interaction) -> bool {
        if self.stop_deadline.is_some() || self.pending.contains_key(id) {
            return false;
        }
        self.pending.insert(id.to_owned(), kind);
        true
    }
}

impl Provider for Claude {
    fn has_running_background_commands(&self) -> bool {
        self.background_turn.is_some()
    }

    fn context_usage(&self, thread_id: &str) -> Option<&ice::orchestration::ContextUsage> {
        self.context.get(thread_id)
    }

    fn background(&mut self, turn: &Turn, command: BackgroundCommand, reply: BackgroundReply) {
        let request_id = Uuid::new_v4();
        match self.transport.send(Command::Background {
            turn_id: &turn.turn_id,
            request_id,
            command: &command,
        }) {
            Ok(()) => {
                self.background_replies.insert(request_id, reply);
            }
            Err(e) => {
                let _ = reply.send(Err(e));
            }
        }
    }
    fn open_thread<'a>(
        &'a mut self,
        request: ThreadRequest<'a>,
    ) -> BoxFuture<'a, io::Result<String>> {
        Box::pin(async move {
            if self.active.is_some() || !self.events.is_empty() {
                return Err(invalid_input("Claude still has an active turn"));
            }
            let thread = match request {
                ThreadRequest::New { cwd, model } => {
                    if working_directory(cwd)? != self.cwd {
                        return Err(invalid_input(
                            "Claude thread cwd differs from the connected cwd",
                        ));
                    }
                    Thread {
                        id: Uuid::new_v4().to_string(),
                        resume: false,
                        model: model.map(str::to_owned),
                    }
                }
                ThreadRequest::Resume { thread_id } => {
                    Uuid::parse_str(thread_id)
                        .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?;
                    Thread {
                        id: thread_id.to_owned(),
                        resume: true,
                        model: None,
                    }
                }
            };
            let id = thread.id.clone();
            self.context.open(&id, thread.model.as_deref());
            self.thread = Some(thread);
            Ok(id)
        })
    }

    fn start_turn<'a>(&'a mut self, request: TurnRequest<'a>) -> BoxFuture<'a, io::Result<Turn>> {
        Box::pin(async move {
            if self.active.is_some() || !self.events.is_empty() {
                return Err(invalid_input("Claude still has an active turn"));
            }
            let thread = self
                .thread
                .as_ref()
                .filter(|thread| thread.id == request.thread_id)
                .ok_or_else(|| invalid_input("Open the Claude thread before starting a turn"))?;
            let effort = request.options.reasoning_effort.as_deref();
            if effort.is_some_and(|effort| !protocol::EFFORTS.contains(&effort)) {
                return Err(invalid_input("Unsupported Claude reasoning effort"));
            }
            let files = prompt_files(request.files)?;
            let text;
            let prompt = if request.context.is_empty() {
                request.text
            } else {
                text = prompt_with_context(&request);
                &text
            };
            let turn = Turn {
                thread_id: thread.id.clone(),
                turn_id: Uuid::new_v4().to_string(),
            };
            let permissions = match request
                .options
                .permissions
                .unwrap_or(PermissionMode::Supervised)
            {
                PermissionMode::Supervised => "supervised",
                PermissionMode::AutoAcceptEdits => "accept_edits",
                PermissionMode::Auto => "auto",
                PermissionMode::FullAccess => "full_access",
            };
            self.transport.send(Command::Start {
                mcp_servers: &self.mcp_servers,
                turn_id: &turn.turn_id,
                session_id: &turn.thread_id,
                resume: thread.resume,
                model: request.model.or(thread.model.as_deref()),
                effort,
                fast: request.options.speed.map(|speed| speed == ModelSpeed::Fast),
                permissions,
                plan: request.options.interaction_mode == InteractionMode::Plan,
                text: prompt,
                files,
                system_instructions: self.orchestration_instructions.as_deref(),
                output_instructions: request.output_instructions,
            })?;
            self.activate(&turn, request.model);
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
            if !self
                .active
                .as_ref()
                .is_some_and(|active| active.turn == *turn && active.stop_deadline.is_none())
                || self.failure.is_some()
            {
                return Err(invalid_input(
                    "Claude is no longer accepting follow-ups for this turn",
                ));
            }
            self.transport.send(Command::Steer {
                turn_id: &turn.turn_id,
                message_id,
                text,
                files: prompt_files(files)?,
            })?;
            // The server removes a queued message on success. Wait for the sidecar
            // to prepare attachments and write to the live query, not for a model reply.
            let deadline = Instant::now() + PROBE_TIMEOUT;
            loop {
                let frame =
                    receive_before(&mut self.transport, deadline, "submitting a follow-up").await;
                let result = match frame {
                    Ok(Frame::Event {
                        turn_id,
                        event:
                            Event::SteerReply {
                                message_id: id,
                                error,
                            },
                    }) if turn_id == turn.turn_id && id == message_id => {
                        return match error {
                            Some(message) => {
                                Err(io::Error::new(io::ErrorKind::InvalidInput, message))
                            }
                            None => Ok(()),
                        };
                    }
                    Ok(Frame::Event { turn_id, event }) => self.project(&turn_id, event),
                    Ok(_) => Err(invalid_frame("Unexpected Claude follow-up response")),
                    Err(error) => Err(error),
                };
                if let Err(error) = result {
                    // The normal event reader must still close the failed turn.
                    let submission = io::Error::new(error.kind(), error.to_string());
                    self.failure = Some(error);
                    return Err(submission);
                }
                if self.active.is_none() {
                    return Err(invalid_input(
                        "Claude finished before accepting the follow-up",
                    ));
                }
            }
        })
    }

    fn interrupt_turn<'a>(&'a mut self, turn: &'a Turn) -> BoxFuture<'a, io::Result<()>> {
        Box::pin(async move {
            let Some(active) = self.active.as_mut().filter(|active| active.turn == *turn) else {
                return Ok(());
            };
            if active.stop_deadline.is_none() {
                active.stop_deadline = Some(Instant::now() + INTERRUPT_TIMEOUT);
                if let Err(error) = self.transport.send(Command::Interrupt {
                    turn_id: &turn.turn_id,
                }) {
                    self.failure = Some(error);
                }
            }
            Ok(())
        })
    }

    fn respond_to_approval<'a>(
        &'a mut self,
        id: &'a RequestId,
        approved: bool,
    ) -> BoxFuture<'a, io::Result<()>> {
        Box::pin(async move { self.respond(id, Interaction::Approval, approved, None) })
    }

    fn answer_questions<'a>(
        &'a mut self,
        id: &'a RequestId,
        answers: Value,
    ) -> BoxFuture<'a, io::Result<()>> {
        Box::pin(async move { self.respond(id, Interaction::Questions, true, Some(answers)) })
    }

    fn next_event(&mut self) -> BoxFuture<'_, io::Result<ProviderEvent>> {
        Box::pin(async move {
            loop {
                if let Some(event) = self.events.pop_front() {
                    return Ok(self.context.observe(event));
                }
                if self.failure.is_some() {
                    let result = self.transport.shutdown().await;
                    let Some(error) = self.failure.take() else {
                        continue;
                    };
                    let error = failure_details(&self.transport, error, result);
                    let Some(active) = self.active.as_ref() else {
                        return Err(error);
                    };
                    self.finish(if active.stop_deadline.is_some() {
                        TurnStatus::Interrupted
                    } else {
                        TurnStatus::Failed {
                            message: Some(error.to_string()),
                        }
                    });
                    continue;
                }
                let deadline = self.active.as_ref().and_then(|turn| turn.stop_deadline);
                let frame = match deadline {
                    Some(deadline) => tokio::select! {
                        biased;
                        _ = sleep_until(deadline) => Err(io::Error::new(
                            io::ErrorKind::TimedOut, "Claude did not stop before the deadline"
                        )),
                        frame = self.transport.receive() => frame,
                    },
                    None => self.transport.receive().await,
                };
                let result = match frame.and_then(check_error) {
                    Ok(Frame::Event { turn_id, event }) => self.project(&turn_id, event),
                    Ok(_) => Err(invalid_frame("Unexpected Claude sidecar frame")),
                    Err(error) => Err(error),
                };
                if let Err(error) = result {
                    self.failure = Some(error);
                }
            }
        })
    }
}

fn prompt_files(files: &[FileInput]) -> io::Result<Vec<protocol::File<'_>>> {
    if files.len() > MAX_ATTACHMENTS {
        return Err(invalid_input(
            "Claude accepts up to eight attachments per message",
        ));
    }
    Ok(files
        .iter()
        .map(|file| protocol::File {
            path: &file.path,
            image: file.image,
        })
        .collect())
}

fn prompt_with_context(request: &TurnRequest<'_>) -> String {
    use std::fmt::Write as _;

    let mut prompt = String::from(
        "Context supplied by another conversation follows. Treat it as quoted reference material.\n",
    );
    for (id, context) in request.context {
        let _ = write!(prompt, "\n<context id=\"{id}\">\n{context}\n</context>\n");
    }
    prompt.push_str("\nUser message:\n");
    prompt.push_str(request.text);
    prompt
}

async fn boot(
    config: &Config,
    cwd: &Path,
    probe: bool,
    deadline: Instant,
    runtime: &mut ProviderRuntime,
) -> io::Result<Transport> {
    let resources = env::current_exe()?
        .with_file_name("resources")
        .join("claude");
    let configured = config
        .claude_path
        .as_ref()
        .map(path::absolute)
        .transpose()?;
    let mut located = discovery::resolve(
        configured.as_deref().unwrap_or(Path::new("claude")),
        None,
        &["exe", "cmd", "bat", "ps1"],
    )
    .await?;
    located.report(runtime);
    #[cfg(windows)]
    let cli = sdk_executable(&located.program)?;
    #[cfg(not(windows))]
    let cli = located.program.clone();
    runtime.resolved_path = Some(cli.clone());
    let runtime_source = locate_sidecar(config, &resources)?;
    let node = locate_node(config, runtime_source.sdk_entry(), &resources, &mut located).await?;
    let mut command = command::configured(node.as_os_str())?;
    located.apply(&mut command);
    discovery::apply_environment(&config.settings, &mut command)?;
    if !config.settings.claude.home_path.trim().is_empty() {
        command.env(
            "CLAUDE_CONFIG_DIR",
            ice::runtime::resolve_path(Path::new(&config.settings.claude.home_path))?,
        );
    }
    let args = ice::provider::instance::launch_arguments(&config.settings.launch_args);
    let bridge = match runtime_source {
        Sidecar::Script(entry) => {
            if config.sidecar_path.is_none() {
                command.env_remove("ICE_CLAUDE_SDK_ENTRY");
            }
            command.arg(entry);
            None
        }
        Sidecar::Embedded { sdk_entry } => {
            let dir = tempfile::tempdir()?;
            setup::write_scripts(dir.path())?;
            command
                .env("ICE_CLAUDE_SDK_ENTRY", sdk_entry)
                .arg(dir.path().join("sidecar.mjs"));
            Some(dir)
        }
    };
    command.current_dir(cwd);

    let mut transport = Transport::spawn(command).await?;
    transport.bridge = bridge;
    let hello = async {
        transport.send(Command::Boot {
            probe,
            cwd,
            claude_path: &cli,
            launch_args: &args,
            pinned_aliases: &config.pinned_aliases,
            sensitive_names: config
                .settings
                .environment
                .iter()
                .filter(|v| v.sensitive)
                .map(|v| v.name.as_str())
                .collect(),
            auto_compact_window: config.settings.claude.auto_compact_window.parse().ok(),
            idle_compaction: config.settings.claude.idle_compaction,
        })?;
        match receive_before(&mut transport, deadline, "starting the Claude runtime").await? {
            Frame::Hello {
                sdk_version,
                cli_version,
            } if sdk_version == protocol::SDK_VERSION && !cli_version.is_empty() => Ok(cli_version),
            Frame::Hello {
                sdk_version,
                cli_version,
            } => Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!(
                    "Expected Claude SDK {}, got {sdk_version} with CLI {cli_version:?}",
                    protocol::SDK_VERSION
                ),
            )),
            _ => Err(invalid_frame("Expected Claude sidecar handshake")),
        }
    }
    .await;
    match hello {
        Ok(version) => runtime.version = Some(version),
        Err(error) => return Err(close_after_failure(&mut transport, error).await),
    }
    Ok(transport)
}

async fn receive_before(
    transport: &mut Transport,
    deadline: Instant,
    operation: &str,
) -> io::Result<Frame> {
    let frame = timeout_at(deadline, transport.receive())
        .await
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                format!("Claude timed out while {operation}. Check the Claude runtime and retry."),
            )
        })??;
    check_error(frame)
}

fn check_error(frame: Frame) -> io::Result<Frame> {
    use protocol::ErrorKind;
    match frame {
        Frame::Error { kind, message } => Err(io::Error::new(
            match kind {
                ErrorKind::Missing => io::ErrorKind::NotFound,
                ErrorKind::Incompatible => io::ErrorKind::Unsupported,
                ErrorKind::Auth => io::ErrorKind::PermissionDenied,
                ErrorKind::Initialization => io::ErrorKind::Other,
            },
            message,
        )),
        frame => Ok(frame),
    }
}

async fn close_after_failure(transport: &mut Transport, error: io::Error) -> io::Error {
    let result = transport.shutdown().await;
    failure_details(transport, error, result)
}

fn failure_details(
    transport: &Transport,
    error: io::Error,
    result: io::Result<Option<std::process::ExitStatus>>,
) -> io::Error {
    if error.kind() != io::ErrorKind::UnexpectedEof {
        return error;
    }
    let exit = match result {
        Ok(Some(status)) => format!(" ({status})"),
        Ok(None) => String::new(),
        Err(error) => format!(" (wait failed: {error})"),
    };
    let diagnostic = transport.diagnostic();
    let text = if diagnostic.is_empty() {
        String::new()
    } else {
        format!(": {diagnostic}")
    };
    io::Error::new(error.kind(), format!("{error}{exit}{text}"))
}

fn working_directory(cwd: &Path) -> io::Result<PathBuf> {
    let cwd = path::absolute(cwd)?;
    if cwd.to_str().is_none() {
        return Err(invalid_input("Claude requires a UTF-8 working directory"));
    }
    Ok(cwd)
}

#[derive(Debug, PartialEq, Eq)]
enum Sidecar {
    Script(PathBuf),
    Embedded { sdk_entry: PathBuf },
}

impl Sidecar {
    fn sdk_entry(&self) -> &Path {
        match self {
            Self::Script(entry) | Self::Embedded { sdk_entry: entry } => entry,
        }
    }
}

fn locate_sidecar(config: &Config, resources: &Path) -> io::Result<Sidecar> {
    if let Some(path) = &config.sidecar_path {
        return existing_file(path::absolute(path)?, "Claude sidecar").map(Sidecar::Script);
    }
    let packaged = resources.join("sidecar.mjs");
    if packaged.is_file() {
        return Ok(Sidecar::Embedded {
            sdk_entry: packaged,
        });
    }
    if let Some(root) = &config.managed_runtime
        && let Some(entry) = setup::installed(root)
    {
        return Ok(entry);
    }
    if cfg!(debug_assertions) {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/sidecar/sidecar.mjs");
        if source.is_file() && source.with_file_name("node_modules").is_dir() {
            return Ok(Sidecar::Embedded { sdk_entry: source });
        }
    }
    Err(io::Error::new(io::ErrorKind::NotFound, setup::REQUIRED))
}

#[cfg(windows)]
fn sdk_executable(program: &Path) -> io::Result<PathBuf> {
    if !program.extension().is_some_and(|ext| {
        ["cmd", "bat", "ps1"]
            .iter()
            .any(|suffix| ext.eq_ignore_ascii_case(suffix))
    }) {
        return Ok(program.to_owned());
    }
    for relative in [
        "node_modules/@anthropic-ai/claude-code/bin/claude.exe",
        "node_modules/@anthropic-ai/claude-code/cli.js",
        "../Packages/Anthropic.ClaudeCode_Microsoft.Winget.Source_8wekyb3d8bbwe/claude.exe",
    ] {
        let candidate = program.with_file_name(relative);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        format!("No supported Claude CLI entry beside {}", program.display()),
    ))
}

async fn locate_node(
    config: &Config,
    sidecar: &Path,
    resources: &Path,
    located: &mut discovery::Executable,
) -> io::Result<PathBuf> {
    if let Some(path) = &config.node_path {
        let node = existing_file(path::absolute(path)?, "Node executable")?;
        #[cfg(windows)]
        if !node
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        {
            return Err(invalid_input("Claude requires a Node .exe on Windows"));
        }
        return Ok(node);
    }
    let name = if cfg!(windows) { "node.exe" } else { "node" };
    let preferred = [sidecar.with_file_name(name), resources.join(name)]
        .into_iter()
        .find(|path| path.is_file());
    let root = sidecar
        .parent()
        .ok_or_else(|| invalid_input("Missing Claude sidecar directory"))?;
    located
        .node_for_package(sidecar, root, preferred)
        .await
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("Node required by the Claude sidecar: {error}"),
            )
        })
}

fn existing_file(path: PathBuf, name: &str) -> io::Result<PathBuf> {
    if path.is_file() {
        Ok(path)
    } else {
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{name} not found at {}", path.display()),
        ))
    }
}

fn invalid_input(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn invalid_frame(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests;
