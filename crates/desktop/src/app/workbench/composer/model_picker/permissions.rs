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
use crate::app::{
    i18n::Locale,
    style::{self, ButtonStyle, Colors},
};

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Toggle(Placement),
    Close(Placement),
    Select(PermissionMode),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::app) enum Placement {
    ModelPicker,
    Composer,
}

#[derive(Default)]
pub(super) struct Permissions {
    open: Option<Placement>,
}

fn option(mode: PermissionMode, locale: Locale) -> (&'static str, &'static str, Icon) {
    let (label, description) = locale.permission_copy(mode);
    let icon = match mode {
        PermissionMode::Supervised => lucide::LOCK,
        PermissionMode::AutoAcceptEdits => lucide::PEN_LINE,
        PermissionMode::Auto => lucide::SHIELD_CHECK,
        PermissionMode::FullAccess => lucide::SHIELD_OFF,
    };
    (label, description, icon)
}

impl Permissions {
    pub(super) fn close(&mut self) {
        self.open = None;
    }

    pub(super) fn update(&mut self, message: Message) -> Option<PermissionMode> {
        match message {
            Message::Toggle(placement) => {
                self.open = (self.open != Some(placement)).then_some(placement);
            }
            Message::Close(placement) if self.open == Some(placement) => self.close(),
            Message::Close(_) => {}
            Message::Select(mode) if self.open.is_some() => return Some(mode),
            Message::Select(_) => {}
        }
        None
    }

    pub(super) fn view(
        &self,
        placement: Placement,
        mode: PermissionMode,
        options: &[PermissionMode],
        locale: Locale,
        cs: Colors,
    ) -> Element<'static, Message> {
        let ct = locale.composer();
        let (label, description, icon) = option(mode, locale);
        let open = self.open == Some(placement);
        let chevron = if open {
            lucide::CHEVRON_DOWN
        } else {
            lucide::CHEVRON_UP
        };
        let composer = placement == Placement::Composer;
        let trigger_label = if composer && mode == PermissionMode::AutoAcceptEdits {
            ct.workspace_access
        } else {
            label
        };
        let trigger = style::control_with(
            row![
                icon.sized(13),
                text(trigger_label).size(12),
                chevron.sized(12)
            ]
            .align_y(Center)
            .spacing(5),
            if composer {
                ButtonStyle::Quiet
            } else {
                ButtonStyle::Selected
            },
        )
        .size(if composer { Size::Xs } else { Size::Sm })
        .expanded(open)
        .padding_x(8.0)
        .on_press(Message::Toggle(placement));

        let segments = options
            .iter()
            .copied()
            .fold(row![].spacing(2), |segments, candidate| {
                let (label, _, icon) = option(candidate, locale);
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
                text(ct.permissions_title).size(12).color(cs.muted),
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
            .open(open)
            .on_dismiss(Message::Close(placement))
            .side(Side::Top)
            .align(Align::End)
            .offset(6.0)
            .into()
    }
}
