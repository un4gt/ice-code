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
    settings::{
        FollowUpBehavior, SendShortcut, Settings, keybindings::Keybindings, typography::Typography,
    },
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
        backend: &'a crate::app::backend::Backend,
        thread: Option<&'a Thread>,
        settings: &'a Settings,
        defaults: Defaults<'a>,
        viewport: Size,
        cs: Colors,
    ) -> Element<'a, Message> {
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
        let prompt = draft.text.text();
        let has_content = !draft.files.is_empty() || !prompt.trim().is_empty();
        let enabled = picker_context.is_some()
            && permission_error.is_none()
            && !draft.sending
            && !draft.choosing
            && has_content;
        let running = is_running(thread);
        let follow_up = thread
            .and_then(|thread| thread.runs.last())
            .filter(|run| run.status.is_active() && has_content)
            .map(|run| {
                let model = picker_context.and_then(|picker| draft.selection.request(picker));
                let can_steer = draft.can_steer(
                    run,
                    model.as_ref().map(|(model, _)| model),
                    backend.providers.as_ref(),
                    &prompt,
                );
                (
                    settings
                        .preferences
                        .follow_up_behavior
                        .resolve(can_steer, false),
                    can_steer,
                )
            });
        let controls = row![
            container(style::icon_button(
                lucide::PAPERCLIP,
                "Attach files",
                ButtonStyle::Quiet,
                (backend.remote.is_none()
                    && self.active.is_some()
                    && !draft.sending
                    && !draft.choosing
                    && draft.files.len() < MAX_ATTACHMENTS)
                    .then_some(Message::Attach),
            ))
            .id("composer-attach"),
            Space::new().width(Fill),
            self.model_picker
                .view(&draft.selection, picker_context, viewport, input_size, cs)
                .map(Message::ModelPicker),
            primary_action(
                draft,
                running && !has_content,
                enabled,
                send_shortcut,
                follow_up,
                self.command_modifier
            ),
        ]
        .align_y(Center)
        .spacing((input_size * 0.35).clamp(3.0, 7.0));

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
                let prompt = if queued.run.prompt.is_empty() {
                    "Attachment"
                } else {
                    &queued.run.prompt
                };
                body = body.push(
                    text(format!(
                        "Queued {} · {}",
                        index + 1,
                        super::super::sidebar::short(prompt, 72)
                    ))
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
        if let Some(notice) = &draft.command_notice {
            body = body.push(text(notice).size(style::TEXT_SIZE).color(cs.muted));
        }
        if draft.fresh_context {
            body = body.push(
                text("Next message starts a fresh session")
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
            running,
            &settings.keybindings,
            settings.preferences.typography,
            viewport.height,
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

        let shell = focus::FocusWithin::new(body.push(controls), shell_style)
            .padding([input_size * 0.45, input_size * 0.65])
            .width(Fill);
        let mut layers = iced::widget::stack![container(shell).id("composer-shell")];
        if let Some(menu) = &self.suggestions {
            layers = layers.push(super::suggestions::popup::view(
                menu.view(cs),
                input_size * 0.65,
            ));
        }
        layers.into()
    }
}

fn shell_style(theme: &Theme, status: focus::Status) -> focus::Style {
    let palette = tokens(theme).palette;
    focus::Style {
        background: Some(palette.card.into()),
        border: Border {
            color: if status.focused {
                shadcn_iced::theme::alpha(palette.foreground, 0.32)
            } else {
                palette.border
            },
            width: 1.0,
            radius: border::radius(12.0),
        },
        ..focus::Style::default()
    }
}

fn editor<'a>(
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
    let editor = text_editor(&draft.text)
        .id(EDITOR)
        .placeholder("Ask anything. @ files, $ skills, / commands")
        .min_height(line_height * 2.0 + padding[0] * 2.0)
        .max_height((window_height * 0.24).clamp(line_height * 2.0, line_height * 10.0))
        .font(font)
        .size(size)
        .line_height(Pixels(line_height))
        .padding(padding)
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
            #[cfg(windows)]
            if matches!(binding, Some(text_editor::Binding::Paste))
                && let Some(source) = super::clipboard::Source::available()
            {
                return Some(text_editor::Binding::Custom(Message::PasteFiles(source)));
            }
            binding
        });
    composition(super::preedit::editor(editor.into(), font, padding.into())).into()
}

fn primary_action(
    draft: &Draft,
    show_stop: bool,
    can_send: bool,
    send_shortcut: SendShortcut,
    follow_up: Option<(FollowUpBehavior, bool)>,
    command_modifier: bool,
) -> Element<'static, Message> {
    let (icon, variant, label, action) = if show_stop {
        (
            lucide::SQUARE,
            Variant::Ghost,
            if draft.stopping {
                "Stopping…"
            } else {
                "Stop"
            }
            .to_owned(),
            (!draft.stopping).then_some(Message::Stop),
        )
    } else if let Some((mode, can_steer)) = follow_up {
        let shortcut = send_shortcut.alternate_key(&draft.text.text());
        let (icon, label) = match mode {
            FollowUpBehavior::Queue if !can_steer => {
                (lucide::LIST_PLUS, "Queue message".to_owned())
            }
            FollowUpBehavior::Queue => (
                lucide::LIST_PLUS,
                format!("Click to queue, Ctrl-click or {shortcut} to steer"),
            ),
            FollowUpBehavior::Steer => (
                lucide::CORNER_UP_RIGHT,
                format!("Click to steer, Ctrl-click or {shortcut} to queue"),
            ),
        };
        let action = if command_modifier {
            Message::SendAlternate
        } else {
            Message::Send
        };
        (icon, Variant::Default, label, can_send.then_some(action))
    } else {
        (
            lucide::ARROW_UP,
            Variant::Default,
            if draft.sending {
                "Sending…".to_owned()
            } else {
                format!("Send ({})", send_shortcut.key(&draft.text.text()))
            },
            can_send.then_some(Message::Send),
        )
    };
    container(tooltip(
        button::icon_button(icon)
            .variant(variant)
            .size(ButtonSize::IconSm)
            .rounded(true)
            .disabled(action.is_none())
            .on_press_maybe(action),
        label,
    ))
    .id(if show_stop {
        "composer-stop"
    } else {
        "composer-send"
    })
    .into()
}
