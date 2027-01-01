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

use ice::{
    environment::{EnvironmentIdentity, EnvironmentSource},
    orchestration::{
        ActivityKind, ActivityStatus, Attachment, AttachmentKind, ContextUsage, ModelSelection,
        ModelSpeed, PendingApproval, PendingQuestion, Run, RunStatus, SteerReceipt, SteeredMessage,
        Subagent, Thread, TurnOptions, Workspace, timestamp,
    },
    provider::failure::ProviderFailure,
    terminal::Key,
    workspace,
};
use time::OffsetDateTime;
use tokio::{
    runtime::Handle,
    sync::{mpsc, oneshot, watch},
    time::timeout,
};
use uuid::Uuid;

use crate::{
    environment::LocalEnvironment,
    mcp,
    provider::{
        Codex, FileInput, Provider, ProviderEvent, RequestId, TurnRequest, TurnStatus,
        native::NativeProviders,
        registry::{
            self, ProviderCatalog, ProviderCatalogs, ProviderDriver, ProviderInstanceConfig,
        },
    },
    terminal::{self, Launch, OpenMode, Opened},
};
use futures_util::{StreamExt, stream};

fn start_provider_turn(
    thread: &mut Thread,
    provider: &dyn Provider,
    turn: &crate::provider::Turn,
) -> io::Result<()> {
    thread.start_run()?;
    let run = thread
        .runs
        .last_mut()
        .ok_or_else(|| io::Error::other("Missing active run"))?;
    run.provider_turn_id = Some(turn.turn_id.clone());
    run.provider_thread_id = Some(turn.thread_id.clone());
    if let Some(wait) = run.provider_wait.take() {
        tracing::info!(?wait, event = "turn_started", "provider progress resumed");
    }
    if let Some(usage) = provider.context_usage(&turn.thread_id) {
        record_context(thread, usage.clone());
    }
    Ok(())
}

fn record_context(thread: &mut Thread, mut usage: ContextUsage) -> bool {
    usage.retain_window(thread.context_usage().as_ref());
    let Some(run) = thread.runs.last_mut() else {
        return false;
    };
    if run.context_usage.as_ref() == Some(&usage) {
        return false;
    }
    run.context_usage = Some(usage);
    true
}

mod agent_history;
mod checkout;
mod codex_export;
mod codex_sessions;
mod delegation;
mod delivery;
mod environment_settings;
mod idle_compaction;
mod inventory;
#[cfg(test)]
mod mcp_tests;
mod native_handoff;
mod native_sessions;
mod output;
mod persistence;
mod progress;
pub(crate) use persistence::Pages;
use progress::Progress;
mod provider_settings;
mod pull_requests;
mod retry;
pub(super) mod review_guides;
pub(super) mod rollback;
mod scheduled;
mod secrets;
mod side_chat;
#[cfg(test)]
mod test_provider;
mod thread_references;
pub(crate) mod timeline;
mod title;
pub(super) mod transfer;

pub(super) use delegation::{
    pending_delegated, result_run as task_result_run, result_summary as task_result_summary,
    task_status as delegated_status,
};
pub(super) use delivery::{DeliveryMode, QueueChange};
pub(super) use output::validate_output_request;
pub(super) use scheduled::{next_scheduled_run, update_schedule_deadline};
pub use secrets::SecretAnswer;
pub(super) use secrets::SecretStore;
pub use side_chat::SideChatDraft;

pub(super) const CODEX_INSTANCE: &str = "codex";
const PRIMARY_PROBE_LIMIT: usize = 2;
const PRIMARY_PROBE_CONCURRENCY: usize = 2;
const BACKGROUND_PROBE_CONCURRENCY: usize = 2;
const PROVIDER_PROBE_TIMEOUT: Duration = Duration::from_secs(50);

struct ProbeJob {
    id: String,
    rev: Uuid,
    config: ProviderInstanceConfig,
    catalog: ProviderCatalog,
    setup: Option<crate::provider::claude::setup::Status>,
    cancelled: oneshot::Receiver<()>,
}
pub(super) const RUNTIME_MODE: &str = "auto-accept-edits";

pub(super) struct Orchestration {
    userdata: PathBuf,
    pub(super) config: ice::config::ConfigFile,
    pub(super) configuration_error: Option<String>,
    environment: Box<dyn EnvironmentSource>,
    store: Mutex<Store>,
    _lock: File,
    pub(super) workspace_epoch: Uuid,
    changes: watch::Sender<u64>,
    pub(super) catalog: watch::Sender<ProviderCatalogs>,
    pub(super) terminals: terminal::Manager,
    native_providers: NativeProviders,
    antigravity_install: tokio::sync::Mutex<Option<provider_settings::Installation>>,
    antigravity_logins: crate::provider::antigravity::login::Logins,
    codex_override: Option<OsString>,
    last_probe: tokio::sync::Mutex<Option<Instant>>,
    probe_revisions: tokio::sync::Mutex<HashMap<String, Uuid>>,
    probe_cancellations: tokio::sync::Mutex<HashMap<String, tokio::sync::oneshot::Sender<()>>>,
    inventories: inventory::Cache,
    runtime: Handle,
    pub(super) mcp: Mutex<Option<mcp::Server>>,
    thread_cli: Mutex<tokio::task::JoinSet<()>>,
    pub(super) pairing: std::sync::OnceLock<crate::launch::PairingEndpoint>,
    pub(super) uploads: mcp::Uploads,
    pub(super) previews: ice_code_mcp::preview::Previews,
    pub(super) workflows: Arc<crate::workflows::Workflows>,
    pub(super) mcp_launch: tokio::sync::Mutex<()>,
    pub(super) guide_start: tokio::sync::Mutex<()>,
    pub(super) usage: crate::usage::Service,
    pub(crate) session_candidates: crate::agent_sessions::Selections,
    pub(crate) thread_pages: mcp::ThreadPages,
}

/// A bounded index of append-only mutations. The body stays in the workspace.
/// Any missing sequence forces the subscriber to reconcile from the projection.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum AppendTarget {
    Message(Uuid),
    Activity(String),
}

pub(super) struct StreamAppend {
    pub thread_id: String,
    pub run_id: Uuid,
    pub target: AppendTarget,
    pub sequence: u64,
}

struct Store {
    appends: std::collections::VecDeque<StreamAppend>,
    workspace: Workspace,
    database: persistence::WorkspaceDb,
    project_mcp_env: HashMap<String, Arc<ice::provider::mcp_environment::McpEnvironment>>,
    active: HashMap<Uuid, ActiveRun>,
    native_operations: std::collections::HashSet<String>,
    // Unlike active operations these may outlive a process. Never wait for
    // an unresolved history conflict during shutdown.
    pending_rollbacks: std::collections::HashSet<String>,
    idle_codex: HashMap<String, codex_sessions::Idle>,
    idle_native: HashMap<String, native_sessions::LiveNative>,
    shutting_down: bool,
    secret_waiters: HashMap<Uuid, usize>,
    claude_setup: HashMap<String, crate::provider::claude::setup::Status>,
}

struct ActiveRun {
    progress: Progress,
    stop: watch::Sender<bool>,
    control: mpsc::UnboundedSender<RunControl>,
    sending_queued: Option<Uuid>,
}

enum RunControl {
    DeliverCompletion,
    Background(
        crate::provider::BackgroundCommand,
        crate::provider::BackgroundReply,
    ),
    Approval {
        id: Uuid,
        approved: bool,
    },
    Answer {
        id: Uuid,
        answers: serde_json::Value,
    },
    Steer {
        message: SteeredMessage,
        queued_run: Option<Uuid>,
        response: oneshot::Sender<io::Result<u64>>,
    },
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
    pub(super) attachments: Vec<Attachment>,
    pub(super) model: Option<ModelSelection>,
    pub(super) options: TurnOptions,
    pub(super) output_schema: Option<serde_json::Value>,
}

struct Job {
    continuation: bool,
    project_id: String,
    id: Uuid,
    thread_id: String,
    instance_id: String,
    native_id: Option<String>,
    directory: PathBuf,
    model: String,
    text: String,
    attachments: Vec<Attachment>,
    options: TurnOptions,
}

impl Orchestration {
    pub(crate) async fn background(
        &self,
        run: Uuid,
        command: crate::provider::BackgroundCommand,
    ) -> io::Result<serde_json::Value> {
        let (send, receive) = oneshot::channel();
        self.lock()?
            .active
            .get(&run)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No active provider run"))?
            .control
            .send(RunControl::Background(command, send))
            .map_err(|_| io::Error::other("Provider finished"))?;
        timeout(Duration::from_secs(15), receive)
            .await
            .map_err(io::Error::other)?
            .map_err(io::Error::other)?
    }
    #[cfg(test)]
    pub(super) fn open(directory: &Path) -> io::Result<Arc<Self>> {
        Self::open_with_config(
            directory,
            ice::config::ConfigFile::new(directory.join("config.toml")),
        )
    }

