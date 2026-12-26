use super::settings::{self, providers::Change};
use ice_desktop_usage as usage;
use std::{collections::BTreeMap, io};
use std::{path::PathBuf, time::Duration};

use ice::orchestration::{RunStatus, Workspace};
use ice::provider::ProviderCatalogs;
use ice_code_server::local::Session;
use ice_code_server::sharing::Sharing;
use iced::{
    Task,
    futures::{SinkExt, Stream},
    stream,
    widget::image,
};

#[derive(Debug)]
pub(super) struct Connection {
    session: Session,
    workspace: Workspace,
    sharing: Result<Sharing, String>,
}

#[derive(Debug)]
pub(super) enum Message {
    Connected(Result<Box<Connection>, String>),
    AccessChanged,
    Workspace(Result<Box<Workspace>, String>),
    ProjectIcon(String, PathBuf, String, Option<image::Handle>),
    Providers(ProviderCatalogs),
}

pub(super) enum Action {
    None,
    ProvidersChanged,
    Connected(Task<Message>),
    WorkspaceChanged(Vec<String>, Task<Message>),
}

#[derive(Default)]
pub(super) struct Backend {
    pub session: Option<Session>,
    pub sharing: Option<Sharing>,
    pub sharing_error: Option<String>,
    pub clients: Vec<ice::sharing::Client>,
    pub remote: Option<super::settings::providers::remote::Remote>,
    pub remote_environment: Option<ice::environment::EnvironmentIdentity>,
    pub remote_fork: bool,
    pub remote_edit_from_here: bool,
    pub remote_rollback: bool,
    pub remote_thread_export: bool,
    pub remote_native_handoff: bool,
    pub remote_agent_sessions: bool,
    pub remote_migration_preflight: bool,
    pub remote_worktree: bool,
    pub workspace: Workspace,
    pub project_icons: BTreeMap<String, image::Handle>,
    pub providers: Option<ProviderCatalogs>,
    pub error: Option<String>,
    connecting: bool,
}

impl Backend {
    pub(super) fn can_access_agent_sessions(&self) -> bool {
        self.session.is_some()
            || (self.remote_agent_sessions
                && self.remote.as_ref().is_some_and(|remote| {
                    remote.allows("orchestration:read") && remote.allows("orchestration:operate")
                }))
    }

    pub(super) fn can_migrate_session(&self) -> bool {
        // Both the source's migrationReady and the destination's preflightMigration
        // require the newer protocol. Older servers can still import native history.
        self.can_access_agent_sessions()
            && (self.session.is_some() || self.remote_migration_preflight)
    }

    pub(super) fn can_import_session(&self) -> bool {
        self.can_access_agent_sessions()
            && self.remote.as_ref().is_none_or(|remote| {
                remote.allows("providers:manage") && remote.allows("filesystem:read")
            })
    }

    pub(super) fn can_handoff_native(&self) -> bool {
        self.can_import_session() && (self.session.is_some() || self.remote_native_handoff)
    }

    pub(super) fn export_access(&self) -> ice::provider::SessionExports {
        if let Some(remote) = &self.remote {
            let read = self.remote_thread_export && remote.allows("orchestration:read");
            return ice::provider::SessionExports {
                markdown: read,
                codex_copy: read && remote.allows("orchestration:operate"),
            };
        }
        ice::provider::SessionExports {
            markdown: self.session.is_some(),
            codex_copy: self.session.is_some(),
        }
    }

    pub(super) fn can_fork(&self) -> bool {
        self.session.is_some() || self.remote_fork
    }

    pub(super) fn can_edit_from_here(&self) -> bool {
        self.session.is_some() || (self.remote_fork && self.remote_edit_from_here)
    }

    pub(super) fn can_create_worktree(&self) -> bool {
        self.session.is_some() || self.remote_worktree
    }

    pub(super) fn environment(&self) -> Option<&ice::environment::EnvironmentIdentity> {
        self.session
            .as_ref()
            .map(Session::environment)
            .or(self.remote_environment.as_ref())
    }

    pub(super) fn project_service(&self) -> Option<&dyn ice::client::ProjectService> {
        self.session
            .as_ref()
            .map(|session| session as &dyn ice::client::ProjectService)
    }

