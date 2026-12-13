use super::{Message, file_mention::FileMention};
use crate::app::style::mix_color;
use ice::provider::inventory::Skill;
use iced::{
    Border, Center, Color, Element, Fill, Font, Pixels, Size, Theme,
    advanced::{
        graphics::text::Editor as LayoutEditor,
        text::{
            Editor as _,
            editor::{Cursor, Direction, Position},
            highlighter::PlainText,
        },
    },
    color,
    widget::{
        Space, container, pin, responsive, row, stack, text,
        text_editor::{Action, Content, Edit, Motion},
        tooltip,
    },
};
use std::{cell::RefCell, ops::Deref};

// Reserve horizontal space in the shaped editor buffer so the overlaid skill
// pill (icon + gap + horizontal padding + full display label) never clips.
const SKILL_PREFIX: &str = "\u{2003}\u{2005}";
const SKILL_SUFFIX: &str = "\u{2002}";

#[derive(Default)]
pub(super) struct DraftText {
    content: Content,
    marks: Vec<Mark>,
    clicked_mark: Option<Position>,
    // iced's Content hides its shaped buffer. Keep the same layout for chip hit testing.
    layout: Option<RefCell<LayoutEditor>>,
}

struct Mark {
    start: Position,
    length: usize,
    kind: MarkKind,
}

pub(super) struct SkillMention {
    name: String,
    label: String,
    description: String,
}

impl SkillMention {
    pub(super) fn from_skill(skill: Skill) -> Self {
        let display = format_skill_display_name(&skill)
            .replace(char::is_control, " ")
            .trim()
            .to_owned();
        let label = if display.is_empty() {
            skill.name.replace(char::is_control, " ")
        } else {
            display
        };
        let description = skill
            .description
            .or(skill.short_description)
            .unwrap_or_else(|| skill.name.clone());
        Self {
            name: skill.name,
            label,
            description,
        }
    }

    pub(super) fn display_length(&self) -> usize {
        SKILL_PREFIX.len() + self.label.len() + SKILL_SUFFIX.len()
    }

    fn display_text(&self) -> String {
        format!("{SKILL_PREFIX}{}{SKILL_SUFFIX}", self.label)
    }

    fn editor_text(&self) -> String {
        format!("{SKILL_PREFIX}{}{SKILL_SUFFIX} ", self.label)
    }

    fn source(&self) -> String {
        format!("${}", self.name)
    }
}

enum MarkKind {
    Skill(SkillMention),
    File(FileMention),
}

impl Mark {
    fn end(&self) -> Position {
        Position {
            column: self.start.column + self.length,
            ..self.start
        }
    }

    fn contains(&self, pos: Position) -> bool {
        self.start.line == pos.line
            && self.start.column < pos.column
            && pos.column < self.end().column
    }
}

impl Deref for DraftText {
    type Target = Content;
    fn deref(&self) -> &Content {
        &self.content
    }
}

fn key(p: Position) -> (usize, usize) {
    (p.line, p.column)
}

impl DraftText {
    pub(super) fn insert_skill(&mut self, start: Position, skill: Skill) {
        let mention = SkillMention::from_skill(skill);
        self.perform_edit_or_motion(Action::Edit(Edit::Paste(std::sync::Arc::new(
            mention.editor_text(),
        ))));
        self.add_mark(Mark {
            start,
            length: mention.display_length(),
            kind: MarkKind::Skill(mention),
        });
    }

    fn add_mark(&mut self, mark: Mark) {
        let index = self
            .marks
            .partition_point(|m| key(m.start) < key(mark.start));
        self.marks.insert(index, mark);
        if self.layout.is_none() {
            let mut layout = LayoutEditor::with_text(&self.content.text());
            layout.move_to(self.cursor());
            self.layout = Some(RefCell::new(layout));
        }
    }

