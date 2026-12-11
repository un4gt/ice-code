use std::borrow::Cow;

use ice::orchestration::{Subagent, SubagentStatus, Thread, record_subagents};
use ice_code_server::local::Session;
use ice_ui::button::{self, Variant};
use iced::{
    Center, Element, Fill, Task,
    widget::{column, container, row},
};
use shadcn_iced::{icon::lucide, primitive::Pressable};

use super::{control, error_text, label};
use crate::app::{
    i18n,
    motion::{self, Spring, SpringParams},
    scrolling,
    style::{self, ButtonStyle, Colors},
};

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

pub(super) struct Pane {
    thread: Option<String>,
    has_native_history: bool,
    had_active_run: bool,
    selection: u64,
    open: bool,
    open_spring: Spring,
    loading: bool,
    history: Option<Vec<Subagent>>,
    error: Option<String>,
}

impl Default for Pane {
    fn default() -> Self {
        Self {
            thread: None,
            has_native_history: false,
            had_active_run: false,
            selection: 0,
            open: false,
            open_spring: Spring::settled(0.0, SpringParams::SNAPPY),
            loading: false,
            history: None,
            error: None,
        }
    }
}

impl Pane {
    pub(super) fn is_animating(&self) -> bool {
        self.open_spring.is_active()
    }

    pub(super) fn advance_motion(&mut self, dt: f32) {
        self.open_spring.step(dt);
    }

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
            self.open_spring.snap_to(0.0);
            self.loading = false;
            self.history = None;
            self.error = None;
            self.had_active_run = false;
        }
        self.has_native_history = thread.is_some_and(|thread| thread.native_id.is_some());
        let active_run = thread
            .is_some_and(|thread| thread.runs.last().is_some_and(|run| run.status.is_active()));
        let run_settled = self.had_active_run && !active_run;
        self.had_active_run = active_run;
        let has_running_subagent = thread.is_some_and(|thread| {
            thread.subagents.iter().any(|agent| {
                matches!(
                    agent.status,
                    SubagentStatus::Running | SubagentStatus::Pending
                )
            })
        });
        if run_settled && has_running_subagent {
            return self.load(session, true);
        }
        if self.history.is_none()
            && self.error.is_none()
            && (self.known(thread).is_empty() || (!active_run && has_running_subagent))
        {
            return self.load(session, false);
        }
        Task::none()
    }

    fn load(&mut self, session: Option<&Session>, force: bool) -> Task<Message> {
        let (Some(thread), Some(session)) = (self.thread.clone(), session.cloned()) else {
            return Task::none();
        };
        if !self.has_native_history || (!force && self.history.is_some()) || self.loading {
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
                self.open_spring
                    .animate_to(if self.open { 1.0 } else { 0.0 });
                if self.open {
                    return self.load(session, true);
                }
            }
            Message::Load => return self.load(session, true),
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
                let mut agents = thread.subagents.clone();
                record_subagents(&mut agents, history.clone(), true);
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
    ) -> Option<Element<'a, Message>> {
        let agents = self.known(thread);
        if agents.is_empty() {
            return None;
        }
        let (previous, active): (Vec<_>, Vec<_>) = agents.iter().rev().partition(|agent| {
            matches!(
                agent.status,
                SubagentStatus::Completed
                    | SubagentStatus::Interrupted
                    | SubagentStatus::Failed
                    | SubagentStatus::Closed
            )
        });
        let locale = i18n::current();
        let pt = locale.panels();
        let mut body = column![];
        if !active.is_empty() {
            let running = active
                .iter()
                .filter(|agent| agent.status == SubagentStatus::Running)
                .count();
            let heading = if running > 0 {
                locale.lineage_running(running)
            } else {
                pt.lineage.to_owned()
            };
            body = body
                .push(
                    container(
                        style::ui_text(heading)
                            .size(style::scaled(12.0))
                            .color(cs.muted),
                    )
                    .padding([4, 8]),
                )
                .push(agent_list(&active, cs));
        }
        if previous.is_empty() {
            return Some(body.padding([4, 6]).into());
        }
        let caret = if self.open {
            lucide::CHEVRON_DOWN
        } else {
            lucide::CHEVRON_RIGHT
        };
        let count = (!self.open).then(|| {
            style::ui_text(previous.len().to_string())
                .size(style::scaled(12.0))
                .color(cs.muted)
        });
        body = body.push(
            control(
                row![
                    lucide::BOT.sized(15).color(cs.muted),
                    label(pt.previous_agents, 24),
                    count,
                    caret.sized(13).color(cs.muted),
                ]
                .spacing(8)
                .align_y(Center),
            )
            .on_press(Message::Toggle),
        );
        let progress = self
            .open_spring
            .effective(if self.open { 1.0 } else { 0.0 })
            .clamp(0.0, 1.0);
        if self.open || progress > 0.001 {
            let mut section = column![];
            if self.loading {
                section = section.push(
                    container(
                        style::ui_text(pt.reading_agent_history)
                            .size(style::scaled(12.0))
                            .color(cs.muted),
                    )
                    .padding([4, 8]),
                );
            }
            if let Some(error) = &self.error {
                section = section.push(error_text(error, cs)).push(
                    style::control(pt.retry_history, ButtonStyle::Quiet).on_press(Message::Load),
                );
            }
            section = section.push(agent_list(&previous, cs));
            body = body.push(motion::collapse(progress, self.open, section).fade(true));
        }
        Some(body.padding([4, 6]).into())
    }
}

fn agent_list<'a>(agents: &[&Subagent], cs: Colors) -> Element<'a, Message> {
    let list = column(agents.iter().map(|agent| agent_row(agent, cs)));
    scrolling::vertical(list, |scroll| {
        scroll.height((agents.len() as f32 * style::scaled(42.0)).min(style::scaled(162.0)))
    })
}

fn agent_row<'a>(agent: &Subagent, cs: Colors) -> Element<'a, Message> {
    let locale = i18n::current();
    let pt = locale.panels();
    let suffix = agent.id.rsplit('-').next().unwrap_or(&agent.id);
    let fallback = locale.agent_fallback(&super::super::sidebar::short(suffix, 10));
    let title = agent.title.as_deref().unwrap_or(&fallback);
    let (status, tone) = match agent.status {
        SubagentStatus::Unknown => (pt.agent_status_recorded, cs.muted),
        SubagentStatus::Pending => (pt.agent_status_pending, cs.muted),
        SubagentStatus::Running => (pt.agent_status_running, cs.accent),
        SubagentStatus::Completed => (pt.agent_status_completed, cs.success),
        SubagentStatus::Interrupted => (pt.agent_status_interrupted, cs.muted),
        SubagentStatus::Failed => (pt.agent_status_failed, cs.danger),
        SubagentStatus::Closed => (pt.agent_status_closed, cs.muted),
    };
    let detail = agent
        .model
        .as_deref()
        .map_or_else(|| status.to_owned(), |model| format!("{status} · {model}"));
    Pressable::new(
        row![
            lucide::BOT.sized(14).color(cs.muted),
            column![
                label(title, 31),
                style::ui_text(super::super::sidebar::short(&detail, 36))
                    .size(style::scaled(11.0))
                    .color(tone),
            ]
            .width(Fill)
            .spacing(2)
        ]
        .width(Fill)
        .height(Fill)
        .spacing(8)
        .align_y(Center),
    )
    .width(Fill)
    .height(style::scaled(42.0))
    .padding([2, 8])
    .focusable(true)
    .style(|theme, status| button::style(theme, status, Variant::Ghost))
    .on_press(Message::Select(agent.id.clone()))
    .into()
}