    pub(super) fn is_connecting(&self) -> bool {
        self.connecting
    }

    pub(super) fn connect(&mut self, userdata: PathBuf) -> Task<Message> {
        if self.session.is_some() || self.connecting {
            return Task::none();
        }
        self.error = None;
        self.connecting = true;
        tracing::debug!("opening local session");
        Task::perform(
            blocking(move || {
                let session = Session::open(&userdata)?;
                let workspace = session.snapshot()?;
                let sharing = Sharing::start(&session, &userdata).map_err(|e| e.to_string());
                Ok(Box::new(Connection {
                    session,
                    workspace,
                    sharing,
                }))
            }),
            Message::Connected,
        )
    }

    pub(super) fn update(&mut self, message: Message) -> Action {
        match message {
            Message::Connected(Ok(connection)) => {
                let Connection {
                    session,
                    workspace,
                    sharing,
                } = *connection;
                tracing::info!(sharing = sharing.is_ok(), "local session connected");
                self.connecting = false;
                self.session = Some(session.clone());
                let initial_sequence = workspace.sequence;
                let mut updates = Task::batch([
                    self.set_workspace(workspace),
                    Task::run(events(session, initial_sequence), |message| message),
                ]);
                match sharing {
                    Ok(sharing) => {
                        let mut changes = sharing.changes();
                        match sharing.clients() {
                            Ok(clients) => self.clients = clients,
                            Err(error) => self.sharing_error = Some(error.to_string()),
                        }
                        let access = stream::channel(1, async move |mut output| {
                            while changes.changed().await.is_ok() {
                                if output.send(Message::AccessChanged).await.is_err() {
                                    break;
                                }
                            }
                        });
                        self.sharing = Some(sharing);
                        updates = Task::batch([updates, Task::run(access, |msg| msg)]);
                    }
                    Err(error) => self.sharing_error = Some(error),
                }
                Action::Connected(updates)
            }
            Message::Connected(Err(error)) => {
                tracing::error!("local session connection failed");
                self.connecting = false;
                self.error = Some(error);
                Action::None
            }
            Message::AccessChanged => {
                if let Some(sharing) = &self.sharing {
                    match sharing.clients() {
                        Ok(list) => {
                            self.clients = list;
                            self.sharing_error = None;
                        }
                        Err(e) => self.sharing_error = Some(e.to_string()),
                    }
                }
                Action::None
            }
            Message::Workspace(result) => {
                let (completed, icons) = match result {
                    Ok(workspace) => {
                        let completed = workspace
                            .threads
                            .summaries()
                            .filter(|thread| {
                                !thread.is_side_chat()
                                    && !thread.is_subagent()
                                    && self
                                        .workspace
                                        .threads
                                        .summary(&thread.id)
                                        .and_then(|previous| previous.runs.last())
                                        .zip(thread.runs.last())
                                        .is_some_and(|(before, after)| {
                                            before.id == after.id
                                                && before.status.is_active()
                                                && after.status == RunStatus::Completed
                                        })
                            })
                            .map(|thread| thread.title.clone())
                            .collect();
                        self.error = None;
                        (completed, self.set_workspace(*workspace))
                    }
                    Err(error) => {
                        tracing::warn!("workspace snapshot failed");
                        self.error = Some(error);
                        (Vec::new(), Task::none())
                    }
                };
                Action::WorkspaceChanged(completed, icons)
            }
            Message::ProjectIcon(id, root, path, handle) => {
                if let Some(icon) = handle
                    && let Some(project) = self.workspace.projects.get(&id)
                    && project.root == root
                    && project.favicon_path.as_ref() == Some(&path)
                    && project.project_icon.is_none()
                {
                    self.project_icons.insert(id, icon);
                }
                Action::None
            }
            Message::Providers(catalog) => {
                self.providers = Some(catalog);
                Action::ProvidersChanged
            }
        }
    }