    pub(super) fn commits_mention(&self, action: &Action) -> bool {
        match action {
            Action::Edit(Edit::Paste(value)) if value.contains('$') => true,
            Action::Edit(Edit::Enter) | Action::Edit(Edit::Insert(' ' | '\t')) => {
                let pos = self.cursor().position;
                !self.at_mark_end()
                    && self.line(pos.line).is_some_and(|line| {
                        line.text
                            .get(..pos.column)
                            .and_then(|s| s.rsplit(char::is_whitespace).next())
                            .is_some_and(|word| word.starts_with('$') && word.len() > 1)
                    })
            }
            _ => false,
        }
    }

    pub(super) fn resolve(&mut self, skills: &[Skill]) {
        let mut cursor = self.cursor();
        let mut additions = Vec::new();
        for (line, content) in self.lines().enumerate() {
            let mut column = 0;
            for chunk in content.text.split_inclusive(char::is_whitespace) {
                let word = chunk.trim_end();
                let start = Position { line, column };
                column += chunk.len();
                if let Some(name) = word.strip_prefix('$')
                    && !self
                        .marks
                        .iter()
                        .any(|m| m.start == start || m.contains(start))
                    && let Some(skill) = skills
                        .iter()
                        .find(|s| s.enabled && s.user_invocable != Some(false) && s.name == name)
                {
                    additions.push((start, word.len(), skill.clone()));
                }
            }
        }
        if additions.is_empty() {
            return;
        }
        // Replace from right to left so earlier token positions remain valid while
        // existing marks to the right shift automatically via perform_edit_or_motion.
        for (start, raw_len, skill) in additions.into_iter().rev() {
            let mention = SkillMention::from_skill(skill);
            let display = mention.display_text();
            let display_len = mention.display_length();
            let end = Position {
                line: start.line,
                column: start.column + raw_len,
            };
            self.move_to(Cursor {
                position: start,
                selection: Some(end),
            });
            self.perform_edit_or_motion(Action::Edit(Edit::Paste(std::sync::Arc::new(display))));
            self.add_mark(Mark {
                start,
                length: display_len,
                kind: MarkKind::Skill(mention),
            });
            let adjust = |pos: &mut Position| {
                if pos.line != start.line {
                    return;
                }
                if pos.column >= end.column {
                    pos.column = pos.column - raw_len + display_len;
                } else if pos.column > start.column {
                    if pos.column - start.column < end.column - pos.column {
                        pos.column = start.column;
                    } else {
                        pos.column = start.column + display_len;
                    }
                }
            };
            adjust(&mut cursor.position);
            if let Some(anchor) = &mut cursor.selection {
                adjust(anchor);
            }
        }
        if let Some(anchor) = cursor.selection {
            let (from, to) = if key(anchor) <= key(cursor.position) {
                (Direction::Left, Direction::Right)
            } else {
                (Direction::Right, Direction::Left)
            };
            cursor.selection = Some(self.snap(anchor, Some(from)));
            cursor.position = self.snap(cursor.position, Some(to));
        } else {
            cursor.position = self.snap(cursor.position, None);
        }
        self.move_to(cursor);
    }

    pub(super) fn at_mark_end(&self) -> bool {
        let pos = self.cursor().position;
        self.marks.iter().any(|m| m.end() == pos)
    }

    pub(super) fn move_to(&mut self, cursor: Cursor) {
        // iced's move_to only replaces the selection when given an anchor.
        if cursor.selection.is_none() && self.cursor().selection.is_some() {
            self.apply(Action::Move(Motion::Left));
        }
        self.content.move_to(cursor);
        if let Some(layout) = &mut self.layout {
            layout.get_mut().move_to(cursor);
        }
    }

    fn apply(&mut self, action: Action) {
        if let Some(layout) = &mut self.layout {
            layout.get_mut().perform(action.clone());
        }
        self.content.perform(action);
    }

