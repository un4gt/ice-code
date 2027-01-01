use super::{Load, Message, Panel, PreparedPreview, Selection, Source};
use ice_workspace::files::{LineWindow, WindowRequest};
use iced::{
    Task,
    widget::text_editor::{Action, Cursor, Motion, Position},
};
use serde_json::{Value, json};

pub(super) enum Read {
    Open(usize),
    Adjacent(WindowRequest, String),
    Complete(String),
}

impl Read {
    pub fn configure(self, params: &mut Value) {
        match self {
            Self::Open(anchor_line) => {
                params["window"] = json!(WindowRequest {
                    anchor_line,
                    before: 80,
                    after: 160
                });
            }
            Self::Adjacent(window, version) => {
                params["window"] = json!(window);
                params["expectedWindow"] = version.into();
            }
            Self::Complete(version) => params["expectedWindow"] = version.into(),
        }
    }
}

impl PreparedPreview {
    pub(super) fn offset(&self) -> usize {
        self.window
            .as_ref()
            .map_or(0, |window| window.first.saturating_sub(1))
    }

    fn adjacent(&self, window: &LineWindow, action: &Action, cursor: Cursor) -> Option<Read> {
        let visible = self.view.visible();
        let mut top = visible.top;
        let mut bottom = visible.bottom;
        let forward = match action {
            Action::Scroll { lines } => *lines > 0,
            Action::Move(motion) => {
                top = cursor.position.line;
                bottom = top;
                matches!(
                    motion,
                    Motion::Down | Motion::PageDown | Motion::Right | Motion::DocumentEnd
                )
            }
            _ => return None,
        };
        let request = if forward && window.more_after && window.first + bottom + 32 >= window.last {
            WindowRequest {
                anchor_line: window.last.saturating_add(1),
                before: 112,
                after: 160,
            }
        } else if !forward && window.first > 1 && top <= 32 {
            WindowRequest {
                anchor_line: window.first - 1,
                before: 160,
                after: 112,
            }
        } else {
            return None;
        };
        Some(Read::Adjacent(request, window.version.clone()))
    }
}

impl Selection {
    fn prepared(&self) -> Option<&PreparedPreview> {
        match &self.preview {
            Load::Done(Ok(preview)) => Some(preview),
            _ => None,
        }
    }

    pub(super) fn offset(&self) -> usize {
        self.prepared().map_or(0, PreparedPreview::offset)
    }

    pub(super) fn partial(&self) -> bool {
        self.prepared().is_some_and(|p| p.window.is_some())
    }

    pub(super) fn contains_target(&self, target: Option<(usize, usize)>) -> bool {
        let Some((line, _)) = target else { return true };
        self.prepared().is_some_and(|p| {
            p.window
                .as_ref()
                .is_none_or(|w| (w.first..=w.last).contains(&line))
        })
    }

    fn install_window(&mut self, preview: PreparedPreview) -> Result<(), String> {
        let Some(previous) = self.prepared() else {
            return Ok(());
        };
        let offset = previous.offset();
        let mut visible = previous.view.visible();
        let mut cursor = self.editor.as_ref().map(|ed| ed.cursor());
        let mut offscreen = self.editing.offscreen;
        let next = preview.offset();
        visible.top = (visible.top + offset).saturating_sub(next);
        let last = preview
            .window
            .as_ref()
            .map_or(usize::MAX, |w| w.last - w.first);
        if visible.top > last {
            visible.top = last;
            visible.vertical = 0.;
        }
        let mut editor = preview
            .editor_at(Some(visible))
            .ok_or("Could not load file text")?;
        // The window key is based on file metadata. Also check the actual
        // displayed lines in case a writer preserved both size and timestamps.
        if preview.writable()
            && let Some(page) = &self.editor
            && !(0..page.line_count()).all(|i| {
                page.line(i)
                    .zip(editor.line(offset + i))
                    .is_some_and(|(old, new)| old.text == new.text)
            })
        {
            return Err("File contents changed since the preview was opened.".into());
        }
        let shift = |pos: &mut Position, global: usize| {
            if global < next || global - next >= editor.line_count() {
                pos.line = visible.top.min(editor.line_count().saturating_sub(1));
                pos.column = 0;
            } else {
                pos.line = global - next;
                if let Some(row) = editor.line(pos.line) {
                    pos.column = row.text.floor_char_boundary(pos.column);
                }
            }
        };
        if let Some(cursor) = cursor.as_mut() {
            // Scrolling the caret out of the loaded page must not redirect the
            // next keystroke to an unrelated line.
            let global = offscreen.unwrap_or(Position {
                line: cursor.position.line + offset,
                column: cursor.position.column,
            });
            offscreen =
                (global.line < next || global.line - next >= editor.line_count()).then_some(global);
            cursor.position = global;
            shift(&mut cursor.position, global.line);
            if let Some(anchor) = cursor.selection.as_mut() {
                shift(anchor, anchor.line + offset);
            }
            editor.move_to(*cursor);
        }
        self.editing.offscreen = offscreen;
        self.editor = Some(editor);
        self.preview = Load::Done(Ok(preview));
        Ok(())
    }
}

