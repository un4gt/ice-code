use std::{collections::VecDeque, path::PathBuf};

use ice_workspace::files::{Preview, WorkspaceFiles};
use iced::{
    Task,
    widget::text_editor::{self, Action, Binding, Content, Cursor, KeyPress, Position},
};
use unicode_segmentation::UnicodeSegmentation;

use super::{Load, Message, Panel, PreparedPreview, Selection, Source, file_request, syntax};

#[derive(Default)]
pub(super) struct Editing {
    pub target: Option<(usize, usize)>,
    pub dirty: bool,
    pub saving: Option<String>,
    pub error: Option<String>,
    pub confirm_discard: bool,
    pub conflict: Option<Conflict>,
    pub reloading: Option<u64>,
    generation: u64,
    current: Option<String>,
    undo: VecDeque<(String, Cursor)>,
    redo: Vec<(String, Cursor)>,
}

pub(super) struct Conflict {
    pub revision: String,
    pub disk: Content,
}

impl Conflict {
    pub fn new(file: Preview) -> Option<Self> {
        let text = file.text?;
        Some(Self {
            revision: file.revision?,
            disk: Content::with_text(&text),
        })
    }
}

impl Editing {
    pub fn pending(&self) -> bool {
        self.dirty || self.saving.is_some() || self.conflict.is_some()
    }

    fn history(&mut self, editor: &mut Content, redo: bool) -> bool {
        let snapshot = if redo {
            self.redo.pop()
        } else {
            self.undo.pop_back()
        };
        let Some((text, cursor)) = snapshot else {
            return false;
        };
        let previous = (
            self.current.take().unwrap_or_else(|| editor.text()),
            editor.cursor(),
        );
        if redo {
            self.undo.push_back(previous);
        } else {
            self.redo.push(previous);
        }
        *editor = Content::with_text(&text);
        editor.move_to(cursor);
        self.current = Some(text);
        true
    }

    fn remember(&mut self, text: String, cursor: Cursor) {
        self.redo.clear();
        self.undo.push_back((text, cursor));
        let mut bytes: usize = self.undo.iter().map(|(text, _)| text.len()).sum();
        while self.undo.len() > 64 || bytes > 4 * 1024 * 1024 {
            let Some((removed, _)) = self.undo.pop_front() else {
                break;
            };
            bytes -= removed.len();
        }
    }
}

pub(super) fn selected_lines(cursor: Cursor) -> Option<std::ops::Range<usize>> {
    let mut first = cursor.position;
    let mut last = cursor.selection?;
    if (first.line, first.column) > (last.line, last.column) {
        std::mem::swap(&mut first, &mut last);
    }
    if first == last {
        return None;
    }
    Some(first.line..last.line + usize::from(last.column != 0))
}

pub(super) fn binding(event: KeyPress, request: u64) -> Option<Binding<Message>> {
    if matches!(event.status, text_editor::Status::Focused { .. })
        && event.modifiers.command()
        && !event.modifiers.alt()
    {
        match event.key.to_latin(event.physical_key) {
            Some('s') => return Some(Binding::Custom(Message::Save(request))),
            Some('z') => {
                return Some(Binding::Custom(Message::History(
                    request,
                    event.modifiers.shift(),
                )));
            }
            Some('y') => return Some(Binding::Custom(Message::History(request, true))),
            _ => {}
        }
    }
    Binding::from_key_press(event)
}

impl Selection {
    pub(super) fn jump(&mut self) {
        let (Some(editor), Some((line, column))) = (&mut self.editor, self.editing.target) else {
            return;
        };
        self.editing.target = None;
        let line = line
            .saturating_sub(1)
            .min(editor.line_count().saturating_sub(1));
        let Some(row) = editor.line(line) else {
            return;
        };
        // Link locations are one-based. Cosmic Text uses byte offsets.
        let column = row
            .text
            .grapheme_indices(true)
            .nth(column.saturating_sub(1))
            .map_or(row.text.len(), |(index, _)| index);
        if editor.cursor().selection.is_some() {
            editor.perform(Action::Move(text_editor::Motion::Left));
        }
        editor.move_to(Cursor {
            position: Position { line, column },
            selection: None,
        });
    }

    pub(super) fn modified(&self) -> bool {
        self.editing.pending()
    }

