use iced::{
    Element, Fill, Font, Right,
    widget::{column, container, row, scrollable, scrollable::Scrollbar, text},
};

use crate::app::style::Colors;

const MAX_ROWS: usize = 5_000;
const MAX_LINE_BYTES: usize = 8_192;
const LINE_HEIGHT: f32 = 18.0;

pub(in crate::app::workbench) fn view<'a, M: 'a>(
    contents: &'a str,
    colors: Colors,
) -> Element<'a, M> {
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
            Some(prefix @ (b'+' | b'-' | b' ')) if numbers.is_some() => {
                let (old, new) = numbers.as_mut().expect("checked hunk");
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
            }
            _ => (None, None, colors.muted, false),
        };
        let display = if line.len() > MAX_LINE_BYTES {
            format!("{}…", &line[..line.floor_char_boundary(MAX_LINE_BYTES)]).into()
        } else {
            std::borrow::Cow::Borrowed(line)
        };
        rendered = rendered.push(
            container(
                row![
                    number(old, colors),
                    number(new, colors),
                    code(display).color(color)
                ]
                .spacing(9),
            )
            .padding([0, 8])
            .height(LINE_HEIGHT)
            .style(move |_| container::Style {
                background: shaded.then(|| color.scale_alpha(0.11).into()),
                ..Default::default()
            }),
        );
    }
    if lines.next().is_some() {
        rendered = rendered.push(
            container(text("Showing the first 5,000 lines of this patch.").size(12))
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
        .into()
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
        .width(52)
        .color(colors.muted)
}

fn code<'a>(value: impl iced::widget::text::IntoFragment<'a>) -> iced::widget::Text<'a> {
    text(value)
        .font(Font::MONOSPACE)
        .size(12)
        .line_height(iced::widget::text::LineHeight::Absolute(iced::Pixels(
            LINE_HEIGHT,
        )))
        .wrapping(iced::widget::text::Wrapping::None)
}
