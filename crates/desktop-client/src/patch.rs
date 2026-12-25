use iced::{
    Color, Element, Fill, Font, Right,
    widget::{Column, column, container, row, scrollable, scrollable::Scrollbar, text},
};

use crate::{
    i18n,
    preferences::DiffLayout,
    style::{self, Colors},
};

const MAX_ROWS: usize = 5_000;
const MAX_LINE_BYTES: usize = 8_192;
const LINE_HEIGHT: f32 = 18.0;

fn line_height() -> f32 {
    style::scaled(LINE_HEIGHT)
}

/// Split view places paired removals and additions on the same row.
pub fn first_match_offset(contents: &str, needle: &str, layout: DiffLayout) -> f32 {
    let needle = needle.trim().to_lowercase();
    if needle.is_empty() {
        return 0.0;
    }
    let mut rows: usize = 0;
    let (mut removed, mut added) = (0, 0);
    let mut in_hunk = false;
    for line in contents.lines().take(MAX_ROWS) {
        let row = match line.as_bytes().first() {
            Some(b'-') if in_hunk => {
                removed += 1;
                rows + removed - 1
            }
            Some(b'+') if in_hunk => {
                added += 1;
                rows + added - 1
            }
            _ => {
                rows += removed.max(added) + 1;
                (removed, added) = (0, 0);
                if line.starts_with("diff --git ") {
                    in_hunk = false;
                } else if line.starts_with('@') {
                    in_hunk = layout == DiffLayout::Split && hunk_start(line).is_some();
                }
                rows - 1
            }
        };
        if line.to_lowercase().contains(&needle) {
            return row.saturating_sub(2) as f32 * line_height();
        }
    }
    0.0
}

#[derive(Clone, Copy, Debug)]
pub struct Line {
    pub index: usize,
    pub number: u64,
    pub old: bool,
    pub split: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct Selection {
    pub first: Line,
    pub last: Line,
}

impl Selection {
    pub fn new(a: Line, b: Line) -> Self {
        if a.index <= b.index {
            Self { first: a, last: b }
        } else {
            Self { first: b, last: a }
        }
    }

    pub fn includes(&self, index: usize, old: bool) -> bool {
        (self.first.index..=self.last.index).contains(&index)
            && (!self.first.split || self.first.old != self.last.old || self.first.old == old)
    }

    pub fn label(&self) -> String {
        let format_line =
            |line: Line| format!("{}{}", if line.old { "-" } else { "+" }, line.number);
        if self.first.index == self.last.index {
            format_line(self.first)
        } else {
            format!("{} to {}", format_line(self.first), format_line(self.last))
        }
    }
}

pub struct Interaction<M> {
    pub selected: Option<Selection>,
    pub event: fn(Line, bool) -> M,
}

fn interactive<'a, M: Clone + 'a>(
    body: Element<'a, M>,
    line: Option<Line>,
    interaction: Option<&Interaction<M>>,
    colors: Colors,
) -> Element<'a, M> {
    let (Some(line), Some(interaction)) = (line, interaction) else {
        return body;
    };
    let selected = interaction
        .selected
        .is_some_and(|s| s.includes(line.index, line.old));
    let body = container(body).style(move |_| container::Style {
        background: selected.then(|| colors.accent.scale_alpha(0.23).into()),
        ..Default::default()
    });
    iced::widget::mouse_area(body)
        .interaction(iced::mouse::Interaction::Text)
        .on_press((interaction.event)(line, true))
        .on_release((interaction.event)(line, false))
        .into()
}

