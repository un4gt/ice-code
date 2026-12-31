//! Bind stable environment identities to the current transport and workbench.
//! A connection generation is only valid for tasks from that particular session.
use super::{
    Backend, Desktop, Message, Workbench, style, usage,
    workbench::{self, remote, sidebar},
};
use ice_desktop_environments::{Event, Item, Kind, Overview};
use iced::Task;
use uuid::Uuid;

impl Desktop {
    pub(super) fn active_remote(&self) -> Option<&remote::Workspace> {
        self.remotes.get(&self.settings.active_connection()?)
    }

    pub(super) fn workspace(&self, generation: Option<u64>) -> Option<(&Workbench, &Backend)> {
        match generation {
            None => Some((&self.workbench, &self.backend)),
            Some(id) => self
                .remotes
                .get(&id)
                .map(|remote| (&remote.workbench, &remote.backend)),
        }
    }

    pub(super) fn workspace_message(
        generation: Option<u64>,
        message: workbench::Message,
    ) -> Message {
        match generation {
            Some(id) => Message::Remote(id, remote::Event::Workbench(message)),
            None => Message::Workbench(message),
        }
    }

    pub(super) fn active_identity(&self) -> Option<Uuid> {
        let (_, backend) = self.workspace(self.settings.active_connection())?;
        Some(backend.environment()?.id)
    }

    pub(super) fn resolve(&self, id: Uuid) -> Option<Option<u64>> {
        if self
            .backend
            .environment()
            .is_some_and(|local| local.id == id)
        {
            return Some(None);
        }
        self.remotes.iter().find_map(|(&key, remote)| {
            remote
                .backend
                .environment()
                .is_some_and(|environment| environment.id == id)
                .then_some(Some(key))
        })
    }

    fn item(&self, generation: Option<u64>) -> Option<Item> {
        let (workbench, backend) = self.workspace(generation)?;
        let environment = backend.environment()?;
        let (kind, name, host, online) = if let Some(id) = generation {
            let connection = self.settings.connections().get(&id)?;
            if connection.managed {
                let distro = environment.name.strip_prefix("WSL · ").unwrap_or_default();
                (
                    Kind::Wsl,
                    String::from("WSL"),
                    distro.to_owned(),
                    connection.online,
                )
            } else {
                (
                    Kind::Remote,
                    environment.name.clone(),
                    connection.remote.host(),
                    connection.online,
                )
            }
        } else {
            let system = match std::env::consts::OS {
                "windows" => "Windows",
                "linux" => "Linux",
                "macos" => "macOS",
                other => other,
            };
            (
                Kind::Local,
                system.to_owned(),
                environment.name.clone(),
                true,
            )
        };
        let running = workbench.sidebar.running();
        Some(Item {
            id: environment.id,
            name,
            host,
            online,
            kind,
            running,
            last_thread: workbench.last_thread(backend),
            waiting: workbench.sidebar.pending_requests(),
        })
    }

    pub(super) fn environment_items(&self) -> impl Iterator<Item = (Item, &Backend)> {
        std::iter::once(None)
            .chain(self.remotes.keys().copied().map(Some))
            .filter_map(|generation| {
                let (_, backend) = self.workspace(generation)?;
                Some((self.item(generation)?, backend))
            })
    }

