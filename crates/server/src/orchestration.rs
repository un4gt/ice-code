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

use t3coder_core::orchestration::{
    ModelSelection, ProviderModel, RunStatus, Thread, TokenUsage, Workspace, timestamp,
};
use tokio::{runtime::Handle, sync::watch, time::timeout};
use uuid::Uuid;

use crate::provider::{Codex, Provider, ProviderEvent, ThreadRequest, TurnRequest, TurnStatus};

pub(super) const CODEX_INSTANCE: &str = "codex";
pub(super) const RUNTIME_MODE: &str = "auto-accept-edits";

pub(super) struct Orchestration {
    path: PathBuf,
    _lock: File,
    store: Mutex<Store>,
    changes: watch::Sender<u64>,
    pub(super) catalog: watch::Sender<ProviderCatalog>,
    codex: OsString,
    last_probe: tokio::sync::Mutex<Option<Instant>>,
    runtime: Handle,
}

struct Store {
    workspace: Workspace,
    active: HashMap<Uuid, watch::Sender<bool>>,
    shutting_down: bool,
}

#[derive(Clone, Debug)]
pub struct ProviderCatalog {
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
}

pub(super) struct Prompt {
    pub(super) id: String,
    pub(super) text: String,
    pub(super) model: Option<ModelSelection>,
}

struct Job {
    id: Uuid,
    thread_id: String,
    native_id: Option<String>,
    directory: PathBuf,
    model: String,
    text: String,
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
            store: Mutex::new(Store {
                workspace,
                active: HashMap::new(),
                shutting_down: false,
            }),
            changes: watch::Sender::new(sequence),
            catalog: watch::Sender::new(ProviderCatalog {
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

    pub(super) fn open_thread(
        self: &Arc<Self>,
        thread: NewThread,
        prompt: Option<Prompt>,
    ) -> io::Result<(Thread, u64)> {
        self.validate_model(&thread.model)?;
        let mut store = self.lock()?;
        let mut draft = store.workspace.clone();
        draft.open_thread(
            thread.id.clone(),
            thread.project_id,
            thread.title,
            thread.model,
        )?;
        self.apply_prompt(&mut store, draft, &thread.id, prompt)
    }

    pub(super) fn send(self: &Arc<Self>, thread_id: &str, prompt: Prompt) -> io::Result<u64> {
        let mut store = self.lock()?;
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
            self.validate_model(prompt.model.as_ref().unwrap_or(&thread.model))?;
            thread.begin(prompt.id, prompt.text, prompt.model)?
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
            }
        });
        let sequence = self.commit(store, draft)?;
        if let Some(job) = job {
            let (stop, stopped) = watch::channel(false);
            store.active.insert(job.id, stop);
            let service = Arc::clone(self);
            self.runtime
                .spawn(async move { service.execute(job, stopped).await });
        }
        Ok((thread, sequence))
    }

    pub(super) fn interrupt(&self, thread_id: &str, id: Uuid) -> io::Result<u64> {
        let store = self.lock()?;
        let thread = store
            .workspace
            .threads
            .get(thread_id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Thread does not exist"))?;
        if thread.runs.last().is_some_and(|run| run.id == id)
            && let Some(stop) = store.active.get(&id)
        {
            stop.send_replace(true);
        }
        Ok(store.workspace.sequence)
    }

    pub(super) async fn shutdown(&self) {
        let mut changes = self.subscribe();
        if let Ok(mut store) = self.lock() {
            store.shutting_down = true;
            for stop in store.active.values() {
                stop.send_replace(true);
            }
        }
        let _ = timeout(Duration::from_secs(12), async {
            while self.lock().is_ok_and(|store| !store.active.is_empty()) {
                if changes.changed().await.is_err() {
                    break;
                }
            }
        })
        .await;
    }

    async fn execute(&self, job: Job, mut stop: watch::Receiver<bool>) {
        let outcome = if *stop.borrow() {
            Ok(TurnStatus::Interrupted)
        } else {
            match Codex::connect(&self.codex).await {
                Ok(mut codex) => {
                    let outcome = self.run(&mut codex, &job, &mut stop).await;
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
            })
            .await?;
        self.edit(|workspace| {
            let thread = workspace.thread_mut(&job.thread_id)?;
            let run = thread.runs.last_mut().expect("active run");
            run.start();
            thread.updated_at = timestamp();
            Ok(())
        })?;
        let mut interrupted = false;
        let mut usage_baseline = None;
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
                    event = provider.next_event() => event?,
                }
            };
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
            models: Vec::new(),
            installed,
            available: false,
            checked_at: timestamp(),
            error: Some(error.to_string()),
        }
    }
}
