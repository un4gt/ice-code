use iced::widget::text_editor::Content;
use iced_graphics::text::{
    cosmic_text::{Buffer, BufferLine, Shaping},
    editor::{Viewport, with_viewport},
};
use std::{
    ops::Range,
    sync::{Arc, Mutex},
};

#[derive(Debug, Clone, Copy, Default)]
pub struct Visible {
    pub top: usize,
    pub bottom: usize,
    pub vertical: f32,
}

#[derive(Clone, Debug, Default)]
pub struct View(Arc<Mutex<Visible>>);

impl View {
    pub fn visible(&self) -> Visible {
        *self.0.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    pub fn load(&self, text: &str, restore: Option<Visible>) -> Content {
        let visible = self.0.clone();
        let mut cached = 0..INITIAL_LINES + 1;
        let viewport = Viewport {
            initial_lines: INITIAL_LINES,
            initial_scroll: restore
                .map(|v| iced_graphics::text::cosmic_text::Scroll::new(v.top, v.vertical, 0.)),
            after_layout: Box::new(move |buffer| {
                let lines = trim(buffer, &mut cached);
                *visible.lock().unwrap_or_else(|poison| poison.into_inner()) = lines;
            }),
        };
        with_viewport(viewport, || Content::with_text(text))
    }
}

const INITIAL_LINES: usize = 60;
const MARGIN_BYTES: usize = 32 * 1024;

pub fn content(text: &str) -> Content {
    View::default().load(text, None)
}

fn trim(buffer: &mut Buffer, cached: &mut Range<usize>) -> Visible {
    let top = buffer.scroll().line;
    let bottom = buffer.layout_runs().last().map_or(top, |run| run.line_i);
    let margin = (bottom.saturating_sub(top) + 1).min(128);
    let mut start = top;
    let mut end = (bottom + 2).min(buffer.lines.len());
    let mut budget = MARGIN_BYTES;
    for i in (top.saturating_sub(margin)..top).rev() {
        let Some(left) = budget.checked_sub(buffer.lines[i].text().len()) else {
            break;
        };
        budget = left;
        start = i;
    }
    budget = MARGIN_BYTES;
    for line in buffer.lines.iter().skip(end).take(margin) {
        let Some(left) = budget.checked_sub(line.text().len()) else {
            break;
        };
        budget = left;
        end += 1;
    }
    // Visit only the part of the previous window that has fallen out of budget.
    for i in cached.start..cached.end.min(buffer.lines.len()) {
        if !(start..end).contains(&i) {
            release(&mut buffer.lines[i]);
        }
    }
    *cached = start..end;
    Visible {
        top,
        bottom,
        vertical: buffer.scroll().vertical,
    }
}

fn release(line: &mut BufferLine) {
    // reset_shaping keeps the allocated glyph vectors as Cached::Unused.
    // iced uses Advanced shaping for all editor lines, including pasted text.
    let mut fresh = BufferLine::new(
        line.text().to_owned(),
        line.ending(),
        line.attrs_list().clone(),
        Shaping::Advanced,
    );
    fresh.set_align(line.align());
    if let Some(metadata) = line.metadata() {
        fresh.set_metadata(metadata);
    }
    *line = fresh;
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced_graphics::text::cosmic_text::{Attrs, FontSystem, Metrics, Scroll};

    #[test]
    fn scrolling_releases_old_layout_but_preserves_text_and_attributes() {
        let mut fonts = FontSystem::new();
        let mut buffer = Buffer::new_empty(Metrics::new(12., 16.));
        buffer.set_size(&mut fonts, None, Some(160.));
        buffer.set_text(
            &mut fonts,
            &"你好\r\n".repeat(500),
            &Attrs::new(),
            Shaping::Advanced,
            None,
        );
        let mut cached = 0..INITIAL_LINES + 1;
        buffer.lines[0].set_metadata(27);
        for line in (0..470).step_by(10) {
            buffer.set_scroll(Scroll::new(line, 0., 0.));
            buffer.shape_until_scroll(&mut fonts, false);
            trim(&mut buffer, &mut cached);
            assert!(
                buffer
                    .lines
                    .iter()
                    .filter(|row| row.layout_opt().is_some())
                    .count()
                    <= 35
            );
            assert!(buffer.lines[line].layout_opt().is_some());
        }
        assert!(buffer.lines[0].layout_opt().is_none());
        assert_eq!(buffer.lines[0].metadata(), Some(27));
        assert_eq!(buffer.lines[0].text(), "你好");
        assert_eq!(buffer.lines[0].ending().as_str(), "\r\n");
    }
}
