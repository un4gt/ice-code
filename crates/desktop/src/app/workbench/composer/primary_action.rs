use ice::orchestration::Run;
use ice_ui::tooltip::tooltip;
use iced::{
    Color, Element, border,
    widget::{Space, button, container, row},
};
use shadcn_iced::{icon::lucide, primitive::Pressable, spinner::spinner, tokens};

use super::{Composer, Message, model_picker};
use crate::app::{
    i18n,
    settings::{FollowUpBehavior, Preferences},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::app::workbench) enum PrimaryAction {
    Send,
    Steer,
    Queue,
    Sending,
    Stop,
}

impl PrimaryAction {
    pub(in crate::app::workbench) fn button<M: Clone + 'static>(
        self,
        label: String,
        message: Option<M>,
    ) -> Element<'static, M> {
        let glyph: Element<'_, M> = match self {
            Self::Send => lucide::ARROW_UP.sized(16).into(),
            Self::Steer => lucide::CORNER_UP_RIGHT.sized(16).into(),
            Self::Queue => lucide::LIST_PLUS.sized(16).into(),
            Self::Sending => spinner().size(16.0).into(),
            Self::Stop => container(Space::new().width(8).height(8))
                .style(|_| container::Style {
                    background: Some(Color::WHITE.into()),
                    border: border::rounded(1.5),
                    ..Default::default()
                })
                .into(),
        };
        let control = Pressable::new(container(glyph).center(32))
            .padding(0)
            .focusable(true)
            .disabled(message.is_none())
            .on_press_maybe(message)
            .style(move |theme, status| {
                let palette = tokens(theme).palette;
                let disabled = status == button::Status::Disabled;
                let (background, text_color, stroke) = if self == Self::Stop {
                    let opacity = match status {
                        button::Status::Disabled => 0.64,
                        button::Status::Hovered => 1.0,
                        button::Status::Pressed => 0.86,
                        button::Status::Active => 0.96,
                    };
                    (palette.destructive.scale_alpha(opacity), Color::WHITE, None)
                } else if disabled {
                    (
                        palette.muted,
                        palette.muted_foreground,
                        Some(palette.border),
                    )
                } else {
                    let opacity = match status {
                        button::Status::Hovered => 0.90,
                        button::Status::Pressed => 0.82,
                        _ => 1.0,
                    };
                    (
                        palette.primary.scale_alpha(opacity),
                        palette.primary_foreground,
                        None,
                    )
                };
                button::Style {
                    background: Some(background.into()),
                    text_color,
                    border: match stroke {
                        Some(color) => border::rounded(16).width(1.0).color(color),
                        None => border::rounded(16),
                    },
                    ..Default::default()
                }
            });
        tooltip(control, label).into()
    }
}

impl Composer {
    pub(super) fn primary_button(
        &self,
        active: Option<&Run>,
        picker: Option<model_picker::Context<'_>>,
        permissions_ok: bool,
        preferences: Preferences,
    ) -> Element<'static, Message> {
        let locale = i18n::current();
        let ct = locale.composer();
        let draft = self.current();
        let prompt = draft.text.text();
        let has_content = !draft.files.is_empty() || !prompt.trim().is_empty();
        let stopping =
            active.is_some_and(|run| draft.stopping == Some(run.id) || run.stop_requested);
        let stop_button = || {
            let label = if stopping {
                ct.stopping
            } else {
                ct.stop_generation
            };
            container(
                PrimaryAction::Stop.button(label.into(), (!stopping).then_some(Message::Stop)),
            )
            .id("composer-stop")
        };
        if active.is_some() && !has_content {
            return stop_button().into();
        }
        let enabled = has_content
            && picker.is_some()
            && permissions_ok
            && !draft.choosing
            && !draft.sending
            && draft.pending.is_none();
        let shortcut = preferences.send_shortcut;
        let (kind, label) = if draft.pending.is_some() {
            (PrimaryAction::Send, ct.starting.into())
        } else if draft.sending {
            (PrimaryAction::Sending, ct.submitting_message.into())
        } else if let Some(run) = active {
            let model = picker.and_then(|p| draft.selection.request(p));
            let can_steer = draft.can_steer(
                run,
                model.as_ref().map(|(m, _)| m),
                picker.map(|p| p.catalogs),
                &prompt,
            );
            let behavior = preferences.follow_up_behavior;
            let key = shortcut.alternate_key(&prompt);
            let label = match (can_steer, behavior) {
                (false, _) => ct.queue_message.into(),
                (true, FollowUpBehavior::Steer) => locale.steer_or_queue_hint(key),
                (true, FollowUpBehavior::Queue) => locale.queue_or_steer_hint(key),
            };
            let kind = match behavior.resolve(can_steer, self.command_modifier) {
                FollowUpBehavior::Steer => PrimaryAction::Steer,
                FollowUpBehavior::Queue => PrimaryAction::Queue,
            };
            (kind, label)
        } else {
            (
                PrimaryAction::Send,
                locale.send_with_shortcut(shortcut.key(&prompt)),
            )
        };
        let send = if active.is_some() && self.command_modifier {
            Message::SendAlternate
        } else {
            Message::Send
        };
        let submit = container(kind.button(label, enabled.then_some(send))).id("composer-send");
        if stopping {
            row![submit, stop_button()].spacing(4).into()
        } else {
            submit.into()
        }
    }
}
