use std::sync::{
    atomic::{AtomicU64, Ordering},
    mpsc,
};

use alacritty_terminal::{
    Term,
    event::{Event, EventListener, WindowSize},
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point, Side},
    selection::{Selection, SelectionType},
    term::{Config, TermDamage, TermMode},
    vte::ansi::Processor,
};
use ice::terminal::Size;

use super::paint::{Metrics, Palette};

static GENERATION: AtomicU64 = AtomicU64::new(1);

pub(super) struct Grid {
    pub term: Term<Events>,
    parser: Processor,
    events: mpsc::Receiver<Event>,
    pub generation: u64,
    pub lines: Vec<u64>,
    revision: u64,
    pub size: Size,
}

#[derive(Clone)]
pub(super) struct Events(mpsc::Sender<Event>);

impl EventListener for Events {
    fn send_event(&self, event: Event) {
        let _ = self.0.send(event);
    }
}

struct DimensionsOf(Size);

impl Dimensions for DimensionsOf {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        usize::from(self.0.rows)
    }

    fn columns(&self) -> usize {
        usize::from(self.0.cols)
    }
}

const SCROLLBACK_LINES: usize = 3_000;

impl Grid {
    pub(super) fn new(size: Size) -> Self {
        let (events, receiver) = mpsc::channel();
        let config = Config {
            scrolling_history: SCROLLBACK_LINES,
            ..Config::default()
        };
        Self {
            term: Term::new(config, &DimensionsOf(size), Events(events)),
            parser: Processor::new(),
            events: receiver,
            generation: GENERATION.fetch_add(1, Ordering::Relaxed),
            lines: vec![1; usize::from(size.rows)],
            revision: 1,
            size,
        }
    }

    pub(super) fn replay(&mut self, history: &str) {
        self.parser.advance(&mut self.term, history.as_bytes());
        self.events.try_iter().for_each(drop);
        self.damage();
    }

    pub(super) fn has_visible_content(&self) -> bool {
        let content = self.term.renderable_content();
        content
            .display_iter
            .into_iter()
            .any(|cell| !cell.c.is_whitespace() && cell.c != '\0')
    }

    pub(super) fn occupied_top_right(&self, width: f32, height: f32, metrics: Metrics) -> bool {
        let cols = usize::from(self.size.cols);
        let start = cols.saturating_sub((width / metrics.width).ceil() as usize);
        let rows = usize::from(self.size.rows).min((height / metrics.height).ceil() as usize);
        let cursor = self.term.renderable_content().cursor.point;
        for row in 0..rows {
            for col in start..cols {
                let point = self.point(col, row);
                let cell = &self.term.grid()[point.line][point.column];
                if point == cursor || !cell.c.is_whitespace() {
                    return true;
                }
            }
        }
        false
    }

    pub(super) fn feed(&mut self, text: &str, palette: Palette, pixels: Metrics) -> Vec<Vec<u8>> {
        self.parser.advance(&mut self.term, text.as_bytes());
        self.damage();
        self.events
            .try_iter()
            .filter_map(|event| match event {
                Event::PtyWrite(text) => Some(text.into_bytes()),
                Event::ColorRequest(index, format) => {
                    let colors = self.term.renderable_content().colors;
                    Some(format(palette.rgb(colors, index)).into_bytes())
                }
                Event::TextAreaSizeRequest(format) => Some(
                    format(WindowSize {
                        num_lines: self.size.rows,
                        num_cols: self.size.cols,
                        cell_width: pixels.width.round() as u16,
                        cell_height: pixels.height.round() as u16,
                    })
                    .into_bytes(),
                ),
                _ => None,
            })
            .collect()
    }

    pub(super) fn resize(&mut self, size: Size) {
        if self.size != size {
            self.size = size;
            self.term.resize(DimensionsOf(size));
            self.lines.resize(usize::from(size.rows), 0);
            self.invalidate();
        }
    }

    pub(super) fn scroll(&mut self, count: i32) {
        self.term.scroll_display(Scroll::Delta(count));
        self.invalidate();
    }

    pub(super) fn snap_to_bottom(&mut self) {
        if self.term.grid().display_offset() != 0 {
            self.term.scroll_display(Scroll::Bottom);
            self.invalidate();
        }
    }

