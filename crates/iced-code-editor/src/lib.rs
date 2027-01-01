//! File editor behavior independent of workspaces, transports and application themes.

mod history;
mod viewport;

pub use history::History;
pub use viewport::{View, Visible, content};

use iced::widget::text_editor::{Action, Content, Cursor, Motion, Position};
use unicode_segmentation::UnicodeSegmentation;

/// Convert a one-based file location to iced's zero-based line and UTF-8 column.
pub fn jump(editor: &mut Content, line: usize, column: usize) {
    let line = line
        .saturating_sub(1)
        .min(editor.line_count().saturating_sub(1));
    let Some(row) = editor.line(line) else { return };
    let column = row
        .text
        .grapheme_indices(true)
        .nth(column.saturating_sub(1))
        .map_or(row.text.len(), |(index, _)| index);
    set_cursor(
        editor,
        Cursor {
            position: Position { line, column },
            selection: None,
        },
    );
}

fn set_cursor(editor: &mut Content, cursor: Cursor) {
    // iced's move_to only sets a selection when the target contains one.
    if editor.cursor().selection.is_some() {
        editor.perform(Action::Move(Motion::Left));
    }
    editor.move_to(cursor);
}

pub fn selected_lines(cursor: Cursor) -> Option<std::ops::Range<usize>> {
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
