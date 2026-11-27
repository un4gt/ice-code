use std::borrow::Cow;

use iced::{
    Center, Element, Fill, Task,
    widget::{column, container, row, text},
};
use shadcn_iced::{icon::lucide, scroll_area::scroll_area};
use t3coder_core::orchestration::{Subagent, SubagentStatus, Thread, record_subagents};
use t3coder_server::local::Session;

use super::{control, error_text, label};
use crate::app::style::{self, ButtonStyle, Colors};

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Toggle,
    Load,
    Select(String),
    Loaded {
        selection: u64,
        result: Result<Vec<Subagent>, String>,
    },
}

#[derive(Default)]
pub(super) struct Pane {
    thread: Option<String>,
    has_native_history: bool,
    selection: u64,
    open: bool,
    loading: bool,
    history: Option<Vec<Subagent>>,
    error: Option<String>,
}

impl Pane {
    pub(super) fn sync(
        &mut self,
        thread: Option<&Thread>,
        session: Option<&Session>,
    ) -> Task<Message> {
        let id = thread.map(|thread| thread.id.as_str());
        if self.thread.as_deref() != id {
            self.thread = id.map(ToOwned::to_owned);
            self.selection += 1;
            self.open = false;
            self.loading = false;
            self.history = None;
            self.error = None;
        }
        self.has_native_history = thread.is_some_and(|thread| thread.native_id.is_some());
        if self.history.is_none() && self.error.is_none() && self.known(thread).is_empty() {
            return self.load(session);
        }
        Task::none()
    }

    fn load(&mut self, session: Option<&Session>) -> Task<Message> {
        let (Some(thread), Some(session)) = (self.thread.clone(), session.cloned()) else {
            return Task::none();
        };
        if !self.has_native_history || self.history.is_some() || self.loading {
            return Task::none();
        }
        self.loading = true;
        self.error = None;
        let selection = self.selection;
        Task::perform(
            async move {
                session
                    .previous_subagents(&thread)
                    .await
                    .map_err(|error| error.to_string())
            },
            move |result| Message::Loaded { selection, result },
        )
    }

    pub(super) fn update(&mut self, message: Message, session: Option<&Session>) -> Task<Message> {
        match message {
            Message::Toggle => {
                self.open = !self.open;
                if self.open {
                    return self.load(session);
                }
            }
            Message::Load => return self.load(session),
            Message::Loaded { selection, result } if selection == self.selection => {
                self.loading = false;
                match result {
                    Ok(history) => self.history = Some(history),
                    Err(error) => self.error = Some(error),
                }
            }
            Message::Loaded { .. } | Message::Select(_) => {}
        }
        Task::none()
    }

    pub(super) fn known<'a>(&self, thread: Option<&'a Thread>) -> Cow<'a, [Subagent]> {
        let Some(thread) = thread else {
            return Cow::Borrowed(&[]);
        };
        let mut agents = match &self.history {
            Some(history) => {
                let mut agents = history.clone();
                record_subagents(&mut agents, thread.subagents.clone(), true);
                Cow::Owned(agents)
            }
            None => Cow::Borrowed(thread.subagents.as_slice()),
        };
        let is_main = |agent: &Subagent| {
            agent.id == thread.id
                || thread.native_id.as_deref() == Some(agent.id.as_str())
                || agent.path.as_deref() == Some("/root")
        };
        if agents.iter().any(is_main) {
            agents.to_mut().retain(|agent| !is_main(agent));
        }
        agents
    }

    pub(super) fn view<'a>(
        &'a self,
        thread: Option<&'a Thread>,
        cs: Colors,
    ) -> Element<'a, Message> {
        let agents = self.known(thread);
        let caret = if self.open {
            lucide::CHEVRON_DOWN
        } else {
            lucide::CHEVRON_RIGHT
        };
        let count = (!self.has_native_history || self.history.is_some() || !agents.is_empty())
            .then(|| text(agents.len().to_string()).size(12).color(cs.muted));
        let mut body = column![
            control(
                row![
                    lucide::BOT.sized(15).color(cs.muted),
                    label("Previous agents", 24),
                    count,
                    caret.sized(13).color(cs.muted),
                ]
                .spacing(8)
                .align_y(Center)
            )
            .on_press(Message::Toggle)
        ];
        if self.open {
            if agents.is_empty() && !self.loading && self.error.is_none() {
                body = body.push(
                    container(text("No subagents in this thread").size(12).color(cs.muted))
                        .padding([4, 8]),
                );
            }
            if self.loading {
                body = body.push(
                    container(text("Reading agent history…").size(12).color(cs.muted))
                        .padding([4, 8]),
                );
            }
            if let Some(error) = &self.error {
                body = body.push(error_text(error, cs)).push(
                    style::control("Retry history", ButtonStyle::Quiet).on_press(Message::Load),
                );
            }
            if !agents.is_empty() {
                let list = column(agents.iter().rev().map(|agent| agent_row(agent, cs)));
                body = body.push(scroll_area(list).height((agents.len() as f32 * 42.0).min(162.0)));
            }
        }
        body.padding([6, 7]).into()
    }
}

fn agent_row<'a>(agent: &Subagent, cs: Colors) -> Element<'a, Message> {
    let suffix = agent.id.rsplit('-').next().unwrap_or(&agent.id);
    let fallback = format!("Agent {}", super::super::sidebar::short(suffix, 10));
    let title = agent.title.as_deref().unwrap_or(&fallback);
    let (status, tone) = match agent.status {
        SubagentStatus::Unknown => ("Recorded", cs.muted),
        SubagentStatus::Pending => ("Pending", cs.muted),
        SubagentStatus::Running => ("Running", cs.accent),
        SubagentStatus::Completed => ("Completed", cs.success),
        SubagentStatus::Interrupted => ("Interrupted", cs.muted),
        SubagentStatus::Failed => ("Failed", cs.danger),
        SubagentStatus::Closed => ("Closed", cs.muted),
    };
    let detail = agent
        .model
        .as_deref()
        .map_or_else(|| status.to_owned(), |model| format!("{status} · {model}"));
    control(
        row![
            lucide::BOT.sized(14).color(cs.muted),
            column![
                label(title, 31),
                text(super::super::sidebar::short(&detail, 36))
                    .size(11)
                    .color(tone),
            ]
            .width(Fill)
            .spacing(2)
        ]
        .height(42)
        .padding([2, 8])
        .spacing(8)
        .align_y(Center),
    )
    .on_press(Message::Select(agent.id.clone()))
    .into()
}