    // Local workspace snapshots arrive during streaming. Only read a favicon when
    // its source changes, and keep all filesystem access off the UI thread.
    fn set_workspace(&mut self, workspace: Workspace) -> Task<Message> {
        let previous = std::mem::replace(&mut self.workspace, workspace);
        self.project_icons
            .retain(|id, _| self.workspace.projects.contains_key(id));
        let mut tasks = Vec::new();
        for (id, project) in &self.workspace.projects {
            if previous.projects.get(id).is_some_and(|old| {
                old.root == project.root
                    && old.favicon_path == project.favicon_path
                    && old.project_icon == project.project_icon
            }) {
                continue;
            }
            self.project_icons.remove(id);
            let Some(path) = project.favicon_path.clone() else {
                continue;
            };
            if project.project_icon.is_some() || self.remote.is_some() {
                continue;
            }
            let root = project.root.clone();
            let id = id.clone();
            tasks.push(Task::future(async move {
                let folder = root.clone();
                let relative = path.clone();
                let handle = blocking(move || {
                    let folder = folder.canonicalize()?;
                    let file = folder.join(relative.trim()).canonicalize()?;
                    if !file.starts_with(&folder) {
                        return Err(io::Error::other("Project icon outside project"));
                    }
                    ice_desktop_client::images::decode_thumbnail(&file, 48, 48, false)
                        .map_err(io::Error::other)
                })
                .await
                .ok();
                Message::ProjectIcon(id, root, path, handle)
            }));
        }
        Task::batch(tasks)
    }

    pub(super) fn refresh_providers(&self) -> Task<Message> {
        let Some(session) = self.session.clone() else {
            return Task::none();
        };
        Task::future(async move { session.refresh_providers().await }).discard()
    }

    pub(super) fn shutdown(&mut self) -> Task<Message> {
        self.sharing.take();
        let Some(session) = self.session.take() else {
            return Task::none();
        };
        Task::future(async move { session.shutdown().await }).discard()
    }
}

// Coalesce bursty streaming workspace updates to ~30 Hz and keep at most one
// snapshot in flight so large workspaces do not stack multiple deep clones.
const WORKSPACE_COALESCE_INTERVAL: Duration = Duration::from_millis(33);

fn events(session: Session, initial_sequence: u64) -> impl Stream<Item = Message> {
    stream::channel(1, async move |mut output| {
        let mut workspace = session.workspace_changes();
        let mut providers = session.providers();
        let initial = providers.borrow_and_update().clone();
        if output.send(Message::Providers(initial)).await.is_err() {
            return;
        }
        let mut last_sent_sequence = initial_sequence;
        let current_sequence = *workspace.borrow_and_update();
        if current_sequence > last_sent_sequence {
            let snapshot = session
                .snapshot()
                .map(Box::new)
                .map_err(|error| error.to_string());
            if let Ok(ref ws) = snapshot {
                last_sent_sequence = ws.sequence;
            }
            if output.send(Message::Workspace(snapshot)).await.is_err() {
                return;
            }
        }
        let mut last_workspace_push = tokio::time::Instant::now()
            .checked_sub(WORKSPACE_COALESCE_INTERVAL)
            .unwrap_or_else(tokio::time::Instant::now);
        loop {
            enum Pending {
                Workspace,
                Providers,
            }
            let next = tokio::select! {
                Ok(()) = workspace.changed() => Pending::Workspace,
                Ok(()) = providers.changed() => Pending::Providers,
                else => break,
            };
            let message = match next {
                Pending::Providers => Message::Providers(providers.borrow_and_update().clone()),
                Pending::Workspace => {
                    let elapsed = last_workspace_push.elapsed();
                    if elapsed < WORKSPACE_COALESCE_INTERVAL {
                        tokio::time::sleep(WORKSPACE_COALESCE_INTERVAL - elapsed).await;
                    }
                    let seq = *workspace.borrow_and_update();
                    if seq <= last_sent_sequence {
                        continue;
                    }
                    let snapshot = session
                        .snapshot()
                        .map(Box::new)
                        .map_err(|error| error.to_string());
                    if let Ok(ref ws) = snapshot {
                        last_sent_sequence = ws.sequence;
                    }
                    last_workspace_push = tokio::time::Instant::now();
                    Message::Workspace(snapshot)
                }
            };
            if output.send(message).await.is_err() {
                break;
            }
        }
    })
}

