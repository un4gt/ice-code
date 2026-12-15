use ice::client::MAX_ATTACHMENTS;
use ice::orchestration::{ModelSelection, Thread};
use ice::provider::ProviderCatalogs;
use ice_ui::Element;
use iced::{
    Border, Center, Color, Fill, Pixels, Shadow, Size, Theme, Vector, border,
    keyboard::{Key, key::Named},
    widget::{Space, column, container, row, text, text_editor},
};
use shadcn_iced::{
    icon::lucide,
    primitive::{composition, composition::is_composing, focus},
    textarea, tokens,
};

use super::{Composer, Defaults, Draft, Message, active_run, model_picker};
use crate::{
    Shortcut, i18n,
    style::{self, ButtonStyle, Colors},
};

use ice_desktop_client::{
    keybindings::Keybindings,
    preferences::{Preferences, SendShortcut},
    typography::Typography,
};

#[derive(Clone, Copy)]
pub struct ViewSettings<'a> {
    pub preferences: Preferences,
    pub favorite_models: &'a [ModelSelection],
    pub keybindings: &'a Keybindings,
}

pub(super) const EDITOR: &str = "composer-editor";
const SHELL_RADIUS: f32 = 16.0;

impl Composer {
    pub fn workspace_access(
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

    pub fn view<'a>(
        &'a self,
        providers: Option<&'a ProviderCatalogs>,
        thread: Option<&'a Thread>,
        settings: ViewSettings<'a>,
        defaults: Defaults<'a>,
        viewport: Size,
        cs: Colors,
    ) -> Element<'a, Message> {
        let locale = i18n::current();
        let ct = locale.composer();
        let draft = self.current();
        let input_size = settings.preferences.typography.input_size();
        let send_shortcut = settings.preferences.send_shortcut;
        let picker_context =
            model_picker::Context::available(providers, thread, settings.favorite_models, defaults);
        let permission_error =
            picker_context.and_then(|context| draft.selection.permission_error(context));
        let active = active_run(thread);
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
            .id(self.widget_id("composer-attach")),
            Space::new().width(Fill),
            self.model_picker
                .view(
                    &draft.selection,
                    picker_context,
                    viewport,
                    input_size,
                    self.widget_id("composer-model"),
                    cs,
                )
                .map(Message::ModelPicker),
            self.primary_button(
                active,
                picker_context,
                permission_error.is_none(),
                settings.preferences
            ),
        ]
        .align_y(Center)
        .spacing((input_size * 0.35).clamp(3.0, 7.0));

        let mut body = column![].spacing(5);
        if let Some(thread) = thread {
            for (index, queued) in thread
                .queued
                .iter()
                .filter(|queued| !queued.run.is_system_delivery())
                .enumerate()
            {
                let prompt = if queued.run.prompt.is_empty() {
                    ct.attachment
                } else {
                    &queued.run.prompt
                };
                body = body.push(
                    text(locale.queued_message(index + 1, &ice_desktop_client::short(prompt, 72)))
                        .size(input_size)
                        .color(cs.muted),
                );
            }
        }
        if !draft.files.is_empty() {
            let mut files = row![].spacing(5);
            for (index, file) in draft.files.iter().enumerate() {
                if file.is_image() {
                    let size = (input_size * 5.0).clamp(48.0, 80.0);
                    let picture: Element<'_, Message> =
                        if let Some(handle) = self.thumbnails.get(file.path()) {
                            iced::widget::image(handle.clone())
                                .width(size)
                                .height(size)
                                .border_radius(8)
                                .content_fit(iced::ContentFit::Cover)
                                .into()
                        } else if self.pending_thumbnails.contains(file.path()) {
                            style::surface(Space::new(), cs.selected, 8.0)
                                .width(size)
                                .height(size)
                                .into()
                        } else {
                            iced::widget::image(file.path().to_owned())
                                .width(size)
                                .height(size)
                                .border_radius(8)
                                .content_fit(iced::ContentFit::Cover)
                                .into()
                        };
                    let thumb = ice_desktop_client::gallery::thumbnail(
                        picture,
                        Message::PreviewImage(index),
                    );
                    let remove = shadcn_iced::primitive::Pressable::new(lucide::X.sized(12))
                        .padding(3)
                        .focusable(true)
                        .style(|_, _| iced::widget::button::Style {
                            background: Some(Color::BLACK.scale_alpha(0.72).into()),
                            text_color: Color::WHITE,
                            border: border::rounded(12),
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
                let label = ice_desktop_client::short(&name, 30);
                let chip = row![
                    lucide::FILE.sized(13).color(cs.muted),
                    text(label).size(12),
                    style::icon_button(
                        lucide::X,
                        ct.remove_attachment,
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
            self.widget_id(EDITOR),
            draft,
            self.suggestions
                .as_ref()
                .map(super::suggestions::Menu::has_choices),
            send_shortcut,
            active.is_some(),
            settings.keybindings,
            settings.preferences.typography,
            viewport.height,
        ));
        let error = draft.error.as_deref().or(permission_error).or_else(|| {
            let catalogs = providers?;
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

        let shell = focus::FocusWithin::new(body.push(controls), shell_style)
            .padding([input_size * 0.45, input_size * 0.65])
            .width(Fill);
        let mut layers = iced::widget::stack![
            container(shell)
                .id(self.widget_id("composer-shell"))
                .style(shell_surface)
        ];
        if self.suggestions_presence.is_mounted()
            && let Some(menu) = self
                .suggestions
                .as_ref()
                .or(self.closing_suggestions.as_ref())
        {
            let open = self.suggestions.is_some();
            let progress = self.suggestions_presence.progress();
            let popup_cs = cs.with_alpha(crate::motion::popover_opacity(progress, open));
            layers = layers.push(super::suggestions::popup::view(
                menu.view(self.widget_id("composer-suggestions"), popup_cs),
                input_size * 0.65,
                progress,
                open,
            ));
        }
        let prompt =
            super::prompt::Prompt::new(settings.preferences.typography, viewport.height, cs);
        let approval = self
            .approvals
            .view(thread, prompt, self.widget_id("composer-approval"))
            .map(|view| view.map(Message::Approval));
        let question = self
            .questions
            .view(thread, prompt, self.widget_id("composer-question"))
            .map(|view| view.map(Message::Question));

        if approval.is_none() && question.is_none() {
            return layers.into();
        }
        // Each sibling needs its own event shell. Otherwise a press captured by an
        // answer field stops Stack at the chips layer, before TextEditor can blur.
        let layers = Element::from(layers).map(std::convert::identity);
        column![approval, question, layers]
            .spacing(10)
            .width(Fill)
            .into()
    }
}

fn shell_surface(theme: &Theme) -> container::Style {
    let dark = theme.extended_palette().is_dark;
    let fill = if dark {
        tokens(theme).palette.card
    } else {
        Color::WHITE
    };
    let shadow = if dark {
        Shadow {
            color: Color::BLACK.scale_alpha(0.38),
            offset: Vector::new(0.0, 8.0),
            blur_radius: 22.0,
        }
    } else {
        Shadow {
            color: Color::BLACK.scale_alpha(0.08),
            offset: Vector::new(0.0, 4.0),
            blur_radius: 16.0,
        }
    };
    container::Style {
        background: Some(fill.into()),
        border: border::rounded(SHELL_RADIUS),
        shadow,
        ..Default::default()
    }
}

fn shell_style(theme: &Theme, status: focus::Status) -> focus::Style {
    let dark = theme.extended_palette().is_dark;
    let palette = tokens(theme).palette;
    let border_color = if status.focused {
        palette.ring.scale_alpha(if dark { 0.50 } else { 0.40 })
    } else if dark {
        palette.border.scale_alpha(0.32)
    } else {
        Color::BLACK.scale_alpha(0.055)
    };
    focus::Style {
        border: Border {
            color: border_color,
            width: 1.0,
            radius: border::radius(SHELL_RADIUS),
        },
        ..focus::Style::default()
    }
}

#[allow(clippy::too_many_arguments)]
fn editor<'a>(
    editor_id: iced::widget::Id,
    draft: &'a Draft,
    suggesting: Option<bool>,
    send_shortcut: SendShortcut,
    running: bool,
    keybindings: &'a Keybindings,
    typography: Typography,
    window_height: f32,
) -> Element<'a, Message> {
    let size = typography.input_size();
    let line_height = (size * 1.625).round();
    let font = typography.input_font.font();
    let padding = [size * 0.4, size * 0.55];
    let max_height = (window_height * 0.24).clamp(line_height * 2.0, line_height * 10.0);
    let editor = text_editor(&draft.text)
        .id(editor_id)
        .placeholder(i18n::composer().placeholder)
        .min_height(line_height * 2.0 + padding[0] * 2.0)
        .max_height(max_height)
        .font(font)
        .size(size)
        .line_height(Pixels(line_height))
        .padding(padding)
        .on_action(Message::Edit)
        .style(|theme, status| {
            let mut style = textarea::style(theme, status, false);
            style.background = Color::TRANSPARENT.into();
            style.border = Border::default();
            if matches!(status, text_editor::Status::Focused { .. }) && is_composing() {
                style.placeholder = Color::TRANSPARENT;
            }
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