    pub(super) fn perform(&mut self, action: Action) {
        if let Action::Edit(Edit::Paste(value)) = &action
            && let Some((visible, files)) = FileMention::parse_paste(value)
        {
            let cursor = self.cursor();
            let start = cursor
                .selection
                .filter(|p| key(*p) < key(cursor.position))
                .unwrap_or(cursor.position);
            self.perform_edit_or_motion(Action::Edit(Edit::Paste(std::sync::Arc::new(visible))));
            for (mut position, file) in files {
                if position.line == 0 {
                    position.column += start.column;
                }
                position.line += start.line;
                self.add_mark(Mark {
                    start: position,
                    length: file.display_length(),
                    kind: MarkKind::File(file),
                });
            }
            return;
        }
        self.perform_edit_or_motion(action);
    }

    pub(super) fn prompt(&self) -> String {
        self.expand_mentions(&self.content.text(), Position { line: 0, column: 0 })
    }

    pub(super) fn restore(&mut self, original: Self) {
        if self.text().is_empty() {
            *self = original;
            return;
        }
        let prefix = original.text();
        if prefix.is_empty() {
            return;
        }
        let mut cursor = self.cursor();
        self.move_to(Cursor {
            position: Position { line: 0, column: 0 },
            selection: None,
        });
        self.perform_edit_or_motion(Action::Edit(Edit::Paste(format!("{prefix}\n").into())));
        let added_lines = self.cursor().position.line;
        for mark in original.marks {
            self.add_mark(mark);
        }
        cursor.position.line += added_lines;
        if let Some(anchor) = &mut cursor.selection {
            anchor.line += added_lines;
        }
        self.move_to(cursor);
    }

    pub(super) fn append_file(&mut self, path: String) {
        let line = self.line_count().saturating_sub(1);
        let (column, needs_space) = self
            .line(line)
            .map(|last| {
                (
                    last.text.len(),
                    last.text.chars().last().is_some_and(|c| !c.is_whitespace()),
                )
            })
            .unwrap_or_default();
        self.move_to(Cursor {
            position: Position { line, column },
            selection: None,
        });
        if needs_space {
            self.perform(Action::Edit(Edit::Insert(' ')));
        }
        self.insert_file(self.cursor().position, path);
    }

    pub(super) fn append_text(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        let line = self.line_count().saturating_sub(1);
        let (column, needs_space) = self
            .line(line)
            .map(|last| {
                (
                    last.text.len(),
                    last.text.chars().last().is_some_and(|c| !c.is_whitespace()),
                )
            })
            .unwrap_or_default();
        self.move_to(Cursor {
            position: Position { line, column },
            selection: None,
        });
        if needs_space {
            self.perform(Action::Edit(Edit::Insert(' ')));
        }
        self.perform_edit_or_motion(Action::Edit(Edit::Paste(std::sync::Arc::new(text))));
    }

    pub(super) fn insert_file(&mut self, start: Position, path: String) {
        let file = FileMention::new(path);
        self.perform_edit_or_motion(Action::Edit(Edit::Paste(std::sync::Arc::new(
            file.editor_text(),
        ))));
        self.add_mark(Mark {
            start,
            length: file.display_length(),
            kind: MarkKind::File(file),
        });
    }

    pub(super) fn selected_source(&self) -> Option<String> {
        let cursor = self.cursor();
        let anchor = cursor.selection?;
        let (start, end) = if key(anchor) <= key(cursor.position) {
            (anchor, cursor.position)
        } else {
            (cursor.position, anchor)
        };
        if self
            .marks
            .iter()
            .any(|m| key(start) <= key(m.start) && key(m.end()) <= key(end))
        {
            Some(self.expand_mentions(&self.content.selection()?, start))
        } else {
            None
        }
    }

