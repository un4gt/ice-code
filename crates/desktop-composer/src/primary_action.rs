use ice::orchestration::Thread;
use ice_ui::Element;
use ice_ui::tooltip::tooltip;
use iced::{
    Color, border,
    widget::{Space, button, container, row},
};
use shadcn_iced::{icon::lucide, primitive::Pressable, spinner::spinner, tokens};

use super::{Composer, Message, model_picker};
use crate::{i18n, style::Colors};
use ice_desktop_client::preferences::{FollowUpBehavior, Preferences};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PrimaryAction {
    Send,
    Steer,
    Queue,
    Resume,
    Sending,
    Stop,
}

impl PrimaryAction {
    pub fn button<M: Clone + 'static>(
        self,
        label: String,
        message: Option<M>,
    ) -> Element<'static, M> {
        self.build_button(label, message, None)
    }

    pub(super) fn button_with_colors<M: Clone + 'static>(
        self,
        label: String,
        message: Option<M>,
        cs: Colors,
    ) -> Element<'static, M> {
        self.build_button(label, message, Some(cs))
    }

    fn build_button<M: Clone + 'static>(
        self,
        label: String,
        message: Option<M>,
        colors: Option<Colors>,
    ) -> Element<'static, M> {
        let glyph: Element<'_, M> = match self {
            Self::Send => lucide::ARROW_UP.sized(16).into(),
            Self::Steer => lucide::CORNER_UP_RIGHT.sized(16).into(),
            Self::Queue => lucide::LIST_PLUS.sized(16).into(),
            Self::Resume => lucide::PLAY.sized(16).into(),
            Self::Sending => spinner().size(16.0).into(),
            Self::Stop => container(Space::new().width(8).height(8))
                .style(move |_| container::Style {
                    background: Some(
                        colors
                            .map_or(Color::WHITE, |cs| cs.danger_foreground)
                            .into(),
                    ),
                    border: border::rounded(1.5),
                    ..Default::default()
                })
                .into(),
        };
        let control = ice_ui::blur_pointer_focus(
            Pressable::new(container(glyph).center(32))
                .padding(0)
                .focusable(true)
                .disabled(message.is_none())
                .on_press_maybe(message)
                .style(move |theme, status| {
                    let palette = tokens(theme).palette;
                    let disabled = status == button::Status::Disabled;
                    let (background, text_color) = if self == Self::Stop {
                        let opacity = match status {
                            button::Status::Disabled => 0.64,
                            button::Status::Active => 0.90,
                            _ => 1.0,
                        };
                        let bg = colors.map_or(palette.destructive, |cs| cs.danger);
                        let fg = colors.map_or(Color::WHITE, |cs| cs.danger_foreground);
                        (bg.scale_alpha(opacity), fg)
                    } else if disabled {
                        (
                            palette.foreground.scale_alpha(0.07),
                            palette.muted_foreground.scale_alpha(0.75),
                        )
                    } else if let Some(cs) = colors {
                        let bg = if matches!(
                            status,
                            button::Status::Hovered | button::Status::Pressed
                        ) {
                            cs.message_action_hover
                        } else {
                            cs.message_action
                        };
                        (bg, cs.message_action_foreground)
                    } else {
                        let opacity = if status == button::Status::Hovered {
                            0.90
                        } else {
                            1.0
                        };
                        (
                            palette.primary.scale_alpha(opacity),
                            palette.primary_foreground,
                        )
                    };
                    button::Style {
                        background: Some(background.into()),
                        text_color,
                        border: border::rounded(16),
                        ..Default::default()
                    }
                }),
        );
        tooltip(control, label).into()
    }
}

impl Composer {
    pub(super) fn primary_button(
        &self,
        thread: Option<&Thread>,
        picker: Option<model_picker::Context<'_>>,
        preferences: Preferences,
        cs: Colors,
    ) -> Element<'static, Message> {
        let locale = i18n::current();
        let ct = locale.composer();
        let active = super::active_run(thread);
        let draft = self.current();
        let prompt = draft.text.text();
        let has_content =
            !draft.files.is_empty() || !prompt.trim().is_empty() || !draft.references.is_empty();
        let stopping = active.is_some_and(|run| draft.is_stopping(run));
        let stop_button = || {
            let label = if stopping {
                ct.stopping
            } else {
                ct.stop_generation
            };
            container(
                PrimaryAction::Stop.button_with_colors(
                    label.into(),
                    active
                        .filter(|_| !stopping)
                        .map(|run| Message::Stop(run.id)),
                    cs,
                ),
            )
            .id(self.widget_id("composer-stop"))
        };
        if active.is_some() && !has_content {
            return stop_button().into();
        }
        if !has_content
            && let Some(thread) = thread.filter(|thread| ice_delivery::can_resume(thread))
            && let Some(first) = thread.queued.first()
        {
            let ready = !draft.choosing
                && draft.queue_edit.is_none()
                && (!first.run.is_compact_command() || thread.queued.len() == 1)
                && !draft.sending
                && draft.pending.is_none()
                && draft.queue_request.is_none()
                && draft.compact_request.is_none()
                && !self.sending_queued;
            return container(PrimaryAction::Resume.button_with_colors(
                locale.resume_queue(first.hold).into(),
                ready.then_some(Message::ResumeQueue(first.run.id)),
                cs,
            ))
            .id(self.widget_id("composer-resume"))
            .into();
        }
        // Click and Enter share send-time validation and feedback.
        let enabled = has_content
            && !draft.choosing
            && !draft.sending
            && draft.pending.is_none()
            && draft.compact_request.is_none();
        let shortcut = preferences.send_shortcut;
        let (kind, label) = if draft.pending.is_some() {
            (PrimaryAction::Send, ct.starting.into())
        } else if draft.sending || draft.compact_request.is_some() {
            (PrimaryAction::Sending, ct.submitting_message.into())
        } else if let Some(run) = active {
            let model = picker.and_then(|p| draft.selection.request(p));
            let can_steer = draft.can_steer(
                run,
                model.as_ref().map(|(model, options)| (model, options)),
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
        } else if thread.is_some_and(ice_delivery::can_resume) {
            (PrimaryAction::Send, locale.send_and_resume().into())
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
        let submit = container(kind.button_with_colors(label, enabled.then_some(send), cs))
            .id(self.widget_id("composer-send"));
        if stopping {
            row![submit, stop_button()].spacing(4).into()
        } else {
            submit.into()
        }
    }
}