    pub(super) fn open_with_config(
        directory: &Path,
        config: ice::config::ConfigFile,
    ) -> io::Result<Arc<Self>> {
        let started = Instant::now();
        tracing::debug!("opening workspace");
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(directory.join("workspace.lock"))?;
        lock.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => io::Error::new(
                io::ErrorKind::WouldBlock,
                "The ICE Code data directory is already in use",
            ),
            TryLockError::Error(error) => error,
        })?;
        let (mut database, mut workspace) = persistence::WorkspaceDb::open(directory)?;
        let mut configuration_error = environment_settings::load(&config, &mut workspace)
            .err()
            .map(|error| format!("Could not load environment settings: {error}"));
        let instances = registry::instances(&config).unwrap_or_else(|error| {
            configuration_error.get_or_insert_with(|| format!("Could not load providers: {error}"));
            [(
                CODEX_INSTANCE.to_owned(),
                ProviderInstanceConfig::builtin(ProviderDriver::Codex),
            )]
            .into_iter()
            .collect()
        });
        let codex_override = env::var_os("ICE_CODEX_BIN").filter(|value| !value.is_empty());
        workspace.recover_runs();
        if ice_delivery::recover(&mut workspace)? {
            workspace.sequence += 1;
            database.save(&workspace)?;
        }
        review_guides::recover(&mut workspace);
        for task in workspace.scheduled_tasks.values_mut() {
            if task.last_run_status == ice::orchestration::ScheduledRunStatus::Running
                && workspace.threads.values().any(|thread| {
                    thread
                        .runs
                        .iter()
                        .any(|run| Some(run.id) == task.last_run_id)
                })
            {
                task.last_run_status = ice::orchestration::ScheduledRunStatus::Failed;
                task.last_run_error = Some("Server restarted during the scheduled run".into());
            }
        }
        let sequence = workspace.sequence;
        tracing::info!(
            projects = workspace.projects.len(),
            threads = workspace.threads.len(),
            providers = instances.len(),
            elapsed_ms = started.elapsed().as_millis(),
            "workspace loaded"
        );
        let pending_rollbacks: std::collections::HashSet<_> = workspace
            .threads
            .summaries()
            .filter(|thread| thread.metadata.native_rollback.is_some())
            .map(|thread| thread.id.clone())
            .collect();
        let result = Arc::new(Self {
            userdata: directory.to_owned(),
            config,
            configuration_error,
            _lock: lock,
            environment: Box::new(LocalEnvironment::load(directory)?),
            workspace_epoch: Uuid::new_v4(),
            store: Mutex::new(Store {
                appends: Default::default(),
                project_mcp_env: HashMap::new(),
                workspace,
                database,
                active: HashMap::new(),
                native_operations: Default::default(),
                pending_rollbacks: pending_rollbacks.clone(),
                idle_codex: HashMap::new(),
                idle_native: HashMap::new(),
                shutting_down: false,
                secret_waiters: HashMap::new(),
                claude_setup: HashMap::new(),
            }),
            changes: watch::Sender::new(sequence),
            terminals: terminal::Manager::new(),
            native_providers: NativeProviders::default(),
            antigravity_logins: Default::default(),
            antigravity_install: Default::default(),
            catalog: watch::Sender::new(
                instances
                    .iter()
                    .map(|(id, config)| (id.clone(), registry::catalog(id, config)))
                    .collect(),
            ),
            codex_override,
            last_probe: tokio::sync::Mutex::new(None),
            probe_cancellations: Default::default(),
            probe_revisions: Default::default(),
            inventories: Default::default(),
            runtime: Handle::current(),
            mcp: Mutex::new(None),
            thread_cli: Mutex::new(tokio::task::JoinSet::new()),
            pairing: Default::default(),
            uploads: mcp::Uploads::default(),
            previews: Default::default(),
            workflows: crate::workflows::Workflows::open(directory)?,
            mcp_launch: tokio::sync::Mutex::new(()),
            guide_start: tokio::sync::Mutex::new(()),
            usage: crate::usage::Service::default(),
            session_candidates: Default::default(),
            thread_pages: Default::default(),
        });
        result.recover_rollbacks(pending_rollbacks);
        result.start_scheduler();
        result.workflows.start(&result);
        result.start_pull_request_watches();
        result.start_secret_cleanup();
        Ok(result)
    }

    pub(super) fn environment(&self) -> &EnvironmentIdentity {
        self.environment.identity()
    }

    pub(super) fn userdata(&self) -> &Path {
        &self.userdata
    }

    pub(crate) async fn opencode_for_sessions(
        &self,
        config: &ProviderInstanceConfig,
        cwd: &Path,
        instance_id: &str,
    ) -> io::Result<Arc<crate::provider::opencode::Instance>> {
        self.native_providers
            .opencode(
                config,
                cwd,
                &self.userdata,
                instance_id,
                &mut Default::default(),
            )
            .await
    }

    pub(super) fn open_terminal(
        &self,
        key: Key,
        launch: Launch,
        mode: OpenMode,
        history_limit: usize,
    ) -> io::Result<Option<Opened>> {
        let thread = key.thread_id.clone();
        // Resolve workspace roots once before locking the terminal registry so PTY attach
        // never nests `store.lock()` inside `terminal::Manager.registry`.
        let allowed = self.read(|workspace| {
            side_chat::main_thread_only(workspace, &thread)?;
            Ok::<_, io::Error>(if let Some(thread) = workspace.threads.get(&thread) {
                TerminalRoots::Thread(
                    workspace
                        .projects
                        .get(&thread.project_id)
                        .filter(|_| thread.metadata.archived_at.is_none())
                        .map(|project| {
                            vec![
                                thread
                                    .metadata
                                    .worktree_path
                                    .clone()
                                    .unwrap_or_else(|| project.root.clone()),
                            ]
                        })
                        .unwrap_or_default(),
                )
            } else if Uuid::parse_str(&thread).is_ok() {
                TerminalRoots::Draft(
                    workspace
                        .projects
                        .values()
                        .map(|project| project.root.clone())
                        .collect(),
                )
            } else {
                TerminalRoots::Missing
            })
        })??;
        self.terminals
            .open(key, launch, mode, history_limit, |requested| {
                resolve_terminal_directory(&allowed, requested)
            })
    }

    pub(super) fn probe(self: &Arc<Self>) {
        let service = Arc::clone(self);
        self.runtime.spawn(async move {
            service.refresh_catalog().await;
            service.resume_provider_queues();
        });
    }

    fn resume_provider_queues(self: &Arc<Self>) {
        let Ok(mut store) = self.lock() else {
            return;
        };
        if store.shutting_down {
            return;
        }
        let queued = store
            .workspace
            .threads
            .summaries()
            .filter(|thread| !thread.queued.is_empty())
            .map(|thread| thread.id.clone())
            .collect::<Vec<_>>();
        for id in queued {
            if let Err(error) = self.advance_queue(&mut store, &id) {
                tracing::warn!(kind = ?error.kind(), "could not resume the queued message");
            }
        }
    }

    pub(super) async fn refresh_catalog(&self) {
        {
            let mut last_probe = self.last_probe.lock().await;
            if last_probe.is_some_and(|time| time.elapsed() < Duration::from_secs(30)) {
                return;
            }
            *last_probe = Some(Instant::now());
        }
        self.refresh_instances(None).await;
    }

    async fn refresh_instances(&self, only: Option<&str>) {
        let started = Instant::now();
        // Claim revisions together with the settings snapshot. A slower probe cannot
        // overwrite a newer edit, even when a manual refresh and a toggle overlap.
        let mut revisions = self.probe_revisions.lock().await;
        let instances = match registry::instances(&self.config) {
            Ok(instances) => instances,
            Err(error) => {
                tracing::warn!(kind = ?error.kind(), "could not read provider configuration");
                return;
            }
        };
        let (overrides, priority) = match self.read(|workspace| {
            (
                workspace
                    .environment_preferences
                    .project_settings_overrides
                    .clone(),
                probe_priority_order(workspace),
            )
        }) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                tracing::warn!(kind = ?error.kind(), "could not read project provider settings");
                return;
            }
        };
        let mut jobs = Vec::new();
        if only.is_none() {
            revisions.retain(|id, _| instances.contains_key(id));
            self.catalog.send_if_modified(|catalogs| {
                let before = catalogs.len();
                catalogs.retain(|id, _| instances.contains_key(id));
                catalogs.len() != before
            });
        }
        for (id, config) in instances {
            if only.is_some_and(|target| target != id) {
                continue;
            }
            let rev = Uuid::new_v4();
            revisions.insert(id.clone(), rev);
            let mut catalog = registry::catalog(&id, &config);
            if catalog.driver == ProviderDriver::Antigravity {
                catalog.runtime.managed_runtime =
                    crate::provider::antigravity::installation::present(self.userdata());
            }
            catalog.project_enabled = overrides
                .iter()
                .filter_map(|(project, settings)| {
                    Some((
                        project.clone(),
                        settings.provider_instances.get(&id)?.enabled?,
                    ))
                })
                .collect();
            let enabled = catalog.enabled_in_any_project();
            registry::include_custom_models(&mut catalog);
            let setup = if enabled
                && config.driver == ProviderDriver::Claude
                && !config.options.contains_key("sidecar_path")
            {
                self.lock()
                    .ok()
                    .and_then(|store| store.claude_setup.get(&id).copied())
            } else {
                None
            };
            if setup == Some(crate::provider::claude::setup::Status::Installing) {
                catalog.error = Some(crate::provider::claude::setup::INSTALLING.into());
                self.catalog.send_modify(|entries| {
                    entries.insert(id.clone(), catalog);
                });
                continue;
            }
            if !enabled || only.is_some() {
                self.catalog.send_modify(|entries| {
                    if enabled
                        && let Some(previous) = entries.get_mut(&id)
                        && previous.driver == catalog.driver
                    {
                        previous.enabled = catalog.enabled;
                        previous
                            .project_enabled
                            .clone_from(&catalog.project_enabled);
                        previous.display_name.clone_from(&catalog.display_name);
                        previous.command.clone_from(&catalog.command);
                        previous
                            .instance_settings
                            .clone_from(&catalog.instance_settings);
                        previous.custom_models.clone_from(&catalog.custom_models);
                        registry::include_custom_models(previous);
                    } else {
                        entries.insert(id.clone(), catalog.clone());
                    }
                });
            }
            let mut cancellations = self.probe_cancellations.lock().await;
            cancellations.remove(&id);
            if enabled {
                let (stop, cancelled) = tokio::sync::oneshot::channel();
                cancellations.insert(id.clone(), stop);
                jobs.push(ProbeJob {
                    id,
                    rev,
                    config,
                    catalog,
                    setup,
                    cancelled,
                });
            }
        }
        drop(revisions);
        let (primary, background) = partition_probe_jobs(jobs, &priority, |job| &job.id);
        tracing::debug!(
            primary = primary.len(),
            background = background.len(),
            "probing providers"
        );
        self.run_probe_batch(primary, PRIMARY_PROBE_CONCURRENCY)
            .await;
        self.run_probe_batch(background, BACKGROUND_PROBE_CONCURRENCY)
            .await;
        tracing::debug!(
            elapsed_ms = started.elapsed().as_millis(),
            "provider probes finished"
        );
    }

    async fn run_probe_batch(&self, jobs: Vec<ProbeJob>, concurrency: usize) {
        if jobs.is_empty() {
            return;
        }
        stream::iter(jobs)
            .for_each_concurrent(concurrency, |job| async move {
                let ProbeJob {
                    id,
                    rev,
                    config,
                    catalog,
                    setup,
                    cancelled,
                } = job;
                let fallback = catalog.clone();
                let mut probed = tokio::select! {
                    biased;
                    _ = cancelled => return,
                    outcome = timeout(PROVIDER_PROBE_TIMEOUT, self.probe_provider(catalog, &config)) => {
                        match outcome {
                            Ok(catalog) => catalog,
                            Err(_) => failed_catalog(
                                fallback,
                                io::Error::new(
                                    io::ErrorKind::TimedOut,
                                    "Provider probe timed out",
                                ),
                            ),
                        }
                    }
                };
                if let Some(crate::provider::claude::setup::Status::Failed(reason)) = setup
                    && !probed.available
                    && (probed.runtime.resolved_path.is_none()
                        || probed.error.as_deref()
                            == Some(crate::provider::claude::setup::REQUIRED))
                {
                    probed.error = Some(format!(
                        "{} {reason}",
                        crate::provider::claude::setup::REQUIRED
                    ));
                }
                let revisions = self.probe_revisions.lock().await;
                if revisions.get(&id) != Some(&rev) {
                    return;
                }
                self.probe_cancellations.lock().await.remove(&id);
                self.catalog.send_modify(|entries| {
                    if let Some(previous) = entries.get(&id)
                        && previous.driver == probed.driver
                        && previous.command == probed.command
                        && (previous.runtime.resolved_path == probed.runtime.resolved_path
                            || probed.runtime.resolved_path.is_none())
                    {
                        registry::retain_models(&mut probed, previous);
                    }
                    registry::include_custom_models(&mut probed);
                    entries.insert(id, probed);
                });
            })
            .await;
    }

    async fn probe_provider(
        &self,
        mut catalog: ProviderCatalog,
        config: &ProviderInstanceConfig,
    ) -> ProviderCatalog {
        if catalog.driver != ProviderDriver::Codex {
            let result = self
                .native_providers
                .probe(
                    config,
                    self.userdata(),
                    self.userdata(),
                    &catalog.instance_id,
                    &mut catalog.runtime,
                )
                .await;
            return match result {
                Ok(models) => {
                    catalog.installed = true;
                    catalog.available = !models.is_empty();
                    catalog.error = models
                        .is_empty()
                        .then(|| "The provider reported no available models".into());
                    catalog.models = models;
                    catalog
                }
                Err(error) => failed_catalog(catalog, error),
            };
        }
        if catalog.instance_id != CODEX_INSTANCE {
            return failed_catalog(
                catalog,
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    "Use the codex instance for Codex",
                ),
            );
        }
        let command = self.codex_command(catalog.command.as_deref());
        let command =
            match crate::provider::codex::command::resolve_runtime(&command, &mut catalog.runtime)
                .await
            {
                Ok(command) => command,
                Err(error) => return failed_catalog(catalog, error),
            };
        match Codex::connect_command(command).await {
            Ok(mut codex) => {
                let result = codex.catalog().await;
                if result.as_ref().is_ok_and(|c| c.available)
                    && let Ok(inventory) = codex.inventory(self.userdata()).await
                {
                    catalog.runtime.inventory = inventory;
                }
                let _ = codex.shutdown().await;
                match result {
                    Ok(result) => {
                        catalog.models = result.models;
                        catalog.runtime.version = result.version;
                        catalog.runtime.usage_limits = result.usage_limits;
                        catalog.runtime.auth = result.auth;
                        catalog.installed = true;
                        catalog.available = result.available;
                        catalog.error = (!result.available)
                            .then(|| "Sign in to Codex to use this provider".into());
                        catalog
                    }
                    Err(error) => failed_catalog(catalog, error),
                }
            }
            Err(error) => failed_catalog(catalog, error),
        }
    }

    pub(super) async fn reload_catalog(self: &Arc<Self>) {
        crate::provider::discovery::refresh().await;
        self.inventories.lock().await.clear();
        *self.last_probe.lock().await = None;
        self.refresh_catalog().await;
        self.resume_provider_queues();
    }

    fn codex_command(&self, configured: Option<&str>) -> OsString {
        configured
            .filter(|path| !path.is_empty())
            .map(OsString::from)
            .or_else(|| self.codex_override.clone())
            .unwrap_or_else(|| "codex".into())
    }

    fn codex_executable(&self) -> OsString {
        let catalogs = self.catalog.borrow();
        self.codex_command(
            catalogs
                .get(CODEX_INSTANCE)
                .and_then(|catalog| catalog.command.as_deref()),
        )
    }

    pub(super) fn attachment_root(&self) -> PathBuf {
        self.userdata.join("attachments")
    }

    pub(super) fn subscribe(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    pub(super) async fn previous_subagents(&self, thread_id: &str) -> io::Result<Vec<Subagent>> {
        let native = self.read(|w| {
            let thread = w.threads.get(thread_id).filter(|t| !t.is_side_chat())?;
            Some((
                thread.native_id.clone()?,
                thread.project_id.clone(),
                thread.model.instance_id.clone(),
            ))
        })?;
        let Some((native, project, instance)) = native else {
            return Ok(Vec::new());
        };
        let antigravity_auth = self
            .catalog
            .borrow()
            .get(&instance)
            .filter(|c| c.driver == ProviderDriver::Antigravity)
            .map(|c| c.runtime.environment_auth);
        if let Some(environment_auth) = antigravity_auth {
            use crate::provider::antigravity::profile;
            let profile = profile::active_root(self.userdata(), &instance, environment_auth)
                .join(profile::app_data_name(environment_auth));
            return tokio::task::spawn_blocking(move || {
                crate::provider::antigravity::children::list(&profile, &native)
            })
            .await
            .map_err(io::Error::other)?;
        }
        if instance != CODEX_INSTANCE {
            return Ok(Vec::new());
        }
        let mut provider = self.codex_for_project(&project).await?;
        let result = provider.read_subagents(&native).await;
        let _ = provider.shutdown().await;
        result
    }

    pub(super) fn read_stream<T>(
        &self,
        read: impl FnOnce(&Workspace, &std::collections::VecDeque<StreamAppend>) -> T,
    ) -> io::Result<T> {
        self.lock()
            .map(|store| read(&store.workspace, &store.appends))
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

    pub(crate) fn delete_thread_if_unused(&self, thread_id: &str) -> io::Result<(bool, u64)> {
        let (deleted, sequence) = {
            let mut store = self.lock()?;
            let removable = store
                .workspace
                .threads
                .get(thread_id)
                .is_some_and(|thread| {
                    thread.runs.is_empty()
                        && thread.queued.is_empty()
                        && !store
                            .workspace
                            .threads
                            .values()
                            .any(|child| child.is_side_chat_of(thread_id))
                });
            if !removable {
                return Ok((false, store.workspace.sequence));
            }
            let mut draft = store.workspace.clone();
            draft.mutate_thread(
                thread_id,
                ice::orchestration::ThreadMutation::Delete,
                OffsetDateTime::now_utc(),
            )?;
            let sequence = self.commit(&mut store, draft)?;
            (true, sequence)
        };
        if deleted && let Err(error) = self.terminals.close(thread_id, None, true) {
            tracing::warn!(kind = ?error.kind(), "could not close terminal");
        }
        Ok((deleted, sequence))
    }

    pub(super) fn validate_model(
        &self,
        selection: &ModelSelection,
        project: Option<&str>,
    ) -> io::Result<()> {
        if selection.model.trim().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Select a provider model",
            ));
        }
        let catalogs = self.catalog.borrow();
        let catalog = catalogs.get(&selection.instance_id).ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "The selected provider instance is missing from this environment. Choose a configured instance.")
        })?;
        if !catalog.enabled_for(project) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "{} is disabled for this project. Enable it in provider settings or choose a different provider.",
                    catalog.display_name
                ),
            ));
        }
        if !catalog.available {
            return Err(io::Error::other(catalog.error.clone().unwrap_or_else(
                || {
                    format!(
                        "{} has not reported a ready status. Refresh it in provider settings.",
                        catalog.display_name
                    )
                },
            )));
        }
        Ok(())
    }

    pub(crate) fn permission_supported(
        &self,
        instance_id: &str,
        mode: ice::orchestration::PermissionMode,
    ) -> bool {
        self.catalog
            .borrow()
            .get(instance_id)
            .is_some_and(|catalog| catalog.driver.permissions().contains(&mode))
    }

    pub(super) fn validate_options(
        &self,
        selection: &ModelSelection,
        options: &TurnOptions,
    ) -> io::Result<()> {
        let catalogs = self.catalog.borrow();
        let catalog = catalogs.get(&selection.instance_id).ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "Cannot check model settings because the selected provider is missing from this environment.")
        })?;
        let permission = options
            .permissions
            .unwrap_or_else(|| catalog.driver.default_permission());
        if !catalog.driver.permissions().contains(&permission) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "This provider does not support the selected permissions",
            ));
        }
        let model = catalog
            .models
            .iter()
            .find(|model| model.matches_slug(&selection.model));
        if options.reasoning_effort.is_some() || options.speed == Some(ModelSpeed::Fast) {
            let model = model.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput,
                "The provider catalog does not list the selected model. Refresh the model list before choosing reasoning or speed."))?;
            if let Some(effort) = &options.reasoning_effort
                && !model.reasoning_efforts.contains(effort)
            {
                let reason = if model.reasoning_efforts.is_empty() {
                    "No reasoning levels were reported for this model. Refresh its options or use the default level."
                } else {
                    "The requested reasoning level is not listed for this model. Choose an available level."
                };
                return Err(io::Error::new(io::ErrorKind::InvalidInput, reason));
            }
            if options.speed == Some(ModelSpeed::Fast) && !model.supports_fast {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Fast mode is not listed for the selected model. Turn off Fast or select another model.",
                ));
            }
        }
        Ok(())
    }

    pub(super) fn open_thread(
        self: &Arc<Self>,
        thread: NewThread,
        prompt: Option<Prompt>,
    ) -> io::Result<(Thread, u64)> {
        self.open_thread_with(thread, prompt, |_, _| Ok(()))
    }

    pub(super) fn open_thread_with(
        self: &Arc<Self>,
        thread: NewThread,
        prompt: Option<Prompt>,
        initialize: impl FnOnce(&mut Workspace, bool) -> io::Result<()>,
    ) -> io::Result<(Thread, u64)> {
        self.validate_model(&thread.model, Some(&thread.project_id))?;
        let mut store = self.lock()?;
        let mut draft = store.workspace.clone();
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
        initialize(&mut draft, created)?;
        self.apply_prompt(&mut store, draft, &thread.id, prompt, false)
    }

    pub(super) fn send(self: &Arc<Self>, thread_id: &str, prompt: Prompt) -> io::Result<u64> {
        self.send_with(thread_id, prompt, |_, _| Ok(()))
    }

    pub(crate) fn retry_unsent(self: &Arc<Self>, thread_id: &str, run_id: Uuid) -> io::Result<u64> {
        let mut store = self.lock()?;
        let mut draft = store.workspace.clone();
        let thread = draft.thread_mut(thread_id)?;
        if store.active.contains_key(&run_id)
            || thread.retryable_unsent().is_none_or(|run| run.id != run_id)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "This message can no longer be retried. Check the latest turn and queue.",
            ));
        }
        // Replace only the unsubmitted attempt. Keep its message ID and staged
        // attachments, and issue a new run ID so stale clicks cannot send twice.
        let previous = thread
            .runs
            .pop()
            .ok_or_else(|| io::Error::other("Missing failed turn"))?;
        let prompt = Prompt {
            id: previous.message_id,
            text: previous.prompt,
            attachments: previous.attachments,
            model: Some(previous.model),
            options: previous.options,
            output_schema: previous.output_schema,
        };
        self.apply_prompt(
            &mut store,
            draft,
            thread_id,
            Some(prompt),
            previous.fresh_context,
        )
        .map(|(_, sequence)| sequence)
    }

    pub(super) fn send_with(
        self: &Arc<Self>,
        thread_id: &str,
        prompt: Prompt,
        prepare: impl FnOnce(&mut Workspace, bool) -> io::Result<()>,
    ) -> io::Result<u64> {
        let mut store = self.lock()?;
        let mut draft = store.workspace.clone();
        let seen = draft
            .thread_mut(thread_id)?
            .runs
            .iter()
            .any(|run| run.message_id == prompt.id);
        prepare(&mut draft, seen)?;
        self.apply_prompt(&mut store, draft, thread_id, Some(prompt), false)
            .map(|(_, sequence)| sequence)
    }

    fn apply_prompt(
        self: &Arc<Self>,
        store: &mut Store,
        mut draft: Workspace,
        thread_id: &str,
        prompt: Option<Prompt>,
        fresh_context: bool,
    ) -> io::Result<(Thread, u64)> {
        if store.shutting_down {
            return Err(io::Error::new(
                io::ErrorKind::Interrupted,
                "Server is shutting down",
            ));
        }
        let run = if let Some(prompt) = prompt {
            let (project_id, target_model, seen) = {
                let thread = draft.thread_mut(thread_id)?;
                let target_model = prompt.model.clone().unwrap_or_else(|| thread.model.clone());
                let seen = thread.runs.iter().any(|r| r.message_id == prompt.id);
                if !seen {
                    prompt.check_compaction_queue(thread)?;
                }
                (thread.project_id.clone(), target_model, seen)
            };
            self.validate_model(&target_model, Some(&project_id))?;
            self.validate_options(&target_model, &prompt.options)?;
            if !seen {
                let first_side_chat_turn = draft
                    .threads
                    .get(thread_id)
                    .is_some_and(|thread| thread.is_side_chat() && thread.runs.is_empty());
                if first_side_chat_turn {
                    side_chat::inject_first_turn_context(&mut draft, thread_id);
                }
                self.prepare_provider_switch(&mut draft, thread_id, &target_model, fresh_context)?;
            }
            let thread = draft.thread_mut(thread_id)?;
            let id = thread.begin_with_attachments(
                prompt.id,
                prompt.text,
                prompt.attachments,
                prompt.model,
                prompt.options,
            )?;
            if id.is_some() {
                ice_delivery::release(thread);
                if let Some(last) = thread.runs.last_mut() {
                    last.output_schema = prompt.output_schema;
                    last.fresh_context = fresh_context;
                }
            }
            id
        } else {
            None
        };
        let thread = draft.thread_mut(thread_id)?.clone();
        let job = run.and_then(|_| {
            thread
                .runs
                .last()
                .map(|last| Job::new(&draft, &thread, last))
        });
        let sequence = self.commit(store, draft)?;
        if let Some(job) = job {
            self.spawn_job(store, job);
        }
        Ok((thread, sequence))
    }

    fn spawn_job(self: &Arc<Self>, store: &mut Store, job: Job) {
        let (stop, stopped) = watch::channel(false);
        let (control, commands) = mpsc::unbounded_channel();
        store.active.insert(
            job.id,
            ActiveRun {
                progress: Progress::default(),
                stop,
                control,
                sending_queued: None,
            },
        );
        let service = Arc::clone(self);
        self.runtime
            .spawn(async move { service.execute(job, stopped, commands).await });
    }

    pub(super) fn interrupt(&self, thread_id: &str, id: Uuid) -> io::Result<u64> {
        let mut store = self.lock()?;
        self.stop_turn(&mut store, thread_id, id)
    }

    // Persist the user's Stop before signalling the worker. RestartActive and
    // internal interrupts use interrupt_run directly so they can still advance.
    fn stop_turn(&self, store: &mut Store, thread_id: &str, id: Uuid) -> io::Result<u64> {
        let mut draft = store.workspace.clone();
        let thread = draft.thread_mut(thread_id)?;
        let Some(run) = thread
            .runs
            .last_mut()
            .filter(|run| run.id == id && run.status.is_active() && !run.stop_requested)
        else {
            return Ok(store.workspace.sequence);
        };
        if !store.active.contains_key(&id) {
            return Ok(store.workspace.sequence);
        }
        run.stop_requested = true;
        let queued = thread.queued.len();
        ice_delivery::hold_pending(thread, ice::orchestration::QueueHold::UserStopped);
        self.commit(store, draft)?;
        tracing::info!(thread_id, run_id = %id, queued, "user requested stop");
        Self::interrupt_run(store, thread_id, id)
    }

    pub(crate) fn interrupt_for_handoff(&self, thread_id: &str, id: Uuid) -> io::Result<()> {
        let store = self.lock()?;
        Self::interrupt_run(&store, thread_id, id).map(|_| ())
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
        let control = active.control.clone();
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
        control
            .send(RunControl::Approval { id, approved })
            .map_err(|_| resolved())?;
        run.approvals.remove(index);
        if let Some(active) = store.active.get_mut(&run_id) {
            active.progress.mark("approval_answered");
        }
        store.workspace.sequence += 1;
        self.changes.send_replace(store.workspace.sequence);
        Ok(())
    }

    pub(super) fn listen_for_thread_commands(self: &Arc<Self>) {
        let listener = match ice::desktop_activation::Listener::bind_thread_cli(&self.userdata) {
            Ok(listener) => listener,
            Err(error) => {
                tracing::warn!(%error, "local thread CLI unavailable");
                return;
            }
        };
        if let Ok(mut tasks) = self.thread_cli.lock() {
            tasks.spawn(mcp::thread_cli::serve(listener, Arc::downgrade(self)));
        }
    }

    pub(super) async fn shutdown(self: &Arc<Self>) {
        if let Ok(mut tasks) = self.thread_cli.lock() {
            tasks.abort_all();
        }
        self.workflows.shutdown().await;
        let mut changes = self.subscribe();
        let (idle, idle_native) = self
            .lock()
            .map(|mut store| {
                store.shutting_down = true;
                for active in store.active.values() {
                    active.stop.send_replace(true);
                }
                (
                    std::mem::take(&mut store.idle_codex),
                    std::mem::take(&mut store.idle_native),
                )
            })
            .unwrap_or_default();
        let service = Arc::clone(self);
        let terminals = tokio::task::spawn_blocking(move || service.terminals.shutdown());
        let service_previews = Arc::clone(self);
        let previews = tokio::task::spawn_blocking(move || service_previews.previews.shutdown());
        let wait_active = timeout(Duration::from_secs(12), async {
            while self
                .lock()
                .is_ok_and(|store| !store.active.is_empty() || !store.native_operations.is_empty())
            {
                if changes.changed().await.is_err() {
                    break;
                }
            }
        });
        let close_idle = futures_util::future::join_all(
            idle.into_iter()
                .map(|(id, idle)| idle.close(id, "server_shutdown")),
        );
        let close_native = futures_util::future::join_all(
            idle_native
                .into_iter()
                .map(|(id, idle)| idle.close(id, "server_shutdown")),
        );
        let _ = tokio::join!(wait_active, close_idle, close_native);
        self.native_providers.shutdown().await;
        let _ = tokio::join!(terminals, previews);
        if let Ok(mut mcp) = self.mcp.lock() {
            mcp.take();
        }
    }

    fn grant_mcp(self: &Arc<Self>, job: &Job) -> io::Result<mcp::Grant> {
        self.mcp_credential(&job.thread_id, job.id, &job.options)
    }

    pub(super) fn mcp_credential(
        self: &Arc<Self>,
        thread: &str,
        run: Uuid,
        options: &TurnOptions,
    ) -> io::Result<mcp::Grant> {
        let mut mcp = self
            .mcp
            .lock()
            .map_err(|_| io::Error::other("MCP server lock was poisoned"))?;
        if mcp.is_none() {
            *mcp = Some(mcp::Server::start(Arc::downgrade(self), &self.runtime)?);
        }
        mcp.as_ref()
            .expect("MCP server started")
            .grant(mcp::Caller {
                thread_id: thread.to_owned(),
                run_id: run,
                options: options.clone(),
                client_id: None,
                peer_scopes: None,
                read_only: false,
            })
    }

    #[tracing::instrument(name = "provider_run", skip_all, fields(run_id = %job.id, thread_id = %job.thread_id, driver = tracing::field::Empty))]
    async fn execute(
        self: &Arc<Self>,
        mut job: Job,
        mut stop: watch::Receiver<bool>,
        mut commands: mpsc::UnboundedReceiver<RunControl>,
    ) {
        let started = Instant::now();
        let (driver, enabled) = self
            .catalog
            .borrow()
            .get(&job.instance_id)
            .map(|catalog| {
                (
                    Some(catalog.driver),
                    catalog.enabled_for(Some(&job.project_id)),
                )
            })
            .unwrap_or_default();
        // Pass the same default to Pi and its MCP caller (including delegated tasks).
        if driver == Some(ProviderDriver::Pi) && job.options.permissions.is_none() {
            job.options.permissions = Some(ProviderDriver::Pi.default_permission());
        }
        tracing::Span::current().record("driver", tracing::field::debug(driver));
        tracing::info!(enabled, "provider run started");
        let outcome = if !enabled {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                if driver.is_none() {
                    "The selected provider was missing from this environment when the turn started. Refresh the provider list."
                } else {
                    "The selected provider is disabled for this project. Enable it in provider settings."
                },
            ))
        } else {
            self.with_progress(&job, async {
                if job.instance_id == CODEX_INSTANCE {
                    self.run_codex(&job, &mut stop, &mut commands).await
                } else {
                    self.run_native(&job, &mut stop, &mut commands).await
                }
            })
            .await
        };
        let invalid_history = matches!(&outcome, Ok(TurnStatus::InvalidHistory { .. }));
        let usage_limit_reached = matches!(&outcome, Ok(TurnStatus::UsageLimit { .. }));
        let failure = match &outcome {
            Ok(TurnStatus::ProviderFailed(failure)) => Some(*failure),
            Err(error) => ProviderFailure::from_io(error),
            _ => None,
        };
        if let Some(reason) = failure {
            tracing::warn!(?driver, stage = ?reason.stage, code = ?reason.code,
                rpc_code = reason.rpc_code, "provider operation failed");
        }
        let (status, error) = match outcome {
            Ok(TurnStatus::Completed) => (RunStatus::Completed, None),
            Ok(TurnStatus::Interrupted) => (RunStatus::Interrupted, None),
            Ok(TurnStatus::UsageLimit { message } | TurnStatus::InvalidHistory { message }) => {
                (RunStatus::Failed, Some(message))
            }
            Ok(TurnStatus::ProviderFailed(reason)) => (RunStatus::Failed, Some(reason.to_string())),
            Ok(TurnStatus::Failed { message }) => {
                let detail = message.filter(|text| !text.trim().is_empty()).unwrap_or_else(|| {
                    "The provider ended this turn without reporting a reason. Check the provider logs for this run.".into()
                });
                (RunStatus::Failed, Some(detail))
            }
            Err(error) => {
                let mut detail = error.to_string();
                if let Some(reason) = failure {
                    if reason.stage != ice::provider::failure::FailureStage::Prompt {
                        detail.push_str(" The message was not sent.");
                    }
                } else {
                    tracing::warn!(kind = ?error.kind(), "provider execution error");
                }
                (RunStatus::Failed, Some(detail))
            }
        };
        let elapsed_ms = started.elapsed().as_millis();
        if status == RunStatus::Failed {
            tracing::warn!(
                invalid_history,
                usage_limit_reached,
                elapsed_ms,
                "provider run failed"
            );
        } else {
            tracing::info!(?status, elapsed_ms, "provider run finished");
        }
        if let Ok(mut store) = self.lock() {
            let mut draft = store.workspace.clone();
            if let Ok(thread) = draft.thread_mut(&job.thread_id)
                && let Some(run) = thread.runs.last_mut().filter(|run| run.id == job.id)
            {
                let background = self
                    .catalog
                    .borrow()
                    .get(&job.instance_id)
                    .is_some_and(|catalog| catalog.driver == ProviderDriver::Antigravity);
                let unconfirmed = Progress::pending(run);
                if unconfirmed > 0 || run.provider_wait.is_some() {
                    tracing::info!(?status, unconfirmed, wait = ?run.provider_wait,
                        stop_requested = *stop.borrow(), "provider turn settled with outstanding wait or follow-ups");
                }
                retry::log_settlement(run, status);
                run.finish_with_background_tools(status, error, background);
                run.provider_failure = failure;
                run.usage_limit_reached = usage_limit_reached;
                run.stop_requested = *stop.borrow();
                let scheduled = run.scheduled_task.map(|id| (id, run.error.clone()));
                if status == RunStatus::Failed {
                    ice_delivery::hold_pending(
                        thread,
                        ice::orchestration::QueueHold::ProviderFailed,
                    );
                    thread.wake_for_attention(OffsetDateTime::now_utc());
                }
                if thread.metadata.settle_after_run == Some(job.id) {
                    thread.metadata.settle_after_run = None;
                    if status == RunStatus::Completed && thread.queued.is_empty() {
                        thread.metadata.settled_at = Some(timestamp());
                        thread.metadata.pinned_at = None;
                        thread.metadata.snoozed_until = None;
                    }
                }
                thread.updated_at = timestamp();
                if invalid_history && thread.has_original_binding() {
                    if let Some(message) = thread.runs.last_mut().and_then(|run| run.error.as_mut())
                    {
                        message.push_str(" The original session is still linked. Restore it or fork the conversation to continue independently.");
                    }
                } else if invalid_history {
                    thread.native_id = None;
                    let context = transfer::portable_context(thread, &thread.runs);
                    draft
                        .context_transfers
                        .push(ice::orchestration::ContextTransfer {
                            id: Uuid::new_v4(),
                            source_thread: job.thread_id.clone(),
                            target_thread: job.thread_id.clone(),
                            status: "resolved_portable".into(),
                            context: Some(context),
                        });
                }
                if let Some((id, error)) = scheduled
                    && let Some(task) = draft
                        .scheduled_tasks
                        .get_mut(&id)
                        .filter(|task| task.last_run_id == Some(job.id))
                {
                    use ice::orchestration::ScheduledRunStatus;
                    task.last_run_status = if status == RunStatus::Completed {
                        ScheduledRunStatus::Succeeded
                    } else {
                        ScheduledRunStatus::Failed
                    };
                    task.last_run_error = error.or_else(|| {
                        (status == RunStatus::Interrupted).then(|| "Run interrupted".into())
                    });
                }
                draft.sequence = store.workspace.sequence + 1;
                if let Err(error) = store.database.save(&draft) {
                    tracing::error!(kind = ?error.kind(), "could not save provider run");
                    let thread = draft.thread_mut(&job.thread_id).expect("thread exists");
                    ice_delivery::hold_pending(
                        thread,
                        ice::orchestration::QueueHold::ProviderFailed,
                    );
                    thread.runs.last_mut().expect("run exists").finish(
                        RunStatus::Failed,
                        Some(format!("Could not save run: {error}")),
                    );
                }
                self.publish(&mut store, draft);
            }
            store.active.remove(&job.id);
            self.deliver_completed_tasks(&store);
            if let Err(error) = self.advance_queue(&mut store, &job.thread_id) {
                tracing::warn!(kind = ?error.kind(), "could not deliver the queued message");
            }
        }
    }

    async fn run(
        &self,
        provider: &mut dyn Provider,
        native_id: &str,
        job: &Job,
        stop: &mut watch::Receiver<bool>,
        commands: &mut mpsc::UnboundedReceiver<RunControl>,
    ) -> io::Result<TurnStatus> {
        if job
            .native_id
            .as_deref()
            .is_some_and(|expected| expected != native_id)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The provider opened a different session. Your message was not sent.",
            ));
        }
        self.edit(|workspace| {
            workspace.thread_mut(&job.thread_id)?.native_id = Some(native_id.to_owned());
            Ok(())
        })?;
        if *stop.borrow() {
            return Ok(TurnStatus::Interrupted);
        }
        let attachment_root = self.attachment_root();
        let files = file_inputs(&attachment_root, &job.attachments)?;
        let output_instructions = self.output_instructions(&job.thread_id, job.id)?;
        let context = self.read(|workspace| {
            workspace
                .context_transfers
                .iter()
                .filter_map(|transfer| {
                    (transfer.target_thread == job.thread_id
                        && transfer.status == "resolved_portable")
                        .then_some(
                            transfer
                                .context
                                .as_ref()
                                .map(|context| (transfer.id, context.clone())),
                        )
                        .flatten()
                })
                .collect::<Vec<_>>()
        })?;
        let wire_model = self.catalog.borrow().get(&job.instance_id).and_then(|c| {
            if c.custom_models
                .iter()
                .any(|entry| entry.slug() == job.model)
            {
                None
            } else {
                c.runtime.claude_model_routes.get(&job.model).cloned()
            }
        });
        let text = thread_references::for_provider(&job.text, self.environment());
        let turn = provider
            .start_turn(TurnRequest {
                thread_id: native_id,
                text: &text,
                files: &files,
                model: Some(wire_model.as_deref().unwrap_or(&job.model)),
                workspace: Some(&job.directory),
                options: &job.options,
                output_instructions: output_instructions.as_deref(),
                context: &context,
            })
            .await?;
        self.edit(|workspace| {
            let target = workspace.thread_mut(&job.thread_id)?;
            start_provider_turn(target, provider, &turn)?;
            for transfer in &mut workspace.context_transfers {
                if context.iter().any(|(id, _)| *id == transfer.id) {
                    transfer.status = "consumed".into();
                    transfer.context = None;
                }
            }
            Ok(())
        })?;
        self.observe_turn(provider, turn, job, stop, commands).await
    }

    async fn observe_turn(
        &self,
        provider: &mut dyn Provider,
        turn: crate::provider::Turn,
        job: &Job,
        stop: &mut watch::Receiver<bool>,
        commands: &mut mpsc::UnboundedReceiver<RunControl>,
    ) -> io::Result<TurnStatus> {
        {
            let mut store = self.lock()?;
            if let Some(active) = store.active.get_mut(&job.id) {
                active.progress.mark("turn_started");
            }
        }
        tracing::debug!("provider turn started");
        let mut retry = retry::Retries::default();
        let mut stop_deadline = None;
        let mut usage_baseline = None;
        let mut pending_approvals = HashMap::<RequestId, Uuid>::new();
        let mut pending_questions = HashMap::<RequestId, Uuid>::new();
        let mut completion_pending = false;
        let mut seen_async_questions = std::collections::HashSet::<String>::new();
        let mut after_compaction = std::collections::VecDeque::new();
        loop {
            // The UI clears requests when it queues the answer. Wait until the
            // provider has actually received every answer before steering.
            if completion_pending && pending_approvals.is_empty() && pending_questions.is_empty() {
                completion_pending = false;
                if !*stop.borrow()
                    && let Err(error) = self.steer_completion(provider, &turn, job).await
                {
                    tracing::warn!(kind = ?error.kind(), "could not steer delegated results into the active turn");
                }
            }
            // Deliver on the turn's worker before reading another event. Sending a control
            // request and awaiting its response here would block the same worker.
            if let Some(queued_id) = after_compaction.pop_front()
                && !*stop.borrow()
            {
                let message = self.read(|workspace| {
                    let thread = workspace.threads.get(&job.thread_id)?;
                    if thread.metadata.queue_held {
                        return None;
                    }
                    self.queued_steer(thread, queued_id, job.id).ok()
                })?;
                if let Some(message) = message
                    && let Err(error) = self
                        .steer(provider, &turn, job, message, Some(queued_id))
                        .await
                {
                    tracing::warn!(run_id = %job.id, %queued_id, kind = ?error.kind(),
                        "follow-up after compaction remains queued");
                    after_compaction.clear();
                }
                continue;
            }
            let event = if let Some(deadline) = stop_deadline {
                tokio::time::timeout_at(deadline, provider.next_event())
                    .await
                    .map_err(|_| {
                        io::Error::new(
                            io::ErrorKind::TimedOut,
                            "The provider did not stop the turn",
                        )
                    })??
            } else {
                tokio::select! {
                    biased;
                    _ = stop.changed() => {
                        tracing::info!("provider interrupt requested");
                        timeout(Duration::from_secs(5), provider.interrupt_turn(&turn)).await
                            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "The provider did not acknowledge stop"))??;
                        stop_deadline = Some(tokio::time::Instant::now() + Duration::from_secs(8));
                        continue;
                    }
                    Some(command) = commands.recv() => {
                        match command {
                            RunControl::DeliverCompletion => {
                                completion_pending = true;
                            }
                            RunControl::Background(command,response)=>provider.background(&turn,command,response),
                            RunControl::Approval { id, approved } => {
                                if let Some(native_id) = pending_approvals.iter()
                                    .find(|(_, pending)| **pending == id)
                                    .map(|(id, _)| id.clone())
                                {
                                    pending_approvals.remove(&native_id);
                                    provider.respond_to_approval(&native_id, approved).await?;
                                }
                            }
                            RunControl::Answer { id, answers } => {
                                if let Some(native_id) = pending_questions.iter()
                                    .find(|(_, pending)| **pending == id)
                                    .map(|(id, _)| id.clone())
                                {
                                    provider.answer_questions(&native_id, answers).await?;
                                    pending_questions.remove(&native_id);
                                }
                            }
                            RunControl::Steer { message, queued_run, response } => {
                                let result = self.steer(provider, &turn, job, message, queued_run).await;
                                let _ = response.send(result);
                            }
                        }
                        continue;
                    }
                    event = provider.next_event() => event?,
                }
            };
            if let ProviderEvent::ApprovalRequested {
                turn: current, id, ..
            } = &event
                && (current != &turn || stop_deadline.is_some())
            {
                provider.respond_to_approval(id, false).await?;
                continue;
            }
            if let Some(owner) = event.timeline_turn()
                && owner != &turn
            {
                if owner.thread_id == turn.thread_id {
                    self.background_event(&job.thread_id, &job.instance_id, event)?;
                }
                continue;
            }
            let is_receipt = matches!(event, ProviderEvent::InputIncluded { .. });
            let mut store = self.lock()?;
            let Store {
                workspace, active, ..
            } = &mut *store;
            let thread = workspace.thread_mut(&job.thread_id)?;
            let Some(run) = thread.runs.last_mut().filter(|run| run.id == job.id) else {
                return Err(io::Error::other("The active provider turn changed."));
            };
            let signal = Progress::signal(&event, run);
            let mut changed_timeline = true;
            // The first fragment creates an entity and can change the preceding
            // item's visibility/streaming flag. Reconcile that transition normally.
            let mut append = match &event {
                ProviderEvent::TextDelta { item_id, .. } => run
                    .replies
                    .iter()
                    .rev()
                    .find(|reply| &reply.native_item_id == item_id)
                    .map(|reply| AppendTarget::Message(reply.id)),
                ProviderEvent::ActivityDelta { item_id, .. } => {
                    Some(AppendTarget::Activity(item_id.clone()))
                }
                _ => None,
            };
            match event {
                ProviderEvent::Retry {
                    turn: current,
                    attempt,
                    max_attempts,
                    reason,
                } if current == turn && stop_deadline.is_none() => {
                    if !retry.record(run, attempt, max_attempts, reason) {
                        continue;
                    }
                }
                ProviderEvent::InputIncluded {
                    turn: current,
                    message_id,
                } if current == turn => {
                    let Some((index, input)) =
                        run.steering.iter_mut().enumerate().find(|(_, input)| {
                            input.id == message_id && input.receipt == Some(SteerReceipt::Submitted)
                        })
                    else {
                        continue;
                    };
                    input.receipt = Some(SteerReceipt::Included);
                    tracing::info!(
                        ordinal = index + 1,
                        "provider included follow-up in conversation"
                    );
                }
                event if event.timeline_turn().is_some() => {
                    let recovered =
                        stop_deadline.is_none() && signal.is_some() && retry.recover(run, &event);
                    if recovered {
                        // The text and the retry status changed together.
                        append = None;
                    }
                    let completed_compaction = matches!(&event, ProviderEvent::Activity { item, .. }
                        if item.kind == ActivityKind::Compaction && item.status == ActivityStatus::Completed);
                    let finished_compaction = completed_compaction && run.is_compacting();
                    changed_timeline = event.apply_timeline(run) || recovered;
                    // The transcript caps stored tool output. Further output
                    // still proves progress, without publishing empty patches.
                    if !changed_timeline
                        && !matches!(&append,
                        Some(AppendTarget::Activity(id)) if signal.is_some()
                            && run.activities.iter().any(|a| &a.id == id && a.status == ActivityStatus::Running))
                    {
                        continue;
                    }
                    if completed_compaction {
                        run.context_usage = None;
                    }
                    if finished_compaction && !run.is_compacting() && stop_deadline.is_none() {
                        after_compaction.extend(
                            thread
                                .queued
                                .iter()
                                .filter(|q| q.run.steer_when_ready_run_id == Some(job.id))
                                .map(|q| q.run.id),
                        );
                    }
                }
                ProviderEvent::Diff {
                    turn: current,
                    patch,
                } if current == turn => {
                    if run.diff.as_deref().unwrap_or_default() == patch {
                        continue;
                    }
                    run.diff = (!patch.is_empty()).then_some(patch.into());
                }
                ProviderEvent::ClaudeCache {
                    turn: current,
                    used_tokens,
                    expires_at,
                } if current == turn => {
                    run.claude_cache_expires_at = expires_at.filter(|_| used_tokens >= 200_000);
                }
                ProviderEvent::ContextUsage {
                    turn: current,
                    usage,
                } if current == turn => {
                    if !record_context(thread, usage) {
                        continue;
                    }
                }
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
                        .and_then(|previous| total.delta_since(previous))
                        .unwrap_or(last);
                    run.token_usage.get_or_insert_default().add(delta);
                }
                event @ ProviderEvent::Subagents { .. } => {
                    if !event.apply_subagents(&turn, &thread.id, &mut thread.subagents) {
                        continue;
                    }
                }
                ProviderEvent::ApprovalRequested { id, prompt, .. } => {
                    if pending_approvals.contains_key(&id) {
                        continue;
                    }
                    let key = Uuid::new_v4();
                    pending_approvals.insert(id, key);
                    run.approvals.push(PendingApproval {
                        id: key,
                        created_at: timestamp(),
                        prompt,
                    });
                    thread.wake_for_attention(OffsetDateTime::now_utc());
                }
                ProviderEvent::ApprovalResolved(id) => {
                    if let Some(key) = pending_approvals.remove(&id) {
                        run.approvals.retain(|approval| approval.id != key);
                    } else if let Some(key) = pending_questions.remove(&id) {
                        run.questions.retain(|question| question.id != key);
                    } else {
                        continue;
                    }
                }
                ProviderEvent::Questions {
                    turn: current,
                    id,
                    questions,
                } if current == turn && stop_deadline.is_none() => {
                    if pending_questions.contains_key(&id) {
                        continue;
                    }
                    let key = Uuid::new_v4();
                    pending_questions.insert(id, key);
                    run.questions.push(PendingQuestion {
                        id: key,
                        created_at: timestamp(),
                        questions,
                        message_response: false,
                    });
                    thread.wake_for_attention(OffsetDateTime::now_utc());
                }
                ProviderEvent::AsyncQuestions {
                    turn: current,
                    item_id,
                    questions,
                } if current == turn && stop_deadline.is_none() => {
                    if !seen_async_questions.insert(item_id.clone()) {
                        continue;
                    }
                    retry.complete(run);
                    run.remove_reply(&item_id);
                    run.questions.push(PendingQuestion {
                        id: Uuid::new_v4(),
                        created_at: timestamp(),
                        questions,
                        message_response: true,
                    });
                    thread.wake_for_attention(OffsetDateTime::now_utc());
                }
                ProviderEvent::ModelChanged {
                    turn: current,
                    model,
                    reasoning_effort,
                } if current == turn => {
                    let mut changed = false;
                    if let Some(model) = model
                        && !model.is_empty()
                        && run.model.model != model
                    {
                        run.context_usage = None;
                        run.model.model = model.clone();
                        thread.model.model = model;
                        changed = true;
                    }
                    if let Some(effort) = reasoning_effort {
                        let effort = effort.filter(|value| !value.trim().is_empty());
                        if run.options.reasoning_effort != effort {
                            run.options.reasoning_effort = effort;
                            changed = true;
                        }
                    }
                    if !changed {
                        continue;
                    }
                }
                ProviderEvent::TurnFinished {
                    turn: current,
                    status,
                } if current == turn => return Ok(status),
                _ => continue,
            }
            if let Some(signal) = signal
                && let Some(active) = active.get_mut(&job.id)
                && active
                    .progress
                    .advance(thread.runs.last_mut().expect("active run"), signal)
            {
                // A text-only patch would leave the remote warning visible.
                append = None;
            } else if !changed_timeline {
                continue;
            }
            thread.updated_at = timestamp();
            store.workspace.sequence += 1;
            if is_receipt {
                // Persist exact acknowledgements even when the next read never
                // returns. A storage error must not abandon the running turn.
                let Store {
                    workspace,
                    database,
                    ..
                } = &mut *store;
                if let Err(error) = database.save(workspace) {
                    tracing::warn!(kind = ?error.kind(), "could not persist provider follow-up receipt");
                }
            }
            let sequence = store.workspace.sequence;
            if let Some(target) = append {
                if store.appends.len() >= 2048 {
                    store.appends.pop_front();
                }
                store.appends.push_back(StreamAppend {
                    sequence,
                    thread_id: job.thread_id.clone(),
                    run_id: job.id,
                    target,
                });
            }
            self.changes.send_replace(sequence);
        }
    }

    fn lock(&self) -> io::Result<MutexGuard<'_, Store>> {
        let mut store = self
            .store
            .lock()
            .map_err(|_| io::Error::other("Workspace state is unavailable"))?;
        store.workspace.threads.maintain_cache(None);
        Ok(store)
    }

    fn commit(&self, store: &mut Store, draft: Workspace) -> io::Result<u64> {
        self.commit_reserved(store, draft, None)
    }

    fn commit_reserved(
        &self,
        store: &mut Store,
        mut draft: Workspace,
        owner: Option<&str>,
    ) -> io::Result<u64> {
        // Native rollback and handoff run outside the mutex. Reserve only their thread.
        for id in store
            .native_operations
            .iter()
            .chain(&store.pending_rollbacks)
        {
            if owner == Some(id.as_str()) {
                continue;
            }
            if !store
                .workspace
                .threads
                .summary(id)
                .zip(draft.threads.summary(id))
                .is_some_and(|(old, next)| Arc::ptr_eq(old, next))
            {
                return Err(io::Error::other(
                    "A native session operation is in progress. Wait for it to finish.",
                ));
            }
        }
        draft.sequence = store.workspace.sequence + 1;
        store.database.save_live(&mut draft)?;
        Ok(self.publish(store, draft))
    }

    fn publish(&self, store: &mut Store, draft: Workspace) -> u64 {
        let stale_reason = |id: &str, instance: &str| match draft.threads.get(id) {
            None => Some("thread_deleted"),
            Some(thread) if thread.metadata.archived_at.is_some() => Some("thread_archived"),
            Some(thread) if thread.model.instance_id != instance => Some("provider_changed"),
            Some(thread) if thread.native_id.is_none() => Some("session_reset"),
            _ => None,
        };
        for (id, idle) in store
            .idle_codex
            .extract_if(|id, _| stale_reason(id, CODEX_INSTANCE).is_some())
        {
            let reason = stale_reason(&id, CODEX_INSTANCE).unwrap_or("stale");
            self.runtime.spawn(idle.close(id, reason));
        }
        for (id, idle) in store
            .idle_native
            .extract_if(|id, idle| stale_reason(id, &idle.instance).is_some())
        {
            let reason = stale_reason(&id, &idle.instance).unwrap_or("stale");
            self.runtime.spawn(idle.close(id, reason));
        }
        let stale_previews = self.previews.take_stale(|id| {
            draft
                .threads
                .get(id)
                .is_some_and(|thread| thread.metadata.archived_at.is_none())
        });
        if !stale_previews.is_empty() {
            self.runtime.spawn_blocking(move || stale_previews.close());
        }
        store.workspace = draft;
        let sequence = store.workspace.sequence;
        self.changes.send_replace(sequence);
        sequence
    }
}

