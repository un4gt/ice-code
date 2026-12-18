use std::borrow::Cow;

use ice::{
    orchestration::{
        DelegatedTask, Run, RunStatus, Subagent, SubagentStatus, Thread, Workspace,
        record_subagents,
    },
    provider::ProviderCatalogs,
};
use ice_ui::Element;
use ice_ui::button::{self, Variant};
use iced::{
    Center, Fill, Task,
    widget::{column, container, row},
};
use shadcn_iced::{icon::lucide, primitive::Pressable};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{control, error_text, label};
use crate::{
    brand, i18n,
    motion::{self, Spring, SpringParams},
    scrolling,
    style::{self, ButtonStyle, Colors},
};

#[derive(Clone, Debug)]
pub enum Message {
    Toggle,
    Load,
    Select(String),
    OpenThread(String),
    Loaded {
        selection: u64,
        result: Result<Vec<Subagent>, String>,
    },
}

pub(super) struct Pane {
    thread: Option<String>,
    native_id: Option<String>,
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
            native_id: None,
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

    fn matches_conversation(&self, thread: Option<&Thread>) -> bool {
        self.thread.as_deref() == thread.map(|thread| thread.id.as_str())
            && self.native_id.as_deref() == thread.and_then(|thread| thread.native_id.as_deref())
    }

    pub(super) fn sync(
        &mut self,
        thread: Option<&Thread>,
        session: Option<&dyn ice::client::ProjectService>,
    ) -> Task<Message> {
        if !self.matches_conversation(thread) {
            self.thread = thread.map(|thread| thread.id.clone());
            self.native_id = thread.and_then(|thread| thread.native_id.clone());
            self.selection += 1;
            self.open = false;
            self.open_spring.snap_to(0.0);
            self.loading = false;
            self.history = None;
            self.error = None;
            self.had_active_run = false;
        }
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

    fn load(
        &mut self,
        session: Option<&dyn ice::client::ProjectService>,
        force: bool,
    ) -> Task<Message> {
        let (Some(thread), Some(session)) = (
            self.thread.clone(),
            session.map(ice::client::ProjectService::to_owned_service),
        ) else {
            return Task::none();
        };
        if self.native_id.is_none() || (!force && self.history.is_some()) || self.loading {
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

    pub(super) fn update(
        &mut self,
        message: Message,
        session: Option<&dyn ice::client::ProjectService>,
    ) -> Task<Message> {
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
            Message::Loaded { .. } | Message::Select(_) | Message::OpenThread(_) => {}
        }
        Task::none()
    }

    pub(super) fn known<'a>(&self, thread: Option<&'a Thread>) -> Cow<'a, [Subagent]> {
        let Some(thread) = thread else {
            return Cow::Borrowed(&[]);
        };
        let mut agents = match &self.history {
            Some(history) if self.matches_conversation(Some(thread)) => {
                let mut agents = thread.subagents.clone();
                record_subagents(&mut agents, history.clone(), true);
                Cow::Owned(agents)
            }
            _ => Cow::Borrowed(thread.subagents.as_slice()),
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
        workspace: &'a Workspace,
        providers: Option<&'a ProviderCatalogs>,
        thread: Option<&'a Thread>,
        cs: Colors,
    ) -> Option<Element<'a, Message>> {
        let thread = thread?;
        let parent = thread
            .is_subagent()
            .then_some(thread.metadata.parent_thread.as_deref())
            .flatten()
            .and_then(|id| workspace.threads.get(id));

        let mut delegated: Vec<(&DelegatedTask, &Thread)> = workspace
            .delegated_tasks
            .values()
            .filter(|task| task.parent_thread == thread.id)
            .filter_map(|task| {
                Some((
                    task,
                    workspace
                        .threads
                        .get(&task.child_thread)
                        .map(std::sync::Arc::as_ref)?,
                ))
            })
            .collect();
        delegated.sort_by(|(_, a), (_, b)| b.created_at.cmp(&a.created_at).then(b.id.cmp(&a.id)));

        let native = self.known(Some(thread));
        let mut entries: Vec<Entry<'_>> = delegated
            .iter()
            .map(|&(task, child)| Entry::Delegated {
                child,
                status: delegated_status(task, child),
            })
            .collect();
        for agent in native.iter().rev() {
            let duplicated = delegated.iter().any(|(_, child)| {
                child.id == agent.id || child.native_id.as_deref() == Some(agent.id.as_str())
            });
            if !duplicated {
                entries.push(Entry::Native(agent));
            }
        }

        if parent.is_none() && entries.is_empty() {
            return None;
        }
        let (previous, active): (Vec<_>, Vec<_>) = entries.into_iter().partition(|entry| {
            matches!(
                entry.status(),
                SubagentStatus::Completed
                    | SubagentStatus::Interrupted
                    | SubagentStatus::Failed
                    | SubagentStatus::Closed
            )
        });
        let locale = i18n::current();
        let pt = locale.panels();
        let mut body = column![];
        if parent.is_some() || !active.is_empty() {
            let running = active
                .iter()
                .filter(|entry| entry.status() == SubagentStatus::Running)
                .count();
            let heading = if running > 0 {
                locale.lineage_running(running)
            } else {
                pt.lineage.to_owned()
            };
            body = body.push(
                container(
                    style::ui_text(heading)
                        .size(style::text_xs())
                        .color(cs.muted),
                )
                .padding([4, 8]),
            );
        }
        if let Some(parent) = parent {
            body = body.push(
                control(
                    row![
                        lucide::CORNER_LEFT_UP.sized(14).color(cs.muted),
                        label(&parent.title, 28),
                    ]
                    .spacing(8)
                    .align_y(Center),
                )
                .on_press(Message::OpenThread(parent.id.clone())),
            );
        }
        if !active.is_empty() {
            body = body.push(agent_list(&active, providers, cs));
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
                .size(style::text_xs())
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
                            .size(style::text_xs())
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
            section = section.push(agent_list(&previous, providers, cs));
            body = body.push(motion::collapse(progress, self.open, section).fade(true));
        }
        Some(body.padding([4, 6]).into())
    }
}

