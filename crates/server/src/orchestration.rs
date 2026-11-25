//! Owns durable workspace state and active provider processes.

use std::{
    collections::HashMap,
    env,
    ffi::OsString,
    fs::{File, OpenOptions, TryLockError},
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use t3coder_core::{
    environment::{EnvironmentIdentity, EnvironmentSource},
    orchestration::{
        ModelSelection, ModelSpeed, PendingApproval, ProviderModel, RunStatus, SideChat, Subagent,
        Thread, TokenUsage, TurnOptions, Workspace, record_subagents, timestamp,
    },
    terminal::Key,
    workspace,
};
use time::OffsetDateTime;
use tokio::{
    runtime::Handle,
    sync::{mpsc, watch},
    time::timeout,
};
use uuid::Uuid;

use crate::{
    environment::LocalEnvironment,
    provider::{Codex, Provider, ProviderEvent, RequestId, ThreadRequest, TurnRequest, TurnStatus},
    terminal::{self, Launch, OpenMode, Opened},
};

mod side_chat;
mod title;

pub use side_chat::SideChatDraft;

pub(super) const CODEX_INSTANCE: &str = "codex";
pub(super) const RUNTIME_MODE: &str = "auto-accept-edits";

pub(super) struct Orchestration {
    path: PathBuf,
    _lock: File,
    environment: Box<dyn EnvironmentSource>,
    store: Mutex<Store>,
    changes: watch::Sender<u64>,
    pub(super) catalog: watch::Sender<ProviderCatalog>,
    pub(super) terminals: terminal::Manager,
    codex: OsString,
    last_probe: tokio::sync::Mutex<Option<Instant>>,
    runtime: Handle,
}

struct Store {
    workspace: Workspace,
    active: HashMap<Uuid, ActiveRun>,
    shutting_down: bool,
}

struct ActiveRun {
    stop: watch::Sender<bool>,
    approvals: mpsc::UnboundedSender<ApprovalResponse>,
}

struct ApprovalResponse {
    id: Uuid,
    approved: bool,
}

#[derive(Clone, Debug)]
pub struct ProviderCatalog {
    pub instance_id: &'static str,
    pub display_name: &'static str,
    pub models: Vec<ProviderModel>,
    pub installed: bool,
    pub available: bool,
    pub checked_at: String,
    pub error: Option<String>,
}

pub(super) struct NewThread {
    pub(super) id: String,
    pub(super) project_id: String,
    pub(super) title: String,
    pub(super) model: ModelSelection,
    pub(super) branch: Option<String>,
}

pub(super) struct Prompt {
    pub(super) id: String,
    pub(super) text: String,
    pub(super) model: Option<ModelSelection>,
    pub(super) options: TurnOptions,
}

struct Job {
    id: Uuid,
    thread_id: String,
    native_id: Option<String>,
    directory: PathBuf,
    model: String,
    text: String,
    options: TurnOptions,
    side_chat: Option<SideChat>,
}

impl Orchestration {
    pub(super) fn open(directory: &Path) -> io::Result<Arc<Self>> {
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("workspace.lock"))?;
        lock.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => io::Error::new(
                io::ErrorKind::WouldBlock,
                "The ice code data directory is already in use",
            ),
            TryLockError::Error(error) => error,
        })?;
        let path = directory.join("workspace.json");
        let mut workspace: Workspace = match File::open(&path) {
            Ok(file) => serde_json::from_reader(io::BufReader::new(file))?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => Workspace::default(),
            Err(error) => return Err(error),
        };
        workspace.recover_runs();
        let sequence = workspace.sequence;
        let result = Arc::new(Self {
            path,
            _lock: lock,
            environment: Box::new(LocalEnvironment::load(directory)?),
            store: Mutex::new(Store {
                workspace,
                active: HashMap::new(),
                shutting_down: false,
            }),
            changes: watch::Sender::new(sequence),
            terminals: terminal::Manager::new(),
            catalog: watch::Sender::new(ProviderCatalog {
                instance_id: CODEX_INSTANCE,
                display_name: "Codex",
                models: Vec::new(),
                installed: false,
                available: false,
                checked_at: timestamp(),
                error: None,
            }),
            codex: env::var_os("ICE_CODEX_BIN")
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "codex".into()),
            last_probe: tokio::sync::Mutex::new(None),
            runtime: Handle::current(),
        });
        Ok(result)
    }

    pub(super) fn environment(&self) -> &EnvironmentIdentity {
        self.environment.identity()
    }

    pub(super) fn open_terminal(
        &self,
        key: Key,
        launch: Launch,
        mode: OpenMode,
        history_limit: usize,
    ) -> io::Result<Option<Opened>> {
        let thread = key.thread_id.clone();
        self.read(|workspace| side_chat::main_thread_only(workspace, &thread))??;
        self.terminals
            .open(key, launch, mode, history_limit, |requested| {
                self.terminal_directory(&thread, requested)
            })
    }

    fn terminal_directory(&self, id: &str, requested: Option<&Path>) -> io::Result<PathBuf> {
        let roots = self.read(|workspace| {
            if let Some(thread) = workspace.threads.get(id) {
                return Ok(workspace
                    .projects
                    .get(&thread.project_id)
                    .filter(|_| thread.metadata.archived_at.is_none())
                    .map(|project| vec![project.root.clone()])
                    .unwrap_or_default());
            }
            // The Web and local clients allocate draft IDs before saving a thread.
            if Uuid::parse_str(id).is_ok() && requested.is_some_and(Path::is_absolute) {
                Ok(workspace
                    .projects
                    .values()
                    .map(|project| project.root.clone())
                    .collect())
            } else {
                Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "Terminal thread does not exist",
                ))
            }
        })??;
        let root = roots.first().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "The terminal has no active workspace",
            )
        })?;
        let cwd = workspace::open_directory(requested.unwrap_or(root), root, false)?;
        if roots.iter().any(|root| cwd.starts_with(root)) {
            Ok(cwd)
        } else {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Terminal directory must be inside its workspace",
            ))
        }
    }

    pub(super) fn probe(self: &Arc<Self>) {
        let service = Arc::clone(self);
        self.runtime
            .spawn(async move { service.refresh_catalog().await });
    }

    pub(super) async fn refresh_catalog(&self) {
        let mut last_probe = self.last_probe.lock().await;
        if last_probe.is_some_and(|time| time.elapsed() < Duration::from_secs(30)) {
            return;
        }
        let catalog = match Codex::connect(&self.codex).await {
            Ok(mut codex) => {
                let result = codex.catalog().await;
                let _ = codex.shutdown().await;
                match result {
                    Ok(catalog) => ProviderCatalog {
                        instance_id: CODEX_INSTANCE,
                        display_name: "Codex",
                        models: catalog.models,
                        installed: true,
                        available: catalog.available,
                        checked_at: timestamp(),
                        error: (!catalog.available)
                            .then(|| "Sign in to Codex to use this provider".into()),
                    },
                    Err(error) => ProviderCatalog::failed(true, error),
                }
            }
            Err(error) => ProviderCatalog::failed(error.kind() != io::ErrorKind::NotFound, error),
        };
        *last_probe = Some(Instant::now());
        self.catalog.send_replace(catalog);
    }

    pub(super) fn subscribe(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    pub(super) async fn previous_subagents(&self, thread_id: &str) -> io::Result<Vec<Subagent>> {
        let native = self.read(|workspace| {
            workspace
                .threads
                .get(thread_id)
                .filter(|thread| {
                    !thread.is_side_chat() && thread.model.instance_id == CODEX_INSTANCE
                })
                .and_then(|thread| thread.native_id.clone())
        })?;
        let Some(native) = native else {
            return Ok(Vec::new());
        };
        let mut provider = Codex::connect(&self.codex).await?;
        let result = provider.read_subagents(&native).await;
        let _ = provider.shutdown().await;
        result
    }

    pub(super) fn read<T>(&self, read: impl FnOnce(&Workspace) -> T) -> io::Result<T> {
        self.lock().map(|store| read(&store.workspace))
    }

    pub(super) fn edit<T>(
        &self,
        edit: impl FnOnce(&mut Workspace) -> io::Result<T>,
    ) -> io::Result<(T, u64)> {
        let mut store = self.lock()?;
        let mut draft = store.workspace.clone();
        let result = edit(&mut draft)?;
        let sequence = self.commit(&mut store, draft)?;
        Ok((result, sequence))
    }

    pub(super) fn validate_model(&self, selection: &ModelSelection) -> io::Result<()> {
        let catalog = self.catalog.borrow();
        if selection.instance_id != CODEX_INSTANCE || selection.model.trim().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Select a Codex model",
            ));
        }
        if !catalog.available {
            return Err(io::Error::other(
                catalog
                    .error
                    .clone()
                    .unwrap_or_else(|| "Waiting for Codex to become available".into()),
            ));
        }
        Ok(())
    }

    fn validate_options(
        &self,
        selection: &ModelSelection,
        options: &TurnOptions,
    ) -> io::Result<()> {
        let catalog = self.catalog.borrow();
        let model = catalog
            .models
            .iter()
            .find(|model| model.slug == selection.model);
        if let Some(effort) = &options.reasoning_effort
            && model.is_none_or(|model| !model.reasoning_efforts.contains(effort))
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "This model no longer offers the selected reasoning level",
            ));
        }
        if options.speed == Some(ModelSpeed::Fast) && model.is_none_or(|model| !model.supports_fast)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "This model does not offer Fast",
            ));
        }
        Ok(())
    }

    pub(super) fn open_thread(
        self: &Arc<Self>,
        thread: NewThread,
        prompt: Option<Prompt>,
    ) -> io::Result<(Thread, u64)> {
        self.validate_model(&thread.model)?;
        let mut store = self.lock()?;
        let mut draft = store.workspace.clone();
        side_chat::main_thread_only(&draft, &thread.id)?;
        let created = !draft.threads.contains_key(&thread.id);
        draft.open_thread(
            thread.id.clone(),
            thread.project_id,
            thread.title,
            thread.model,
        )?;
        if created {
            draft.thread_mut(&thread.id)?.branch = thread.branch;
        }
        self.apply_prompt(&mut store, draft, &thread.id, prompt)
    }

    pub(super) fn send(self: &Arc<Self>, thread_id: &str, prompt: Prompt) -> io::Result<u64> {
        let mut store = self.lock()?;
        side_chat::main_thread_only(&store.workspace, thread_id)?;
        let draft = store.workspace.clone();
        self.apply_prompt(&mut store, draft, thread_id, Some(prompt))
            .map(|(_, sequence)| sequence)
    }

    fn apply_prompt(
        self: &Arc<Self>,
        store: &mut Store,
        mut draft: Workspace,
        thread_id: &str,
        prompt: Option<Prompt>,
    ) -> io::Result<(Thread, u64)> {
        if store.shutting_down {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Server is shutting down",
            ));
        }
        let thread = draft.thread_mut(thread_id)?;
        let run = if let Some(prompt) = prompt {
            let model = prompt.model.as_ref().unwrap_or(&thread.model);
            self.validate_model(model)?;
            self.validate_options(model, &prompt.options)?;
            thread.begin_with_options(prompt.id, prompt.text, prompt.model, prompt.options)?
        } else {
            None
        };
        let thread = thread.clone();
        let job = run.map(|id| {
            let run = thread.runs.last().expect("begin appended a run");
            Job {
                id,
                thread_id: thread.id.clone(),
                native_id: thread.native_id.clone(),
                directory: draft.projects[&thread.project_id].root.clone(),
                model: run.model.model.clone(),
                text: run.prompt.clone(),
                options: run.options.clone(),
                side_chat: thread.side_chat.clone(),
            }
        });
        let sequence = self.commit(store, draft)?;
        if let Some(job) = job {
            let (stop, stopped) = watch::channel(false);
            let (approvals, responses) = mpsc::unbounded_channel();
            store.active.insert(job.id, ActiveRun { stop, approvals });
            let service = Arc::clone(self);
            self.runtime
                .spawn(async move { service.execute(job, stopped, responses).await });
        }
        Ok((thread, sequence))
    }

    pub(super) fn interrupt(&self, thread_id: &str, id: Uuid) -> io::Result<u64> {
        let store = self.lock()?;
        side_chat::main_thread_only(&store.workspace, thread_id)?;
        Self::interrupt_run(&store, thread_id, id)
    }

    fn interrupt_run(store: &Store, thread_id: &str, id: Uuid) -> io::Result<u64> {
        let thread = store
            .workspace
            .threads
            .get(thread_id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Thread does not exist"))?;
        if thread.runs.last().is_some_and(|run| run.id == id)
            && let Some(active) = store.active.get(&id)
        {
            active.stop.send_replace(true);
        }
        Ok(store.workspace.sequence)
    }

    pub(super) fn respond_to_approval(
        &self,
        thread_id: &str,
        run_id: Uuid,
        id: Uuid,
        approved: bool,
    ) -> io::Result<()> {
        let mut store = self.lock()?;
        side_chat::main_thread_only(&store.workspace, thread_id)?;
        let resolved = || {
            io::Error::new(
                io::ErrorKind::NotFound,
                "This approval is no longer pending",
            )
        };
        let active = store.active.get(&run_id).ok_or_else(resolved)?;
        if *active.stop.borrow() {
            return Err(resolved());
        }
        let responses = active.approvals.clone();
        let run = store
            .workspace
            .thread_mut(thread_id)?
            .runs
            .last_mut()
            .filter(|run| run.id == run_id && run.status.is_active())
            .ok_or_else(resolved)?;
        let index = run
            .approvals
            .iter()
            .position(|approval| approval.id == id)
            .ok_or_else(resolved)?;
        if approved && !run.approvals[index].prompt.can_approve {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "This request cannot be approved once",
            ));
        }
        responses
            .send(ApprovalResponse { id, approved })
            .map_err(|_| resolved())?;
        run.approvals.remove(index);
        store.workspace.sequence += 1;
        self.changes.send_replace(store.workspace.sequence);
        Ok(())
    }

    pub(super) async fn shutdown(self: &Arc<Self>) {
        let mut changes = self.subscribe();
        if let Ok(mut store) = self.lock() {
            store.shutting_down = true;
            for active in store.active.values() {
                active.stop.send_replace(true);
            }
        }
        let service = Arc::clone(self);
        let terminals = tokio::task::spawn_blocking(move || service.terminals.shutdown());
        let _ = timeout(Duration::from_secs(12), async {
            while self.lock().is_ok_and(|store| !store.active.is_empty()) {
                if changes.changed().await.is_err() {
                    break;
                }
            }
        })
        .await;
        let _ = terminals.await;
    }

    async fn execute(
        &self,
        job: Job,
        mut stop: watch::Receiver<bool>,
        mut responses: mpsc::UnboundedReceiver<ApprovalResponse>,
    ) {
        let outcome = if *stop.borrow() {
            Ok(TurnStatus::Interrupted)
        } else {
            let connection = if let Some(context) = &job.side_chat {
                Codex::connect_side_chat(
                    &self.codex,
                    self.path.parent().expect("workspace data directory"),
                    &job.directory,
                    context.clone(),
                )
                .await
            } else {
                Codex::connect(&self.codex).await
            };
            match connection {
                Ok(mut codex) => {
                    let outcome = self.run(&mut codex, &job, &mut stop, &mut responses).await;
                    let _ = codex.shutdown().await;
                    outcome
                }
                Err(error) => Err(error),
            }
        };
        let (status, error) = match outcome {
            Ok(TurnStatus::Completed) => (RunStatus::Completed, None),
            Ok(TurnStatus::Interrupted) => (RunStatus::Interrupted, None),
            Ok(TurnStatus::Failed { message }) => (
                RunStatus::Failed,
                message.or_else(|| Some("Codex turn failed".into())),
            ),
            Err(error) => (RunStatus::Failed, Some(error.to_string())),
        };
        if let Ok(mut store) = self.lock() {
            let mut draft = store.workspace.clone();
            if let Ok(thread) = draft.thread_mut(&job.thread_id)
                && let Some(run) = thread.runs.last_mut().filter(|run| run.id == job.id)
            {
                run.finish(status, error);
                if status == RunStatus::Failed {
                    thread.wake_for_attention(OffsetDateTime::now_utc());
                }
                thread.updated_at = timestamp();
                draft.sequence = store.workspace.sequence + 1;
                if let Err(error) = self.persist(&draft) {
                    draft
                        .thread_mut(&job.thread_id)
                        .expect("thread exists")
                        .runs
                        .last_mut()
                        .expect("run exists")
                        .finish(
                            RunStatus::Failed,
                            Some(format!("Could not save run: {error}")),
                        );
                }
                self.publish(&mut store, draft);
            }
            store.active.remove(&job.id);
        }
    }

    async fn run(
        &self,
        provider: &mut dyn Provider,
        job: &Job,
        stop: &mut watch::Receiver<bool>,
        responses: &mut mpsc::UnboundedReceiver<ApprovalResponse>,
    ) -> io::Result<TurnStatus> {
        let request = match &job.native_id {
            Some(thread_id) => ThreadRequest::Resume { thread_id },
            None => ThreadRequest::New {
                cwd: &job.directory,
                model: Some(&job.model),
            },
        };
        let native_id = provider.open_thread(request).await?;
        self.edit(|workspace| {
            workspace.thread_mut(&job.thread_id)?.native_id = Some(native_id.clone());
            Ok(())
        })?;
        if *stop.borrow() {
            return Ok(TurnStatus::Interrupted);
        }
        let turn = provider
            .start_turn(TurnRequest {
                thread_id: &native_id,
                text: &job.text,
                model: Some(&job.model),
                workspace: Some(&job.directory),
                options: &job.options,
            })
            .await?;
        self.edit(|workspace| workspace.thread_mut(&job.thread_id)?.start_run())?;
        let mut interrupted = false;
        let mut usage_baseline = None;
        let mut pending_approvals = HashMap::<RequestId, Uuid>::new();
        loop {
            let event = if interrupted {
                timeout(Duration::from_secs(8), provider.next_event())
                    .await
                    .map_err(|_| {
                        io::Error::new(io::ErrorKind::TimedOut, "Codex did not stop the turn")
                    })??
            } else {
                tokio::select! {
                    biased;
                    _ = stop.changed() => {
                        timeout(Duration::from_secs(5), provider.interrupt_turn(&turn)).await
                            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "Codex did not acknowledge stop"))??;
                        interrupted = true;
                        continue;
                    }
                    Some(response) = responses.recv() => {
                        if let Some(id) = pending_approvals.iter()
                            .find(|(_, id)| **id == response.id)
                            .map(|(id, _)| id.clone())
                        {
                            pending_approvals.remove(&id);
                            provider.respond_to_approval(&id, response.approved).await?;
                        }
                        continue;
                    }
                    event = provider.next_event() => event?,
                }
            };
            if let ProviderEvent::ApprovalRequested {
                turn: current, id, ..
            } = &event
                && (current != &turn || interrupted || job.side_chat.is_some())
            {
                provider.respond_to_approval(id, false).await?;
                continue;
            }
            let mut store = self.lock()?;
            let thread = store.workspace.thread_mut(&job.thread_id)?;
            let run = thread.runs.last_mut().expect("active run");
            match event {
                ProviderEvent::TextDelta {
                    turn: current,
                    item_id,
                    delta,
                } if current == turn => run.update_reply(item_id, &delta, false),
                ProviderEvent::TextCompleted {
                    turn: current,
                    item_id,
                    text,
                } if current == turn => run.update_reply(item_id, &text, true),
                ProviderEvent::Usage {
                    turn: current,
                    total,
                    last,
                } if current.thread_id == turn.thread_id => {
                    let baseline = usage_baseline.replace(total);
                    if current != turn {
                        continue;
                    }
                    let delta = baseline
                        .and_then(|previous| usage_delta(previous, total))
                        .unwrap_or(last);
                    run.token_usage.get_or_insert_default().add(delta);
                }
                ProviderEvent::Subagents {
                    parent,
                    agents,
                    discover,
                } if job.side_chat.is_none()
                    && (parent == turn.thread_id
                        || thread.subagents.iter().any(|agent| agent.id == parent)) =>
                {
                    if !record_subagents(&mut thread.subagents, agents, discover) {
                        continue;
                    }
                }
                ProviderEvent::ApprovalRequested { id, prompt, .. } => {
                    if pending_approvals.contains_key(&id) {
                        continue;
                    }
                    let key = Uuid::new_v4();
                    pending_approvals.insert(id, key);
                    run.approvals.push(PendingApproval { id: key, prompt });
                    thread.wake_for_attention(OffsetDateTime::now_utc());
                }
                ProviderEvent::ApprovalResolved(id) => {
                    let Some(key) = pending_approvals.remove(&id) else {
                        continue;
                    };
                    run.approvals.retain(|approval| approval.id != key);
                }
                ProviderEvent::TurnFinished {
                    turn: current,
                    status,
                } if current == turn => return Ok(status),
                _ => continue,
            }
            thread.updated_at = timestamp();
            store.workspace.sequence += 1;
            self.changes.send_replace(store.workspace.sequence);
        }
    }

    fn lock(&self) -> io::Result<MutexGuard<'_, Store>> {
        self.store
            .lock()
            .map_err(|_| io::Error::other("Workspace state is unavailable"))
    }

    fn commit(&self, store: &mut Store, mut draft: Workspace) -> io::Result<u64> {
        draft.sequence = store.workspace.sequence + 1;
        self.persist(&draft)?;
        Ok(self.publish(store, draft))
    }

    fn publish(&self, store: &mut Store, draft: Workspace) -> u64 {
        store.workspace = draft;
        let sequence = store.workspace.sequence;
        self.changes.send_replace(sequence);
        sequence
    }

    fn persist(&self, workspace: &Workspace) -> io::Result<()> {
        let mut file =
            tempfile::NamedTempFile::new_in(self.path.parent().expect("workspace data directory"))?;
        serde_json::to_writer(file.as_file_mut(), workspace)?;
        file.as_file().sync_all()?;
        file.persist(&self.path).map_err(|error| error.error)?;
        Ok(())
    }
}

// Codex reports a thread-wide total and the last request's usage. A newly
// connected provider or a reset of that total starts a new baseline.
fn usage_delta(previous: TokenUsage, current: TokenUsage) -> Option<TokenUsage> {
    Some(TokenUsage {
        input_tokens: current.input_tokens.checked_sub(previous.input_tokens)?,
        cached_input_tokens: current
            .cached_input_tokens
            .checked_sub(previous.cached_input_tokens)?,
        output_tokens: current.output_tokens.checked_sub(previous.output_tokens)?,
    })
}

impl ProviderCatalog {
    fn failed(installed: bool, error: io::Error) -> Self {
        Self {
            instance_id: CODEX_INSTANCE,
            display_name: "Codex",
            models: Vec::new(),
            installed,
            available: false,
            checked_at: timestamp(),
            error: Some(error.to_string()),
        }
    }
}