    fn expand_mentions(&self, visible: &str, start: Position) -> String {
        let mut result = String::with_capacity(visible.len());
        let mut marks = self.marks[self.marks.partition_point(|m| key(m.start) < key(start))..]
            .iter()
            .peekable();
        for (i, (range, ending)) in cosmic_text::LineIter::new(visible).enumerate() {
            let line = &visible[range];
            let offset = if i == 0 { start.column } else { 0 };
            let mut copied = 0;
            while let Some(m) = marks.next_if(|m| m.start.line == start.line + i) {
                let source = match &m.kind {
                    MarkKind::File(file) => file.source(),
                    MarkKind::Skill(skill) => skill.source(),
                };
                let end = m.end().column - offset;
                if end > line.len() {
                    break;
                }
                result.push_str(&line[copied..m.start.column - offset]);
                result.push_str(&source);
                copied = end;
            }
            result.push_str(&line[copied..]);
            result.push_str(ending.as_str());
        }
        result
    }

    fn perform_edit_or_motion(&mut self, action: Action) {
        if self.marks.is_empty() {
            self.content.perform(action);
            return;
        }
        if let Some(start) = self.clicked_mark.take()
            && action == Action::SelectWord
            && let Some(mark) = self.marks.iter().find(|m| m.start == start)
        {
            self.move_to(Cursor {
                position: mark.end(),
                selection: Some(start),
            });
            return;
        }
        let before = self.cursor();
        if let Action::Edit(edit) = &action {
            if matches!(edit, Edit::Indent | Edit::Unindent) {
                let old: Vec<_> = self
                    .marks
                    .iter()
                    .map(|m| self.indentation(m.start.line))
                    .collect();
                self.apply(action);
                for (i, width) in old.into_iter().enumerate() {
                    let mark = &self.marks[i];
                    let new = self.indentation(mark.start.line);
                    self.marks[i].start.column = mark.start.column + new - width;
                }
                return;
            }
            if before.selection.is_none() {
                let adjacent = self.marks.iter().find(|m| match edit {
                    Edit::Backspace => m.end() == before.position,
                    Edit::Delete => m.start == before.position,
                    _ => false,
                });
                if let Some(m) = adjacent {
                    self.move_to(Cursor {
                        position: m.start,
                        selection: Some(m.end()),
                    });
                }
            }
            self.replace(action);
            return;
        }
        self.apply(action.clone());
        if matches!(action, Action::SelectWord | Action::SelectLine) {
            // The native word/line selection stores its anchor, not the expanded endpoints.
            if let Some(selected) = self.content.selection() {
                self.apply(Action::Move(Motion::Left));
                let start = self.cursor().position;
                let mut end = start;
                for c in selected.chars() {
                    match c {
                        '\n' => {
                            end.line += 1;
                            end.column = 0;
                        }
                        _ => end.column += c.len_utf8(),
                    }
                }
                self.move_to(Cursor {
                    position: self.snap(end, Some(Direction::Right)),
                    selection: Some(self.snap(start, Some(Direction::Left))),
                });
            }
            return;
        }
        let mut cursor = self.cursor();
        let direction = match action {
            Action::Move(m) | Action::Select(m) => Some(m.direction()),
            Action::Drag(_) => cursor.selection.map(|anchor| {
                if key(anchor) < key(cursor.position) {
                    Direction::Right
                } else {
                    Direction::Left
                }
            }),
            _ => None,
        };
        if matches!(action, Action::Click(_)) {
            self.clicked_mark = self
                .marks
                .iter()
                .find(|m| m.contains(cursor.position))
                .map(|m| m.start);
        }
        let snapped = self.snap(cursor.position, direction);
        if snapped != cursor.position {
            cursor.position = snapped;
            self.move_to(cursor);
        }
    }

    fn indentation(&self, line: usize) -> usize {
        self.line(line).map_or(0, |l| {
            l.text.len() - l.text.trim_start_matches([' ', '\t']).len()
        })
    }

    fn snap(&self, pos: Position, dir: Option<Direction>) -> Position {
        let Some(mark) = self.marks.iter().find(|m| m.contains(pos)) else {
            return pos;
        };
        match dir {
            Some(Direction::Left) => mark.start,
            Some(Direction::Right) => mark.end(),
            None if pos.column - mark.start.column < mark.end().column - pos.column => mark.start,
            None => mark.end(),
        }
    }