    pub(super) fn overview(&self) -> Option<Overview<'_>> {
        if self.remotes.is_empty() {
            return None;
        }
        let active = self.active_identity()?;
        let items = self.environment_items().map(|(item, _)| item).collect();
        let overview = Overview {
            items,
            active,
            pins: self.settings.pinned_environments(),
            state: &self.switcher,
        };
        overview.multiple().then_some(overview)
    }

    fn usage_sources(&self) -> usage::Sources {
        let mut sources = usage::Sources::new();
        for (item, backend) in self.environment_items() {
            let connection = match (&backend.session, &backend.remote) {
                (Some(_), _) => usage::Connection::Local,
                (_, Some(remote)) if item.online => usage::Connection::Remote(remote.clone()),
                _ => usage::Connection::Offline,
            };
            let name = if item.kind == Kind::Local {
                item.name
            } else {
                item.full_name()
            };
            sources.entry(item.id).or_insert_with(|| {
                usage::Source::new(
                    name,
                    connection,
                    backend
                        .workspace
                        .environment_preferences
                        .include_other_provider_usage,
                    backend.providers.as_ref(),
                )
            });
        }
        sources
    }

    pub(super) fn open_usage(&mut self) -> Task<Message> {
        if self.usage.is_open() {
            return Task::none();
        }
        self.usage
            .restore(self.settings.usage_preferences().clone());
        self.usage.restore_prices(self.settings.usage_config());
        let action = self.usage.show(self.usage_sources(), self.switcher.filter);
        self.backend.usage_task(action).map(Message::Usage)
    }

    pub(super) fn sync_usage(&mut self) -> Task<Message> {
        if !self.usage.is_open() {
            return Task::none();
        }
        let action = self.usage.sync_sources(self.usage_sources());
        self.backend.usage_task(action).map(Message::Usage)
    }

    pub(super) fn sidebar_view<'a>(
        &'a self,
        target: Option<u64>,
        workbench: &'a Workbench,
        backend: &'a Backend,
    ) -> sidebar::View<'a> {
        let prepare_links = |owner: &Workbench, view: &sidebar::View<'_>| {
            owner.sidebar.prepare_migration_links(
                view,
                self.environment_items()
                    .map(|(item, state)| (item, &state.workspace)),
            );
        };
        let mut view = workbench.sidebar_view(backend, &self.settings);
        prepare_links(workbench, &view);
        view.environments = self.overview();
        if view.environments.is_none() || self.switcher.filter.is_some() {
            return view;
        }
        let sources = std::iter::once(None).chain(self.remotes.keys().copied().map(Some));
        for generation in sources.filter(|key| *key != target) {
            let Some((owner, state)) = self.workspace(generation) else {
                continue;
            };
            if state.environment().is_none() {
                continue;
            }
            let mut peer = owner.sidebar_view(state, &self.settings);
            prepare_links(owner, &peer);
            peer.thread = None;
            peer.project = None;
            for draft in &mut peer.drafts {
                draft.active = false;
            }
            view.peers.push((&owner.sidebar, peer));
        }
        view
    }

    fn sync_sidebar_width(&mut self) {
        let width = (!self.remotes.is_empty())
            .then(|| self.switcher.width.unwrap_or_else(|| style::scaled(304.0)));
        self.workbench.sidebar.environment_width = width;
        for workspace in self.remotes.values_mut() {
            workspace.workbench.sidebar.environment_width = width;
        }
    }

    pub(super) fn sync_shared_environments(&self) {
        let Some(host) = &self.backend.sharing else {
            return;
        };
        host.set_destinations(self.settings.connections().iter().filter_map(
            |(&generation, connection)| {
                if !connection.online {
                    return None;
                }
                let snapshot = connection.snapshot.as_ref()?;
                let identity = ice::environment::EnvironmentIdentity {
                    id: snapshot.environment_id?,
                    name: snapshot.label.clone(),
                };
                let remote = connection.remote.clone();
                let forwarded_port = remote.forwarded_port();
                Some(
                    ice_code_server::sharing::Destination::with_expiring_sessions(
                        identity,
                        generation,
                        move |scopes| {
                            let remote = remote.clone();
                            async move { remote.delegated_session_with_expiry(scopes).await }
                        },
                    )
                    .with_forwarded_port(forwarded_port),
                )
            },
        ));
    }

    pub(super) fn sync_connections(
        &mut self,
        snapshot: Option<u64>,
        previous: Option<Uuid>,
    ) -> Task<Message> {
        let mut task = Task::none();
        if let Some(generation) = snapshot {
            if let Some(local) = self.backend.environment() {
                self.settings.reject_self_pairing(generation, local.id);
            }
            if let Some(connection) = self.settings.connections().get(&generation) {
                if !connection.online {
                    if let Some(workspace) = self.remotes.get_mut(&generation) {
                        workspace.offline();
                    }
                } else if let Some(snapshot) = connection.snapshot.as_ref() {
                    let mode = self.settings.preferences.notification_mode;
                    let notices =
                        snapshot
                            .notification_threads
                            .as_ref()
                            .map_or_else(Task::none, |threads| {
                                self.notifications
                                    .observe(Some(generation), threads.clone(), mode)
                            });
                    // Pairing again after a disconnect replaces the transport, not the draft.
                    if !self.remotes.contains_key(&generation)
                        && let Some(id) = snapshot.environment_id
                        && let Some(Some(old)) = self.resolve(id)
                        && let Some(mut workspace) = self.remotes.remove(&old)
                    {
                        workspace.offline();
                        self.remotes.insert(generation, workspace);
                    }
                    let remote = self.remotes.entry(generation).or_default();
                    task = Task::batch([
                        self.notifications
                            .review_guides(
                                Some(generation),
                                &snapshot.workspace.pull_request_guides,
                                mode,
                            )
                            .map(Message::Notification),
                        notices.map(Message::Notification),
                        remote
                            .snapshot(
                                generation,
                                &connection.remote,
                                snapshot,
                                self.settings.preferences.auto_settle_threads,
                            )
                            .map(move |e| Message::Remote(generation, e)),
                    ]);
                }
            }
        }
        let connections = self.settings.connections();
        self.sync_shared_environments();
        self.remotes.retain(|id, workspace| {
            if connections.contains_key(id) {
                return true;
            }
            workspace.offline();
            false
        });
        self.notifications
            .retain_remotes(|id| connections.contains_key(&id));
        if let (Some(from), Some(to)) = (previous, self.active_identity()) {
            self.switcher.switched(from, to);
        }
        if self.remotes.is_empty() {
            self.switcher.close();
            self.switcher.filter = None;
        }
        self.sync_sidebar_width();
        Task::batch([task, self.sync_usage()])
    }

    fn reset_active_scope(&mut self) {
        match self.settings.active_connection() {
            Some(generation) => {
                if let Some(remote) = self.remotes.get_mut(&generation) {
                    remote.workbench.sidebar.reset_scope();
                }
            }
            None => self.workbench.sidebar.reset_scope(),
        }
    }

    pub(super) fn select_workspace(&mut self, generation: Option<u64>) -> bool {
        let Some((_, backend)) = self.workspace(generation) else {
            return false;
        };
        let next = backend.environment().map(|env| env.id);
        let previous = self.active_identity();
        if !self.settings.select_connection(generation) {
            return false;
        }
        if let (Some(from), Some(to)) = (previous, next) {
            self.switcher.switched(from, to);
        }
        self.reset_active_scope();
        self.switcher.close();
        true
    }

    pub(super) fn navigate(&mut self, navigation: sidebar::Navigation) -> Task<Message> {
        match navigation {
            sidebar::Navigation::Environment(event) => self.environment_event(event),
            sidebar::Navigation::ImportSession(environment, project) => {
                self.scan_sessions(environment, project)
            }
            sidebar::Navigation::MigrateSession(environment, thread, last_run) => {
                self.choose_destination(environment, thread, last_run)
            }
            sidebar::Navigation::OpenMigration(environment, thread) => {
                self.open_migration_thread(environment, thread, false)
            }
            sidebar::Navigation::LoadMigration(environment, thread) => {
                self.open_migration_thread(environment, thread, true)
            }
            sidebar::Navigation::Scoped(id, message) => {
                let Some(target) = self.resolve(id) else {
                    return Task::none();
                };
                if !self.select_workspace(target) {
                    return Task::none();
                }
                self.dispatch(Self::workspace_message(
                    target,
                    workbench::Message::Sidebar(*message),
                ))
            }
        }
    }

    fn open_migration_thread(
        &mut self,
        environment: Uuid,
        thread: String,
        start_migration: bool,
    ) -> Task<Message> {
        let target = self.resolve(environment).filter(|generation| {
            self.item(*generation).is_some_and(|item| item.online)
                && self
                    .workspace(*generation)
                    .is_some_and(|(_, backend)| backend.workspace.threads.contains_key(&thread))
        });
        let Some(target) = target else {
            let active = self
                .settings
                .active_connection()
                .and_then(|id| self.remotes.get_mut(&id))
                .map_or(&mut self.workbench, |remote| &mut remote.workbench);
            active.show_migration_notice(super::i18n::workbench().session_changed, true);
            return Task::none();
        };
        let open = self.open_workspace_thread(target, thread.clone());
        if start_migration
            && let Some(generation) = target
            && self.settings.active_connection() == target
            && let Some(remote) = self.remotes.get_mut(&generation)
        {
            let migrate = remote
                .migrate_when_loaded(&thread)
                .map(move |event| Message::Remote(generation, event));
            return Task::batch([open, migrate]);
        }
        open
    }

    pub(super) fn open_workspace_thread(&mut self, env: Option<u64>, id: String) -> Task<Message> {
        if !self.select_workspace(env) {
            return Task::none();
        }
        self.settings.update(super::settings::Message::Close);
        if let Some(g) = env {
            let Some(remote) = self.remotes.get_mut(&g) else {
                return Task::none();
            };
            let open = remote
                .workbench
                .open_thread_from_settings(id, &remote.backend)
                .map(workbench::remote::Event::Workbench);
            Task::batch([open, remote.subscribe()]).map(move |e| Message::Remote(g, e))
        } else {
            self.workbench
                .open_thread_from_settings(id, &self.backend)
                .map(Message::Workbench)
        }
    }

    fn focus_active(&self) -> Task<Message> {
        let generation = self.settings.active_connection();
        let Some((workbench, _)) = self.workspace(generation) else {
            return Task::none();
        };
        workbench
            .focus_composer()
            .map(move |m| Self::workspace_message(generation, m))
    }

    pub(super) fn environment_event(&mut self, event: Event) -> Task<Message> {
        match event {
            Event::Open(mode) => {
                if self.overview().is_none() {
                    return Task::none();
                }
                self.switcher.open(mode);
                return iced::widget::operation::focus("environment-filter");
            }
            Event::Close => {
                self.switcher.close();
                return self.focus_active();
            }
            Event::Query(query) => {
                self.switcher.search(query);
                return self
                    .overview()
                    .map_or_else(Task::none, |view| view.scroll_to_selection());
            }
            Event::Step(delta) => {
                let count = self
                    .overview()
                    .map_or(0, |overview| overview.selectable_count());
                self.switcher.step(delta, count);
                return self
                    .overview()
                    .map_or_else(Task::none, |view| view.scroll_to_selection());
            }
            Event::Submit => {
                if let Some(event) = self.overview().and_then(|overview| overview.submit()) {
                    return self.environment_event(event);
                }
            }
            Event::All => {
                self.switcher.filter = None;
                self.switcher.close();
                self.reset_active_scope();
            }
            Event::Select(id) | Event::New(id) => {
                let Some(target) = self.resolve(id) else {
                    return Task::none();
                };
                let new = matches!(event, Event::New(_));
                if new && self.item(target).is_none_or(|item| !item.online) {
                    return Task::none();
                }
                if !self.select_workspace(target) {
                    return Task::none();
                }
                if new {
                    let empty = self
                        .workspace(target)
                        .is_none_or(|(_, backend)| backend.workspace.projects.is_empty());
                    let message = if empty {
                        sidebar::Message::OpenFolder
                    } else {
                        sidebar::Message::NewThread
                    };
                    return self.dispatch(Self::workspace_message(
                        target,
                        workbench::Message::Sidebar(message),
                    ));
                }
                self.switcher.filter = Some(id);
                return self.focus_active();
            }
            Event::Previous => {
                if let Some(id) = self.overview().and_then(|overview| overview.previous()) {
                    return self.environment_event(Event::Select(id));
                }
            }
            Event::Pin(id) => {
                if self.resolve(id).is_some()
                    && let Err(error) = self.settings.toggle_environment_pin(id)
                {
                    self.workbench.show_settings_error(error.to_string());
                }
            }
            Event::Resize(width) => {
                self.switcher.width = Some(width);
                self.sync_sidebar_width();
            }
        }
        Task::none()
    }
}
