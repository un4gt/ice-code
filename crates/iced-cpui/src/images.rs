use crate::paint::rect;
use cpui_render::Frame;
use graphics::Image;
use graphics::core::{
    Color, Rectangle, Renderer, Size, Transformation, image, renderer::Headless, svg,
};
use iced_graphics as graphics;
use iced_tiny_skia as skia;
use std::cell::RefCell;
use std::collections::{HashMap, hash_map::Entry};
use std::sync::Weak;

#[derive(Default)]
pub(super) struct Images(RefCell<HashMap<image::Id, Raster>>);

struct Raster {
    pixels: graphics::image::Buffer,
    reduced: Option<(Size<u32>, Vec<u8>)>,
    allocation: Weak<image::Memory>,
    used: bool,
}

impl Raster {
    fn size(&self) -> Size<u32> {
        Size::new(self.pixels.width(), self.pixels.height())
    }

    fn samples(&mut self, size: Size<u32>) -> &[u8] {
        let source = self.size();
        if size == source {
            return &self.pixels;
        }
        // Downsample in premultiplied space so transparent pixels do not darken
        // the edges. Keep just the last requested thumbnail for this handle.
        if self
            .reduced
            .as_ref()
            .is_some_and(|(cached, _)| *cached != size)
        {
            self.reduced = None;
        }
        let (_, rgba) = self.reduced.get_or_insert_with(|| {
            let pixels = cpui_render::scale_rgba(
                &self.pixels,
                source.width,
                (0, 0, source.width, source.height),
                (size.width, size.height),
            );
            (size, pixels)
        });
        rgba
    }
}

impl Images {
    fn get<'a>(
        entries: &'a mut HashMap<image::Id, Raster>,
        handle: &image::Handle,
    ) -> Result<&'a mut Raster, image::Error> {
        let raster = match entries.entry(handle.id()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let pixels = graphics::image::load(handle)?;
                if pixels.width() == 0 || pixels.height() == 0 {
                    return Err(image::Error::Empty);
                }
                entry.insert(Raster {
                    pixels,
                    reduced: None,
                    allocation: Weak::new(),
                    used: true,
                })
            }
        };
        raster.used = true;
        Ok(raster)
    }

    pub(super) fn load(&self, handle: &image::Handle) -> Result<image::Allocation, image::Error> {
        let mut entries = self.0.borrow_mut();
        let raster = Self::get(&mut entries, handle)?;
        if let Some(allocation) = image::Allocation::upgrade(&raster.allocation) {
            return Ok(allocation);
        }
        // SAFETY: the decoded image is resident. trim keeps it until all allocations are dropped.
        let allocation = unsafe { image::allocate(handle, raster.size()) };
        raster.allocation = allocation.downgrade();
        Ok(allocation)
    }

    pub(super) fn measure(&self, handle: &image::Handle) -> Option<Size<u32>> {
        Some(Self::get(&mut self.0.borrow_mut(), handle).ok()?.size())
    }

    pub(super) fn trim(&mut self) {
        self.0.get_mut().retain(|_, raster| {
            std::mem::take(&mut raster.used) || raster.allocation.strong_count() > 0
        });
    }

    pub(super) fn draw(
        &mut self,
        frame: &mut Frame<'_>,
        vectors: &mut skia::Renderer,
        item: &Image,
        clip: Rectangle,
    ) {
        let (Image::Raster {
            bounds,
            clip_bounds,
            ..
        }
        | Image::Vector {
            bounds,
            clip_bounds,
            ..
        }) = item;
        let Some(clip) = clip.intersection(clip_bounds) else {
            return;
        };
        let Some(visible) = item.bounds().intersection(&clip) else {
            return;
        };
        match item {
            Image::Raster { image, .. } if image.rotation.0 == 0.0 => {
                let Ok(raster) = Self::get(self.0.get_mut(), &image.handle) else {
                    return;
                };
                let source = raster.size();
                let physical = *bounds * frame.scale();
                let size = if image.filter_method == image::FilterMethod::Linear {
                    Size::new(
                        (physical.width.round() as u32).clamp(1, source.width),
                        (physical.height.round() as u32).clamp(1, source.height),
                    )
                } else {
                    source
                };
                let pixels = raster.samples(size);
                let paint = |frame: &mut Frame<'_>| {
                    frame.pixels_scaled(rect(*bounds), size.width, size.height, pixels, rect(clip));
                };
                frame.with_opacity(image.opacity, |frame| {
                    let radii = <[f32; 4]>::from(image.border_radius);
                    if radii.iter().any(|&r| r > 0.0) {
                        let scale = frame.scale();
                        let visible = clip * scale;
                        let area = (
                            visible.x.floor() as i32,
                            visible.y.floor() as i32,
                            (visible.x + visible.width).ceil() as i32,
                            (visible.y + visible.height).ceil() as i32,
                        );
                        frame.within_rounded(rect(*clip_bounds), radii, (0, 0), area, paint);
                    } else {
                        paint(frame);
                    }
                });
            }
            Image::Raster { image, .. } => {
                render_tile(frame, vectors, visible, |renderer| {
                    image::Renderer::draw_image(renderer, image.clone(), *bounds, clip);
                });
            }
            Image::Vector { svg, .. } => {
                render_tile(frame, vectors, visible, |renderer| {
                    svg::Renderer::draw_svg(renderer, svg.clone(), *bounds, clip);
                });
            }
        }
    }
}

// Only rasterize the visible portion of unsupported primitives, then composite it with CPUI.
pub(super) fn render_tile(
    frame: &mut Frame<'_>,
    renderer: &mut skia::Renderer,
    clip: Rectangle,
    draw: impl FnOnce(&mut skia::Renderer),
) {
    let scale = frame.scale();
    let Some(tile) = (clip * scale).snap() else {
        return;
    };
    let origin = (tile.x as f32 / scale, tile.y as f32 / scale);
    renderer.reset(Rectangle::with_size(Size::new(
        tile.width as f32 / scale,
        tile.height as f32 / scale,
    )));
    renderer.with_transformation(Transformation::translate(-origin.0, -origin.1), draw);
    let mut pixels = renderer.screenshot(
        Size::new(tile.width, tile.height),
        scale,
        Color::TRANSPARENT,
    );
    // Iced's software screenshots are premultiplied, CPUI expects straight RGBA.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let alpha = u16::from(pixel[3]);
        if alpha != 0 && alpha != 255 {
            for channel in &mut pixel[..3] {
                *channel = ((u16::from(*channel) * 255 + alpha / 2) / alpha) as u8;
            }
        }
    }
    frame.pixels(origin, tile.width, tile.height, &pixels, rect(clip));
}
