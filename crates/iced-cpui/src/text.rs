use crate::paint::rect;
use cosmic_text::{CacheKey, Placement, SwashCache, SwashContent, SwashImage};
use cpui_render::Frame;
use iced_graphics as graphics;
use iced_graphics::core::{Point, Rectangle, Transformation, alignment::Vertical, text::Alignment};
use iced_graphics::text::{self, cache, cosmic_text};
use std::collections::HashMap;

#[cfg(windows)]
type GlyphKey = (CacheKey, [u8; 3], Option<ice_iced_text::Treatment>);
#[cfg(not(windows))]
type GlyphKey = (CacheKey, [u8; 3]);

// Keep the glyph IDs and positions chosen by iced, including spans, editor selection,
// fallback fonts and the embedded icon fonts. CPUI blends the resulting RGBA masks.
pub(super) struct Text {
    layouts: text::Cache,
    glyphs: HashMap<GlyphKey, Option<Glyph>>,
    #[cfg(windows)]
    positions: ice_iced_text::Positions,
    swash: SwashCache,
}

struct Glyph {
    placement: Placement,
    rgba: Vec<u8>,
}

impl Glyph {
    fn from_image(image: SwashImage, [r, g, b]: [u8; 3]) -> Option<Self> {
        let placement = image.placement;
        if placement.width == 0 || placement.height == 0 {
            return None;
        }
        let rgba = match image.content {
            SwashContent::Color => image.data,
            SwashContent::Mask => image
                .data
                .into_iter()
                .flat_map(|coverage| [r, g, b, coverage])
                .collect(),
            SwashContent::SubpixelMask => image
                .data
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|pixel| [r, g, b, pixel[0].max(pixel[1]).max(pixel[2])])
                .collect(),
        };
        Some(Self { placement, rgba })
    }
}

impl Text {
    pub(super) fn new() -> Self {
        Self {
            layouts: text::Cache::new(),
            glyphs: HashMap::new(),
            #[cfg(windows)]
            positions: ice_iced_text::Positions::default(),
            swash: SwashCache::new(),
        }
    }

    pub(super) fn draw(
        &mut self,
        frame: &mut Frame<'_>,
        text: &graphics::Text,
        transform: Transformation,
        clip: Rectangle,
    ) {
        let mut fonts = text::font_system()
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let fonts = fonts.raw();
        let paragraph;
        let editor;
        let raw_buffer;
        let (buffer, position, color, bounds, transform) = match text {
            graphics::Text::Paragraph {
                paragraph: weak,
                position,
                color,
                clip_bounds,
                transformation,
            } => {
                let Some(strong) = weak.upgrade() else { return };
                paragraph = strong;
                (
                    paragraph.buffer(),
                    *position,
                    *color,
                    *clip_bounds,
                    transform * *transformation,
                )
            }
            graphics::Text::Editor {
                editor: weak,
                position,
                color,
                clip_bounds,
                transformation,
            } => {
                let Some(strong) = weak.upgrade() else { return };
                editor = strong;
                (
                    editor.buffer(),
                    *position,
                    *color,
                    *clip_bounds,
                    transform * *transformation,
                )
            }
            graphics::Text::Raw {
                raw,
                transformation,
            } => {
                let Some(strong) = raw.buffer.upgrade() else {
                    return;
                };
                raw_buffer = strong;
                (
                    raw_buffer.as_ref(),
                    raw.position,
                    raw.color,
                    raw.clip_bounds,
                    transform * *transformation,
                )
            }
            graphics::Text::Cached {
                content,
                bounds,
                color,
                size,
                line_height,
                font,
                align_x,
                align_y,
                shaping,
                clip_bounds,
            } => {
                let (_, layout) = self.layouts.allocate(
                    fonts,
                    cache::Key {
                        content,
                        font: *font,
                        size: size.0,
                        line_height: line_height.0,
                        bounds: bounds.size(),
                        shaping: *shaping,
                        align_x: *align_x,
                    },
                );
                let x = match align_x {
                    Alignment::Center => bounds.x - layout.min_bounds.width / 2.0,
                    Alignment::Right => bounds.x - layout.min_bounds.width,
                    _ => bounds.x,
                };
                let y = match align_y {
                    Vertical::Top => bounds.y,
                    Vertical::Center => bounds.y - layout.min_bounds.height / 2.0,
                    Vertical::Bottom => bounds.y - layout.min_bounds.height,
                };
                (
                    &layout.buffer,
                    Point::new(x, y),
                    *color,
                    *clip_bounds,
                    transform,
                )
            }
        };

        let Some(clip) = clip.intersection(&(bounds * transform)) else {
            return;
        };
        let position = position * transform;
        let dpi = frame.scale();
        let scale = transform.scale_factor() * dpi;
        let origin = (position.x * dpi, position.y * dpi);
        let base = color.into_rgba8();
        #[cfg(windows)]
        let treatment = ice_iced_text::Treatment::for_buffer(buffer);

        for line in buffer.layout_runs() {
            let baseline = (line.line_y * scale).round() as i32;
            for glyph in line.glyphs {
                let physical = glyph.physical(origin, scale);
                let [r, g, b, a] = glyph.color_opt.map_or(base, |color| color.as_rgba());
                #[cfg(windows)]
                let treatment = treatment.filter(|_| glyph.color_opt.is_none());
                #[cfg(windows)]
                let physical = if treatment.is_some() {
                    let mut adjusted = physical;
                    self.positions
                        .adjust(glyph, line.text, &mut adjusted, fonts, &mut self.swash);
                    adjusted
                } else {
                    physical
                };
                #[cfg(windows)]
                let key = (physical.cache_key, [r, g, b], treatment);
                #[cfg(not(windows))]
                let key = (physical.cache_key, [r, g, b]);
                let image = self.glyphs.entry(key).or_insert_with(|| {
                    let image = self.swash.get_image_uncached(fonts, physical.cache_key)?;
                    #[cfg(windows)]
                    let image = ice_iced_text::correct_image(image, [r, g, b], treatment);
                    Glyph::from_image(image, [r, g, b])
                });
                let Some(image) = image else { continue };
                let p = image.placement;
                let x = (physical.x + p.left) as f32 / dpi;
                let y = (physical.y + baseline - p.top) as f32 / dpi;
                let opacity = if glyph.color_opt.is_some() {
                    color.a * f32::from(a) / 255.0
                } else {
                    color.a
                };
                frame.with_opacity(opacity, |frame| {
                    frame.pixels((x, y), p.width, p.height, &image.rgba, rect(clip));
                });
            }
        }
    }

    pub(super) fn trim(&mut self) {
        self.layouts.trim();
        if self.glyphs.len() > 16_384 {
            self.glyphs.clear();
        }
    }
}