impl Job {
    fn new(workspace: &Workspace, thread: &Thread, run: &Run) -> Self {
        Self {
            continuation: false,
            id: run.id,
            project_id: thread.project_id.clone(),
            thread_id: thread.id.clone(),
            instance_id: run.model.instance_id.clone(),
            native_id: thread.native_id.clone(),
            directory: thread
                .metadata
                .worktree_path
                .clone()
                .unwrap_or_else(|| workspace.projects[&thread.project_id].root.clone()),
            model: run.model.model.clone(),
            text: run.prompt.clone(),
            attachments: run.attachments.clone(),
            options: run.options.clone(),
        }
    }
}

fn file_inputs(root: &Path, attachments: &[Attachment]) -> io::Result<Vec<FileInput>> {
    attachments
        .iter()
        .map(|attachment| {
            let path = crate::local::attachments::original(root, attachment).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "Invalid attachment file name")
            })?;
            Ok(FileInput {
                path,
                image: attachment.kind == AttachmentKind::Image,
            })
        })
        .collect()
}

fn failed_catalog(mut catalog: ProviderCatalog, error: io::Error) -> ProviderCatalog {
    catalog.installed = catalog.runtime.resolved_path.is_some()
        || (catalog.driver == ProviderDriver::Acp && error.kind() != io::ErrorKind::NotFound);
    catalog.error = Some(error.to_string());
    catalog
}

