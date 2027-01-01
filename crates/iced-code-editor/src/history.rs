use iced::widget::text_editor::{Action, Content, Cursor, Edit, LineEnding, Position};
use std::{collections::VecDeque, sync::Arc};

use super::set_cursor;

const MAX_CHANGES: usize = 256;
const MAX_BYTES: usize = 4 * 1024 * 1024;

/// One editor's reversible replacements, in document order within each change.
#[derive(Default)]
pub struct History {
    undo: VecDeque<Change>,
    redo: Vec<Change>,
    length: Option<usize>,
}

struct Change {
    first: usize,
    before: Fragment,
    after: Fragment,
}

struct Fragment {
    cursor: Cursor,
    end: Position,
    text: Arc<String>,
}

impl Fragment {
    fn read(editor: &Content, first: usize, last: usize) -> Self {
        let mut text = String::new();
        let mut column = 0;
        for line in first..=last {
            let Some(row) = editor.line(line) else { break };
            column = row.text.len();
            text.push_str(&row.text);
            if line < last {
                let ending = if row.ending == LineEnding::None {
                    LineEnding::default()
                } else {
                    row.ending
                };
                text.push_str(ending.as_str());
            }
        }
        Self {
            cursor: editor.cursor(),
            end: Position { line: last, column },
            text: Arc::new(text),
        }
    }
}

impl History {
    /// Record only the affected logical lines. A boundary delete can also join two lines.
    pub fn edit(&mut self, editor: &mut Content, action: Action, original_len: usize) -> bool {
        let Action::Edit(ref edit) = action else {
            return false;
        };
        let old_lines = editor.line_count();
        let Cursor {
            position,
            selection,
        } = editor.cursor();
        let other = selection.unwrap_or(position);
        let mut first = position.line.min(other.line);
        let mut last = position.line.max(other.line);
        if position == other {
            match edit {
                Edit::Backspace if position.column == 0 => first = first.saturating_sub(1),
                Edit::Delete => last = (last + 1).min(old_lines.saturating_sub(1)),
                _ => {}
            }
        }
        let before = Fragment::read(editor, first, last);
        editor.perform(action);
        let trailing = old_lines.saturating_sub(last + 1);
        let after = Fragment::read(
            editor,
            first,
            editor.line_count().saturating_sub(trailing + 1),
        );
        if before.text == after.text {
            return false;
        }
        self.length.get_or_insert(original_len);
        self.adjust_size(&before, &after);
        self.redo.clear();
        self.undo.push_back(Change {
            first,
            before,
            after,
        });
        let mut bytes: usize = self.undo.iter().map(Change::bytes).sum();
        while self.undo.len() > MAX_CHANGES || bytes > MAX_BYTES {
            let Some(old) = self.undo.pop_front() else {
                break;
            };
            bytes -= old.bytes();
        }
        true
    }

    fn adjust_size(&mut self, from: &Fragment, to: &Fragment) {
        if let Some(size) = self.length.as_mut() {
            *size = size.saturating_sub(from.text.len()) + to.text.len();
        }
    }

    pub fn restore(&mut self, editor: &mut Content, redo: bool) -> bool {
        let change = if redo {
            self.redo.pop()
        } else {
            self.undo.pop_back()
        };
        let Some(change) = change else { return false };
        let (from, to) = if redo {
            (&change.before, &change.after)
        } else {
            (&change.after, &change.before)
        };
        let start = Position {
            line: change.first,
            column: 0,
        };
        set_cursor(
            editor,
            Cursor {
                position: start,
                selection: (from.end != start).then_some(from.end),
            },
        );
        editor.perform(Action::Edit(Edit::Paste(to.text.clone())));
        set_cursor(editor, to.cursor);
        self.adjust_size(from, to);
        if redo {
            self.undo.push_back(change);
        } else {
            self.redo.push(change);
        }
        true
    }

    pub fn differs(&self, editor: &Content, original: &str) -> bool {
        self.length.is_some_and(|len| len != original.len()) || editor.text() != original
    }
}

impl Change {
    fn bytes(&self) -> usize {
        self.before.text.len() + self.after.text.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_and_redo_preserve_selection_and_multiline_text() {
        let original = "one\n你好\nthree\nfour";
        let mut editor = crate::content(original);
        let mut history = History::default();
        let cursor = Cursor {
            position: Position { line: 2, column: 2 },
            selection: Some(Position { line: 1, column: 3 }),
        };
        editor.move_to(cursor);
        let action = Action::Edit(Edit::Paste(Arc::new("学\n习\n".into())));
        assert!(history.edit(&mut editor, action, original.len()));
        let edited = editor.text();
        assert_eq!(edited, "one\n你学\n习\nree\nfour");
        assert!(history.restore(&mut editor, false));
        assert_eq!(editor.cursor(), cursor);
        assert_eq!(editor.text(), original);
        assert!(history.restore(&mut editor, true));
        assert_eq!(editor.text(), edited);
        assert!(history.edit(&mut editor, Action::Edit(Edit::Backspace), original.len()));
        assert!(history.restore(&mut editor, false));
        assert_eq!(editor.text(), edited);
    }
}
