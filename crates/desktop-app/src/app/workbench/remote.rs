#[cfg(test)]
mod tests;

use ice::orchestration::Thread;
use ice_desktop_client::remote::{Remote, Snapshot};
use iced::{Task, task::Handle};
use uuid::Uuid;

use super::{Action, Backend, Message, Settings, Workbench, composer, sidebar, transcript};
use crate::app::i18n;

#[derive(Debug, Clone)]
pub(in crate::app) enum Event {
    Workbench(Message),
    Thread {
        watch: Uuid,
        id: String,
        result: Result<Box<Thread>, String>,
    },
    RetryThread(Uuid),
}

struct Watch {
    id: String,
    token: Uuid,
    _handle: Handle,
}

#[derive(Default)]
pub(in crate::app) struct Workspace {
    pub workbench: Workbench,
    pub backend: Backend,
    pub generation: u64,
    offline: bool,
    watched: Option<Watch>,
    retrying: bool,
    loaded_thread: Option<String>,
    pending_jump: Option<(String, String)>,
    pending_migration: Option<Uuid>,
    search_request: Option<Handle>,
}

impl Workspace {
    pub fn offline(&mut self) {
        self.workbench.terminal.disconnect();
        self.offline = true;
        self.backend.remote_access = Default::default();
        self.watched = None;
        self.retrying = false;
        self.search_request = None;
        self.pending_jump = None;
        self.pending_migration = None;
        if let Some(remote) = &self.backend.remote {
            remote.offline();
        }
    }

    pub fn snapshot(
        &mut self,
        generation: u64,
        remote: &Remote,
        snapshot: &Snapshot,
        auto_settle: bool,
    ) -> Task<Event> {
        if self.generation != generation || self.offline || self.backend.remote.is_none() {
            self.workbench.terminal.disconnect();
            self.backend.remote = Some(remote.workspace_handle());
        }
        self.generation = generation;
        self.offline = false;
        self.backend.remote_access = remote.workspace_access(snapshot);
        self.backend.remote_environment =
            snapshot
                .environment_id
                .map(|id| ice::environment::EnvironmentIdentity {
                    id,
                    name: snapshot.label.clone(),
                });
        let mut workspace = snapshot.workspace.clone();
        if let Some(id) = &self.loaded_thread
            && let Some(header) = workspace.threads.get_mut(id)
            && let Some(previous) = self.backend.workspace.threads.get_mut(id)
        {
            let header = std::sync::Arc::make_mut(header);
            let previous = std::sync::Arc::make_mut(previous);
            header.metadata.inherited_runs = previous.metadata.inherited_runs;
            // A shell refresh can race the thread subscription. Keep write access
            // paired with the displayed runs until the new transcript arrives.
            header.metadata.native_handoff_id = previous.metadata.native_handoff_id;
            header.runs = std::mem::take(&mut previous.runs);
            header.subagents = std::mem::take(&mut previous.subagents);
            header.queued = std::mem::take(&mut previous.queued);
        }
        workspace.environment_preferences = snapshot.preferences.clone();
        self.backend.workspace = workspace;
        self.backend.providers = Some(snapshot.providers.clone());
        if self
            .pending_jump
            .as_ref()
            .is_some_and(|(id, _)| !self.backend.workspace.threads.contains_key(id))
        {
            self.pending_jump = None;
        }
        if let Some(threads) = &snapshot.notification_threads {
            self.workbench.sidebar.sync_remote(threads);
        }
        let task = self
            .workbench
            .sync_workspace(&self.backend, auto_settle)
            .map(Event::Workbench);
        Task::batch([task, self.subscribe()])
    }

    pub fn subscribe(&mut self) -> Task<Event> {
        if self.offline {
            return Task::none();
        }
        let Some(id) = self.workbench.thread.as_deref() else {
            self.watched = None;
            self.loaded_thread = None;
            self.retrying = false;
            return Task::none();
        };
        if self.watched.as_ref().is_some_and(|watch| watch.id == id) {
            return Task::none();
        }
        if self.watched.take().is_some() {
            self.retrying = false;
        }
        if self.loaded_thread.as_deref() == Some(id) {
            // Keep the last transcript visible until the replacement stream is ready.
            self.retrying = true;
        } else {
            self.loaded_thread = None;
        }
        let Some(remote) = self.backend.remote.clone() else {
            return Task::none();
        };
        let id = id.to_owned();
        let requested = id.clone();
        let token = Uuid::new_v4();
        let (task, handle) = Task::run(remote.thread(id.clone()), move |result| Event::Thread {
            watch: token,
            id: requested.clone(),
            result: result.map(Box::new),
        })
        .abortable();
        self.watched = Some(Watch {
            id,
            token,
            _handle: handle.abort_on_drop(),
        });
        task
    }

