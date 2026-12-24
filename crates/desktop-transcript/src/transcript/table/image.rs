//! Lay out the whole table off-screen, including columns outside the viewport.
use std::io;

use cosmic_text::{Align, Attrs, Buffer, Color, FontSystem, Metrics, Shaping, SwashCache, Weight};
use image::{Pixel, Rgb, RgbImage, Rgba};
use pulldown_cmark::Alignment;

use super::export::{Table, too_large};

const PAD_X: u32 = 20;
const PAD_Y: u32 = 12;
const LINE_HEIGHT: u32 = 36;
const MAX_COLUMN: u32 = 768;
const MAX_SIDE: u32 = 8192;

pub(super) fn render(table: &Table) -> io::Result<RgbImage> {
    if table.rows.len() > 140 || table.alignments.len() > 100 {
        return Err(too_large());
    }
    // Clone only the font database. Font shaping and rasterization must not
    // hold the renderer lock while the user continues to interact with Ice.
    let db = iced::advanced::graphics::text::font_system()
        .write()
        .map_err(|_| io::Error::other("Could not access desktop fonts"))?
        .raw()
        .db()
        .clone();
    let mut fonts = FontSystem::new_with_locale_and_db("en-US".to_owned(), db);
    let mut buffer = Buffer::new(&mut fonts, Metrics::new(26.0, LINE_HEIGHT as f32));
    buffer.set_size(&mut fonts, Some(MAX_COLUMN as f32), None);
    let mut widths = vec![40; table.alignments.len()];
    let mut heights = vec![LINE_HEIGHT; table.rows.len()];
    let attrs = |i| Attrs::new().weight(if i == 0 { Weight::BOLD } else { Weight::NORMAL });
    for (i, row) in table.rows.iter().enumerate() {
        for (j, cell) in row.iter().enumerate() {
            buffer.set_text(&mut fonts, &cell.text, &attrs(i), Shaping::Advanced, None);
            let mut lines = 0;
            for run in buffer.layout_runs() {
                widths[j] = widths[j].max(run.line_w.ceil() as u32);
                lines += 1;
            }
            if lines > 1 {
                widths[j] = MAX_COLUMN;
            }
            heights[i] = heights[i].max(lines * LINE_HEIGHT);
        }
    }
    let width = 1 + widths.iter().map(|w| w + 2 * PAD_X + 1).sum::<u32>();
    let height = 1 + heights.iter().map(|h| h + 2 * PAD_Y + 1).sum::<u32>();
    if width > MAX_SIDE || height > MAX_SIDE || width * height > 12_000_000 {
        return Err(too_large());
    }
    let mut pixels = RgbImage::from_pixel(width, height, Rgb([203, 213, 225]));
    let mut cache = SwashCache::new();
    let mut y = 1;
    for (i, row) in table.rows.iter().enumerate() {
        let background = if i == 0 {
            Rgb([241, 245, 249])
        } else {
            Rgb([255, 255, 255])
        };
        let mut x = 1;
        for (j, cell) in row.iter().enumerate() {
            let w = widths[j] + 2 * PAD_X;
            let h = heights[i] + 2 * PAD_Y;
            for py in y..y + h {
                for px in x..x + w {
                    pixels.put_pixel(px, py, background);
                }
            }
            let align = match table.alignments[j] {
                Alignment::Right => Align::Right,
                Alignment::Center => Align::Center,
                _ => Align::Left,
            };
            buffer.set_size(&mut fonts, Some(widths[j] as f32), None);
            buffer.set_text(
                &mut fonts,
                &cell.text,
                &attrs(i),
                Shaping::Advanced,
                Some(align),
            );
            buffer.draw(
                &mut fonts,
                &mut cache,
                Color::rgb(30, 41, 59),
                |dx, dy, _, _, color| {
                    let px = (x + PAD_X).wrapping_add_signed(dx);
                    let py = (y + PAD_Y).wrapping_add_signed(dy);
                    if px >= x && px < x + w && py >= y && py < y + h {
                        let mut pixel = pixels.get_pixel(px, py).to_rgba();
                        pixel.blend(&Rgba(color.as_rgba()));
                        pixels.put_pixel(px, py, pixel.to_rgb());
                    }
                },
            );
            x += w + 1;
        }
        y += heights[i] + 2 * PAD_Y + 1;
    }
    Ok(pixels)
}
