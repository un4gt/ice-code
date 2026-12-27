use super::{
    Action, Composer, DraftFile, Message, Reference, Target, i18n, model_picker, skill_text, style,
};
use ice_desktop_client::short;
use ice_ui::{
    Element,
    style::{ButtonStyle, Colors},
};
use iced::{
    Center, Fill,
    widget::{column, container, row, scrollable, text},
};
use shadcn_iced::{button::Size, icon::lucide};
use uuid::Uuid;

const LIMIT: usize = 20;

// A composer belongs to one environment. Keep the actual editor and temporary
// file handles alive until restored, explicitly discarded or the workspace closes.
pub(super) struct Entry {
    pub(super) id: Uuid,
    source: Target,
    preview: String,
    text: skill_text::DraftText,
    pub(super) files: Vec<DraftFile>,
    references: Vec<Reference>,
    selection: model_picker::Selection,
    fresh_context: bool,
}

impl Composer {
    pub(super) fn update_stash(&mut self, action: Message) -> Action {
        let Some(source) = self.active.clone() else {
            return Action::None;
        };
        let draft = self.drafts.entry(source.clone()).or_default();
        if !draft.can_edit_queue() {
            return Action::None;
        }
        let preview = draft.preview();
        let restore = match action {
            Message::DeleteStash(id) => {
                self.stash.retain(|entry| entry.id != id);
                self.stash_open = !self.stash.is_empty();
                self.prune_thumbnails();
                return Action::Task(self.focus());
            }
            Message::ToggleStash => {
                self.stash_open = !self.stash_open;
                return Action::Task(self.focus());
            }
            Message::Stash if preview.is_none() => {
                if self.stash.len() != 1 {
                    self.stash_open = !self.stash.is_empty() && !self.stash_open;
                    return Action::Task(self.focus());
                }
                Some(self.stash.remove(0))
            }
            Message::RestoreStash(id) => {
                let Some(index) = self.stash.iter().position(|entry| entry.id == id) else {
                    return Action::None;
                };
                Some(self.stash.remove(index))
            }
            Message::Stash if self.stash.len() >= LIMIT => {
                self.stash_open = true;
                return Action::warning(i18n::composer().stash_full);
            }
            Message::Stash => None,
            _ => return Action::None,
        };
        // Selecting a stash while typing swaps it with the current draft.
        if let Some(preview) = preview {
            self.stash.insert(
                0,
                Entry {
                    id: Uuid::new_v4(),
                    source: source.clone(),
                    preview: short(&preview, 64),
                    text: std::mem::take(&mut draft.text),
                    files: std::mem::take(&mut draft.files),
                    references: std::mem::take(&mut draft.references),
                    selection: draft.selection.clone(),
                    fresh_context: std::mem::take(&mut draft.fresh_context),
                },
            );
        }
        if let Some(entry) = restore {
            draft.text = entry.text;
            draft.files = entry.files;
            draft.references = entry.references;
            // Never change another conversation's provider, permissions or reset flag.
            if entry.source == source {
                draft.selection = entry.selection;
                draft.fresh_context = entry.fresh_context;
            }
        }
        draft.skill_request = None;
        draft.command_notice = None;
        self.stash_open = false;
        self.suggestions = None;
        self.model_picker.close();
        Action::Task(self.focus())
    }

