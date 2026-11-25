use iced::{
    Border, Center, Color, Element, Fill, Pixels, Theme, border,
    keyboard::{Key, key::Named},
    widget::{Space, column, container, row, text, text_editor},
};
use shadcn_iced::{
    button::{self, Size as ButtonSize, Variant},
    icon::lucide,
    primitive::{composition, focus},
    textarea, tokens,
    tooltip::tooltip,
};
use t3coder_core::orchestration::{ModelSelection, Thread};
use t3coder_server::local::ProviderCatalog;

use super::{Composer, Draft, Message, is_running, model_picker};
use crate::app::{
    style::{self, ButtonStyle, Colors},
    windows::Shortcut,
};

impl Composer {
    pub(in crate::app::workbench) fn view<'a>(
        &'a self,
        catalog: Option<&'a ProviderCatalog>,
        thread: Option<&'a Thread>,
        favorites: &'a [ModelSelection],
        send_with_enter: bool,
        width: f32,
        cs: Colors,
    ) -> Element<'a, Message> {
        let draft = self.current();
        let picker_context = model_picker::Context::available(catalog, thread, favorites);
        let enabled =
            picker_context.is_some() && !draft.sending && !draft.text.text().trim().is_empty();
        let controls = row![
            style::icon_button(
                lucide::PAPERCLIP,
                "File attachments unavailable",
                ButtonStyle::Quiet,
                None,
            ),
            Space::new().width(Fill),
            self.model_picker
                .view(&draft.selection, picker_context, width, cs)
                .map(Message::ModelPicker),
            style::icon_button(
                lucide::MIC,
                "Voice input unavailable",
                ButtonStyle::Quiet,
                None
            ),
            primary_action(draft, is_running(thread), enabled, send_with_enter),
        ]
        .align_y(Center)
        .spacing(5);

        let mut body = column![
            self.approvals
                .view(thread, cs)
                .map(|view| view.map(Message::Approval)),
            editor(draft, send_with_enter),
        ]
        .spacing(5);
        let error = draft
            .error
            .as_deref()
            .or_else(|| catalog.and_then(|catalog| catalog.error.as_deref()));
        if let Some(error) = error {
            body = body.push(container(text(error).size(12).color(cs.danger)).padding([0, 8]));
        }

        focus::FocusWithin::new(body.push(controls), shell_style)
            .padding([8, 9])
            .width(Fill)
            .into()
    }
}

fn shell_style(theme: &Theme, status: focus::Status) -> focus::Style {
    let palette = tokens(theme).palette;
    focus::Style {
        background: Some(palette.card.into()),
        border: Border {
            color: if status.focused {
                shadcn_iced::theme::alpha(palette.ring, 0.42)
            } else {
                palette.border
            },
            width: 1.0,
            radius: border::radius(18.0),
        },
        ..focus::Style::default()
    }
}

fn editor(draft: &Draft, send_with_enter: bool) -> Element<'_, Message> {
    composition(
        text_editor(&draft.text)
            .placeholder("Ask Codex about this workspace…")
            .min_height(55.0)
            .max_height(194.0)
            .size(15)
            .line_height(Pixels(21.0))
            .padding([8, 8])
            .on_action(Message::Edit)
            .style(|theme, status| text_editor::Style {
                background: Color::TRANSPARENT.into(),
                border: Border::default(),
                ..textarea::style(theme, status, false)
            })
            .key_binding(move |key| {
                if matches!(key.status, text_editor::Status::Focused { .. })
                    && key.key == Key::Named(Named::Enter)
                    && !key.modifiers.shift()
                    && !key.modifiers.alt()
                    && (key.modifiers.command() || send_with_enter)
                {
                    return Some(text_editor::Binding::Custom(Message::Send));
                }
                if Shortcut::from_key(&key.key, key.modifiers).is_some_and(|shortcut| {
                    !matches!(shortcut, Shortcut::Escape | Shortcut::ModelPickerStep(_))
                }) {
                    return None;
                }
                text_editor::Binding::from_key_press(key)
            }),
    )
    .into()
}

fn primary_action(
    draft: &Draft,
    running: bool,
    can_send: bool,
    send_with_enter: bool,
) -> Element<'static, Message> {
    let (icon, variant, label, action) = if running {
        (
            lucide::SQUARE,
            Variant::Destructive,
            if draft.stopping {
                "Stopping…"
            } else {
                "Stop"
            },
            (!draft.stopping).then_some(Message::Stop),
        )
    } else {
        let label = if draft.sending {
            "Sending…"
        } else if send_with_enter {
            "Send (Enter)"
        } else {
            "Send (Ctrl+Enter)"
        };
        (
            lucide::ARROW_UP,
            Variant::Default,
            label,
            can_send.then_some(Message::Send),
        )
    };
    tooltip(
        button::icon_button(icon)
            .variant(variant)
            .size(ButtonSize::IconLg)
            .rounded(true)
            .disabled(action.is_none())
            .on_press_maybe(action),
        label,
    )
    .into()
}
