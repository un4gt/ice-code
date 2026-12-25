use std::collections::{BTreeMap, BTreeSet};

use ice::orchestration::ThreadMutation;
use ice_code_server::local::Session;
use iced::Task;
use uuid::Uuid;

use crate::app::{backend, i18n};

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    BranchLoaded {
        project_id: String,
        result: Result<Option<String>, String>,
    },
    MutationFinished {
        thread_id: String,
        leave_thread: bool,
        result: Result<(), String>,
    },
    TitleFinished {
        thread_id: String,
        result: Result<(), String>,
    },
    ForkFinished {
        source: String,
        result: Result<String, String>,
    },
}

pub(super) enum Action {
    Leave(String),
    OpenFork { source: String, target: String },
    TitleRegenerated,
    Failed { title: &'static str, detail: String },
}

#[derive(Default)]
pub(super) struct ThreadActions {
    pub(super) branches: BTreeMap<String, Option<String>>,
    pub(super) regenerating: BTreeSet<String>,
    pub(super) forking: BTreeSet<String>,
    loading_branches: BTreeSet<String>,
}

impl ThreadActions {
    pub(super) fn inspect_branch(
        &mut self,
        session: &Session,
        project_id: String,
    ) -> Task<Message> {
        if !self.loading_branches.insert(project_id.clone()) {
            return Task::none();
        }
        let session = session.clone();
        let lookup = project_id.clone();
        Task::perform(
            backend::blocking(move || session.project_branch(&lookup)),
            move |result| Message::BranchLoaded { project_id, result },
        )
    }

    pub(super) fn mutate(
        &mut self,
        session: &Session,
        thread_id: String,
        mutation: ThreadMutation,
    ) -> Task<Message> {
        let deleting = matches!(&mutation, ThreadMutation::Delete);
        let leave_thread = matches!(
            &mutation,
            ThreadMutation::Delete
                | ThreadMutation::Archive(true)
                | ThreadMutation::Settle
                | ThreadMutation::Snooze(_)
        );
        let session = session.clone();
        let target = thread_id.clone();
        Task::perform(
            async move {
                if deleting {
                    session
                        .delete_thread(&target)
                        .await
                        .map_err(|error| error.to_string())
                } else {
                    backend::blocking(move || session.mutate_thread(&target, mutation)).await
                }
            },
            move |result| Message::MutationFinished {
                thread_id,
                leave_thread,
                result,
            },
        )
    }

    pub(super) fn regenerate(
        &mut self,
        backend: &backend::Backend,
        thread_id: String,
        title_model: Option<String>,
    ) -> Task<Message> {
        if !self.regenerating.insert(thread_id.clone()) {
            return Task::none();
        }
        let session = backend.session.clone();
        let remote = backend.remote.clone();
        let target = thread_id.clone();
        Task::perform(
            async move {
                match (remote, session) {
                    (Some(remote), _) => remote.regenerate_title(target).await,
                    (_, Some(session)) => {
                        session.regenerate_thread_title(&target, title_model).await
                    }
                    _ => Err(std::io::Error::other("Workspace disconnected")),
                }
                .map_err(|error| error.to_string())
            },
            move |result| Message::TitleFinished { thread_id, result },
        )
    }

    pub(super) fn fork(
        &mut self,
        backend: &backend::Backend,
        source: String,
        run: Uuid,
        strategy: Option<ice::client::WorkspaceStrategy>,
    ) -> Task<Message> {
        if !self.forking.insert(source.clone()) {
            return Task::none();
        }
        let session = backend.session.clone();
        let remote = backend.remote.clone();
        let thread_id = source.clone();
        Task::perform(
            async move {
                match (remote, session) {
                    (Some(remote), _) => remote.fork_thread(&thread_id, run, strategy).await,
                    (_, Some(session)) => session.fork_thread_in(&thread_id, run, strategy).await,
                    _ => Err(std::io::Error::other("Workspace disconnected")),
                }
                .map_err(|error| error.to_string())
            },
            move |result| Message::ForkFinished { source, result },
        )
    }

    pub(super) fn update(&mut self, message: Message) -> Option<Action> {
        let wt = i18n::workbench();
        match message {
            Message::BranchLoaded { project_id, result } => {
                self.loading_branches.remove(&project_id);
                self.branches.insert(project_id, result.unwrap_or_default());
            }
            Message::MutationFinished {
                thread_id,
                leave_thread,
                result,
            } => match result {
                Ok(()) if leave_thread => return Some(Action::Leave(thread_id)),
                Err(detail) => {
                    return Some(Action::Failed {
                        title: wt.thread_action_failed,
                        detail,
                    });
                }
                _ => {}
            },
            Message::TitleFinished { thread_id, result } => {
                self.regenerating.remove(&thread_id);
                return Some(match result {
                    Ok(()) => Action::TitleRegenerated,
                    Err(detail) => Action::Failed {
                        title: wt.could_not_regenerate_title,
                        detail,
                    },
                });
            }
            Message::ForkFinished { source, result } => {
                self.forking.remove(&source);
                return Some(match result {
                    Ok(target) => Action::OpenFork { source, target },
                    Err(detail) => Action::Failed {
                        title: wt.could_not_fork_response,
                        detail,
                    },
                });
            }
        }
        None
    }
}