    pub(super) fn apply(&mut self, message: Message) -> Task<Message> {
        let (Some(editor), Load::Done(Ok(preview))) = (&mut self.editor, &mut self.preview) else {
            return Task::none();
        };
        if let Message::EditorAction(_, action) = &message
            && !action.is_edit()
        {
            editor.perform(action.clone());
            return Task::none();
        }
        if !preview.writable() {
            return Task::none();
        }
        let editing = &mut self.editing;
        match message {
            Message::EditorAction(_, action) => {
                let before = editing.current.take().unwrap_or_else(|| editor.text());
                let cursor = editor.cursor();
                editor.perform(action);
                let after = editor.text();
                let changed = after != before;
                editing.current = Some(after);
                if !changed {
                    return Task::none();
                }
                editing.remember(before, cursor);
            }
            Message::History(_, redo) => {
                if !editing.history(editor, redo) {
                    return Task::none();
                }
            }
            _ => return Task::none(),
        }
        let original = preview.file.text.as_deref().unwrap_or_default();
        editing.dirty = editing.current.as_deref()
            != Some(original.strip_prefix('\u{feff}').unwrap_or(original));
        if !editing.dirty {
            editing.error = None;
        }
        editing.confirm_discard = false;
        // Edits made while a slow remote reload is pending take precedence.
        editing.reloading = None;
        editing.generation = editing.generation.wrapping_add(1);
        let request = self.request;
        let generation = editing.generation;
        if preview.highlighting.is_none() {
            return Task::none();
        }
        Task::perform(
            async { tokio::time::sleep(std::time::Duration::from_millis(160)).await },
            move |()| Message::Rehighlight(request, generation),
        )
    }

    pub(super) fn rehighlight(&self, generation: u64, session: Source<'_>) -> Task<Message> {
        if self.editing.generation != generation {
            return Task::none();
        }
        let Some(text) = &self.editing.current else {
            return Task::none();
        };
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let path = self.path.clone();
        let request = self.request;
        let local = match session {
            Source::Local(local) => Some(syntax::directory(local.data_directory())),
            Source::Remote { .. } => None,
        };
        Task::perform(
            ice_desktop_platform::blocking(move || {
                let directory = match local {
                    Some(directory) => directory,
                    None => syntax::directory(
                        &ice::runtime::RuntimePaths::resolve(None)?.userdata_dir(),
                    ),
                };
                Ok(syntax::highlight(&path, &text, &directory))
            }),
            move |result| Message::Highlighted(request, generation, result.ok().flatten()),
        )
    }

    pub(super) fn highlighted(&mut self, generation: u64, result: Option<syntax::Highlighting>) {
        if self.editing.generation == generation
            && let Load::Done(Ok(preview)) = &mut self.preview
            && let Some(highlighting) = result
        {
            preview.highlighting = Some(highlighting);
        }
    }

    pub(super) fn saved(&mut self, result: Result<String, String>) {
        let Some(text) = self.editing.saving.take() else {
            return;
        };
        match result {
            Ok(revision) => {
                if let Load::Done(Ok(preview)) = &mut self.preview {
                    preview.file.revision = Some(revision);
                    preview.file.byte_len = text.len() as u64;
                    self.editing.dirty = self
                        .editor
                        .as_ref()
                        .is_some_and(|editor| save_text(editor, &preview.file) != text);
                    preview.file.text = Some(text);
                }
                self.editing.error = None;
                self.editing.conflict = None;
            }
            Err(error) => self.editing.error = Some(error),
        }
    }
}

impl PreparedPreview {
    pub(super) fn writable(&self) -> bool {
        self.file.revision.is_some() && !self.file.truncated && self.shortened_text.is_none()
    }
}

pub(super) fn save_text(editor: &Content, original: &Preview) -> String {
    let mut text = editor.text();
    if let Some(source) = &original.text {
        if source.starts_with('\u{feff}') {
            text.insert(0, '\u{feff}');
        }
        // New lines and pasted text may use the host's native line ending.
        let (crlf, lf) = (source.matches("\r\n").count(), source.matches('\n').count());
        if lf > 0 && crlf == lf {
            text = text.replace("\r\n", "\n").replace('\n', "\r\n");
        } else if crlf == 0 && lf > 0 {
            text = text.replace("\r\n", "\n");
        }
    }
    text
}