enum Entry<'a> {
    Delegated {
        child: &'a Thread,
        status: SubagentStatus,
    },
    Native(&'a Subagent),
}

impl Entry<'_> {
    fn status(&self) -> SubagentStatus {
        match self {
            Self::Delegated { status, .. } => *status,
            Self::Native(agent) => agent.status,
        }
    }
}

fn delegated_status(task: &DelegatedTask, child: &Thread) -> SubagentStatus {
    if task.cancelled {
        return SubagentStatus::Interrupted;
    }
    let latest = child.local_runs().last();
    if latest.is_some_and(|run| run.status.is_active())
        || (!child.metadata.queue_held && !child.queued.is_empty())
    {
        return SubagentStatus::Running;
    }
    match latest.map(|run| run.status) {
        Some(RunStatus::Starting | RunStatus::Running) => SubagentStatus::Running,
        Some(RunStatus::Completed) => SubagentStatus::Completed,
        Some(RunStatus::Interrupted) => SubagentStatus::Interrupted,
        Some(RunStatus::Failed) => SubagentStatus::Failed,
        None => SubagentStatus::Pending,
    }
}

fn agent_list<'a>(
    entries: &[Entry<'_>],
    providers: Option<&ProviderCatalogs>,
    cs: Colors,
) -> Element<'a, Message> {
    let list = column(entries.iter().map(|entry| entry_row(entry, providers, cs)));
    scrolling::vertical(list, |scroll| {
        scroll.height((entries.len() as f32 * style::scaled(42.0)).min(style::scaled(162.0)))
    })
}

fn entry_row<'a>(
    entry: &Entry<'_>,
    providers: Option<&ProviderCatalogs>,
    cs: Colors,
) -> Element<'a, Message> {
    match entry {
        Entry::Delegated { child, status } => delegated_row(child, *status, providers, cs),
        Entry::Native(agent) => native_row(agent, cs),
    }
}

