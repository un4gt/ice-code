//! Pi coding agent's bidirectional JSONL RPC adapter (Pi 1.6.1+).

use std::{
    collections::VecDeque,
    fs, io,
    path::{Path, PathBuf},
    time::Duration,
};

use futures_util::future::BoxFuture;
use ice::orchestration::{InteractionMode, ModelSpeed, PermissionMode, ProviderModel};
use serde_json::Value;
use tokio::time::timeout;
use uuid::Uuid;

use ice_provider::{
    FileInput, Provider, ProviderEvent, RequestId, ThreadRequest, Turn, TurnRequest, TurnStatus,
};

mod catalog;
mod events;
pub mod external;
mod input;
mod launch;
mod rpc;
mod session;
#[cfg(test)]
mod tests;
mod turn;
mod ui;

pub use catalog::model_slug;
pub use launch::Config;

pub fn session_directory(userdata: &Path, instance_id: &str) -> PathBuf {
    userdata
        .join("providers")
        .join("pi")
        .join(Uuid::new_v5(&Uuid::NAMESPACE_OID, instance_id.as_bytes()).to_string())
}

use events::failure;
use rpc::{Rpc, invalid, timed_out};
use session::{Session, State, absolute_dir, ensure_cwd};
use turn::{Progress, Run};

pub struct Pi {
    context: ice_provider::ContextState,
    stats: Option<(String, tokio::time::Instant)>,
    config: Config,
    skills: Option<Vec<ice::provider::inventory::Skill>>,
    rpc: Rpc,
    extension_dir: tempfile::TempDir,
    tool_prefix: String,
    tier_may_be_set: bool,
    cwd: PathBuf,
    session_dir: PathBuf,
    initial: Option<Session>,
    opened: Option<(String, Session)>,
    active: Option<Run>,
    retiring: Option<TurnStatus>,
    events: VecDeque<ProviderEvent>,
}

impl Pi {
    pub async fn connect(
        config: &Config,
        cwd: &Path,
        userdata: &Path,
        instance_id: &str,
    ) -> io::Result<Self> {
        let cwd = absolute_dir(cwd)?;
        let session_dir = session_directory(&std::path::absolute(userdata)?, instance_id);
        fs::create_dir_all(&session_dir)?;
        let canonical_cwd = fs::canonicalize(&cwd)?;
        let canonical_sessions = fs::canonicalize(&session_dir)?;
        let extension_dir = tempfile::tempdir()?;
        let extension = extension_dir.path().join("ice-mcp.mjs");
        let tool_prefix = format!("ice-tool-{}:", Uuid::new_v4());
        fs::write(&extension, include_bytes!("mcp.mjs"))?;
        fs::write(
            extension_dir.path().join("ice-service-tier.mjs"),
            include_bytes!("service-tier.js"),
        )?;
        fs::write(
            extension_dir.path().join("servers.json"),
            serde_json::to_vec(&serde_json::json!({
                "servers": config.mcp_servers,
                "orchestrationInstructions": config.orchestration_instructions,
                "toolPrefix": tool_prefix,
            }))?,
        )?;
        let mut launch = config.clone();
        launch.launch_args.extend([
            "--extension".into(),
            extension
                .to_str()
                .ok_or_else(|| invalid("Invalid Pi extension path"))?
                .into(),
        ]);
        let mut rpc = launch.start(&cwd, Some(&session_dir), None).await?;
        let initial = match State::read(&mut rpc)
            .await
            .and_then(|state| Session::from_state(state, &canonical_sessions))
        {
            Ok(initial) => initial,
            Err(error) => {
                let _ = rpc.shutdown().await;
                return Err(error);
            }
        };
        Ok(Self {
            context: Default::default(),
            stats: None,
            config: config.clone(),
            skills: None,
            rpc,
            extension_dir,
            tool_prefix,
            tier_may_be_set: false,
            cwd: canonical_cwd,
            session_dir: canonical_sessions,
            initial: Some(initial),
            opened: None,
            active: None,
            retiring: None,
            events: VecDeque::new(),
        })
    }