impl Panel {
    pub fn prevent_close(&mut self, path: &std::path::Path) -> bool {
        let draft = self
            .selection
            .iter_mut()
            .find(|s| s.path == path)
            .or_else(|| {
                self.drafts
                    .get_mut(&(self.checkout.clone(), path.to_owned()))
            });
        let Some(draft) = draft.filter(|s| s.modified()) else {
            return false;
        };
        draft
            .editing
            .error
            .get_or_insert_with(|| super::i18n::panels().keep_file.to_owned());
        true
    }

    pub(super) fn park_draft(&mut self) {
        if let Some(selection) = self.selection.take().filter(Selection::modified) {
            self.drafts
                .insert((self.checkout.clone(), selection.path.clone()), selection);
        }
    }

    pub(super) fn selection_for(&mut self, request: u64) -> Option<&mut Selection> {
        self.selection
            .iter_mut()
            .chain(self.drafts.values_mut())
            .find(|s| s.request == request)
    }

    pub fn modified(&self, path: &std::path::Path) -> bool {
        self.selection
            .as_ref()
            .is_some_and(|s| s.path == path && s.modified())
            || self
                .drafts
                .get(&(self.checkout.clone(), path.to_owned()))
                .is_some_and(Selection::modified)
    }

    pub(super) fn save(
        &mut self,
        request: u64,
        session: Source<'_>,
        project: &str,
        overwrite: bool,
    ) -> Task<Message> {
        let Some(selection) = self
            .selection
            .as_mut()
            .filter(|s| s.request == request && s.modified() && s.editing.saving.is_none())
        else {
            return Task::none();
        };
        let (Load::Done(Ok(preview)), Some(editor)) = (&selection.preview, &selection.editor)
        else {
            return Task::none();
        };
        let expected = match (&selection.editing.conflict, overwrite) {
            (Some(conflict), true) => conflict.revision.clone(),
            (None, false) if preview.writable() => {
                let Some(revision) = &preview.file.revision else {
                    return Task::none();
                };
                revision.clone()
            }
            _ => return Task::none(),
        };
        let text = save_text(editor, &preview.file);
        if text.len() > ice_workspace::files::PREVIEW_LIMIT || text.contains('\0') {
            selection.editing.error = Some(super::i18n::panels().save_too_large.into());
            return Task::none();
        }
        selection.editing.saving = Some(text.clone());
        selection.editing.reloading = None;
        selection.editing.error = None;
        selection.editing.confirm_discard = false;
        let path: PathBuf = selection.path.clone();
        // A failed write can also mean denied access or a transport error.
        // Offer overwrite only after reading a different, complete revision.
        let saved = move |result: Result<Message, String>| {
            result.unwrap_or_else(|error| Message::Saved(request, Err(error)))
        };
        match session {
            Source::Local(local) => {
                let files = self.workspace_files(local, project);
                Task::perform(
                    ice_desktop_platform::blocking(move || {
                        let files = WorkspaceFiles(files?.0);
                        match files.save_text(&path, &expected, &text) {
                            Ok(revision) => Ok(Message::Saved(request, Ok(revision))),
                            Err(error) => match files.preview(&path) {
                                Ok(file) if changed(&file, &expected) => {
                                    Ok(Message::Conflict(request, file))
                                }
                                _ => Err(error),
                            },
                        }
                    }),
                    saved,
                )
            }
            Source::Remote { client, thread, .. } => {
                let client = client.clone();
                let read = file_request(project, thread, &path);
                let mut params = read.clone();
                params["text"] = text.into();
                params["expectedRevision"] = expected.clone().into();
                Task::perform(
                    async move {
                        match client.request("workspace.saveFile", params).await {
                            Ok(response) => {
                                let revision = response["revision"]
                                    .as_str()
                                    .ok_or_else(|| "Missing saved file revision".to_owned())?;
                                Ok(Message::Saved(request, Ok(revision.to_owned())))
                            }
                            Err(error) => {
                                let disk = client
                                    .request("workspace.previewFile", read)
                                    .await
                                    .ok()
                                    .and_then(|value| serde_json::from_value(value).ok())
                                    .filter(|file| changed(file, &expected));
                                disk.map(|file| Message::Conflict(request, file))
                                    .ok_or_else(|| error.to_string())
                            }
                        }
                    },
                    saved,
                )
            }
        }
    }
}

fn changed(file: &Preview, expected: &str) -> bool {
    !file.truncated
        && file.text.is_some()
        && file.revision.as_deref().is_some_and(|rev| rev != expected)
}
