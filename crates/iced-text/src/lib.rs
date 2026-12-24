//! Text rendering shared by the desktop compositor backends.

use iced_graphics::text::{
    Paragraph,
    cosmic_text::{
        Buffer, CacheKey, FontSystem, LayoutGlyph, PhysicalGlyph, SubpixelBin, SwashCache,
        SwashContent, SwashImage,
    },
    paragraph,
};
use std::{
    any::Any,
    cell::{Cell, RefCell},
    collections::HashMap,
};

/// The samples were tuned against the light and dark Mist foregrounds.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Treatment {
    Light,
    Dark,
}

thread_local! {
    static EDITOR: Cell<Option<iced_graphics::text::editor::Weak>> = const { Cell::new(None) };
    static CAPTURING_EDITOR: Cell<bool> = const { Cell::new(false) };
    static ACTIVE: Cell<Option<Treatment>> = const { Cell::new(None) };
    // iced queues paragraph draws and resolves the original buffers later in the same
    // render pass. Keep a weak identity, never a copy of the text or the shaped glyphs.
    static PARAGRAPHS: RefCell<HashMap<*const Buffer, (paragraph::Weak, Treatment)>> =
        RefCell::new(HashMap::new());
}

/// Iced's TextEditor owns its scroll position privately. Borrow the actual
/// shaped viewport during this draw so gutters never have to simulate scrolling.
pub fn capture_editor(draw: impl FnOnce()) -> Option<iced_graphics::text::Editor> {
    struct Restore(bool, Option<iced_graphics::text::editor::Weak>);
    impl Drop for Restore {
        fn drop(&mut self) {
            CAPTURING_EDITOR.set(self.0);
            EDITOR.set(self.1.take());
        }
    }
    let _restore = Restore(CAPTURING_EDITOR.replace(true), EDITOR.take());
    draw();
    EDITOR.take()?.upgrade()
}

pub fn record_editor(value: &dyn Any) {
    if CAPTURING_EDITOR.get()
        && let Some(editor) = value.downcast_ref::<iced_graphics::text::Editor>()
    {
        EDITOR.set(Some(editor.downgrade()));
    }
}

impl Treatment {
    pub fn draw(self, draw: impl FnOnce()) {
        struct Restore(Option<Treatment>);
        impl Drop for Restore {
            fn drop(&mut self) {
                ACTIVE.set(self.0);
            }
        }
        let _restore = Restore(ACTIVE.replace(Some(self)));
        draw();
    }

    pub fn for_buffer(buffer: &Buffer) -> Option<Self> {
        PARAGRAPHS.with_borrow(|entries| {
            let (weak, treatment) = entries.get(&std::ptr::from_ref(buffer))?;
            let paragraph = weak.upgrade()?;
            std::ptr::eq(paragraph.buffer(), buffer).then_some(*treatment)
        })
    }

    pub fn percent(self) -> u8 {
        match self {
            Self::Light => 25,
            Self::Dark => 8,
        }
    }

    /// Apply the same monochrome alpha curve as the WGPU shader, before
    /// premultiplication. Color glyphs and independent span colors bypass it.
    pub fn correct(self, mask: &mut [u8], [r, g, b]: [u8; 3]) {
        let brightness = (0.30 * f32::from(r) + 0.59 * f32::from(g) + 0.11 * f32::from(b)) / 255.0;
        let contrast = (4.0 * (0.75 - brightness)).clamp(0.0, 1.0);
        let strength = f32::from(self.percent()) / 100.0;
        // GPUI / Windows Terminal grayscale coefficients at gamma 1.8.
        let u = 65536.0 / 65025.0;
        let v = 256.0 / 255.0;
        let slope = 0.1469 * u * brightness - 0.8911 * v;
        let intercept = 1.4644 * u * brightness - 0.3234 * v;
        for value in mask {
            if *value == 0 || *value == 255 {
                continue;
            }
            let a = f32::from(*value) / 255.0;
            let t = a * (1.0 + contrast) / (1.0 + a * contrast);
            let corrected = t + t * (1.0 - t) * (slope * t + intercept);
            *value = ((a + strength * (corrected - a)) * 255.0).round() as u8;
        }
    }
}

/// Called by iced_renderer while the originating widget is still drawing.
pub fn record_paragraph(value: &dyn Any) {
    let Some(paragraph) = value.downcast_ref::<Paragraph>() else {
        return;
    };
    let key = std::ptr::from_ref(paragraph.buffer());
    PARAGRAPHS.with_borrow_mut(|entries| {
        if let Some(treatment) = ACTIVE.get() {
            entries.insert(key, (paragraph.downgrade(), treatment));
        } else if !entries.is_empty() {
            entries.remove(&key);
        }
    });
}

pub fn begin_frame() {
    PARAGRAPHS.with_borrow_mut(HashMap::clear);
}

pub fn correct_image(
    mut image: SwashImage,
    rgb: [u8; 3],
    treatment: Option<Treatment>,
) -> SwashImage {
    if let Some(treatment) = treatment
        && matches!(image.content, SwashContent::Mask)
    {
        treatment.correct(&mut image.data, rgb);
    }
    image
}

/// Cache only scalar scores. The renderer owns glyph images and the atlas.
#[derive(Debug, Default, Clone)]
pub struct Positions {
    scores: HashMap<CacheKey, f64>,
}

impl Positions {
    pub fn adjust(
        &mut self,
        glyph: &LayoutGlyph,
        text: &str,
        physical: &mut PhysicalGlyph,
        fonts: &mut FontSystem,
        swash: &mut SwashCache,
    ) {
        if glyph.x_offset != 0.0 || glyph.y_offset != 0.0 || !glyph.cache_key_flags.is_empty() {
            return;
        }
        let Some(cluster) = text.get(glyph.start..glyph.end) else {
            return;
        };
        let mut chars = cluster.chars();
        if !matches!(chars.next(), Some('\u{4e00}'..='\u{9fff}')) || chars.next().is_some() {
            return;
        }
        if self.scores.len() >= 16_384 {
            self.scores.clear();
        }
        let original = physical.cache_key;
        let mut best = 0.0;
        let pixel = physical.x;
        for shift in [0.0, -0.25, 0.25] {
            let (carry, x_bin) = SubpixelBin::new(original.x_bin.as_float() + shift);
            let key = CacheKey { x_bin, ..original };
            let score = *self.scores.entry(key).or_insert_with(|| {
                swash
                    .get_image_uncached(fonts, key)
                    .as_ref()
                    .map_or(0.0, edge_score)
            });
            if score > best {
                best = score;
                physical.x = pixel + carry;
                physical.cache_key = key;
            }
        }
    }
}

fn edge_score(image: &SwashImage) -> f64 {
    let width = image.placement.width as usize;
    if width == 0 || !matches!(image.content, SwashContent::Mask) {
        return 0.0;
    }
    let mut ink = 0u64;
    let mut edges = 0u64;
    for row in image.data.chunks_exact(width) {
        let mut previous = 0u8;
        for &sample in row {
            ink += u64::from(sample);
            edges += u64::from(sample.abs_diff(previous)).pow(2);
            previous = sample;
        }
        edges += u64::from(previous).pow(2);
    }
    edges as f64 / ink.max(1) as f64
}