pub fn view<'a, M: Clone + 'a>(contents: &'a str, colors: Colors) -> Element<'a, M> {
    unified(contents, colors, None).into()
}

fn unified<'a, M: Clone + 'a>(
    contents: &'a str,
    colors: Colors,
    interaction: Option<&Interaction<M>>,
) -> scrollable::Scrollable<'a, M> {
    let mut numbers = None;
    let mut rendered = column![];
    let mut lines = contents.lines();
    for (index, line) in lines.by_ref().take(MAX_ROWS).enumerate() {
        if line.starts_with("diff --git ") {
            numbers = None;
        }
        let (old, new, color, shaded) = match line.as_bytes().first() {
            Some(b'@') => {
                numbers = hunk_start(line);
                (None, None, colors.accent, true)
            }
            Some(prefix @ (b'+' | b'-' | b' ')) => {
                if let Some((old, new)) = numbers.as_mut() {
                    let left = (*prefix != b'+').then_some(*old);
                    let right = (*prefix != b'-').then_some(*new);
                    *old = old.saturating_add(u64::from(left.is_some()));
                    *new = new.saturating_add(u64::from(right.is_some()));
                    let color = match prefix {
                        b'+' => colors.success,
                        b'-' => colors.danger,
                        _ => colors.text,
                    };
                    (left, right, color, *prefix != b' ')
                } else {
                    (None, None, colors.muted, false)
                }
            }
            _ => (None, None, colors.muted, false),
        };
        let target = new.or(old).map(|number| Line {
            index,
            number,
            old: new.is_none(),
            split: false,
        });
        rendered = rendered.push(interactive(
            container(
                row![
                    number(old, colors),
                    number(new, colors),
                    code(limited(line)).color(color)
                ]
                .spacing(9),
            )
            .padding([0, 8])
            .height(line_height())
            .style(move |_| container::Style {
                background: shaded.then(|| color.scale_alpha(0.11).into()),
                ..Default::default()
            })
            .into(),
            target,
            interaction,
            colors,
        ));
    }
    if lines.next().is_some() {
        rendered = rendered.push(
            container(
                style::ui_text(i18n::panels().patch_first_5000_lines).size(style::scaled(12.0)),
            )
            .padding([6, 12]),
        );
    }
    let bar = Scrollbar::new().width(6).scroller_width(4);
    scrollable(rendered)
        .direction(scrollable::Direction::Both {
            vertical: bar,
            horizontal: bar,
        })
        .width(Fill)
        .height(Fill)
}

pub fn with_layout<'a, M: Clone + 'a>(
    contents: &'a str,
    layout: DiffLayout,
    colors: Colors,
) -> scrollable::Scrollable<'a, M> {
    with_selection(contents, layout, colors, None)
}

pub fn with_selection<'a, M: Clone + 'a>(
    contents: &'a str,
    layout: DiffLayout,
    colors: Colors,
    interaction: Option<Interaction<M>>,
) -> scrollable::Scrollable<'a, M> {
    match layout {
        DiffLayout::Unified => unified(contents, colors, interaction.as_ref()),
        DiffLayout::Split => split_view(contents, colors, interaction.as_ref()),
    }
}

fn split_view<'a, M: Clone + 'a>(
    contents: &'a str,
    colors: Colors,
    interaction: Option<&Interaction<M>>,
) -> scrollable::Scrollable<'a, M> {
    let mut rendered = Column::new();
    let mut numbers: Option<(u64, u64)> = None;
    let mut removed = Vec::new();
    let mut added = Vec::new();
    let mut lines = contents.lines();
    for (index, line) in lines.by_ref().take(MAX_ROWS).enumerate() {
        let target = |number, old| Line {
            number,
            old,
            index,
            split: true,
        };
        let prefix = line.as_bytes().first().copied();
        if let Some((old, new)) = &mut numbers {
            match prefix {
                Some(b'-') => {
                    removed.push((target(*old, true), line));
                    *old = old.saturating_add(1);
                    continue;
                }
                Some(b'+') => {
                    added.push((target(*new, false), line));
                    *new = new.saturating_add(1);
                    continue;
                }
                _ => {}
            }
        }
        rendered = split_changes(rendered, &mut removed, &mut added, colors, interaction);
        match (prefix, &mut numbers) {
            (Some(b' '), Some((old, new))) => {
                rendered = rendered.push(row![
                    split_cell(
                        Some((target(*old, true), line)),
                        colors.text,
                        false,
                        colors,
                        interaction
                    ),
                    split_cell(
                        Some((target(*new, false), line)),
                        colors.text,
                        false,
                        colors,
                        interaction
                    ),
                ]);
                *old = old.saturating_add(1);
                *new = new.saturating_add(1);
            }
            _ => {
                if line.starts_with("diff --git ") {
                    numbers = None;
                }
                if prefix == Some(b'@') {
                    numbers = hunk_start(line);
                }
                let color = if prefix == Some(b'@') {
                    colors.accent
                } else {
                    colors.muted
                };
                rendered =
                    rendered.push(container(code(limited(line)).color(color)).padding([0, 8]));
            }
        }
    }
    rendered = split_changes(rendered, &mut removed, &mut added, colors, interaction);
    if lines.next().is_some() {
        rendered = rendered.push(
            container(
                style::ui_text(i18n::panels().patch_first_5000_lines).size(style::scaled(12.0)),
            )
            .padding([6, 12]),
        );
    }
    scrollable(rendered.width(Fill)).width(Fill).height(Fill)
}

