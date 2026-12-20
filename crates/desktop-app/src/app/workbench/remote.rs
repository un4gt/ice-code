use ice::orchestration::Thread;
use iced::{Task, task::Handle};

use super::{Action, Backend, Message, Settings, Workbench, composer, sidebar, transcript};
use crate::app::{
    i18n,
    settings::providers::remote::{Remote, Snapshot},
};

#[derive(Debug, Clone)]
pub(in crate::app) enum Event {
    Workbench(Message),

    Thread(String, Result<Box<Thread>, String>),
}

#[derive(Default)]
pub(in crate::app) struct Workspace {
    pub workbench: Workbench,
    pub backend: Backend,
    pub generation: u64,
    watched: Option<(String, Handle)>,
    loaded_thread: Option<String>,
    pending_jump: Option<(String, String)>,
    search_request: Option<Handle>,
}

impl Workspace {
    pub fn snapshot(
        &mut self,
        generation: u64,
        remote: &Remote,
        snapshot: &Snapshot,
    ) -> Task<Event> {
        if self.generation != generation {
            *self = Self::default();
            self.generation = generation;
        }
        self.backend.remote = Some(remote.clone());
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
            header.runs = std::mem::take(&mut previous.runs);
            header.subagents = std::mem::take(&mut previous.subagents);
            header.queued = std::mem::take(&mut previous.queued);
        }
        workspace.environment_preferences = snapshot.preferences.clone();
        self.backend.workspace = workspace;
        self.backend.providers = Some(snapshot.providers.clone());
        if self
            .workbench
            .project
            .as_ref()
            .is_some_and(|p| !self.backend.workspace.projects.contains_key(&p.id))
        {
            self.workbench = Workbench::default();
        }
        self.workbench.sidebar.sync_requests(
            snapshot
                .notification_threads
                .iter()
                .flatten()
                .filter_map(|(id, row)| row.pending_request(id)),
        );
        let task = self.workbench.sync(&self.backend).map(Event::Workbench);
        Task::batch([task, self.subscribe()])
    }

    pub fn subscribe(&mut self) -> Task<Event> {
        let selected = self.workbench.thread.as_deref();
        if self.watched.as_ref().map(|(id, _)| id.as_str()) == selected {
            return Task::none();
        }
        self.watched = None;
        self.loaded_thread = None;
        let (Some(id), Some(remote)) = (selected, self.backend.remote.clone()) else {
            return Task::none();
        };
        let id = id.to_owned();
        let requested = id.clone();
        let (task, handle) = Task::run(remote.thread(id.clone()), move |result| {
            Event::Thread(requested.clone(), result.map(Box::new))
        })
        .abortable();
        self.watched = Some((id, handle.abort_on_drop()));
        task
    }

    pub fn detail(&mut self, id: String, result: Result<Box<Thread>, String>) -> Task<Event> {
        if self.workbench.thread.as_ref() != Some(&id) {
            return Task::none();
        }
        match result {
            Ok(thread) if thread.id == id => {
                self.loaded_thread = Some(id.clone());
                self.backend
                    .workspace
                    .threads
                    .insert(id.clone(), (*thread).into());
                let sync = self.workbench.sync(&self.backend).map(Event::Workbench);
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
                self.workbench
                    .notifications
                    .show_error_message(i18n::panels().remote_conversation, error);
                Task::none()
            }
            _ => Task::none(),
        }
    }

    pub fn update(&mut self, message: Message, settings: &mut Settings) -> Action {
        match &message {
            Message::Sidebar(sidebar::Message::Search(query)) => {
                self.workbench.sidebar.remote_hits.clear();
                self.search_request = None;
                let action = self
                    .workbench
                    .update(message.clone(), &self.backend, settings);
                if query.trim().is_empty() || query.starts_with("ice-thread://") {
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
            Message::Composer(composer::Message::Send | composer::Message::SendAlternate)
                if self.workbench.thread.is_some()
                    && self.workbench.thread != self.loaded_thread =>
            {
                Action::Task(Task::none())
            }
            Message::Agents(
                super::agents::Message::Open(_)
                | super::agents::Message::Close
                | super::agents::Message::Toggle
                | super::agents::Message::Loaded { .. }
                | super::agents::Message::Transcript(
                    transcript::Message::Html(_)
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
                transcript::Message::OpenLink(_)
                | transcript::Message::RevealFile(_)
                | transcript::Message::OpenFileInEditor(_)
                | transcript::Message::Inspect(_),
            )
            | Message::Sidebar(sidebar::Message::Usage)
            | Message::Terminal(_)
            | Message::RightPanel(_)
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