/// Rank provider instances by recent activity (LRU) and configured defaults so
/// startup probing finishes the providers the user is most likely to use first.
fn probe_priority_order(workspace: &Workspace) -> Vec<String> {
    let mut ordered = Vec::new();
    let mut push_unique = |id: &str| {
        if !id.is_empty() && !ordered.iter().any(|existing| existing == id) {
            ordered.push(id.to_owned());
        }
    };

    let mut recent_threads: Vec<&Thread> = workspace
        .threads
        .summaries()
        .map(Arc::as_ref)
        .filter(|thread| {
            thread.metadata.archived_at.is_none() && !thread.is_side_chat() && !thread.is_subagent()
        })
        .collect();
    recent_threads.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    for thread in recent_threads {
        push_unique(&thread.model.instance_id);
    }

    if let Some(default) = &workspace.environment_preferences.default_thread_model {
        push_unique(&default.selection.instance_id);
    }
    if let Some(fallback) = &workspace.environment_preferences.fallback_thread_model {
        push_unique(&fallback.instance_id);
    }
    for project in workspace.projects.values() {
        if let Some(default) = &project.default_model {
            push_unique(&default.instance_id);
        }
    }
    push_unique(CODEX_INSTANCE);
    ordered
}

fn partition_probe_jobs<T>(
    mut jobs: Vec<T>,
    priority: &[String],
    id_of: impl Fn(&T) -> &str,
) -> (Vec<T>, Vec<T>) {
    jobs.sort_by(|a, b| {
        let rank = |item: &T| {
            let id = id_of(item);
            priority
                .iter()
                .position(|candidate| candidate == id)
                .unwrap_or(usize::MAX)
        };
        rank(a).cmp(&rank(b)).then_with(|| id_of(a).cmp(id_of(b)))
    });
    let split = jobs.len().min(PRIMARY_PROBE_LIMIT);
    let background = jobs.split_off(split);
    (jobs, background)
}

