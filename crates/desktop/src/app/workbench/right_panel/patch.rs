use iced::{
    Color, Element, Fill, Font, Right,
    widget::{Column, column, container, row, scrollable, scrollable::Scrollbar, text},
};

use crate::app::{
    i18n,
    settings::DiffLayout,
    style::{self, Colors, TypeScale},
};

const MAX_ROWS: usize = 5_000;
const MAX_LINE_BYTES: usize = 8_192;
const LINE_HEIGHT: f32 = 18.0;

fn line_height() -> f32 {
    style::scaled(LINE_HEIGHT)
}

pub(in crate::app::workbench) fn view<'a, M: 'a>(
    contents: &'a str,
    colors: Colors,
) -> Element<'a, M> {
    unified(contents, colors).into()
}

fn unified<'a, M: 'a>(contents: &'a str, colors: Colors) -> scrollable::Scrollable<'a, M> {
    let mut numbers = None;
    let mut rendered = column![];
    let mut lines = contents.lines();
    for line in lines.by_ref().take(MAX_ROWS) {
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
        let row_height = line_height();
        let gutter = container(
            row![number(old, colors), number(new, colors)]
                .spacing(6)
                .padding([0, 6])
                .align_y(iced::Center),
        )
        .height(row_height)
        .align_y(iced::Center)
        .style(move |_| container::Style {
            background: Some(colors.surface_subtle.into()),
            ..Default::default()
        });
        rendered = rendered.push(
            container(
                row![
                    gutter,
                    style::hairline_v(colors.border_subtle, row_height),
                    container(code(limited(line)).color(color)).padding([0, 8]),
                ]
                .align_y(iced::Center),
            )
            .height(row_height)
            .align_y(iced::Center)
            .style(move |_| container::Style {
                background: shaded.then(|| color.scale_alpha(0.11).into()),
                ..Default::default()
            }),
        );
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

pub(super) fn with_layout<'a, M: 'a>(
    contents: &'a str,
    layout: DiffLayout,
    colors: Colors,
) -> scrollable::Scrollable<'a, M> {
    match layout {
        DiffLayout::Unified => unified(contents, colors),
        DiffLayout::Split => split_view(contents, colors),
    }
}

fn split_view<'a, M: 'a>(contents: &'a str, colors: Colors) -> scrollable::Scrollable<'a, M> {
    let mut rendered = Column::new();
    let mut numbers: Option<(u64, u64)> = None;
    let mut removed = Vec::new();
    let mut added = Vec::new();
    let mut lines = contents.lines();
    for line in lines.by_ref().take(MAX_ROWS) {
        let prefix = line.as_bytes().first().copied();
        if let Some((old, new)) = &mut numbers {
            match prefix {
                Some(b'-') => {
                    removed.push((*old, line));
                    *old = old.saturating_add(1);
                    continue;
                }
                Some(b'+') => {
                    added.push((*new, line));
                    *new = new.saturating_add(1);
                    continue;
                }
                _ => {}
            }
        }
        rendered = split_changes(rendered, &mut removed, &mut added, colors);
        match (prefix, &mut numbers) {
            (Some(b' '), Some((old, new))) => {
                rendered = rendered.push(row![
                    split_cell(Some((*old, line)), colors.text, false, colors),
                    split_cell(Some((*new, line)), colors.text, false, colors),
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
    rendered = split_changes(rendered, &mut removed, &mut added, colors);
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

fn split_changes<'a, M: 'a>(
    mut column: Column<'a, M>,
    removed: &mut Vec<(u64, &'a str)>,
    added: &mut Vec<(u64, &'a str)>,
    colors: Colors,
) -> Column<'a, M> {
    let count = removed.len().max(added.len());
    let mut old = removed.drain(..);
    let mut new = added.drain(..);
    for _ in 0..count {
        column = column.push(row![
            split_cell(old.next(), colors.danger, true, colors),
            split_cell(new.next(), colors.success, true, colors),
        ]);
    }
    column
}

fn split_cell<'a, M: 'a>(
    line: Option<(u64, &'a str)>,
    ink: Color,
    shaded: bool,
    colors: Colors,
) -> Element<'a, M> {
    let (number_value, value) = line.map_or((None, ""), |(number, value)| (Some(number), value));
    let row_height = line_height();
    let gutter = container(number(number_value, colors))
        .padding([0, 6])
        .height(row_height)
        .align_y(iced::Center)
        .style(move |_| container::Style {
            background: Some(colors.surface_subtle.into()),
            ..Default::default()
        });
    container(
        row![
            gutter,
            style::hairline_v(colors.border_subtle, row_height),
            container(code(limited(value)).color(ink)).padding([0, 6]),
        ]
        .align_y(iced::Center),
    )
    .height(row_height)
    .align_y(iced::Center)
    .width(Fill)
    .clip(true)
    .style(move |_| container::Style {
        background: (shaded && line.is_some()).then(|| ink.scale_alpha(0.11).into()),
        ..Default::default()
    })
    .into()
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
        .width(style::scaled(40.0))
        .color(colors.faint)
}

fn code<'a>(value: impl iced::widget::text::IntoFragment<'a>) -> iced::widget::Text<'a> {
    text(value)
        .font(Font::MONOSPACE)
        .size(style::scaled(TypeScale::MONO))
        .line_height(iced::widget::text::LineHeight::Absolute(iced::Pixels(
            line_height(),
        )))
        .wrapping(iced::widget::text::Wrapping::None)
}
