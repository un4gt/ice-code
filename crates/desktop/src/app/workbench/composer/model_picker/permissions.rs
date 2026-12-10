use ice::orchestration::PermissionMode;
use ice_ui::tooltip::tooltip;
use iced::{
    Center, Element, Fill,
    widget::{column, container, row, text},
};
use shadcn_iced::{
    Icon,
    button::Size,
    icon::lucide,
    primitive::{Align, Anchored, Side},
};

use super::view::popover_style;
use crate::app::{
    i18n,
    style::{self, ButtonStyle, Colors, Radius, TypeScale},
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

fn option(mode: PermissionMode) -> (&'static str, &'static str, Icon) {
    let (label, description) = i18n::current().permission_copy(mode);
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
        cs: Colors,
    ) -> Element<'static, Message> {
        let locale = i18n::current();
        let ct = locale.composer();
        let (label, description, icon) = option(mode);
        let open = self.open == Some(placement);
        let composer = placement == Placement::Composer;
        let chevron = if open {
            lucide::CHEVRON_UP
        } else {
            lucide::CHEVRON_DOWN
        };
        let trigger_label = if composer && mode == PermissionMode::AutoAcceptEdits {
            ct.workspace_access
        } else {
            label
        };
        let trigger = style::control_with(
            row![
                icon.sized(13),
                text(trigger_label)
                    .size(TypeScale::CAPTION)
                    .font(style::font_ui(locale)),
                chevron.sized(11).color(cs.faint)
            ]
            .align_y(Center)
            .spacing(5),
            if composer {
                ButtonStyle::Quiet
            } else {
                ButtonStyle::Selected
            },
        )
        .size(Size::Sm)
        .expanded(open)
        .padding_x(9.0)
        .on_press(Message::Toggle(placement));
        let trigger: Element<'static, Message> = if composer {
            style::bordered_surface(trigger, cs.surface_subtle, cs.border_subtle, Radius::MD).into()
        } else {
            trigger.into()
        };

        let segments = options
            .iter()
            .copied()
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
                text(ct.permissions_title)
                    .size(TypeScale::CAPTION)
                    .font(style::font_heading(locale))
                    .color(cs.muted),
                style::bordered_surface(
                    segments.width(Fill),
                    cs.surface_subtle,
                    cs.border_subtle,
                    Radius::MD,
                )
                .padding(2),
                column![
                    text(label)
                        .size(TypeScale::UI)
                        .font(style::font_heading(locale)),
                    text(description)
                        .size(TypeScale::CAPTION)
                        .font(style::font_ui(locale))
                        .color(cs.muted),
                ]
                .spacing(3),
            ]
            .spacing(8),
        )
        .width(304)
        .padding([12, 14])
        .style(popover_style);

        Anchored::new(trigger, content)
            .open(open)
            .on_dismiss(Message::Close(placement))
            .side(Side::Top)
            .align(if composer { Align::Start } else { Align::End })
            .offset(6.0)
            .animate(false)
            .into()
    }
}