    pub fn retry_thread(&mut self, token: Uuid) -> Task<Event> {
        if self
            .watched
            .as_ref()
            .is_none_or(|watch| watch.token != token)
        {
            return Task::none();
        }
        self.watched = None;
        self.subscribe()
    }

    pub fn migrate_when_loaded(&mut self, id: &str) -> Task<Event> {
        if self.workbench.thread.as_deref() != Some(id) || self.offline {
            return Task::none();
        }
        // Shell rows do not carry turns or queued prompts. Bind the request to
        // this exact subscription so switching threads cannot migrate another.
        if self.loaded_thread.as_deref() != Some(id) {
            self.pending_migration = self.watched.as_ref().map(|watch| watch.token);
            return Task::none();
        }
        if self.backend.can_migrate_session()
            && let Some(environment) = self.backend.environment()
            && let Some(thread) = self.backend.workspace.threads.get(id)
            && !self.workbench.sidebar.is_nested(thread)
            && thread.metadata.archived_at.is_none()
            && thread.queued.is_empty()
            && let Some(run) = thread.runs.last()
        {
            let action = sidebar::Navigation::MigrateSession(environment.id, id.to_owned(), run.id);
            return Task::done(Event::Workbench(Message::Sidebar(
                sidebar::Message::Navigate(action),
            )));
        }
        self.workbench
            .show_migration_notice(i18n::workbench().session_changed, true);
        Task::none()
    }

    pub fn detail(
        &mut self,
        token: Uuid,
        id: String,
        result: Result<Box<Thread>, String>,
    ) -> Task<Event> {
        if self.offline
            || self.workbench.thread.as_ref() != Some(&id)
            || self
                .watched
                .as_ref()
                .is_none_or(|watch| watch.token != token)
        {
            return Task::none();
        }
        match result {
            Ok(thread) if thread.id == id => {
                self.retrying = false;
                self.loaded_thread = Some(id.clone());
                self.backend
                    .workspace
                    .threads
                    .insert(id.clone(), (*thread).into());
                let sync = self.workbench.sync(&self.backend).map(Event::Workbench);
                if self.pending_migration.take() == Some(token) {
                    return Task::batch([sync, self.migrate_when_loaded(&id)]);
                }
                if let Some((target, message)) = self.pending_jump.take()
                    && target == id
                {
                    return sync.chain(Task::done(Event::Workbench(Message::Transcript(
                        transcript::Message::Jump(message),
                    ))));
                }
                sync
            }
            Err(error) => {
                self.pending_migration = None;
                if !self.retrying {
                    self.workbench
                        .notifications
                        .show_error_message(i18n::panels().remote_conversation, error);
                }
                self.retrying = true;
                Task::perform(
                    async { tokio::time::sleep(std::time::Duration::from_secs(5)).await },
                    move |()| Event::RetryThread(token),
                )
            }
            _ => Task::none(),
        }
    }

