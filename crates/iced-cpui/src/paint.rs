use crate::{images::Images, text::Text};
use cpui_render::{Color, ColorStop, Frame, GradientShape, Rect, StrokeStyle};
use graphics::Viewport;
use graphics::core::{self, Background, Font, Gradient, Pixels, Rectangle, renderer::Quad};
use iced_graphics as graphics;
use iced_tiny_skia::{self as skia, Layer};

pub(super) struct Painter {
    target: Option<cpui_render::Renderer>,
    text: Text,
    pub(super) images: Images,
    pub(super) vectors: skia::Renderer,
}

impl Painter {
    pub(super) fn new(font: Font, size: Pixels) -> Self {
        Self {
            target: None,
            text: Text::new(),
            images: Images::default(),
            vectors: skia::Renderer::new(font, size),
        }
    }

    pub(super) fn draw(
        &mut self,
        layers: &[Layer],
        viewport: &Viewport,
        background: core::Color,
    ) -> Result<&[u32], graphics::Error> {
        let size = viewport.physical_size();
        if size.width == 0 || size.height == 0 {
            return Ok(&[]);
        }
        let background = color(background);
        let scale = viewport.scale_factor();
        let screen = Rectangle::with_size(viewport.logical_size());

        // Offscreen targets have a fixed pixel size. Applying DPI as zoom avoids
        // losing a row or column to truncation at fractional display scales.
        let previous = self
            .target
            .as_ref()
            .and_then(cpui_render::Renderer::snapshot);
        if previous.is_none_or(|s| s.width != size.width || s.height != size.height) {
            self.target = Some(
                cpui_render::Renderer::offscreen(
                    size.width as f32,
                    size.height as f32,
                    1.0,
                    background,
                )
                .map_err(|error| graphics::Error::BackendError(error.to_string()))?,
            );
        }
        let target = self
            .target
            .as_mut()
            .ok_or(graphics::Error::NoAvailablePixelFormat)?;
        target.set_zoom(scale);
        target.set_background(background);
        target.set_transparent(background.a < 1.0);

        let drawn = target.draw(|frame| {
            if background.a < 1.0 {
                frame.rect(frame.bounds(), background);
            }
            for layer in layers {
                let Some(clip) = screen.intersection(&layer.bounds) else {
                    continue;
                };
                frame.within(rect(clip), |frame| {
                    for (quad, background) in &layer.quads {
                        draw_quad(frame, quad, background);
                    }
                    for group in &layer.primitives {
                        if let Some(bounds) = clip.intersection(&group.clip_bounds()) {
                            crate::canvas::draw(
                                frame,
                                &mut self.vectors,
                                group.as_slice(),
                                group.transformation(),
                                bounds,
                            );
                        }
                    }
                    for image in &layer.images {
                        self.images.draw(frame, &mut self.vectors, image, clip);
                    }
                    for group in &layer.text {
                        let transform = group.transformation();
                        let bounds = group.clip_bounds();
                        let group_clip = if bounds == Rectangle::INFINITE {
                            clip
                        } else if let Some(bounds) = clip.intersection(&(bounds * transform)) {
                            bounds
                        } else {
                            continue;
                        };
                        for text in group.as_slice() {
                            self.text.draw(frame, text, transform, group_clip);
                        }
                    }
                });
            }
        });
        self.text.trim();
        self.images.trim();
        if !drawn {
            return Err(graphics::Error::BackendError(
                "CPUI frame unavailable".into(),
            ));
        }
        target
            .snapshot()
            .map(|s| s.pixels.as_slice())
            .ok_or(graphics::Error::NoAvailablePixelFormat)
    }
}

pub(super) fn rect(bounds: Rectangle) -> Rect {
    Rect::new(bounds.x, bounds.y, bounds.width, bounds.height)
}

fn color(core::Color { r, g, b, a }: core::Color) -> Color {
    Color { r, g, b, a }
}

fn draw_quad(frame: &mut Frame<'_>, quad: &Quad, background: &Background) {
    let mut bounds = rect(quad.bounds);
    if quad.snap {
        let scale = frame.scale();
        let snap = |x: f32| (x * scale).round() / scale;
        let (x, y) = (snap(bounds.x), snap(bounds.y));
        bounds = Rect::new(x, y, snap(bounds.right()) - x, snap(bounds.bottom()) - y);
    }
    if bounds.w <= 0.0 || bounds.h <= 0.0 {
        return;
    }
    let limit = bounds.w.min(bounds.h) / 2.0;
    let radii = <[f32; 4]>::from(quad.border.radius).map(|radius| radius.clamp(0.0, limit));
    let shadow = quad.shadow;
    if shadow.color.a > 0.0 {
        let area = Rect {
            x: bounds.x + shadow.offset.x,
            ..bounds
        };
        frame.shadow(
            area,
            radii,
            shadow.blur_radius,
            shadow.offset.y,
            color(shadow.color),
            None,
        );
    }
    match background {
        Background::Color(fill) => frame.rounded(bounds, radii, color(*fill)),
        Background::Gradient(Gradient::Linear(gradient)) => {
            let stops: Vec<_> = gradient
                .stops
                .iter()
                .flatten()
                .map(|stop| ColorStop::new(color(stop.color), stop.offset))
                .collect();
            if !stops.is_empty() {
                let shape = GradientShape::Linear(gradient.angle.0.to_degrees());
                frame.fill_gradient(bounds, radii, shape, &stops, frame.bounds());
            }
        }
    }
    let width = quad.border.width.min(limit);
    if width > 0.0 && quad.border.color.a > 0.0 {
        // iced places the entire border inside the quad. CPUI centers strokes on the path.
        let inset = width / 2.0;
        frame.stroke_rounded(
            bounds.inset(inset, inset),
            radii.map(|r| (r - inset).max(0.0)),
            StrokeStyle::new(width),
            color(quad.border.color),
            frame.bounds(),
        );
    }
}
