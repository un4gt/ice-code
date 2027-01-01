use ice::client::MAX_ATTACHMENTS;
use ice::orchestration::{AttachmentKind, ModelSelection, Thread};
use ice::provider::ProviderCatalogs;
use ice_ui::Element;
use iced::{
    Border, Center, Color, Fill, Pixels, Shadow, Size, Vector, border,
    keyboard::{Key, Modifiers, key::Named},
    widget::{Space, column, container, row, text, text_editor},
};
use shadcn_iced::{
    icon::lucide,
    primitive::{composition, composition::is_composing, focus},
    textarea,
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
        let active = active_run(thread);
        let controls = row![
            container(style::icon_button(
                lucide::PAPERCLIP,
                ct.attach_files,
                ButtonStyle::Quiet,
                (self.active.is_some()
                    && !draft.sending
                    && !draft.choosing
                    && draft.attachment_count() < MAX_ATTACHMENTS)
                    .then_some(Message::Attach),
            ))
            .id(self.widget_id("composer-attach")),
            self.stash_button(),
            Space::new().width(Fill),
        ];
        let controls = if let Some(edit) = &draft.queue_edit {
            let common = i18n::common();
            let ready = !draft.choosing && !draft.sending;
            let save = ready
                && draft.queue_request.is_none()
                && thread.is_some_and(|thread| edit.current(thread))
                && (draft.attachment_count() > 0
                    || !draft.text.text().trim().is_empty()
                    || !draft.references.is_empty());
            controls
                .push(
                    style::control(common.cancel, ButtonStyle::Quiet)
                        .size(shadcn_iced::button::Size::Sm)
                        .disabled(!ready)
                        .on_press_maybe(ready.then_some(Message::CancelQueueEdit(edit.id))),
                )
                .push(
                    style::control(
                        if draft.sending {
                            common.saving
                        } else {
                            common.save
                        },
                        ButtonStyle::Primary,
                    )
                    .size(shadcn_iced::button::Size::Sm)
                    .disabled(!save)
                    .on_press_maybe(save.then_some(Message::SaveQueued(edit.id))),
                )
        } else {
            controls
                .push(self.model_picker.context_meter(draft, picker_context, cs))
                .push(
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
                )
                .push(self.primary_button(thread, picker_context, settings.preferences, cs))
        };
        let controls = controls
            .align_y(Center)
            .spacing((input_size * 0.35).clamp(3.0, 7.0));

        const QUEUE_GAP: f32 = 2.0;
        let row_height = shadcn_iced::button::Size::IconSm
            .height()
            .max((input_size * 1.5 + 6.0).ceil());
        let mut queue = Vec::new();
        let last = thread
            .filter(|thread| thread.metadata.archived_at.is_none())
            .and_then(|thread| {
                thread
                    .queued
                    .iter()
                    .rfind(|item| !item.run.is_system_delivery())
                    .map(|item| item.run.id)
            });
        if let Some(thread) = thread {
            let busy = self.sending_queued || draft.queue_request.is_some();
            let stopping = active.is_some_and(|run| draft.is_stopping(run));
            for (index, queued) in thread
                .queued
                .iter()
                .filter(|queued| !queued.run.is_system_delivery())
                .enumerate()
            {
                let id = queued.run.id;
                if draft.queue_edit.as_ref().is_some_and(|edit| edit.id == id) {
                    continue;
                }
                let prompt = if queued.run.prompt.is_empty() {
                    ct.attachment
                } else {
                    &queued.run.prompt
                };
                let preview =
                    ice_desktop_client::short(&ice::prompt_context::readable(prompt), 256);
                let label = if queued.hold.is_some() || thread.metadata.queue_held || stopping {
                    locale.paused_message(index + 1, &preview)
                } else if active.is_some_and(|run| {
                    queued.run.steer_when_ready_run_id == Some(run.id) && run.is_compacting()
                }) {
                    locale.after_compaction(&preview)
                } else {
                    locale.queued_message(index + 1, &preview)
                };
                let preview =
                    ice_ui::ellipsized::sized_label(&label, Some(cs.muted), Fill, input_size);
                let mut entry = row![preview].height(row_height).align_y(Center).spacing(4);
                if thread.metadata.archived_at.is_none()
                    && !stopping
                    && (!queued.run.is_compact_command() || thread.queued.len() == 1)
                    && active.is_none_or(|run| {
                        providers
                            .and_then(|catalogs| catalogs.get(&run.model.instance_id))
                            .is_some_and(|provider| queued.can_steer(run, provider.driver))
                    })
                {
                    let send = (!busy).then_some(Message::SendQueued {
                        queued: id,
                        target: active.map(|run| run.id),
                    });
                    let send_label = if ice_delivery::can_resume(thread) && thread.queued.len() > 1
                    {
                        locale.send_and_resume()
                    } else {
                        locale.send_now()
                    };
                    entry = if viewport.width < input_size * 25.0 {
                        entry.push(style::icon_button(
                            lucide::ARROW_UP,
                            send_label,
                            ButtonStyle::Quiet,
                            send,
                        ))
                    } else {
                        entry.push(
                            style::control(send_label, ButtonStyle::Quiet)
                                .size(shadcn_iced::button::Size::Sm)
                                .text_size(input_size)
                                .disabled(busy)
                                .on_press_maybe(send),
                        )
                    };
                }
                if thread.metadata.archived_at.is_none() {
                    if draft.queue_edit.is_none() {
                        entry = entry.push(style::icon_button(
                            lucide::PENCIL,
                            if last == Some(id) {
                                ct.edit_last_queued
                            } else {
                                ct.edit_queued
                            },
                            ButtonStyle::Quiet,
                            (!busy && draft.can_edit_queue()).then_some(Message::EditQueued(id)),
                        ));
                    }
                    entry = entry.push(style::icon_button(
                        lucide::X,
                        ct.remove_queued,
                        ButtonStyle::Quiet,
                        (!busy).then_some(Message::RemoveQueued(id)),
                    ));
                }
                queue.push(entry.into());
            }
        }
        let mut header = Vec::new();
        if let Some(edit) = &draft.queue_edit {
            let label = if draft.sending || thread.is_some_and(|thread| edit.current(thread)) {
                ct.editing_queued
            } else {
                ct.queue_changed
            };
            header.push(
                row![
                    lucide::PENCIL.sized(13),
                    text(label).size(input_size).color(cs.muted)
                ]
                .align_y(Center)
                .spacing(6)
                .into(),
            );
        }
        if let Some(items) = self.reference_list(cs, viewport.width) {
            header.push(items);
        }
        if draft.attachment_count() > 0 {
            let mut files = row![].spacing(5);
            let file_chip = |kind, name: &str, remove| {
                let icon = match kind {
                    AttachmentKind::Image => lucide::IMAGE,
                    AttachmentKind::File => lucide::FILE,
                };
                let chip = row![
                    icon.sized(13).color(cs.muted),
                    text(ice_desktop_client::short(name, 30)).size(12),
                    style::icon_button(
                        lucide::X,
                        ct.remove_attachment,
                        ButtonStyle::Quiet,
                        (!draft.sending).then_some(remove),
                    ),
                ]
                .align_y(Center)
                .spacing(5);
                style::surface(chip, cs.selected, 8.0).padding([0, 5])
            };
            if let Some(edit) = &draft.queue_edit {
                for file in &edit.retained {
                    files = files.push(file_chip(
                        file.kind,
                        &file.name,
                        Message::RemoveRetained(file.id),
                    ));
                }
            }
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
                files = files.push(file_chip(
                    AttachmentKind::File,
                    &name,
                    Message::RemoveAttachment(index),
                ));
            }
            header.push(
                container(files.wrap().vertical_spacing(5))
                    .padding([2, 7])
                    .into(),
            );
        }
        if draft.queue_edit.is_none()
            && let Some(notice) = &draft.command_notice
        {
            header.push(text(notice).size(style::TEXT_SIZE).color(cs.muted).into());
        }
        if draft.queue_edit.is_none() && draft.fresh_context {
            header.push(
                text(ct.fresh_session_notice)
                    .size(style::TEXT_SIZE)
                    .color(cs.muted)
                    .into(),
            );
        }
        let editor = editor(
            self.widget_id(EDITOR),
            draft,
            self.suggestions
                .as_ref()
                .map(super::suggestions::Menu::has_choices),
            send_shortcut,
            active.is_some() && draft.queue_edit.is_none(),
            last,
            settings.keybindings,
            settings.preferences.typography,
            viewport.height,
        );
        // Iced tracks children by position. Keep the editor in the same slot when
        // the first attachment appears or the last one disappears.
        let spacing = if header.is_empty() { 0 } else { 5 };
        let body = column![
            column(header).spacing(5),
            column![editor, controls].spacing(5)
        ]
        .spacing(spacing);
        let shell = focus::FocusWithin::new(body, move |_theme, status| shell_style(cs, status))
            .padding([input_size * 0.45, input_size * 0.65])
            .width(Fill);
        let mut layers = iced::widget::stack![
            container(shell)
                .id(self.widget_id("composer-shell"))
                .style(move |_| shell_surface(cs))
        ];
        if let Some(editor) = &self.citation {
            layers = layers.push(editor.popup(self, settings.preferences.typography, cs));
        } else if self.suggestions_presence.is_mounted()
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

        // Keep the editor in the same child slot as the queue appears and drains.
        let has_content = approval.is_some() || question.is_some() || !queue.is_empty();
        let mut above = column![approval, question].spacing(10).width(Fill);
        if !queue.is_empty() {
            // Fit whole rows so the initial scroll position never clips the last preview.
            let stride = row_height + QUEUE_GAP;
            let visible_rows = (viewport.height * 0.22 / stride).floor().clamp(1.0, 5.0);
            let list = column(queue).spacing(QUEUE_GAP).width(Fill);
            let scroll = crate::scrolling::vertical(list, |scroll| {
                scroll
                    .id(self.widget_id("composer-queue"))
                    .width(Fill)
                    .height(iced::Shrink)
            });
            above = above.push(
                container(scroll)
                    .max_height(visible_rows * stride - QUEUE_GAP)
                    .padding([0.0, input_size * 0.65]),
            );
        }
        // Each sibling needs its own event shell. Otherwise a press captured by an
        // answer field stops Stack at the chips layer, before TextEditor can blur.
        let layers = Element::from(layers).map(std::convert::identity);
        column![above, layers]
            .spacing(if has_content { 8 } else { 0 })
            .width(Fill)
            .into()
    }
}

