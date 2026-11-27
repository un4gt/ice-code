use iced::{
    Element,
    widget::{column, text},
};
use shadcn_iced::{
    button::{Size, Variant, button},
    dialog::dialog,
    input::input,
};
use t3coder_core::orchestration::ThreadMutation;
use time::OffsetDateTime;

use super::{Message as SidebarMessage, snooze};
use crate::app::style::{self, ButtonStyle, Colors};

#[derive(Clone, Debug)]
pub(in crate::app) enum Open {
    Rename {
        thread_id: String,
        title: String,
    },
    Snooze {
        thread_id: String,
    },
    Confirm {
        thread_id: String,
        title: String,
        kind: Confirmation,
    },
}

#[derive(Clone, Copy, Debug)]
pub(in crate::app) enum Confirmation {
    Unpin,
    Archive,
    Delete,
}

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Edit(String),
    Submit,
    Close,
}

pub(super) struct Dialog {
    kind: Open,
    input: String,
}

impl Dialog {
    pub(super) fn new(kind: Open) -> Self {
        let input = match &kind {
            Open::Rename { title, .. } => title.clone(),
            _ => String::new(),
        };
        Self { kind, input }
    }

    pub(super) fn edit(&mut self, input: String) {
        self.input = input;
    }

    pub(super) fn mutation(&self, now: OffsetDateTime) -> Option<(&str, ThreadMutation)> {
        match &self.kind {
            Open::Rename { thread_id, .. } => {
                let title = self.input.trim();
                (!title.is_empty())
                    .then(|| (thread_id.as_str(), ThreadMutation::Rename(title.to_owned())))
            }
            Open::Snooze { thread_id } => Some((
                thread_id,
                ThreadMutation::Snooze(snooze::custom(&self.input, now)?),
            )),
            Open::Confirm {
                thread_id, kind, ..
            } => Some((
                thread_id,
                match kind {
                    Confirmation::Unpin => ThreadMutation::Pin(false),
                    Confirmation::Archive => ThreadMutation::Archive(true),
                    Confirmation::Delete => ThreadMutation::Delete,
                },
            )),
        }
    }
}

pub(super) fn view<'a>(
    base: Element<'a, SidebarMessage>,
    active: Option<&Dialog>,
    now: OffsetDateTime,
    cs: Colors,
) -> Element<'a, SidebarMessage> {
    let close = SidebarMessage::Dialog(Message::Close);
    let overlay = dialog(base, active.is_some()).on_close(close.clone());
    let Some(active) = active else {
        return overlay.into();
    };
    let submit = SidebarMessage::Dialog(Message::Submit);
    let can_submit = active.mutation(now).is_some();
    let (overlay, confirm, destructive) = match &active.kind {
        Open::Rename { .. } => {
            let mut name = input("Thread title", &active.input)
                .on_input(|value| SidebarMessage::Dialog(Message::Edit(value)));
            if can_submit {
                name = name.on_submit(submit.clone());
            }
            (
                overlay.title("Rename thread").content(name),
                "Rename",
                false,
            )
        }
        Open::Snooze { .. } => {
            let mut date = input(snooze::PLACEHOLDER, &active.input)
                .on_input(|value| SidebarMessage::Dialog(Message::Edit(value)));
            if can_submit {
                date = date.on_submit(submit.clone());
            }
            let error = !can_submit && !active.input.trim().is_empty();
            (
                overlay
                    .title("Snooze thread")
                    .description("Enter a future date and time in your local time zone.")
                    .content(
                        column![
                            date,
                            error.then(|| text("Enter a valid future time as YYYY-MM-DD HH:MM.")
                                .size(12)
                                .color(cs.danger)),
                        ]
                        .spacing(6),
                    ),
                "Snooze",
                false,
            )
        }
        Open::Confirm { title, kind, .. } => match kind {
            Confirmation::Unpin => (
                overlay.title("Unpin thread").description(format!("Unpin “{title}”?")),
                "Unpin",
                false,
            ),
            Confirmation::Archive => (
                overlay.title("Archive thread").description(format!("Archive “{title}”?")),
                "Archive",
                false,
            ),
            Confirmation::Delete => (
                overlay.title("Delete thread").description(format!(
                    "Deleting “{title}” stops any running turn and removes its conversation history."
                )),
                "Delete",
                true,
            ),
        },
    };
    overlay
        .footer_buttons(|fill| {
            let cancel = style::control("Cancel", ButtonStyle::Plain)
                .size(Size::Sm)
                .on_press(close.clone());
            let confirm = button(confirm)
                .variant(if destructive {
                    Variant::Destructive
                } else {
                    Variant::Default
                })
                .size(Size::Sm)
                .disabled(!can_submit)
                .on_press_maybe(can_submit.then(|| submit.clone()));
            if fill {
                vec![
                    cancel.width(iced::Fill).into(),
                    confirm.width(iced::Fill).into(),
                ]
            } else {
                vec![cancel.into(), confirm.into()]
            }
        })
        .into()
}