pub(super) use ice_desktop_platform::blocking;

impl Backend {
    pub(super) fn usage_task(&self, action: usage::Action) -> Task<usage::Message> {
        let (revision, load_cached, other_tasks) = match action {
            usage::Action::None => return Task::none(),
            usage::Action::Task(task) => return task,
            usage::Action::Load {
                revision,
                cached,
                task,
            } => (revision, cached, task),
        };
        let Some(session) = self.session.clone() else {
            return other_tasks;
        };
        let id = session.environment().id;
        let cached = session.clone();
        let scanning = session.clone();
        let scan = Task::perform(blocking(move || scanning.usage(true)), move |result| {
            usage::Message::Refreshed(id, revision, result)
        });
        let history = if !load_cached {
            scan
        } else {
            Task::perform(
                blocking(move || Ok((cached.usage(false)?, cached.cached_usage_prices()))),
                move |result| usage::Message::Cached(id, revision, result),
            )
            .chain(scan)
        };
        let rates = Task::perform(
            async move {
                session
                    .refresh_usage_prices()
                    .await
                    .map_err(|error| error.to_string())
            },
            move |result| usage::Message::Rates(id, revision, result),
        );
        Task::batch([other_tasks, history, rates])
    }
}

pub(super) async fn apply_provider(change: Change, session: &Session) -> io::Result<()> {
    match change {
        Change::Preferences(patch) => session.set_model_preferences(patch),
        Change::Custom(id, slug, add) => session.set_custom_model(&id, &slug, add).await,
        Change::UpdateCustom(id, slug, name, capabilities) => {
            session
                .update_custom_model(&id, &slug, &name, capabilities)
                .await
        }
        Change::RemoveInstance(id) => session.remove_instance(&id).await,
        Change::Configure(draft) => {
            let (id, edit) = draft.into_edit();
            session.configure_instance(id, edit).await
        }
        Change::InstallClaudeRuntime(id) => session.install_claude_runtime(&id).await,
        Change::Toggle(id, enabled) => session.set_provider_enabled(id, enabled).await,
        Change::Project(project, id, enabled) => {
            session.set_project_provider(&[project], &id, enabled).await
        }
    }
}

impl Backend {
    pub(super) fn settings_context(&self, settings: &settings::Settings) -> settings::Context<'_> {
        settings::Context {
            workspace: &self.workspace,
            providers: self.providers.as_ref(),
            environment: self.session.as_ref().map(Session::environment),
            userdata: self.session.as_ref().map(Session::data_directory),
            clients: &self.clients,
            sharing_error: self.sharing_error.as_ref(),
            sharing: self
                .sharing
                .as_ref()
                .filter(|_| settings.showing_access())
                .map(|service| settings::sharing::Info {
                    label: service.label(),
                    environments: service.destinations(),
                    local_address: service.local_address(),
                    address: service.address(),
                    public_origin: service.public_origin(),
                    network: service.network(),
                    endpoints: service.network_endpoints(),
                    restore_error: service.restore_error(),
                }),
        }
    }

    pub(super) fn update_sharing(
        &mut self,
        state: &mut settings::sharing::State,
        message: settings::sharing::Message,
    ) -> Task<settings::Message> {
        use settings::sharing::Operation;
        let Some(service) = &mut self.sharing else {
            return Task::none();
        };
        state.update(message, &mut self.clients, |action, clients| {
            let link = match action {
                Operation::Network(on) => return service.set_network(on).map(|()| None),
                Operation::Primary(address) => {
                    return service.set_primary_network_address(address).map(|()| None);
                }
                Operation::PublicOrigin(origin) => {
                    return service.set_public_origin(origin).map(|()| None);
                }
                Operation::Create {
                    label,
                    scopes,
                    local,
                    environments,
                } => Some(service.create_for(label, scopes, local, environments)?),
                Operation::Revoke(id) => {
                    service.revoke(id)?;
                    None
                }
            };
            if let Ok(refreshed) = service.clients() {
                *clients = refreshed;
            }
            Ok(link)
        })
    }
}