fn split_changes<'a, M: Clone + 'a>(
    mut column: Column<'a, M>,
    removed: &mut Vec<(Line, &'a str)>,
    added: &mut Vec<(Line, &'a str)>,
    colors: Colors,
    interaction: Option<&Interaction<M>>,
) -> Column<'a, M> {
    let count = removed.len().max(added.len());
    let mut old = removed.drain(..);
    let mut new = added.drain(..);
    for _ in 0..count {
        column = column.push(row![
            split_cell(old.next(), colors.danger, true, colors, interaction),
            split_cell(new.next(), colors.success, true, colors, interaction),
        ]);
    }
    column
}

fn split_cell<'a, M: Clone + 'a>(
    line: Option<(Line, &'a str)>,
    ink: Color,
    shaded: bool,
    colors: Colors,
    interaction: Option<&Interaction<M>>,
) -> Element<'a, M> {
    let (number_value, value) = line.map_or((None, ""), |(line, value)| (Some(line.number), value));
    interactive(
        container(
            row![
                number(number_value, colors),
                code(limited(value)).color(ink)
            ]
            .spacing(8),
        )
        .height(line_height())
        .width(Fill)
        .padding([0, 5])
        .clip(true)
        .style(move |_| container::Style {
            background: (shaded && line.is_some()).then(|| ink.scale_alpha(0.11).into()),
            ..Default::default()
        })
        .into(),
        line.map(|(target, _)| target),
        interaction,
        colors,
    )
}

fn limited(line: &str) -> std::borrow::Cow<'_, str> {
    if line.len() > MAX_LINE_BYTES {
        format!("{}…", &line[..line.floor_char_boundary(MAX_LINE_BYTES)]).into()
    } else {
        line.into()
    }
}

fn hunk_start(line: &str) -> Option<(u64, u64)> {
    let mut parts = line.strip_prefix("@@ ")?.split_ascii_whitespace();
    let old = parts.next()?.strip_prefix('-')?;
    let new = parts.next()?.strip_prefix('+')?;
    Some((
        old.split(',').next()?.parse().ok()?,
        new.split(',').next()?.parse().ok()?,
    ))
}

fn number<'a>(value: Option<u64>, colors: Colors) -> iced::widget::Text<'a> {
    code(value.map_or_else(String::new, |value| value.to_string()))
        .align_x(Right)
        .width(style::scaled(52.0))
        .color(colors.muted)
}

fn code<'a>(value: impl iced::widget::text::IntoFragment<'a>) -> iced::widget::Text<'a> {
    text(value)
        .font(Font::MONOSPACE)
        .size(style::scaled(12.0))
        .line_height(iced::widget::text::LineHeight::Absolute(iced::Pixels(
            line_height(),
        )))
        .wrapping(iced::widget::text::Wrapping::None)
}