    fn replace(&mut self, action: Action) {
        let cursor = self.cursor();
        let anchor = cursor.selection.unwrap_or(cursor.position);
        let (mut start, mut end) = if key(anchor) < key(cursor.position) {
            (anchor, cursor.position)
        } else {
            (cursor.position, anchor)
        };
        let delete_forward = start == end && matches!(action, Action::Edit(Edit::Delete));
        let old_length = self.line(end.line).map_or(0, |l| l.text.len());
        let lines = self.line_count();
        self.apply(action);
        let after = self.cursor().position;
        if key(after) < key(start) {
            start = after; // Backspace, including joining with the preceding line.
        }
        if delete_forward {
            if lines > self.line_count() {
                end = Position {
                    line: end.line + 1,
                    column: 0,
                };
            } else if let Some(line) = self.line(end.line) {
                end.column += old_length.saturating_sub(line.text.len());
            }
        }
        self.marks.retain_mut(|m| {
            if key(m.end()) <= key(start) {
                return true;
            }
            if key(m.start) < key(end) {
                return false;
            }
            if m.start.line == end.line {
                m.start.column = after.column + (m.start.column - end.column);
            }
            m.start.line = after.line + (m.start.line - end.line);
            true
        });
        if self.marks.is_empty() {
            self.layout = None;
        }
    }

    pub(super) fn chips(
        &self,
        font: Font,
        size: f32,
        line_height: f32,
        padding: [f32; 2],
        max_height: f32,
    ) -> Element<'_, Message> {
        responsive(move |bounds| {
            let Some(layout) = &self.layout else {
                return Space::new().into();
            };
            let mut layout = layout.borrow_mut();
            let [top, left] = padding;
            let inner = Size::new(
                (bounds.width - left * 2.0).max(0.0),
                (bounds.height.min(max_height) - top * 2.0).max(0.0),
            );
            layout.update(
                inner,
                font,
                Pixels(size),
                Pixels(line_height).into(),
                Default::default(),
                &mut PlainText,
            );
            let mut layers = stack![Space::new().width(Fill).height(Fill)];
            for run in layout.buffer().layout_runs() {
                for mark in self.marks.iter().filter(|m| m.start.line == run.line_i) {
                    let start = cosmic_text::Cursor::new(run.line_i, mark.start.column);
                    let end = cosmic_text::Cursor::new(run.line_i, mark.end().column);
                    let Some((x, width)) = run.highlight(start, end) else {
                        continue;
                    };
                    if width <= 0.0 {
                        continue;
                    }
                    let y = (run.line_top + 1.0).max(0.0);
                    let bottom = (run.line_top + run.line_height - 1.0).min(inner.height);
                    if bottom <= y {
                        continue;
                    }
                    let (chip, description): (Element<'_, Message>, &str) = match &mark.kind {
                        MarkKind::Skill(skill) => {
                            let label_start = mark.start.column + SKILL_PREFIX.len();
                            let label_end = mark.end().column.saturating_sub(SKILL_SUFFIX.len());
                            let mut seg_start = usize::MAX;
                            let mut seg_end = 0usize;
                            for glyph in run.glyphs {
                                if glyph.start >= mark.start.column
                                    && glyph.end <= mark.end().column
                                {
                                    seg_start = seg_start.min(glyph.start);
                                    seg_end = seg_end.max(glyph.end);
                                }
                            }
                            if seg_start < seg_end
                                && (seg_end <= label_start || seg_start >= label_end)
                            {
                                continue;
                            }
                            let segment = if seg_start < seg_end {
                                let slice_start = seg_start.max(label_start);
                                let slice_end = seg_end.min(label_end);
                                self.line(run.line_i)
                                    .and_then(|line| {
                                        line.text.get(slice_start..slice_end).map(str::to_owned)
                                    })
                                    .unwrap_or_default()
                            } else {
                                skill.label.clone()
                            };
                            let show_icon = seg_start == usize::MAX || seg_start <= label_start;
                            let mut content = row![].spacing(3).align_y(Center);
                            if show_icon {
                                content =
                                    content.push(shadcn_iced::icon::lucide::BOX.sized(size * 0.84));
                            }
                            content = content.push(
                                text(segment)
                                    .size(size)
                                    .font(font)
                                    .wrapping(text::Wrapping::None),
                            );
                            let pill = container(content)
                                .width(width + 2.0)
                                .height(bottom - y)
                                .align_y(Center)
                                .padding([0, 3])
                                .clip(true)
                                .style(skill_pill_container_style);
                            (pill.into(), skill.description.as_str())
                        }
                        MarkKind::File(file) => {
                            let chip = container(Space::new())
                                .width(width + 2.0)
                                .height(bottom - y)
                                .style(|theme: &Theme| {
                                    let accent = shadcn_iced::tokens(theme).palette.primary;
                                    container::Style {
                                        background: Some(accent.scale_alpha(0.10).into()),
                                        border: Border {
                                            radius: 5.0.into(),
                                            color: accent.scale_alpha(0.22),
                                            width: 0.5,
                                        },
                                        ..Default::default()
                                    }
                                });
                            let element: Element<'_, Message> = if let Some(glyph) =
                                run.glyphs.iter().find(|g| g.start == mark.start.column)
                            {
                                stack![
                                    chip,
                                    pin(shadcn_iced::icon::lucide::FILE.sized(size * 0.85))
                                        .x(glyph.x - x)
                                        .y(((bottom - y - size) * 0.5).max(0.0))
                                ]
                                .into()
                            } else {
                                chip.into()
                            };
                            (element, file.path())
                        }
                    };
                    layers = layers.push(pin(hint(chip, description)).x(left + x - 1.0).y(top + y));
                }
            }
            layers.into()
        })
        .into()
    }
}

