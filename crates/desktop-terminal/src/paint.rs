use std::sync::{Arc, OnceLock};

use alacritty_terminal::{
    term::{cell::Flags, color::Colors},
    vte::ansi::{Color as Ansi, CursorShape, NamedColor, Rgb},
};
use cosmic_text::{
    Align, Attrs, Buffer, Family, FontSystem, Metrics as TextMetrics, Shaping, Style, Weight, Wrap,
};
use iced::{
    Border, Color, Point, Rectangle, Renderer,
    advanced::{
        graphics::text::{Raw, Renderer as _, font_system},
        renderer::{Quad, Renderer as _},
    },
};

use super::grid::Grid;
use ice_ui::style::{Appearance, Colors as ThemeColors};

pub(super) const FONT_SIZE: f32 = 14.0;
pub(super) const INSET: f32 = 8.0;

fn terminal_font_family(fonts: &FontSystem, preferred: Option<&'static str>) -> Family<'static> {
    if let Some(name) = preferred {
        return Family::Name(name);
    }
    static FAMILY: OnceLock<Family<'static>> = OnceLock::new();
    *FAMILY.get_or_init(|| {
        // Resolve a concrete installed monospace font once so cosmic-text never
        // falls back to scanning the entire system fonts directory for "Noto Sans Mono"
        // on the UI thread (especially on Windows).
        #[cfg(windows)]
        const CANDIDATES: &[&str] = &[
            "CaskaydiaCove Nerd Font Mono",
            "CaskaydiaMono Nerd Font Mono",
            "Cascadia Mono NF",
            "Cascadia Code NF",
            "JetBrainsMono Nerd Font Mono",
            "JetBrainsMono NF",
            "MesloLGM Nerd Font Mono",
            "MesloLGS NF",
            "Hack Nerd Font Mono",
            "FiraCode Nerd Font Mono",
            "Cascadia Mono",
            "Cascadia Code",
            "Consolas",
            "Geist Mono",
            "Lucida Console",
        ];
        #[cfg(not(windows))]
        const CANDIDATES: &[&str] = &[
            "CaskaydiaCove Nerd Font Mono",
            "JetBrainsMono Nerd Font Mono",
            "MesloLGM Nerd Font Mono",
            "MesloLGS NF",
            "Hack Nerd Font Mono",
            "FiraCode Nerd Font Mono",
            "Geist Mono",
            "JetBrains Mono",
            "DejaVu Sans Mono",
        ];

        let db = fonts.db();
        for candidate in CANDIDATES {
            if db.faces().any(|face| {
                face.families
                    .iter()
                    .any(|(name, _)| name.eq_ignore_ascii_case(candidate))
            }) {
                return Family::Name(candidate);
            }
        }
        Family::Monospace
    })
}

struct Symbol {
    family: Family<'static>,
    size: f32,
    offset: f32,
}

// Private-use code points are shared by unrelated symbol sets on Windows.
// Only bypass normal fallback when an installed Nerd Font has the glyph.
fn terminal_symbol(fonts: &mut FontSystem, c: char, available: f32) -> Option<Symbol> {
    if !matches!(c, '\u{e000}'..='\u{f8ff}' | '\u{f0000}'..='\u{ffffd}') {
        return None;
    }
    static FACES: OnceLock<Vec<(String, cosmic_text::fontdb::ID)>> = OnceLock::new();
    let faces = FACES.get_or_init(|| {
        let mut faces: Vec<_> = fonts
            .db()
            .faces()
            .filter(|face| face.weight == Weight::NORMAL && face.style == Style::Normal)
            .filter_map(|face| {
                let name = &face.families.first()?.0;
                let nerd =
                    name.contains("Nerd Font") || name.split_whitespace().any(|word| word == "NF");
                (nerd && (face.monospaced || name == "Symbols Nerd Font"))
                    .then(|| (name.clone(), face.id))
            })
            .collect();
        faces.sort_by_key(|(name, _)| match name.as_str() {
            "Symbols Nerd Font Mono" => 0,
            "Symbols Nerd Font" => 1,
            _ => 2,
        });
        faces
    });
    for (name, id) in faces {
        let Some(font) = fonts.get_font(*id, Weight::NORMAL) else {
            continue;
        };
        let face = font.as_swash();
        let glyph = face.charmap().map(c);
        if glyph == 0 {
            continue;
        }
        let metrics = face.glyph_metrics(&[]).scale(FONT_SIZE);
        let advance = metrics.advance_width(glyph);
        // Symbols Nerd Font Mono centers even narrow glyphs in a full em.
        // Reclaim that padding before shrinking a branch icon next to text.
        let padding = if name == "Symbols Nerd Font Mono" {
            metrics.lsb(glyph).max(0.0)
        } else {
            0.0
        };
        let scale = (available / (advance - 2.0 * padding).max(1.0)).min(1.0);
        return Some(Symbol {
            family: Family::Name(name),
            size: FONT_SIZE * scale,
            offset: ((available - advance * scale) / 2.0).min(0.0),
        });
    }
    None
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Metrics {
    pub font: Option<&'static str>,
    pub width: f32,
    pub height: f32,
}

impl Metrics {
    pub(super) fn measure(font: Option<&'static str>) -> Self {
        let height = 20.0;
        let mut fonts = font_system()
            .write()
            .unwrap_or_else(|error| error.into_inner());
        let fonts = fonts.raw();
        let family = terminal_font_family(fonts, font);
        let mut buffer = Buffer::new(fonts, TextMetrics::new(FONT_SIZE, height));
        buffer.set_text(
            fonts,
            "0",
            &Attrs::new().family(family),
            Shaping::Basic,
            None,
        );
        let width = buffer
            .layout_runs()
            .next()
            .map_or(8.0, |line| line.line_w)
            .max(1.0);
        Metrics {
            font,
            width,
            height,
        }
    }

    pub(super) fn grid(self, bounds: Rectangle) -> ice::terminal::Size {
        ice::terminal::Size {
            cols: (((bounds.width - 2.0 * INSET) / self.width).floor() as u16).clamp(1, 1000),
            rows: (((bounds.height - 2.0 * INSET) / self.height).floor() as u16).clamp(1, 500),
        }
    }

    fn band(self, origin: Point, row: usize, from: usize, to: usize) -> Rectangle {
        Rectangle {
            x: origin.x + from as f32 * self.width,
            y: origin.y + row as f32 * self.height,
            width: (to - from) as f32 * self.width,
            height: self.height,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Palette {
    foreground: Color,
    pub background: Color,
    selection: Color,
    cursor: Color,
    ansi: &'static [u32; 16],
}

impl Palette {
    pub(super) fn new(appearance: Appearance, colors: ThemeColors) -> Self {
        const LIGHT_ANSI: [u32; 16] = [
            0x251d24, 0xa13527, 0x087762, 0x765600, 0x245da4, 0x843d79, 0x096b7c, 0x59515a,
            0x716670, 0xb33140, 0x137440, 0x895d00, 0x145dba, 0x8034a0, 0x007281, 0x473c46,
        ];
        const DARK_ANSI: [u32; 16] = [
            0x20262b, 0xe16975, 0x7bbd91, 0xd8b66d, 0x79a8e2, 0xc08fdb, 0x72bdc1, 0xdce2e9,
            0x65717d, 0xf08b95, 0x9cd4ad, 0xebcf8e, 0xa2c3f1, 0xd4abea, 0x92d4da, 0xf5f7fa,
        ];

        Self {
            foreground: colors.terminal_foreground,
            background: colors.terminal_background,
            selection: colors.terminal_selection,
            cursor: colors.terminal_cursor,
            ansi: match appearance {
                Appearance::Light => &LIGHT_ANSI,
                Appearance::Graphite | Appearance::Forest => &DARK_ANSI,
            },
        }
    }

    pub(super) fn rgb(self, colors: &Colors, index: usize) -> Rgb {
        if let Some(color) = colors[index] {
            return color;
        }
        let color = match index {
            0..=15 => {
                let n = self.ansi[index];
                Color::from_rgb8((n >> 16) as u8, (n >> 8) as u8, n as u8)
            }
            16..=231 => {
                let n = index - 16;
                let component = |part| {
                    if part == 0 {
                        0u8
                    } else {
                        (55 + 40 * part) as u8
                    }
                };
                Color::from_rgb8(component(n / 36), component(n / 6 % 6), component(n % 6))
            }
            232..=255 => {
                let value = (8 + (index - 232) * 10) as u8;
                Color::from_rgb8(value, value, value)
            }
            n if n == NamedColor::Background as usize => self.background,
            n if n == NamedColor::Cursor as usize => self.cursor,
            _ => self.foreground,
        };
        let [r, g, b, _] = color.into_rgba8();
        Rgb { r, g, b }
    }

    fn color(self, colors: &Colors, code: Ansi) -> Color {
        let Rgb { r, g, b } = match code {
            Ansi::Spec(color) => color,
            Ansi::Named(index) => self.rgb(colors, index as usize),
            Ansi::Indexed(index) => self.rgb(colors, usize::from(index)),
        };
        Color::from_rgb8(r, g, b)
    }
}

#[derive(Default)]
pub(super) struct Cache {
    generation: u64,
    palette: Option<Palette>,
    metrics: Option<Metrics>,
    rows: Vec<Row>,
}

#[derive(Default)]
struct Row {
    revision: u64,
    background: Vec<Band>,
    underlines: Vec<Band>,
    strikes: Vec<Band>,
    text: Vec<TextRun>,
}

struct TextRun {
    x: f32,
    buffer: Arc<Buffer>,
}

struct Band {
    from: usize,
    to: usize,
    color: Color,
}

pub(super) struct View {
    pub bounds: Rectangle,
    pub clip: Rectangle,
    pub palette: Palette,
    pub metrics: Metrics,
    pub focused: bool,
}

impl Band {
    fn add(bands: &mut Vec<Self>, col: usize, color: Color) {
        if let Some(last) = bands.last_mut()
            && last.to == col
            && last.color == color
        {
            last.to += 1;
        } else {
            bands.push(Self {
                from: col,
                to: col + 1,
                color,
            });
        }
    }
}

impl Cache {
    pub(super) fn draw(&mut self, renderer: &mut Renderer, grid: &Grid, view: View) {
        let View {
            bounds,
            clip,
            palette,
            metrics,
            focused,
        } = view;
        if self.generation != grid.generation
            || self.palette != Some(palette)
            || self.metrics != Some(metrics)
        {
            self.rows.clear();
            self.generation = grid.generation;
            self.palette = Some(palette);
            self.metrics = Some(metrics);
        }
        self.rows.resize_with(grid.lines.len(), Row::default);
        let display = grid.term.renderable_content();
        let background = palette.color(display.colors, Ansi::Named(NamedColor::Background));
        let origin = Point::new(bounds.x + INSET, bounds.y + INSET);
        if self
            .rows
            .iter()
            .zip(&grid.lines)
            .any(|(row, revision)| row.revision != *revision)
        {
            let mut fonts = font_system()
                .write()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for (line, (row, revision)) in self.rows.iter_mut().zip(&grid.lines).enumerate() {
                if row.revision != *revision {
                    *row = Row::shape(grid, line, *revision, palette, metrics, fonts.raw());
                }
            }
        }
        renderer.with_layer(clip, |renderer| {
            quad(renderer, bounds, background);
            for (line, row) in self.rows.iter().enumerate() {
                let top = metrics.band(origin, line, 0, usize::from(grid.size.cols));
                if top.y >= clip.y + clip.height {
                    break;
                }
                for band in &row.background {
                    quad(
                        renderer,
                        metrics.band(origin, line, band.from, band.to),
                        band.color,
                    );
                }
                for run in &row.text {
                    renderer.fill_raw(Raw {
                        buffer: Arc::downgrade(&run.buffer),
                        position: Point::new(top.x + run.x, top.y),
                        color: palette.foreground,
                        clip_bounds: clip,
                    });
                }
                for (bands, offset) in [
                    (&row.underlines, metrics.height - 3.0),
                    (&row.strikes, metrics.height / 2.0),
                ] {
                    for band in bands {
                        let mut rectangle = metrics.band(origin, line, band.from, band.to);
                        rectangle.y += offset;
                        rectangle.height = 1.0;
                        quad(renderer, rectangle, band.color);
                    }
                }
            }
            let cursor = display.cursor;
            if let Some(mut rectangle) = cursor_bounds(grid, bounds, metrics) {
                let color = palette.color(display.colors, Ansi::Named(NamedColor::Cursor));
                match cursor.shape {
                    CursorShape::Beam => rectangle.width = 2.0,
                    CursorShape::Underline => {
                        rectangle.y += rectangle.height - 2.0;
                        rectangle.height = 2.0;
                    }
                    _ => {}
                }
                if cursor.shape == CursorShape::HollowBlock || !focused {
                    renderer.fill_quad(
                        Quad {
                            bounds: rectangle,
                            border: Border {
                                color,
                                width: 1.0,
                                ..Border::default()
                            },
                            ..Quad::default()
                        },
                        Color::TRANSPARENT,
                    );
                } else {
                    quad(
                        renderer,
                        rectangle,
                        if cursor.shape == CursorShape::Block {
                            Color { a: 0.45, ..color }
                        } else {
                            color
                        },
                    );
                }
            }
        });
    }
}

impl Row {
    fn shape(
        grid: &Grid,
        line: usize,
        revision: u64,
        palette: Palette,
        metrics: Metrics,
        fonts: &mut FontSystem,
    ) -> Self {
        let mut row = Self {
            revision,
            ..Self::default()
        };
        let display = grid.term.renderable_content();
        let base = palette.color(display.colors, Ansi::Named(NamedColor::Background));
        let mut spans: Vec<(String, Attrs<'static>)> = Vec::new();
        let family = terminal_font_family(fonts, metrics.font);
        let mut start = 0.0;
        for col in 0..usize::from(grid.size.cols) {
            let point = grid.point(col, line);
            let cell = &grid.term.grid()[point.line][point.column];
            let mut fg = palette.color(display.colors, cell.fg);
            let mut bg = palette.color(display.colors, cell.bg);
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if display
                .selection
                .as_ref()
                .is_some_and(|selected| selected.contains(point))
            {
                bg = palette.selection;
                fg = palette.foreground;
            }
            if cell.flags.contains(Flags::DIM) {
                fg = fg.scale_alpha(0.7);
            }
            if bg != base {
                Band::add(&mut row.background, col, bg);
            }
            if cell
                .flags
                .intersects(Flags::UNDERLINE | Flags::DOUBLE_UNDERLINE)
            {
                Band::add(&mut row.underlines, col, fg);
            }
            if cell.flags.contains(Flags::STRIKEOUT) {
                Band::add(&mut row.strikes, col, fg);
            }
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let [r, g, b, a] = fg.into_rgba8();
            let attrs = Attrs::new()
                .family(family)
                .color(cosmic_text::Color::rgba(r, g, b, a))
                .weight(if cell.flags.contains(Flags::BOLD) {
                    Weight::BOLD
                } else {
                    Weight::NORMAL
                })
                .style(if cell.flags.contains(Flags::ITALIC) {
                    Style::Italic
                } else {
                    Style::Normal
                });
            let hidden = cell.flags.contains(Flags::HIDDEN);
            let extra = cell.zerowidth().unwrap_or_default();
            if !hidden && (!cell.c.is_ascii() || !extra.is_empty()) {
                // Fallback fonts can have different advances. Pin their glyphs to VT cell boundaries.
                row.shape_run(start, &mut spans, metrics, fonts, Shaping::Basic);
                if !cell.c.is_whitespace() {
                    let mut text = String::from(cell.c);
                    text.extend(extra);
                    let x = col as f32 * metrics.width;
                    let space = col + 1 < usize::from(grid.size.cols)
                        && grid.term.grid()[point.line][point.column + 1].c == ' ';
                    let available = if space {
                        2.0 * metrics.width
                    } else {
                        metrics.width
                    };
                    if extra.is_empty()
                        && let Some(symbol) = terminal_symbol(fonts, cell.c, available)
                    {
                        let attrs = attrs
                            .family(symbol.family)
                            .weight(Weight::NORMAL)
                            .style(Style::Normal)
                            .metrics(TextMetrics::new(symbol.size, metrics.height));
                        spans.push((text, attrs));
                        row.shape_run(
                            x + symbol.offset,
                            &mut spans,
                            metrics,
                            fonts,
                            Shaping::Basic,
                        );
                    } else {
                        spans.push((text, attrs));
                        row.shape_run(x, &mut spans, metrics, fonts, Shaping::Advanced);
                    }
                }
                continue;
            }
            let character = if hidden || cell.c.is_ascii_control() {
                ' '
            } else {
                cell.c
            };
            if spans.is_empty() {
                if character == ' ' {
                    continue;
                }
                start = col as f32 * metrics.width;
            }
            if spans.last().is_none_or(|(_, last)| *last != attrs) {
                spans.push((String::new(), attrs));
            }
            let text = &mut spans.last_mut().expect("text span").0;
            text.push(character);
            if hidden && cell.flags.contains(Flags::WIDE_CHAR) {
                text.push(' ');
            }
        }
        row.shape_run(start, &mut spans, metrics, fonts, Shaping::Basic);
        row
    }

    fn shape_run(
        &mut self,
        x: f32,
        spans: &mut Vec<(String, Attrs<'static>)>,
        metrics: Metrics,
        fonts: &mut FontSystem,
        shaping: Shaping,
    ) {
        for (text, _) in spans.iter_mut().rev() {
            text.truncate(text.trim_end().len());
            if !text.is_empty() {
                break;
            }
        }
        if let Some((_, attrs)) = spans.iter().find(|(text, _)| !text.is_empty()) {
            let mut buffer = Buffer::new(fonts, TextMetrics::new(FONT_SIZE, metrics.height));
            buffer.set_wrap(fonts, Wrap::None);
            // A symbol already fitted to the available cells must keep that size.
            if attrs.metrics_opt.is_none() {
                buffer.set_monospace_width(fonts, Some(metrics.width));
            }
            buffer.set_rich_text(
                fonts,
                spans
                    .iter()
                    .map(|(text, attrs)| (text.as_str(), attrs.clone())),
                &Attrs::new().family(attrs.family),
                shaping,
                Some(Align::Left),
            );
            self.text.push(TextRun {
                x,
                buffer: Arc::new(buffer),
            });
        }
        spans.clear();
    }
}

pub(super) fn cursor_bounds(grid: &Grid, bounds: Rectangle, metrics: Metrics) -> Option<Rectangle> {
    let display = grid.term.renderable_content();
    let cursor = display.cursor;
    let row = cursor.point.line.0 + display.display_offset as i32;
    if cursor.shape == CursorShape::Hidden || !(0..i32::from(grid.size.rows)).contains(&row) {
        return None;
    }
    let origin = Point::new(bounds.x + INSET, bounds.y + INSET);
    Some(metrics.band(
        origin,
        row as usize,
        cursor.point.column.0,
        cursor.point.column.0 + 1,
    ))
}

pub(super) fn quad(renderer: &mut Renderer, bounds: Rectangle, color: Color) {
    renderer.fill_quad(
        Quad {
            bounds,
            ..Quad::default()
        },
        color,
    );
}