    pub(super) fn select(&mut self, col: usize, row: usize, side: Side, start: bool) {
        let point = self.point(col, row);
        if start {
            self.term.selection = Some(Selection::new(SelectionType::Simple, point, side));
        } else if let Some(selection) = &mut self.term.selection {
            selection.update(point, side);
        }
        self.invalidate();
    }

    pub(super) fn clear_selection(&mut self) {
        self.term.selection = None;
        self.invalidate();
    }

    pub(super) fn selection(&self) -> Option<String> {
        self.term
            .selection_to_string()
            .filter(|text| !text.is_empty())
    }

    pub(super) fn selected_rows(&self) -> Option<(usize, usize)> {
        let range = self.term.selection.as_ref()?.to_range(&self.term)?;
        let line = |row: i32| {
            self.term
                .grid()
                .history_size()
                .saturating_add_signed(row as isize)
                + 1
        };
        Some((line(range.start.line.0), line(range.end.line.0)))
    }

    pub(super) fn point(&self, col: usize, row: usize) -> Point {
        let offset = self.term.grid().display_offset() as i32;
        Point::new(Line(row as i32 - offset), Column(col))
    }

    pub(super) fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    fn invalidate(&mut self) {
        self.revision += 1;
        self.lines.fill(self.revision);
    }

    fn damage(&mut self) {
        self.revision += 1;
        match self.term.damage() {
            TermDamage::Full => self.lines.fill(self.revision),
            TermDamage::Partial(lines) => {
                for damage in lines {
                    if let Some(line) = self.lines.get_mut(damage.line) {
                        *line = self.revision;
                    }
                }
            }
        }
        self.term.reset_damage();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ice_ui::style::Appearance;

    #[test]
    fn terminal_quote_keeps_the_selected_rows_after_scrolling() -> Result<(), &'static str> {
        let mut grid = Grid::new(Size::default());
        let metrics = Metrics {
            font: None,
            width: 8.,
            height: 20.,
        };
        let palette = || Palette::new(Appearance::Light, Appearance::Light.colors());
        grid.feed("hello\r\nworld", palette(), metrics);
        grid.select(0, 0, Side::Left, true);
        grid.select(4, 1, Side::Right, false);
        let (start, end) = grid.selected_rows().ok_or("no rows")?;
        assert_eq!((start, end), (1, 2));
        let snapshot = ice::prompt_context::Reference::terminal(
            "term-1",
            "shell",
            start,
            end,
            grid.selection().ok_or("no text")?,
        );
        grid.feed(&"\r\nnext".repeat(50), palette(), metrics);
        grid.scroll(10);
        assert_eq!(snapshot.excerpt(), "hello\nworld");
        Ok(())
    }

    #[test]
    fn color_queries_follow_the_current_theme_and_respect_overrides() {
        let osc_rgb = |color: iced::Color| {
            let [r, g, b, _] = color.into_rgba8();
            format!("rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}")
        };
        let mut grid = Grid::new(Size::default());
        let metrics = Metrics {
            font: None,
            width: 8.0,
            height: 20.0,
        };
        let query = "\x1b]11;?\x07\x1b]4;1;?\x07";
        let light_colors = Appearance::Light.colors();
        let light = grid.feed(
            query,
            Palette::new(Appearance::Light, light_colors),
            metrics,
        );
        assert_eq!(
            osc_rgb(light_colors.terminal_background),
            "rgb:fcfc/fcfc/fcfc"
        );
        assert_eq!(
            light.concat(),
            format!(
                "\x1b]11;{}\x07\x1b]4;1;rgb:cfcf/2222/2e2e\x07",
                osc_rgb(light_colors.terminal_background)
            )
            .into_bytes()
        );

        let forest_colors = Appearance::Forest.colors();
        let forest = grid.feed(
            query,
            Palette::new(Appearance::Forest, forest_colors),
            metrics,
        );
        assert_eq!(
            forest.concat(),
            format!(
                "\x1b]11;{}\x07\x1b]4;1;rgb:f4f4/7070/6767\x07",
                osc_rgb(forest_colors.terminal_background)
            )
            .into_bytes()
        );

        let customized = grid.feed(
            "\x1b]11;#123456\x07\x1b]11;?\x07",
            Palette::new(Appearance::Graphite, Appearance::Graphite.colors()),
            metrics,
        );
        assert_eq!(customized.concat(), b"\x1b]11;rgb:1212/3434/5656\x07");
    }
}