pub(in crate::app::workbench) fn skill_pill_palette(dark: bool, shell: Color) -> (Color, Color) {
    let ink = if dark {
        color!(0xc4b5fd)
    } else {
        color!(0x7c3aed)
    };
    let background = mix_color(shell, ink, if dark { 0.14 } else { 0.08 });
    (background, ink)
}

fn skill_pill_container_style(theme: &Theme) -> container::Style {
    let dark = theme.extended_palette().is_dark;
    let shell = if dark {
        shadcn_iced::tokens(theme).palette.card
    } else {
        Color::WHITE
    };
    let (background, ink) = skill_pill_palette(dark, shell);
    container::Style {
        background: Some(background.into()),
        text_color: Some(ink),
        border: Border {
            radius: 6.0.into(),
            color: Color::TRANSPARENT,
            width: 0.0,
        },
        ..Default::default()
    }
}

pub(in crate::app::workbench) fn format_skill_display_name(skill: &Skill) -> String {
    if let Some(display) = skill
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        return display.to_owned();
    }
    let formatted: Vec<String> = skill
        .name
        .split(['-', '_', ' '])
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => {
                    let mut word = String::new();
                    word.extend(first.to_uppercase());
                    word.push_str(chars.as_str());
                    word
                }
                None => String::new(),
            }
        })
        .collect();
    if formatted.is_empty() {
        skill.name.clone()
    } else {
        formatted.join(" ")
    }
}

pub(super) fn hint<'a>(
    trigger: impl Into<Element<'a, Message>>,
    description: &'a str,
) -> Element<'a, Message> {
    tooltip(
        trigger,
        container(text(description).size(12))
            .padding([5, 8])
            .max_width(400)
            .style(ice_ui::tooltip::style),
        tooltip::Position::Top,
    )
    .gap(4)
    .padding(8)
    .snap_within_viewport(true)
    .style(shadcn_iced::popover::style)
    .into()
}

#[cfg(test)]
mod tests;
