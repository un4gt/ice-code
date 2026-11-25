use iced::{
    Center, Element, Fill,
    widget::{column, container, row, text},
};
use shadcn_iced::{
    Icon,
    button::Size,
    icon::lucide,
    primitive::{Align, Anchored, Side},
    tooltip::tooltip,
};
use t3coder_core::orchestration::PermissionMode;

use super::view::popover_style;
use crate::app::style::{self, ButtonStyle, Colors};

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Toggle,
    Close,
    Select(PermissionMode),
}

#[derive(Default)]
pub(super) struct Permissions {
    open: bool,
}

const OPTIONS: [PermissionMode; 4] = [
    PermissionMode::Supervised,
    PermissionMode::AutoAcceptEdits,
    PermissionMode::Auto,
    PermissionMode::FullAccess,
];

fn option(mode: PermissionMode) -> (&'static str, &'static str, Icon) {
    match mode {
        PermissionMode::Supervised => (
            "Supervised",
            "Ask before commands and file changes.",
            lucide::LOCK,
        ),
        PermissionMode::AutoAcceptEdits => (
            "Auto-accept edits",
            "Auto-approve workspace edits, ask before other actions.",
            lucide::PEN_LINE,
        ),
        PermissionMode::Auto => (
            "Auto",
            "Supported providers approve routine actions; others still ask.",
            lucide::SHIELD_CHECK,
        ),
        PermissionMode::FullAccess => (
            "Full access",
            "Allow commands and edits without prompts.",
            lucide::SHIELD_OFF,
        ),
    }
}

impl Permissions {
    pub(super) fn close(&mut self) {
        self.open = false;
    }

    pub(super) fn update(&mut self, message: Message) -> Option<PermissionMode> {
        match message {
            Message::Toggle => self.open = !self.open,
            Message::Close => self.close(),
            Message::Select(mode) if self.open => return Some(mode),
            Message::Select(_) => {}
        }
        None
    }

    pub(super) fn view(&self, mode: PermissionMode, cs: Colors) -> Element<'_, Message> {
        let (label, description, icon) = option(mode);
        let chevron = if self.open {
            lucide::CHEVRON_DOWN
        } else {
            lucide::CHEVRON_UP
        };
        let trigger = style::control_with(
            row![icon.sized(13), text(label).size(12), chevron.sized(12)]
                .align_y(Center)
                .spacing(5),
            ButtonStyle::Selected,
        )
        .size(Size::Sm)
        .padding_x(8.0)
        .on_press(Message::Toggle);

        let segments = OPTIONS
            .into_iter()
            .fold(row![].spacing(2), |segments, candidate| {
                let (label, _, icon) = option(candidate);
                let variant = if mode == candidate {
                    ButtonStyle::Selected
                } else {
                    ButtonStyle::Quiet
                };
                let button = style::control_with(icon.sized(15), variant)
                    .size(Size::Sm)
                    .width(Fill)
                    .padding_x(0.0)
                    .on_press(Message::Select(candidate));
                segments.push(tooltip(button, label))
            });
        let content = container(
            column![
                text("Permissions").size(12).color(cs.muted),
                style::surface(segments.width(Fill), cs.sidebar, 7.0).padding(2),
                column![
                    text(label).size(14).font(shadcn_iced::font::medium()),
                    text(description).size(12).color(cs.muted),
                ]
                .spacing(3),
            ]
            .spacing(8),
        )
        .width(304)
        .padding([11, 12])
        .style(popover_style);

        Anchored::new(trigger, content)
            .open(self.open)
            .on_dismiss(Message::Close)
            .side(Side::Top)
            .align(Align::End)
            .offset(6.0)
            .into()
    }
}