    async fn skill_prompt(&mut self, text: &str) -> io::Result<String> {
        let mentions = ice::provider::inventory::skill_mentions(text);
        if mentions.is_empty() {
            return Ok(text.into());
        }
        if self.skills.is_none() {
            self.skills = Some(Self::inventory(&self.config, &self.cwd).await?.skills);
        }
        let mut prompt = text.to_owned();
        for skill in self.skills.iter().flatten() {
            let name = skill.name.as_str();
            if !mentions.contains(&name) {
                continue;
            }
            let path = Path::new(&skill.path);
            if path.is_absolute() {
                let body = tokio::fs::read_to_string(path).await.map_err(|error| {
                    io::Error::new(
                        error.kind(),
                        format!("Could not load Pi skill {name}: {error}"),
                    )
                })?;
                let body = body.replace("\r\n", "\n");
                let body = body
                    .strip_prefix("---\n")
                    .and_then(|meta| meta.split_once("\n---\n"))
                    .map_or(body.as_str(), |(_, body)| body);
                let location = path.parent().unwrap_or(path);
                prompt.push_str(&format!("\n\n<skill name=\"{name}\" location=\"{}\">\nReferences are relative to {}.\n\n{}\n</skill>", path.display(), location.display(), body.trim()));
            } else if mentions.len() == 1 {
                let mention = format!("${name}");
                let args = text
                    .trim_start()
                    .strip_prefix(&mention)
                    .filter(|rest| rest.is_empty() || rest.starts_with(char::is_whitespace))
                    .unwrap_or(text)
                    .trim();
                prompt = format!("/skill:{name} {args}");
            } else {
                return Err(io::Error::other(format!(
                    "Pi omitted the file path for skill {name}"
                )));
            }
        }
        Ok(prompt)
    }

