use std::collections::{BTreeMap, BTreeSet};

use iced::{
    Center, Element, Fill, Task,
    widget::{container, row, text},
};
use shadcn_iced::icon::lucide;
use t3coder_core::orchestration::ThreadMutation;
use t3coder_server::local::Session;

use crate::app::{
    backend,
    style::{self, ButtonStyle, Colors},
};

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
    DismissError,
}

#[derive(Default)]
pub(super) struct ThreadActions {
    pub(super) branches: BTreeMap<String, Option<String>>,
    pub(super) regenerating: BTreeSet<String>,
    loading_branches: BTreeSet<String>,
    error: Option<String>,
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
        self.error = None;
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
        session: &Session,
        thread_id: String,
        title_model: Option<String>,
    ) -> Task<Message> {
        if !self.regenerating.insert(thread_id.clone()) {
            return Task::none();
        }
        self.error = None;
        let session = session.clone();
        let target = thread_id.clone();
        Task::perform(
            async move {
                session
                    .regenerate_thread_title(&target, title_model)
                    .await
                    .map_err(|error| error.to_string())
            },
            move |result| Message::TitleFinished { thread_id, result },
        )
    }

    pub(super) fn update(&mut self, message: Message) -> Option<String> {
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
                Ok(()) if leave_thread => return Some(thread_id),
                Err(error) => self.error = Some(error),
                _ => {}
            },
            Message::TitleFinished { thread_id, result } => {
                self.regenerating.remove(&thread_id);
                if let Err(error) = result {
                    self.error = Some(format!("Could not regenerate title: {error}"));
                }
            }
            Message::DismissError => self.error = None,
        }
        None
    }

    pub(super) fn error(&self, colors: Colors) -> Option<Element<'_, Message>> {
        let message = self.error.as_deref()?;
        Some(
            container(
                row![
                    lucide::CIRCLE_ALERT.sized(15).color(colors.danger),
                    text(message).size(13).color(colors.danger).width(Fill),
                    style::icon_button(
                        lucide::X,
                        "Dismiss",
                        ButtonStyle::Quiet,
                        Some(Message::DismissError)
                    ),
                ]
                .spacing(8)
                .align_y(Center),
            )
            .width(Fill)
            .padding([4, 10])
            .into(),
        )
    }
}