    pub(super) fn stash_button(&self) -> Option<Element<'_, Message>> {
        let draft = self.current();
        if draft.queue_edit.is_some() || self.active.is_none() {
            return None;
        }
        let ready = draft.can_edit_queue();
        let control = style::icon_button(
            lucide::ARCHIVE,
            i18n::composer().stash,
            ButtonStyle::Quiet,
            ready.then_some(if self.stash.is_empty() {
                Message::Stash
            } else {
                Message::ToggleStash
            }),
        );
        Some(
            row![
                control,
                (!self.stash.is_empty()).then(|| text(self.stash.len().to_string()).size(11))
            ]
            .align_y(Center)
            .into(),
        )
    }

    pub(super) fn reference_list(&self, cs: Colors, width: f32) -> Option<Element<'_, Message>> {
        let draft = self.current();
        let labels = i18n::composer();
        let mut entries = column![].spacing(5);
        if self.stash_open && draft.can_edit_queue() {
            if draft.preview().is_some() {
                entries = entries.push(
                    style::control(labels.stash, ButtonStyle::Quiet).on_press(Message::Stash),
                );
            }
            for entry in &self.stash {
                let mut label = entry.preview.clone();
                if !entry.files.is_empty() {
                    label.push_str(&format!(
                        " · {}",
                        i18n::current().draft_attachments(entry.files.len())
                    ))
                }
                if !entry.references.is_empty() {
                    label.push_str(&format!(" · {} ×{}", labels.quote, entry.references.len()))
                }
                entries = entries.push(
                    row![
                        container(
                            style::control(label, ButtonStyle::Quiet)
                                .on_press(Message::RestoreStash(entry.id))
                        )
                        .width(Fill),
                        style::icon_button(
                            lucide::X,
                            labels.remove_stash,
                            ButtonStyle::Quiet,
                            Some(Message::DeleteStash(entry.id))
                        )
                    ]
                    .align_y(Center),
                );
            }
        }
        for (index, reference) in draft.references.iter().enumerate() {
            if let Reference::Reply(citation) = reference {
                let color = style::mix(cs.accent, cs.text, 0.8);
                let label = ice_ui::ellipsized::sized_label(
                    &short(citation.text.trim(), 72),
                    Some(color),
                    iced::Shrink,
                    style::text_size(),
                );
                let source = style::control_with(
                    row![lucide::QUOTE.sized(13).color(color), label]
                        .align_y(Center)
                        .spacing(4),
                    ButtonStyle::Plain,
                )
                .size(Size::Xs)
                .padding_x(4.0)
                .on_press(Message::OpenCitation(citation.url()));
                let edit = style::icon_control(
                    lucide::PENCIL,
                    ButtonStyle::Quiet,
                    (!draft.sending)
                        .then_some(Message::Citation(super::citation::Event::Open(index))),
                )
                .size(Size::IconXs);
                let remove = style::icon_control(
                    lucide::X,
                    ButtonStyle::Quiet,
                    (!draft.sending).then_some(Message::RemoveReference(index)),
                )
                .size(Size::IconXs);
                let actions = 2.0 * Size::IconXs.height();
                let max_label = (width - actions - 40.0).clamp(32.0, style::text_size() * 18.0);
                let chip = row![
                    container(source).max_width(max_label),
                    ice_ui::tooltip::tooltip(edit, i18n::common().edit),
                    ice_ui::tooltip::tooltip(remove, labels.remove_reference),
                ]
                .align_y(Center);
                entries = entries.push(
                    style::surface(chip, style::mix(cs.accent, cs.composer_surface, 0.055), 8.0)
                        .padding([1, 3]),
                );
                continue;
            }
            let snippet = short(reference.excerpt().trim(), 88).replace(['\n', '\r'], " ");
            let mut card = column![
                row![
                    text(short(reference.label(), 36)).size(12),
                    text(snippet).color(cs.muted).size(12).width(Fill),
                    style::icon_button(
                        lucide::X,
                        labels.remove_reference,
                        ButtonStyle::Quiet,
                        (!draft.sending).then_some(Message::RemoveReference(index))
                    )
                ]
                .align_y(Center)
                .spacing(6)
            ];
            if let Some(comment) = reference.comment() {
                card = card.push(
                    ice_ui::input::input(labels.add_comment, comment).on_input_maybe(
                        (!draft.sending).then_some(move |value| Message::Comment(index, value)),
                    ),
                );
            }
            entries = entries.push(style::surface(card, cs.surface_subtle, 8.0).padding([4, 7]));
        }
        if draft.references.is_empty() && !(self.stash_open && draft.can_edit_queue()) {
            return None;
        }
        Some(
            container(scrollable(entries).width(Fill))
                .max_height(172)
                .into(),
        )
    }
}