enum TerminalRoots {
    Thread(Vec<PathBuf>),
    Draft(Vec<PathBuf>),
    Missing,
}

fn resolve_terminal_directory(
    allowed: &TerminalRoots,
    requested: Option<&Path>,
) -> io::Result<PathBuf> {
    let roots = match allowed {
        TerminalRoots::Thread(roots) => roots,
        // The Web and local clients allocate draft IDs before saving a thread.
        TerminalRoots::Draft(roots) if requested.is_some_and(Path::is_absolute) => roots,
        TerminalRoots::Draft(_) | TerminalRoots::Missing => {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Terminal thread does not exist",
            ));
        }
    };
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

#[cfg(test)]
mod probe_order_tests {
    use super::*;
    use ice::environment::ThreadModel;

    #[test]
    fn probe_priority_orders_recent_active_providers_and_splits_two_stages()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut workspace = Workspace::default();
        workspace.add_project(
            "p1".into(),
            PathBuf::from("p1"),
            "Project 1".into(),
            Some(ModelSelection {
                instance_id: "opencode".into(),
                model: "m".into(),
            }),
        )?;
        workspace.environment_preferences.default_thread_model = Some(ThreadModel {
            selection: ModelSelection {
                instance_id: "claude".into(),
                model: "claude-sonnet".into(),
            },
            options: TurnOptions::default(),
        });
        workspace.open_thread(
            "t-older".into(),
            "p1".into(),
            "Older".into(),
            ModelSelection {
                instance_id: "pi".into(),
                model: "pi-default".into(),
            },
        )?;
        workspace.thread_mut("t-older")?.updated_at = "2026-12-10T00:00:00Z".into();