fn shell_surface(cs: Colors) -> container::Style {
    // Matches `ComposerSurface` + `--shadow-composer` in `refrence/t3code`:
    // soft 1px/2px lift in light mode and flat glass surface in dark mode.
    let shadow = if cs.dark {
        Shadow::default()
    } else {
        Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.05 * cs.opacity),
            offset: Vector::new(0.0, 1.0),
            blur_radius: 3.0,
        }
    };
    container::Style {
        background: Some(cs.composer_surface.into()),
        border: border::rounded(SHELL_RADIUS),
        shadow,
        ..Default::default()
    }
}

fn shell_style(cs: Colors, status: focus::Status) -> focus::Style {
    let border_color = if status.focused {
        cs.focus.scale_alpha(if cs.dark { 0.55 } else { 0.48 })
    } else {
        cs.composer_border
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
    last_queued: Option<uuid::Uuid>,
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
            if matches!(key.status, text_editor::Status::Focused { .. })
                && !is_composing()
                && key.modifiers.command()
                && !key.modifiers.alt()
                && !key.modifiers.shift()
                && matches!(key.key.as_ref(),Key::Character(c) if c.eq_ignore_ascii_case("s"))
            {
                return Some(text_editor::Binding::Custom(Message::Stash));
            }
            if matches!(key.status, text_editor::Status::Focused { .. })
                && !is_composing()
                && key.modifiers == Modifiers::ALT
                && key.key == Key::Named(Named::ArrowUp)
                && draft.can_edit_queue()
                && let Some(id) = last_queued
            {
                return Some(text_editor::Binding::Custom(Message::EditQueued(id)));
            }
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
            if let Some(edit) = &draft.queue_edit
                && matches!(key.status, text_editor::Status::Focused { .. })
                && key.key == Key::Named(Named::Escape)
                && key.modifiers.is_empty()
                && !is_composing()
            {
                return Some(text_editor::Binding::Custom(Message::CancelQueueEdit(
                    edit.id,
                )));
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
                return Some(text_editor::Binding::Custom(
                    if let Some(edit) = &draft.queue_edit {
                        Message::SaveQueued(edit.id)
                    } else if alternate {
                        Message::SendAlternate
                    } else {
                        Message::Send
                    },
                ));
            }
            if keybindings
                .shortcut(&key.key, key.modifiers)
                .is_some_and(|shortcut| {
                    !matches!(shortcut, Shortcut::Escape | Shortcut::ModelPickerStep(_))
                })
            {
                return None;
            }
            if matches!(key.status, text_editor::Status::Focused { .. }) && !is_composing() {
                let shortcut = key.key.to_latin(key.physical_key);
                if key.modifiers == Modifiers::COMMAND {
                    match shortcut {
                        Some('z') => return Some(text_editor::Binding::Custom(Message::Undo)),
                        Some('y') => return Some(text_editor::Binding::Custom(Message::Redo)),
                        _ => {}
                    }
                }
                if key.modifiers == Modifiers::COMMAND | Modifiers::SHIFT && shortcut == Some('z') {
                    return Some(text_editor::Binding::Custom(Message::Redo));
                }
                if key.modifiers.is_empty()
                    && suggesting.is_none()
                    && draft.queue_edit.is_none()
                    && draft.files.is_empty()
                    && let Key::Named(arrow @ (Named::ArrowUp | Named::ArrowDown)) = key.key
                    && draft.text.cursor().selection.is_none()
                    && (draft.text.is_recalled()
                        || (arrow == Named::ArrowUp && draft.text.is_empty()))
                {
                    return Some(text_editor::Binding::Custom(Message::Recall {
                        newer: arrow == Named::ArrowDown,
                    }));
                }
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
