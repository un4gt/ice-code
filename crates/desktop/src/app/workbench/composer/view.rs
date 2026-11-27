use iced::{
    Border, Center, Color, Element, Fill, Pixels, Size, Theme, border,
    keyboard::{Key, key::Named},
    widget::{Space, column, container, row, text, text_editor},
};
use shadcn_iced::{
    button::{self, Size as ButtonSize, Variant},
    icon::lucide,
    primitive::{composition, composition::is_composing, focus},
    textarea, tokens,
    tooltip::tooltip,
};
use t3coder_core::orchestration::{ModelSelection, Thread};
use t3coder_server::local::{MAX_ATTACHMENTS, ProviderCatalogs};

use super::{Composer, Defaults, Draft, Message, is_running, model_picker};
use crate::app::{
    settings::{SendShortcut, Settings, keybindings::Keybindings, typography::Typography},
    style::{self, ButtonStyle, Colors},
    windows::Shortcut,
};

pub(super) const EDITOR: &str = "composer-editor";

impl Composer {
    pub(in crate::app::workbench) fn workspace_access(
        &self,
        catalogs: Option<&ProviderCatalogs>,
        thread: Option<&Thread>,
        favorites: &[ModelSelection],
        defaults: Defaults<'_>,
        cs: Colors,
    ) -> Element<'static, Message> {
        self.model_picker
            .workspace_access(
                &self.current().selection,
                model_picker::Context::available(catalogs, thread, favorites, defaults),
                cs,
            )
            .map(Message::ModelPicker)
    }

    pub(in crate::app::workbench) fn view<'a>(
        &'a self,
        catalog: Option<&'a ProviderCatalogs>,
        thread: Option<&'a Thread>,
        settings: &'a Settings,
        defaults: Defaults<'a>,
        viewport: Size,
        cs: Colors,
    ) -> Element<'a, Message> {
        let draft = self.current();
        let send_shortcut = settings.preferences.send_shortcut;
        let picker_context =
            model_picker::Context::available(catalog, thread, &settings.favorite_models, defaults);
        let permission_error =
            picker_context.and_then(|context| draft.selection.permission_error(context));
        let enabled = picker_context.is_some()
            && permission_error.is_none()
            && !draft.sending
            && !draft.choosing
            && (!draft.files.is_empty() || !draft.text.text().trim().is_empty());
        let controls = row![
            style::icon_button(
                lucide::PAPERCLIP,
                "Attach files",
                ButtonStyle::Quiet,
                (self.active.is_some()
                    && !draft.sending
                    && !draft.choosing
                    && draft.files.len() < MAX_ATTACHMENTS)
                    .then_some(Message::Attach),
            ),
            Space::new().width(Fill),
            self.model_picker
                .view(&draft.selection, picker_context, viewport, cs)
                .map(Message::ModelPicker),
            style::icon_button(
                lucide::MIC,
                "Voice input unavailable",
                ButtonStyle::Quiet,
                None
            ),
            primary_action(draft, is_running(thread), enabled, send_shortcut),
        ]
        .align_y(Center)
        .spacing(5);

        let mut body = column![
            self.approvals
                .view(thread, cs)
                .map(|view| view.map(Message::Approval)),
            self.questions
                .view(thread, cs)
                .map(|view| view.map(Message::Question)),
        ]
        .spacing(5);
        if !draft.files.is_empty() {
            let mut files = row![].spacing(5);
            for (index, file) in draft.files.iter().enumerate() {
                let name = file
                    .file_name()
                    .unwrap_or(file.as_os_str())
                    .to_string_lossy();
                let label = super::super::sidebar::short(&name, 30);
                let chip = row![
                    lucide::FILE.sized(13).color(cs.muted),
                    text(label).size(12),
                    style::icon_button(
                        lucide::X,
                        "Remove attachment",
                        ButtonStyle::Quiet,
                        (!draft.sending).then_some(Message::RemoveAttachment(index)),
                    ),
                ]
                .align_y(Center)
                .spacing(5);
                files = files.push(style::surface(chip, cs.selected, 8.0).padding([0, 5]));
            }
            body = body.push(container(files.wrap().vertical_spacing(5)).padding([2, 7]));
        }
        body = body.push(editor(
            draft,
            send_shortcut,
            &settings.keybindings,
            settings.preferences.typography,
        ));
        let error = draft.error.as_deref().or(permission_error).or_else(|| {
            let catalogs = catalog?;
            if picker_context.is_some() {
                return None;
            }
            let catalog = thread
                .and_then(|thread| catalogs.get(&thread.model.instance_id))
                .or_else(|| catalogs.get("codex"))?;
            catalog.error.as_deref()
        });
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

fn editor<'a>(
    draft: &'a Draft,
    send_shortcut: SendShortcut,
    keybindings: &'a Keybindings,
    typography: Typography,
) -> Element<'a, Message> {
    composition(
        text_editor(&draft.text)
            .id(EDITOR)
            .placeholder("Ask about this workspace…")
            .min_height(55.0)
            .max_height(194.0)
            .font(typography.input_font.font(iced::Font::DEFAULT))
            .size(typography.input_size())
            .line_height(Pixels(typography.input_size() + 6.0))
            .padding([8, 8])
            .on_action(Message::Edit)
            .style(|theme, status| {
                let mut style = textarea::style(theme, status, false);
                style.background = Color::TRANSPARENT.into();
                style.border = Border::default();
                if is_composing() {
                    style.placeholder = Color::TRANSPARENT;
                }
                style
            })
            .key_binding(move |key| {
                if matches!(key.status, text_editor::Status::Focused { .. })
                    && key.key == Key::Named(Named::Enter)
                    && !key.modifiers.shift()
                    && !key.modifiers.alt()
                    && send_shortcut.sends(&draft.text.text(), key.modifiers.command())
                {
                    return Some(text_editor::Binding::Custom(Message::Send));
                }
                if keybindings
                    .shortcut(&key.key, key.modifiers)
                    .is_some_and(|shortcut| {
                        !matches!(shortcut, Shortcut::Escape | Shortcut::ModelPickerStep(_))
                    })
                {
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
    send_shortcut: SendShortcut,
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
        } else if send_shortcut.key(&draft.text.text()) == "Enter" {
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