        workspace.open_thread(
            "t-newest".into(),
            "p1".into(),
            "Newest".into(),
            ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.3".into(),
            },
        )?;
        workspace.thread_mut("t-newest")?.updated_at = "2026-12-12T00:00:00Z".into();

        // Archived threads must not push their provider ahead of active recent threads.
        workspace.open_thread(
            "t-archived".into(),
            "p1".into(),
            "Archived".into(),
            ModelSelection {
                instance_id: "acp-slow".into(),
                model: "m".into(),
            },
        )?;
        let archived = workspace.thread_mut("t-archived")?;
        archived.updated_at = "2026-12-13T00:00:00Z".into();
        archived.metadata.archived_at = Some("2026-12-13T00:00:01Z".into());

        let priority = probe_priority_order(&workspace);
        assert_eq!(priority, vec!["codex", "pi", "claude", "opencode"]);

        // Even when slow ACP providers sort earlier alphabetically, the two most recent
        // active providers are probed in the first stage and the rest in the background stage.
        let jobs = vec![
            "acp-alpha".to_owned(),
            "acp-slow".to_owned(),
            "claude".to_owned(),
            "codex".to_owned(),
            "opencode".to_owned(),
            "pi".to_owned(),
        ];
        let (primary, background) = partition_probe_jobs(jobs, &priority, String::as_str);
        assert_eq!(primary, vec!["codex", "pi"]);
        assert_eq!(
            background,
            vec!["claude", "opencode", "acp-alpha", "acp-slow"]
        );
        Ok(())
    }
}