fn delegated_row<'a>(
    child: &Thread,
    status: SubagentStatus,
    providers: Option<&ProviderCatalogs>,
    cs: Colors,
) -> Element<'a, Message> {
    let (status_label, tone) = status_style(status, cs);
    let latest = child.local_runs().last();
    let elapsed = latest.and_then(run_elapsed);
    let detail = match elapsed {
        Some(duration) => format!("{status_label} · {duration}"),
        None if !child.model.model.is_empty() => format!("{status_label} · {}", child.model.model),
        None => status_label.to_owned(),
    };
    let driver = brand::driver_for(&child.model.instance_id, providers);
    let icon_color = match status {
        SubagentStatus::Running => cs.accent,
        SubagentStatus::Failed => cs.danger,
        _ => cs.muted,
    };
    let icon: Element<'_, Message> = brand::provider_icon(driver, icon_color, 14);
    Pressable::new(
        row![
            icon,
            column![
                label(&child.title, 31),
                style::ui_text(super::super::sidebar::short(&detail, 36))
                    .size(style::text_xs())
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
    .on_press(Message::OpenThread(child.id.clone()))
    .into()
}

fn native_row<'a>(agent: &Subagent, cs: Colors) -> Element<'a, Message> {
    let locale = i18n::current();
    let suffix = agent.id.rsplit('-').next().unwrap_or(&agent.id);
    let fallback = locale.agent_fallback(&super::super::sidebar::short(suffix, 10));
    let title = agent.title.as_deref().unwrap_or(&fallback);
    let (status, tone) = status_style(agent.status, cs);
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
                    .size(style::text_xs())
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

fn status_style(status: SubagentStatus, cs: Colors) -> (&'static str, iced::Color) {
    let pt = i18n::panels();
    match status {
        SubagentStatus::Unknown => (pt.agent_status_recorded, cs.muted),
        SubagentStatus::Pending => (pt.agent_status_pending, cs.muted),
        SubagentStatus::Running => (pt.agent_status_running, cs.accent),
        SubagentStatus::Completed => (pt.agent_status_completed, cs.success),
        SubagentStatus::Interrupted => (pt.agent_status_interrupted, cs.muted),
        SubagentStatus::Failed => (pt.agent_status_failed, cs.danger),
        SubagentStatus::Closed => (pt.agent_status_closed, cs.muted),
    }
}

fn run_elapsed(run: &Run) -> Option<String> {
    let start_str = run.started_at.as_deref().unwrap_or(&run.requested_at);
    let start = OffsetDateTime::parse(start_str, &Rfc3339).ok()?;
    let end = if let Some(completed) = run.completed_at.as_deref() {
        OffsetDateTime::parse(completed, &Rfc3339).ok()?
    } else if run.status.is_active() {
        OffsetDateTime::now_utc()
    } else {
        return None;
    };
    let seconds = (end - start).whole_seconds().max(1);
    Some(i18n::current().duration_text(seconds))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ice::orchestration::ModelSelection;

    #[test]
    fn history_belongs_to_one_thread_and_native_session() -> std::io::Result<()> {
        let mut workspace = Workspace::default();
        workspace.add_project("p".into(), "workspace".into(), "Project".into(), None)?;
        for id in ["first", "second"] {
            workspace.open_thread(
                id.into(),
                "p".into(),
                id.into(),
                ModelSelection {
                    instance_id: "codex".into(),
                    model: "test".into(),
                },
            )?;
            workspace.thread_mut(id)?.native_id = Some(format!("native-{id}"));
        }
        let mut pane = Pane::default();
        let first = &workspace.threads["first"];
        let _ = pane.sync(Some(first), None);
        let loaded = Message::Loaded {
            selection: pane.selection,
            result: Ok(vec![Subagent {
                id: "worker".into(),
                title: None,
                path: None,
                parent: first.native_id.clone(),
                model: None,
                status: SubagentStatus::Completed,
            }]),
        };
        let _ = pane.update(loaded.clone(), None);
        assert_eq!(pane.known(Some(first)).len(), 1);

        // A view can receive the next workspace snapshot before the pane syncs.
        let second = &workspace.threads["second"];
        assert!(pane.known(Some(second)).is_empty());
        let first = workspace.thread_mut("first")?;
        first.native_id = Some("fresh".into());
        let _ = pane.sync(Some(first), None);
        assert!(pane.known(Some(first)).is_empty());
        let _ = pane.update(loaded.clone(), None);
        assert!(pane.known(Some(first)).is_empty());

        let second = &workspace.threads["second"];
        let _ = pane.sync(Some(second), None);
        let _ = pane.update(loaded, None);
        assert!(pane.known(Some(second)).is_empty());
        Ok(())
    }
}