    pub async fn inventory(
        config: &Config,
        cwd: &Path,
    ) -> io::Result<ice::provider::inventory::Inventory> {
        use ice::provider::inventory::{Inventory, Skill};
        let mut rpc = config.start(cwd, None, None).await?;
        let response = timeout(
            Duration::from_secs(30),
            rpc.call(serde_json::json!({"type":"get_commands"})),
        )
        .await;
        let closed = rpc.shutdown().await;
        let data = response
            .map_err(|_| timed_out("command discovery"))??
            .data("get_commands")?;
        closed?;
        let mut inventory = Inventory::default();
        inventory.add_command(
            "compact",
            "Summarize the conversation and reduce context usage",
            Some("Optional instructions"),
        );
        for item in data["commands"].as_array().into_iter().flatten() {
            let Some(name) = item["name"].as_str() else {
                continue;
            };
            let description = item["description"].as_str();
            if item["source"] == "skill" {
                let name = name.strip_prefix("skill:").unwrap_or(name);
                inventory.skills.push(Skill {
                    scope: item["sourceInfo"]["scope"]
                        .as_str()
                        .or(item["scope"].as_str())
                        .map(str::to_owned),
                    name: name.into(),
                    path: item["sourceInfo"]["path"]
                        .as_str()
                        .or(item["path"].as_str())
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("pi:skill:{name}")),
                    description: description.map(str::to_owned),
                    short_description: item["shortDescription"]
                        .as_str()
                        .or(item["sourceInfo"]["shortDescription"].as_str())
                        .or(item["interface"]["shortDescription"].as_str())
                        .map(str::to_owned),
                    display_name: item["displayName"]
                        .as_str()
                        .or(item["sourceInfo"]["displayName"].as_str())
                        .or(item["interface"]["displayName"].as_str())
                        .map(str::to_owned),
                    enabled: true,
                    user_invocable: None,
                });
            } else {
                inventory.add_command(name, description.unwrap_or_default(), None);
            }
        }
        Ok(inventory)
    }

    pub async fn probe(
        config: &Config,
        cwd: &Path,
        runtime: &mut ice::provider::ProviderRuntime,
    ) -> io::Result<Vec<ProviderModel>> {
        let cwd = absolute_dir(cwd)?;
        let mut rpc = config.start(&cwd, None, Some(runtime)).await?;
        let result = timeout(Duration::from_secs(45), catalog::discover(&mut rpc)).await;
        let closed = rpc.shutdown().await;
        let models = result.map_err(|_| timed_out("model discovery"))??;
        closed?;
        if !models.is_empty() {
            runtime.auth = ice::provider::AuthStatus::Authenticated;
            runtime.auth_label = Some("pi".into());
        }
        Ok(models)
    }

    pub async fn shutdown(&mut self) -> io::Result<()> {
        self.rpc.shutdown().await
    }

    async fn configure_extension(
        &mut self,
        model: &catalog::Model,
        speed: Option<ModelSpeed>,
        permission: PermissionMode,
    ) -> io::Result<()> {
        let tier = if speed == Some(ModelSpeed::Fast) {
            Some(model.fast_tier().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "This Pi model does not advertise a Fast service tier",
                )
            })?)
        } else {
            None
        };
        let change_tier = tier.is_some() || self.tier_may_be_set;
        if !change_tier && permission == PermissionMode::FullAccess {
            return Ok(());
        }
        // The bridge registers this command only after installing the blocking tool hook.
        // Check its origin before every restricted turn, including after a session reload.
        let commands = self
            .rpc
            .call(serde_json::json!({"type":"get_commands"}))
            .await?
            .data("get_commands")?;
        let extension = self.extension_dir.path().join("ice-mcp.mjs");
        if !commands["commands"].as_array().is_some_and(|items| {
            items.iter().any(|item| {
                item["name"] == "ice-service-tier"
                    && item["source"] == "extension"
                    && item["sourceInfo"]["path"].as_str().map(Path::new) == Some(&extension)
            })
        }) {
            return Err(invalid(
                "Pi did not load the ICE Code permissions extension",
            ));
        }
        if !change_tier {
            return Ok(());
        }
        let message = match &tier {
            Some(tier) => format!("/ice-service-tier {}", tier.id),
            None => "/ice-service-tier".into(),
        };
        self.tier_may_be_set = true;
        let reply = self
            .rpc
            .call(serde_json::json!({"type":"prompt","message":message}))
            .await?
            .data("prompt")?;
        if reply["disposition"] != "handled" {
            self.rpc.close();
            return Err(invalid(
                "Pi did not handle the ICE Code service tier command",
            ));
        }
        self.tier_may_be_set = tier.is_some();
        Ok(())
    }

    // Query only at idle boundaries. A timeout or an older Pi without this
    // command must leave the transport and the terminal event intact.
    fn request_stats(&mut self) {
        self.stats = self
            .rpc
            .submit(serde_json::json!({"type":"get_session_stats"}))
            .ok()
            .map(|id| (id, tokio::time::Instant::now() + Duration::from_millis(750)));
    }

    async fn receive_stats(&mut self) -> Option<ice::orchestration::ContextUsage> {
        let (id, deadline) = self.stats.as_ref()?;
        let reply =
            tokio::time::timeout_at(*deadline, self.rpc.receive_reply(id, "get_session_stats"))
                .await;
        self.stats = None;
        let data = reply.ok()?.ok()?.data("get_session_stats").ok()?;
        let (_, session) = self.opened.as_ref()?;
        if data["sessionId"] != session.id.to_string() {
            return None;
        }
        let usage = &data["contextUsage"];
        Some(ice::orchestration::ContextUsage {
            used_tokens: usage["tokens"].as_u64()?,
            max_tokens: usage["contextWindow"].as_u64().filter(|n| *n > 0),
            ..Default::default()
        })
    }

    async fn refresh_context(&mut self, thread_id: &str) {
        self.request_stats();
        if let Some(usage) = self.receive_stats().await {
            self.context.update(thread_id, usage);
        }
    }

    async fn open(&mut self, request: ThreadRequest<'_>) -> io::Result<String> {
        if let Some((native_id, session)) = &self.opened {
            if matches!(request, ThreadRequest::Resume { thread_id } if native_id == thread_id)
                && self.active.is_none()
            {
                let state = State::read(&mut self.rpc).await?;
                if session.matches(&state, &self.session_dir) && state.idle() {
                    return Ok(native_id.clone());
                }
                return Err(invalid("Pi is not idle on the requested session"));
            }
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "A Pi connection can open only one session",
            ));
        }
        let mut directory = self.session_dir.clone();
        let (session, switch, model, lease, id) = match request {
            ThreadRequest::New { cwd, model } => {
                ensure_cwd(&self.cwd, cwd)?;
                let session = self
                    .initial
                    .take()
                    .ok_or_else(|| io::Error::other("Pi connection has no initial session"))?;
                let lease = session.lease(&self.session_dir)?;
                let id = session.encode()?;
                (session, None, model, lease, id)
            }
            ThreadRequest::Resume { thread_id } => {
                let session = Session::decode(thread_id, &mut directory, &self.config)?;
                // Keep the lease in Ice's instance directory, even when Pi is
                // resuming a transcript from the user's external session store.
                let lease = session.lease(&self.session_dir)?;
                let switch = session.switch_request(&directory, &self.cwd)?;
                (session, Some(switch), None, lease, thread_id.to_owned())
            }
        };
        self.rpc.hold_session(lease)?;
        let result = async {
            if let Some(switch) = switch {
                let data = self.rpc.call(switch).await?.data("switch_session")?;
                if data["cancelled"].as_bool() != Some(false) {
                    return Err(io::Error::other(
                        "Pi did not switch to the requested session",
                    ));
                }
            }
            let state = State::read(&mut self.rpc).await?;
            if !session.matches(&state, &directory) || !state.idle() {
                return Err(invalid("Pi did not open the expected idle session"));
            }
            let selected = if model.is_some() {
                Some(
                    catalog::configure(&mut self.rpc, &state, model, None)
                        .await?
                        .identity
                        .slug(),
                )
            } else {
                state.model.map(|model| model.slug())
            };
            Ok(selected)
        }
        .await;
        match result {
            Ok(selected) => {
                self.session_dir = directory;
                self.opened = Some((id.clone(), session));
                self.context.open(&id, selected.as_deref());
                self.refresh_context(&id).await;
                Ok(id)
            }
            Err(error) => {
                let _ = self.rpc.shutdown().await;
                Err(error)
            }
        }
    }

    fn retire(&mut self, status: TurnStatus) {
        self.rpc.close();
        self.retiring = Some(status);
    }

    fn progress(&mut self, progress: io::Result<Progress>) {
        let Some(run) = &mut self.active else {
            return;
        };
        let status = match progress {
            Ok(Progress::Running) => return,
            Ok(Progress::Finish(status)) => status,
            Ok(Progress::Idle(state)) => {
                if !self
                    .opened
                    .as_ref()
                    .is_some_and(|(_, session)| session.matches(&state, &self.session_dir))
                {
                    self.retire(failure("Pi changed its native session during the turn"));
                    return;
                }
                run.outcome()
            }
            Ok(Progress::Retire) => {
                self.retire(TurnStatus::Interrupted);
                return;
            }
            Err(error) => {
                let status = if run.is_stopping() {
                    TurnStatus::Interrupted
                } else {
                    failure(&error.to_string())
                };
                self.retire(status);
                return;
            }
        };
        if let Some(run) = self.active.take() {
            if matches!(status, TurnStatus::Completed) {
                self.request_stats();
            }
            run.finish(status, &mut self.events);
        }
    }

    fn respond(&mut self, id: &RequestId, response: ui::Response<'_>) -> io::Result<()> {
        if let (Some(run), RequestId::String(id)) = (&mut self.active, id)
            && !run.is_stopping()
            && self.retiring.is_none()
        {
            run.answer(&mut self.rpc, id, response)?;
        }
        Ok(())
    }

    async fn next(&mut self) -> io::Result<ProviderEvent> {
        loop {
            if self.stats.is_some()
                && matches!(
                    self.events.front(),
                    Some(ProviderEvent::TurnFinished { .. })
                )
                && let Some(usage) = self.receive_stats().await
                && let Some(ProviderEvent::TurnFinished { turn, .. }) = self.events.front()
                && self.context.get(&turn.thread_id) != Some(&usage)
            {
                return Ok(self.context.observe(ProviderEvent::ContextUsage {
                    turn: turn.clone(),
                    usage,
                }));
            }
            if let Some(event) = self.events.pop_front() {
                return Ok(self.context.observe(event));
            }
            if self.retiring.is_some() {
                let _ = self.rpc.shutdown().await;
                if let (Some(status), Some(run)) = (self.retiring.take(), self.active.take()) {
                    run.finish(status, &mut self.events);
                }
                continue;
            }
            if let Some(run) = &mut self.active {
                let progress = run.tick(&mut self.rpc, &mut self.events);
                self.progress(progress);
                if self.retiring.is_some() || !self.events.is_empty() {
                    continue;
                }
            }
            let deadline = self.active.as_ref().and_then(Run::deadline);
            let frame = if let Some(deadline) = deadline {
                match tokio::time::timeout_at(deadline, self.rpc.next()).await {
                    Ok(frame) => frame,
                    Err(_) => continue,
                }
            } else {
                self.rpc.next().await
            };
            if let Some(run) = &mut self.active {
                let progress = frame.and_then(|frame| {
                    run.observe(&self.rpc, frame, &self.tool_prefix, &mut self.events)
                });
                self.progress(progress);
            } else {
                let frame = frame?;
                if ui::is_dialog(&frame)
                    && let Some(id) = frame["id"].as_str()
                {
                    self.rpc.send(ui::cancel(id))?;
                }
            }
        }
    }
}

