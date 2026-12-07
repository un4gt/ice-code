use ice::orchestration::ThreadMutation;
use ice_ui::{
    button::{Size, Variant, button},
    input::input,
};
use iced::{Element, widget::column};
use shadcn_iced::dialog::dialog;
use time::OffsetDateTime;

use super::{Message as SidebarMessage, snooze};
use crate::app::{
    i18n,
    style::{self, ButtonStyle, Colors},
};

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
    let locale = i18n::current();
    let wt = locale.workbench();
    let common = locale.common();
    let submit = SidebarMessage::Dialog(Message::Submit);
    let can_submit = active.mutation(now).is_some();
    let (overlay, confirm, destructive) = match &active.kind {
        Open::Rename { .. } => {
            let mut name = input(wt.dialog_thread_title_placeholder, &active.input)
                .on_input(|value| SidebarMessage::Dialog(Message::Edit(value)));
            if can_submit {
                name = name.on_submit(submit.clone());
            }
            (
                overlay.title(wt.menu_rename_thread).content(name),
                wt.dialog_rename_action,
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
                    .title(wt.dialog_snooze_title)
                    .description(wt.dialog_snooze_desc)
                    .content(
                        column![
                            date,
                            error.then(|| {
                                style::ui_text(wt.dialog_snooze_invalid)
                                    .size(style::scaled(12.0))
                                    .color(cs.danger)
                            }),
                        ]
                        .spacing(6),
                    ),
                wt.menu_snooze,
                false,
            )
        }
        Open::Confirm { title, kind, .. } => match kind {
            Confirmation::Unpin => (
                overlay
                    .title(wt.menu_unpin_thread)
                    .description(locale.confirm_unpin_desc(title)),
                wt.dialog_unpin_action,
                false,
            ),
            Confirmation::Archive => (
                overlay
                    .title(wt.menu_archive_thread)
                    .description(locale.confirm_archive_desc(title)),
                wt.dialog_archive_action,
                false,
            ),
            Confirmation::Delete => (
                overlay
                    .title(wt.dialog_delete_title)
                    .description(locale.confirm_delete_desc(title)),
                common.delete,
                true,
            ),
        },
    };
    overlay
        .footer_buttons(|fill| {
            let cancel = style::control(common.cancel, ButtonStyle::Plain)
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
