use ice::orchestration::Thread;
use ice_code_server::local::MAX_ATTACHMENTS;
use iced::{
    Border, Center, Color, Element, Fill, Pixels, Size, Theme, border,
    keyboard::{Key, key::Named},
    widget::{Space, column, container, row, text, text_editor},
};
use shadcn_iced::{
    icon::lucide,
    primitive::{composition, composition::is_composing, focus},
    textarea, tokens,
};

use super::{Composer, Defaults, Draft, Message, active_run, model_picker};
use crate::app::{
    i18n,
    settings::{
        SendShortcut, Settings,
        keybindings::Keybindings,
        typography::{TextFont, Typography},
    },
    style::{self, ButtonStyle, Colors, Radius, ShadowLevel, TypeScale},
    windows::Shortcut,
};

pub(super) const EDITOR: &str = "composer-editor";
const SHELL_RADIUS: f32 = Radius::XL;

impl Composer {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::app::workbench) fn view<'a>(
        &'a self,
        backend: &'a crate::app::backend::Backend,
        thread: Option<&'a Thread>,
        settings: &'a Settings,
        defaults: Defaults<'a>,
        viewport: Size,
        draft_factor: f32,
        cs: Colors,
    ) -> Element<'a, Message> {
        let locale = i18n::current();
        let ct = locale.composer();
        let draft = self.current();
        let input_size = settings.preferences.typography.input_size();
        let send_shortcut = settings.preferences.send_shortcut;
        let picker_context = model_picker::Context::available(
            backend.providers.as_ref(),
            thread,
            &settings.favorite_models,
            defaults,
        );
        let permission_error =
            picker_context.and_then(|context| draft.selection.permission_error(context));
        let active = active_run(thread);
        let show_permissions = viewport.width >= 360.0;
        let permissions = show_permissions.then(|| {
            self.model_picker
                .workspace_access(&draft.selection, picker_context, cs)
                .map(Message::ModelPicker)
        });
        let controls = row![
            container(style::icon_button(
                lucide::PAPERCLIP,
                ct.attach_files,
                ButtonStyle::Quiet,
                (self.active.is_some()
                    && !draft.sending
                    && !draft.choosing
                    && draft.files.len() < MAX_ATTACHMENTS)
                    .then_some(Message::Attach),
            ))
            .id("composer-attach"),
            permissions,
            Space::new().width(Fill),
            self.model_picker
                .view(&draft.selection, picker_context, viewport, input_size, cs)
                .map(Message::ModelPicker),
            self.primary_button(
                active,
                picker_context,
                permission_error.is_none(),
                settings.preferences
            ),
        ]
        .align_y(Center)
        .spacing((input_size * 0.35).clamp(4.0, 6.0));

        let mut body = column![
            self.approvals
                .view(thread, cs)
                .map(|view| view.map(Message::Approval)),
            self.questions
                .view(thread, cs)
                .map(|view| view.map(Message::Question)),
        ]
        .spacing(5);
        if let Some(thread) = thread {
            for (index, queued) in thread.queued.iter().enumerate() {
                let prompt = if queued.run.is_system_delivery() {
                    i18n::transcript().delegated_task_completed
                } else if queued.run.prompt.is_empty() {
                    ct.attachment
                } else {
                    &queued.run.prompt
                };
                let badge = style::bordered_surface(
                    text(format!("#{}", index + 1))
                        .size(TypeScale::MICRO)
                        .font(shadcn_iced::font::mono())
                        .color(cs.accent),
                    cs.accent.scale_alpha(0.12),
                    cs.accent.scale_alpha(0.24),
                    Radius::PILL,
                )
                .padding([1, 6]);
                let queued_row = row![
                    badge,
                    text(
                        locale.queued_message(index + 1, &super::super::sidebar::short(prompt, 72)),
                    )
                    .size(TypeScale::CAPTION)
                    .color(cs.muted),
                ]
                .align_y(Center)
                .spacing(7);
                body = body.push(
                    style::bordered_surface(
                        queued_row,
                        cs.surface_subtle,
                        cs.border_subtle,
                        Radius::MD,
                    )
                    .padding([5, 9])
                    .width(Fill),
                );
            }
        }
        if !draft.files.is_empty() {
            let mut files = row![].spacing(5);
            for (index, file) in draft.files.iter().enumerate() {
                if file.is_image() {
                    let size = (input_size * 5.0).clamp(48.0, 80.0);
                    let thumb = super::super::gallery::thumbnail(
                        iced::widget::image(file.path().to_owned())
                            .width(size)
                            .height(size)
                            .border_radius(8)
                            .content_fit(iced::ContentFit::Cover),
                        Message::PreviewImage(index),
                    );
                    let remove = shadcn_iced::primitive::Pressable::new(lucide::X.sized(12))
                        .padding(3)
                        .focusable(true)
                        .style(|_, _| iced::widget::button::Style {
                            background: Some(Color::BLACK.scale_alpha(0.74).into()),
                            text_color: Color::WHITE,
                            border: border::rounded(12)
                                .width(1.0)
                                .color(Color::WHITE.scale_alpha(0.18)),
                            ..Default::default()
                        })
                        .on_press_maybe(
                            (!draft.sending).then_some(Message::RemoveAttachment(index)),
                        );
                    // Cover scales wide images beyond the tile. Put the picture in
                    // a clipped layer so software and GPU renderers crop it alike.
                    files = files.push(
                        iced::widget::stack![
                            Space::new().width(size).height(size),
                            thumb,
                            container(remove).padding(3).align_right(size)
                        ]
                        .clip(true),
                    );
                    continue;
                }
                let file = file.path();
                let name = file
                    .file_name()
                    .unwrap_or(file.as_os_str())
                    .to_string_lossy();
                let label = super::super::sidebar::short(&name, 30);
                let chip = row![
                    lucide::FILE.sized(13).color(cs.muted),
                    text(label).size(TypeScale::CAPTION).color(cs.text),
                    style::icon_button(
                        lucide::X,
                        ct.remove_attachment,
                        ButtonStyle::Quiet,
                        (!draft.sending).then_some(Message::RemoveAttachment(index)),
                    ),
                ]
                .align_y(Center)
                .spacing(5);
                files = files.push(
                    style::bordered_surface(chip, cs.surface_subtle, cs.border_subtle, Radius::MD)
                        .padding([1, 6]),
                );
            }
            body = body.push(container(files.wrap().vertical_spacing(5)).padding([2, 7]));
        }
        if let Some(notice) = &draft.command_notice {
            body = body.push(text(notice).size(style::TEXT_SIZE).color(cs.muted));
        }
        if draft.fresh_context {
            body = body.push(
                text(ct.fresh_session_notice)
                    .size(style::TEXT_SIZE)
                    .color(cs.muted),
            );
        }
        body = body.push(editor(
            draft,
            self.suggestions
                .as_ref()
                .map(super::suggestions::Menu::has_choices),
            send_shortcut,
            active.is_some(),
            draft_factor,
            &settings.keybindings,
            settings.preferences.typography,
            viewport.height,
            cs,
        ));
        let error = draft.error.as_deref().or(permission_error).or_else(|| {
            let catalogs = backend.providers.as_ref()?;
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

        let pad_y = (input_size * 0.55).clamp(8.0, 12.0);
        let pad_x = (input_size * 0.85).clamp(10.0, 14.0);
        let shell = focus::FocusWithin::new(body.push(controls), shell_style)
            .padding([pad_y, pad_x])
            .width(Fill);
        let mut layers =
            iced::widget::stack![container(shell).id("composer-shell").style(shell_surface)];
        if self.suggestions_presence.is_mounted()
            && let Some(menu) = self
                .suggestions
                .as_ref()
                .or(self.closing_suggestions.as_ref())
        {
            let open = self.suggestions.is_some();
            let progress = self.suggestions_presence.progress();
            let popup_cs = cs.with_alpha(crate::app::motion::popover_opacity(progress, open));
            layers = layers.push(super::suggestions::popup::view(
                menu.view(popup_cs),
                pad_x,
                progress,
                open,
            ));
        }
        layers.into()
    }
}