    pub fn update(&mut self, message: Message, settings: &mut Settings) -> Action {
        match &message {
            Message::Sidebar(sidebar::Message::Navigate(sidebar::Navigation::MigrateSession(
                _,
                id,
                _,
            ))) if settings.active_connection() != Some(self.generation)
                || self.workbench.thread.as_ref() != Some(id) =>
            {
                Action::Task(Task::none())
            }
            Message::Composer(
                composer::Message::Send
                | composer::Message::SendAlternate
                | composer::Message::Stop(_)
                | composer::Message::SendQueued { .. }
                | composer::Message::ResumeQueue(_)
                | composer::Message::EditQueued(_)
                | composer::Message::SaveQueued(_)
                | composer::Message::RemoveQueued(_),
            ) => {
                if self.offline || self.retrying {
                    self.workbench
                        .notifications
                        .show_warning_message(i18n::updates().remote_workspace_unavailable);
                    return Action::Task(Task::none());
                }
                if self.workbench.thread.is_some() && self.workbench.thread != self.loaded_thread {
                    return Action::Task(Task::none());
                }
                self.workbench.update(message, &self.backend, settings)
            }
            Message::Sidebar(sidebar::Message::Search(query)) => {
                self.workbench.sidebar.remote_hits.clear();
                self.search_request = None;
                let action = self
                    .workbench
                    .update(message.clone(), &self.backend, settings);
                if self.offline || query.trim().is_empty() || query.starts_with("ice-thread://") {
                    return action;
                }
                let Some(remote) = self.backend.remote.clone() else {
                    return action;
                };
                let query = query.clone();
                let (task, handle) = Task::perform(
                    async move {
                        tokio::time::sleep(std::time::Duration::from_millis(180)).await;
                        let result = remote
                            .request(
                                "orchestration.searchMessages",
                                serde_json::json!({"query":query}),
                            )
                            .await
                            .and_then(|v| serde_json::from_value(v).map_err(std::io::Error::other))
                            .map_err(|e| e.to_string());
                        (query, result)
                    },
                    |(query, hits)| Message::RemoteSearch(query, hits),
                )
                .abortable();
                self.search_request = Some(handle.abort_on_drop());
                Action::Task(task)
            }
            Message::RemoteSearch(query, hits) => {
                if self.workbench.sidebar.search == *query {
                    match hits {
                        Ok(hits) => self.workbench.sidebar.remote_hits = hits.clone(),
                        Err(error) => self
                            .workbench
                            .notifications
                            .show_error_message(i18n::panels().remote_thread_search, error.clone()),
                    }
                }
                Action::Task(Task::none())
            }
            Message::Sidebar(sidebar::Message::Match(id, message))
                if self.loaded_thread.as_ref() != Some(id) =>
            {
                self.pending_jump = Some((id.clone(), message.clone()));
                self.workbench.update(
                    Message::Sidebar(sidebar::Message::Thread(id.clone())),
                    &self.backend,
                    settings,
                )
            }
            Message::Agents(
                super::agents::Message::Open(_)
                | super::agents::Message::Close
                | super::agents::Message::Toggle
                | super::agents::Message::Loaded { .. }
                | super::agents::Message::Transcript(
                    transcript::Message::TurnWindow { .. }
                    | transcript::Message::BlockWindow(..)
                    | transcript::Message::Scrolled { .. }
                    | transcript::Message::ReadingAnchor { .. }
                    | transcript::Message::Located { .. }
                    | transcript::Message::Jump(_)
                    | transcript::Message::Latest
                    | transcript::Message::ImageLoaded { .. }
                    | transcript::Message::Inspect(_)
                    | transcript::Message::Copy(_)
                    | transcript::Message::OpenExternalLink(_)
                    | transcript::Message::CopyTable(..)
                    | transcript::Message::TableCopied(_)
                    | transcript::Message::ClearTableCopy(..)
                    | transcript::Message::TableCopyFailed(_)
                    | transcript::Message::OpenInBrowser { .. }
                    | transcript::Message::Html(_)
                    | transcript::Message::LoadChart(..)
                    | transcript::Message::ChartLoaded { .. }
                    | transcript::Message::OpenVisualization(_)
                    | transcript::Message::SelectChart(..),
                ),
            )
            | Message::Details(super::details::Message::Agents(
                super::details::agents::Message::Select(_),
            )) => self.workbench.update(message, &self.backend, settings),
            Message::Transcript(
                transcript::Message::RevealFile(_) | transcript::Message::OpenFileInEditor(_),
            )
            | Message::RightPanel(
                super::right_panel::Message::NewSideChat
                | super::right_panel::Message::PromoteSideChat(_)
                | super::right_panel::Message::Open(
                    super::Surface::SideChat(_) | super::Surface::PullRequest,
                ),
            )
            | Message::Details(_)
            | Message::Agents(_)
            | Message::Retry => {
                self.workbench
                    .notifications
                    .show_warning_message(i18n::panels().requires_local_workspace);
                Action::Task(Task::none())
            }
            _ => self.workbench.update(message, &self.backend, settings),
        }
    }
}