impl Provider for Pi {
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
        Box::pin(async move {
            let driver = ice::provider::ProviderDriver::Pi;
            let permission = request
                .options
                .permissions
                .unwrap_or_else(|| driver.default_permission());
            if !driver.permissions().contains(&permission) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Pi does not support the selected permissions",
                ));
            }
            if request.options.interaction_mode != InteractionMode::Default {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "Pi does not support plan mode. Switch to the default interaction mode.",
                ));
            }
            if request.output_instructions.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "Pi cannot apply the requested structured output schema.",
                ));
            }
            if self.active.is_some() || !self.events.is_empty() {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "Pi still has a running turn or unread events",
                ));
            }
            let (_, session) = self
                .opened
                .as_ref()
                .filter(|(id, _)| id == request.thread_id)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Pi session is not open"))?;
            if let Some(cwd) = request.workspace {
                ensure_cwd(&self.cwd, cwd)?;
            }
            let state = State::read(&mut self.rpc).await?;
            if !session.matches(&state, &self.session_dir) || !state.idle() {
                return Err(invalid("Pi is not idle on the requested session"));
            }
            let model = catalog::configure(
                &mut self.rpc,
                &state,
                request.model,
                request.options.reasoning_effort.as_deref(),
            )
            .await?;
            let slug = model.identity.slug();
            if state.model.as_ref() != Some(&model.identity) {
                self.context.select_model(&slug);
                self.refresh_context(request.thread_id).await;
            }
            self.configure_extension(&model, request.options.speed, permission)
                .await?;
            let (command, args) = request
                .text
                .trim()
                .split_once(char::is_whitespace)
                .unwrap_or((request.text.trim(), ""));
            if request.files.is_empty() && command == "/compact" {
                let mut params = serde_json::json!({"type":"compact"});
                if !args.trim().is_empty() {
                    params["customInstructions"] = serde_json::json!(args.trim());
                }
                let turn = Turn {
                    thread_id: request.thread_id.to_owned(),
                    turn_id: Uuid::new_v4().to_string(),
                };
                let mut run = Run::start(turn.clone(), false, permission, &mut self.rpc, params)?;
                run.start_compaction(&mut self.events);
                self.active = Some(run);
                self.context.start(&turn, Some(&slug));
                return Ok(turn);
            }
            let accepts_images = model.has_images();
            let text = self.skill_prompt(request.text).await?;
            let prompt = input::message(
                "prompt",
                &text,
                request.files,
                accepts_images,
                request.context,
            )
            .await?;
            let turn = Turn {
                thread_id: request.thread_id.to_owned(),
                turn_id: Uuid::new_v4().to_string(),
            };
            self.active = Some(Run::start(
                turn.clone(),
                accepts_images,
                permission,
                &mut self.rpc,
                prompt,
            )?);
            self.context.start(&turn, Some(&slug));
            Ok(turn)
        })
    }

    fn steer_turn<'a>(
        &'a mut self,
        turn: &'a Turn,
        _message_id: &'a str,
        text: &'a str,
        files: &'a [FileInput],
    ) -> BoxFuture<'a, io::Result<()>> {
        Box::pin(async move {
            let text = self.skill_prompt(text).await?;
            let run = self
                .active
                .as_mut()
                .filter(|run| run.turn == *turn)
                .ok_or_else(|| {
                    io::Error::new(io::ErrorKind::NotFound, "Pi turn is no longer active")
                })?;
            let steer = input::message("steer", &text, files, run.accepts_images, &[]).await?;
            run.steer(&mut self.rpc, steer)
        })
    }

    fn interrupt_turn<'a>(&'a mut self, turn: &'a Turn) -> BoxFuture<'a, io::Result<()>> {
        Box::pin(async move {
            if let Some(run) = self.active.as_mut().filter(|run| run.turn == *turn) {
                if self.retiring.is_none()
                    && run.interrupt(&mut self.rpc, &mut self.events).is_err()
                {
                    self.retire(TurnStatus::Interrupted);
                }
                return Ok(());
            }
            if self.events.iter().any(|event| matches!(event, ProviderEvent::TurnFinished { turn: finished, .. } if finished == turn)) {
                return Ok(());
            }
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Pi turn is no longer active",
            ))
        })
    }

    fn respond_to_approval<'a>(
        &'a mut self,
        id: &'a RequestId,
        approved: bool,
    ) -> BoxFuture<'a, io::Result<()>> {
        Box::pin(async move { self.respond(id, ui::Response::Approval(approved)) })
    }

    fn answer_questions<'a>(
        &'a mut self,
        id: &'a RequestId,
        answers: Value,
    ) -> BoxFuture<'a, io::Result<()>> {
        Box::pin(async move { self.respond(id, ui::Response::Answers(&answers)) })
    }

    fn next_event(&mut self) -> BoxFuture<'_, io::Result<ProviderEvent>> {
        Box::pin(self.next())
    }
}