fn shell_surface(theme: &Theme) -> container::Style {
    let dark = theme.extended_palette().is_dark;
    container::Style {
        background: Some(tokens(theme).palette.card.into()),
        border: border::rounded(SHELL_RADIUS),
        shadow: style::shadow(ShadowLevel::Subtle, dark),
        ..Default::default()
    }
}

fn shell_style(theme: &Theme, status: focus::Status) -> focus::Style {
    let palette = tokens(theme).palette;
    focus::Style {
        border: Border {
            color: if status.focused {
                palette.ring
            } else {
                palette.border
            },
            width: if status.focused { 1.5 } else { 1.0 },
            radius: border::radius(SHELL_RADIUS),
        },
        ..focus::Style::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn editor<'a>(
    draft: &'a Draft,
    suggesting: Option<bool>,
    send_shortcut: SendShortcut,
    running: bool,
    draft_factor: f32,
    keybindings: &'a Keybindings,
    typography: Typography,
    window_height: f32,
    cs: Colors,
) -> Element<'a, Message> {
    let locale = i18n::current();
    let size = typography.input_size();
    let line_height = (size * 1.6).round();
    let font = if typography.input_font == TextFont::Default {
        style::font_ui(locale)
    } else {
        typography.input_font.font()
    };
    let padding = [
        (size * 0.45).clamp(4.0, 10.0),
        (size * 0.55).clamp(5.0, 12.0),
    ];
    let min_lines = crate::app::motion::lerp(2.0, 2.6, draft_factor.clamp(0.0, 1.0));
    let min_height = line_height * min_lines + padding[0] * 2.0;
    let max_height = (window_height * 0.26).clamp(min_height, line_height * 10.0);
    let editor = text_editor(&draft.text)
        .id(EDITOR)
        .placeholder(locale.composer().placeholder)
        .min_height(min_height)
        .max_height(max_height)
        .font(font)
        .size(size)
        .line_height(Pixels(line_height))
        .padding(padding)
        .on_action(Message::Edit)
        .style(move |theme, status| {
            let mut style = textarea::style(theme, status, false);
            style.background = Color::TRANSPARENT.into();
            style.border = Border::default();
            style.placeholder = if is_composing() {
                Color::TRANSPARENT
            } else {
                cs.faint
            };
            style
        })
        .key_binding(move |key| {
            if let Some(has_choices) = suggesting
                && matches!(key.status, text_editor::Status::Focused { .. })
                && key.modifiers.is_empty()
                && !is_composing()
            {
                use super::suggestions::Event;
                let event = match key.key {
                    Key::Named(Named::ArrowDown) => Some(Event::Step(true)),
                    Key::Named(Named::ArrowUp) => Some(Event::Step(false)),
                    Key::Named(Named::Tab | Named::Enter) if has_choices => Some(Event::Accept),
                    Key::Named(Named::Escape) => Some(Event::Close),
                    _ => None,
                };
                if let Some(event) = event {
                    return Some(text_editor::Binding::Custom(Message::Suggest(event)));
                }
            }
            if matches!(key.status, text_editor::Status::Focused { .. })
                && !is_composing()
                && key.key == Key::Named(Named::Enter)
                && !key.modifiers.alt()
                && let Some(alternate) = send_shortcut.submission(
                    &draft.text.text(),
                    running,
                    key.modifiers.command(),
                    key.modifiers.shift(),
                )
            {
                return Some(text_editor::Binding::Custom(if alternate {
                    Message::SendAlternate
                } else {
                    Message::Send
                }));
            }
            if keybindings
                .shortcut(&key.key, key.modifiers)
                .is_some_and(|shortcut| {
                    !matches!(shortcut, Shortcut::Escape | Shortcut::ModelPickerStep(_))
                })
            {
                return None;
            }
            let binding = text_editor::Binding::from_key_press(key);
            if matches!(
                binding,
                Some(text_editor::Binding::Cut | text_editor::Binding::Copy)
            ) && draft.text.selected_source().is_some()
            {
                return Some(text_editor::Binding::Custom(Message::CopyFileSelection {
                    cut: matches!(binding, Some(text_editor::Binding::Cut)),
                }));
            }
            #[cfg(windows)]
            if matches!(binding, Some(text_editor::Binding::Paste))
                && let Some(source) = super::clipboard::Source::available()
            {
                return Some(text_editor::Binding::Custom(Message::PasteFiles(source)));
            }
            binding
        });
    let field = composition(super::preedit::editor(editor.into(), font, padding.into()));
    iced::widget::stack![
        field,
        draft
            .text
            .chips(font, size, line_height, padding, max_height)
    ]
    .into()
}
