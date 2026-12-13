use ice::orchestration::{Run, RunStatus, Thread, Workspace};
use ice_ui::{
    button::{self, Variant},
    context_menu,
    menu::{item, menu},
};
use iced::{
    Center, Element, Fill,
    widget::{column, container, row},
};
use shadcn_iced::{icon::lucide, primitive::Pressable};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{control, label};
use crate::app::{
    i18n, scrolling,
    style::{self, Colors},
};

const INITIAL_LIMIT: usize = 6;
const PAGE_STEP: usize = 12;

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    OpenInPanel(String),
    OpenInMain(String),
    RequestDelete {
        id: String,
        title: String,
        used: bool,
    },
    ConfirmDelete(String),
    CancelDelete,
    ShowMore,
}

pub(super) struct Pane {
    thread: Option<String>,
    visible_limit: usize,
    confirm_delete: Option<(String, String)>,
}

impl Default for Pane {
    fn default() -> Self {
        Self {
            thread: None,
            visible_limit: INITIAL_LIMIT,
            confirm_delete: None,
        }
    }
}

impl Pane {
    pub(super) fn sync(&mut self, thread: Option<&Thread>) {
        let next = thread.map(|thread| thread.id.as_str());
        if self.thread.as_deref() != next {
            self.thread = next.map(ToOwned::to_owned);
            self.visible_limit = INITIAL_LIMIT;
            self.confirm_delete = None;
        }
    }

    pub(super) fn update(&mut self, message: Message, confirm_delete: bool) -> Option<String> {
        match message {
            Message::ShowMore => {
                self.visible_limit = self.visible_limit.saturating_add(PAGE_STEP);
            }
            Message::RequestDelete { id, title, used } => {
                if confirm_delete && used {
                    self.confirm_delete = Some((id, title));
                } else {
                    self.confirm_delete = None;
                    return Some(id);
                }
            }
            Message::ConfirmDelete(id) => {
                self.confirm_delete = None;
                return Some(id);
            }
            Message::CancelDelete => {
                self.confirm_delete = None;
            }
            Message::OpenInPanel(_) | Message::OpenInMain(_) => {}
        }
        None
    }

    pub(super) fn view<'a>(
        &'a self,
        workspace: &'a Workspace,
        thread: Option<&'a Thread>,
        cs: Colors,
    ) -> Option<Element<'a, Message>> {
        let thread = thread?;
        let locale = i18n::current();
        let pt = locale.panels();
        if let Some(side) = thread.side_chat.as_ref() {
            let parent = workspace.threads.get(&side.parent_id)?;
            let section = column![
                container(
                    style::ui_text(pt.side_chat_parent_thread)
                        .size(style::text_xs())
                        .color(cs.muted),
                )
                .padding([4, 8]),
                control(
                    row![
                        lucide::CORNER_LEFT_UP.sized(14).color(cs.muted),
                        label(&parent.title, 28),
                    ]
                    .spacing(8)
                    .align_y(Center),
                )
                .on_press(Message::OpenInMain(parent.id.clone())),
            ]
            .padding([4, 6]);
            return Some(section.into());
        }

        let side_chats = workspace.side_chats(&thread.id);
        if side_chats.is_empty() {
            return None;
        }
        let running = side_chats
            .iter()
            .filter(|child| child.runs.last().is_some_and(|run| run.status.is_active()))
            .count();
        let heading = if running > 0 {
            locale.side_chats_running(running)
        } else {
            pt.side_chats_section.to_owned()
        };
        let shown_count = side_chats.len().min(self.visible_limit);
        let remaining = side_chats.len().saturating_sub(shown_count);
        let rows = column(
            side_chats
                .iter()
                .take(shown_count)
                .map(|child| side_chat_row(child, cs)),
        );
        let list = scrolling::vertical(rows, |scroll| {
            scroll.height((shown_count as f32 * style::scaled(42.0)).min(style::scaled(210.0)))
        });
        let mut body = column![
            container(
                style::ui_text(heading)
                    .size(style::text_xs())
                    .color(cs.muted),
            )
            .padding([4, 8]),
            list,
        ]
        .padding([4, 6]);
        if remaining > 0 {
            body = body.push(
                control(
                    style::ui_text(locale.side_chats_show_more(remaining))
                        .size(style::text_xs())
                        .color(cs.muted),
                )
                .on_press(Message::ShowMore),
            );
        }
        Some(body.into())
    }

    pub(super) fn dismiss(&mut self) -> bool {
        self.confirm_delete.take().is_some()
    }

    pub(super) fn confirming_delete(&self) -> Option<(&str, &str)> {
        self.confirm_delete
            .as_ref()
            .map(|(id, title)| (id.as_str(), title.as_str()))
    }
}

fn side_chat_row<'a>(child: &Thread, cs: Colors) -> Element<'a, Message> {
    let locale = i18n::current();
    let pt = locale.panels();
    let common = locale.common();
    let latest = child.runs.last();
    let (status_label, tone, icon_color) = status_presentation(latest, cs);
    let elapsed = latest.and_then(run_elapsed);
    let detail = match elapsed {
        Some(duration) => format!("{status_label} · {duration}"),
        None if !child.model.model.is_empty() => format!("{status_label} · {}", child.model.model),
        None => status_label.to_owned(),
    };
    let title = if child.title.trim().is_empty() {
        pt.surface_side_chat
    } else {
        child.title.as_str()
    };
    let row_button = Pressable::new(
        row![
            lucide::MESSAGES_SQUARE.sized(14).color(icon_color),
            column![
                label(title, 31),
                style::ui_text(super::super::sidebar::short(&detail, 36))
                    .size(style::text_xs())
                    .color(tone),
            ]
            .width(Fill)
            .spacing(2),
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
    .on_press(Message::OpenInPanel(child.id.clone()));

    let row_menu = menu()
        .min_width(style::scaled(176.0))
        .item(
            item(pt.side_chat_open_in_panel)
                .icon(lucide::PANEL_RIGHT)
                .on_select(Message::OpenInPanel(child.id.clone())),
        )
        .item(
            item(pt.side_chat_open_in_main)
                .icon(lucide::ARROW_UP_LEFT)
                .on_select(Message::OpenInMain(child.id.clone())),
        )
        .separator()
        .item(
            item(common.delete)
                .icon(lucide::TRASH_2)
                .destructive()
                .on_select(Message::RequestDelete {
                    id: child.id.clone(),
                    title: title.to_owned(),
                    used: child.has_side_chat_usage(),
                }),
        );
    context_menu(row_button, row_menu).into()
}

fn status_presentation(
    latest: Option<&Run>,
    cs: Colors,
) -> (&'static str, iced::Color, iced::Color) {
    let pt = i18n::panels();
    let Some(run) = latest else {
        return (pt.agent_status_pending, cs.muted, cs.muted);
    };
    if run.status.is_active() {
        if !run.approvals.is_empty() || run.questions.iter().any(|q| !q.message_response) {
            return (pt.side_chat_waiting, cs.warning, cs.warning);
        }
        return (pt.agent_status_running, cs.accent, cs.accent);
    }
    match run.status {
        RunStatus::Completed => (pt.agent_status_completed, cs.success, cs.muted),
        RunStatus::Interrupted => (pt.agent_status_interrupted, cs.muted, cs.muted),
        RunStatus::Failed => (pt.agent_status_failed, cs.danger, cs.danger),
        RunStatus::Starting | RunStatus::Running => (pt.agent_status_running, cs.accent, cs.accent),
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