impl Panel {
    pub(super) fn window_action(
        &mut self,
        message: Message,
        session: Source<'_>,
        project: &str,
    ) -> Task<Message> {
        let Some(selection) = self.selection.as_mut() else {
            return Task::none();
        };
        let (Load::Done(Ok(preview)), Some(editor)) = (&selection.preview, &mut selection.editor)
        else {
            return Task::none();
        };
        let Some(window) = &preview.window else {
            return Task::none();
        };
        if !selection.editing.deferred.is_empty() {
            selection.editing.deferred.push(message);
            return Task::none();
        }
        let Message::EditorAction(_, action) = &message else {
            return Task::none();
        };
        let whole_document = matches!(
            action,
            Action::SelectAll
                | Action::Select(_)
                | Action::Move(Motion::DocumentStart | Motion::DocumentEnd)
        );
        let read = if (window.editable && action.is_edit())
            || (whole_document
                && preview.file.byte_len <= ice_workspace::files::PREVIEW_LIMIT as u64
                && !window.clipped)
        {
            // Never edit a slice. Reapply input to the checked full document, in order.
            selection.editing.deferred.push(message);
            Read::Complete(window.version.clone())
        } else {
            if action.is_edit() {
                return Task::none();
            }
            if !matches!(action, Action::Scroll { .. }) {
                selection.editing.offscreen = None;
            }
            editor.perform(action.clone());
            if selection.editing.page_request.is_some() || editor.cursor().selection.is_some() {
                return Task::none();
            }
            let Some(read) = preview.adjacent(window, action, editor.cursor()) else {
                return Task::none();
            };
            read
        };
        let path = selection.path.clone();
        let request = selection.request;
        self.sequence += 1;
        let sequence = self.sequence;
        selection.editing.page_request = Some(sequence);
        self.load_preview(session, project, path, read, move |result| {
            Message::WindowLoaded(request, sequence, result)
        })
    }

    pub(super) fn finish_window(
        &mut self,
        request: u64,
        sequence: u64,
        result: Result<PreparedPreview, String>,
        session: Source<'_>,
        project: &str,
    ) -> Task<Message> {
        let Some(selection) = self.selection_for(request) else {
            return Task::none();
        };
        if selection.editing.page_request != Some(sequence) {
            return Task::none();
        }
        selection.editing.page_request = None;
        let pending = std::mem::take(&mut selection.editing.deferred);
        let editing = pending
            .iter()
            .any(|m| matches!(m,Message::EditorAction(_,a) if a.is_edit()));
        let result = result.and_then(|preview| {
            if editing && !preview.writable() {
                return Err("This file cannot be edited as a complete document.".into());
            }
            selection.install_window(preview)
        });
        if let Err(error) = result {
            if !editing {
                selection.editing.error = Some(error);
                return Task::none();
            }
            // Recover typed text in a local, copyable draft. This partial document
            // never acquires a write revision, even after an explicit Ctrl+S.
            selection.editing.detached = true;
            selection.editing.error = Some(format!(
                "{error} Copy your changes before reloading this preview."
            ));
        } else {
            selection.editing.error = None;
        }
        let mut tasks = Vec::new();
        for message in pending {
            if matches!(message, Message::Save(_)) {
                tasks.push(self.save(request, session, project, false));
            } else if let Some(selection) = self.selection_for(request) {
                tasks.push(selection.apply(message));
            }
        }
        if let Some(selection) = self.selection_for(request) {
            selection.jump();
        }
        Task::batch(tasks)
    }
}
