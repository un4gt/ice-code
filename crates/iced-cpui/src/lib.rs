//! CPUI software backend for iced 0.14. The same scene is used for windows and screenshots.
mod canvas;
mod compositor;
mod images;
mod paint;
mod text;

pub use compositor::Compositor;

use core::{image, renderer, svg};
use graphics::core::{
    self, Background, Color, Font, Pixels, Point, Rectangle, Size, Transformation,
};
use graphics::text::{Editor, Paragraph};
use graphics::{Viewport, geometry};
use iced_graphics as graphics;
use iced_tiny_skia as skia;

pub(crate) const BACKEND: &str = "cpui";

pub struct Renderer {
    // Reuse iced's software display list, including its Canvas cache and weak text references.
    // Only the recording methods are used. CPUI consumes the resulting layers directly.
    scene: skia::Renderer,
    painter: Box<paint::Painter>,
}

impl Renderer {
    pub fn new(font: Font, size: Pixels) -> Self {
        Self {
            scene: skia::Renderer::new(font, size),
            painter: Box::new(paint::Painter::new(font, size)),
        }
    }

    fn draw(&mut self, viewport: &Viewport, background: Color) -> Result<&[u32], graphics::Error> {
        self.painter.draw(self.scene.layers(), viewport, background)
    }

    fn rgba(&mut self, viewport: &Viewport, background: Color) -> Vec<u8> {
        let pixels = match self.draw(viewport, background) {
            Ok(pixels) => pixels,
            Err(error) => {
                log::error!("CPUI screenshot failed: {error}");
                return Vec::new();
            }
        };
        let mut rgba = Vec::with_capacity(pixels.len() * 4);
        for pixel in pixels {
            let [a, r, g, b] = pixel.to_be_bytes();
            rgba.extend_from_slice(&[r, g, b, a]);
        }
        rgba
    }
}

impl graphics::compositor::Default for Renderer {
    type Compositor = Compositor;
}

impl renderer::Headless for Renderer {
    async fn new(font: Font, size: Pixels, backend: Option<&str>) -> Option<Self> {
        (backend == Some(BACKEND)).then(|| Self::new(font, size))
    }

    fn name(&self) -> String {
        BACKEND.to_owned()
    }

    fn screenshot(&mut self, size: Size<u32>, scale: f32, background: Color) -> Vec<u8> {
        self.rgba(&Viewport::with_physical_size(size, scale), background)
    }
}

impl core::Renderer for Renderer {
    fn reset(&mut self, bounds: Rectangle) {
        self.scene.reset(bounds);
    }

    fn start_layer(&mut self, bounds: Rectangle) {
        self.scene.start_layer(bounds);
    }

    fn end_layer(&mut self) {
        self.scene.end_layer();
    }

    fn start_transformation(&mut self, transform: Transformation) {
        self.scene.start_transformation(transform);
    }

    fn end_transformation(&mut self) {
        self.scene.end_transformation();
    }

    fn fill_quad(&mut self, quad: renderer::Quad, background: impl Into<Background>) {
        self.scene.fill_quad(quad, background);
    }

    fn allocate_image(
        &mut self,
        handle: &image::Handle,
        callback: impl FnOnce(Result<image::Allocation, image::Error>) + Send + 'static,
    ) {
        callback(self.painter.images.load(handle));
    }
}

impl core::text::Renderer for Renderer {
    type Font = Font;
    type Paragraph = Paragraph;
    type Editor = Editor;

    const ICON_FONT: Font = skia::Renderer::ICON_FONT;
    const CHECKMARK_ICON: char = skia::Renderer::CHECKMARK_ICON;
    const ARROW_DOWN_ICON: char = skia::Renderer::ARROW_DOWN_ICON;
    const ICED_LOGO: char = skia::Renderer::ICED_LOGO;
    const SCROLL_UP_ICON: char = skia::Renderer::SCROLL_UP_ICON;
    const SCROLL_DOWN_ICON: char = skia::Renderer::SCROLL_DOWN_ICON;
    const SCROLL_LEFT_ICON: char = skia::Renderer::SCROLL_LEFT_ICON;
    const SCROLL_RIGHT_ICON: char = skia::Renderer::SCROLL_RIGHT_ICON;

    fn default_font(&self) -> Font {
        self.scene.default_font()
    }

    fn default_size(&self) -> Pixels {
        self.scene.default_size()
    }

    fn fill_paragraph(
        &mut self,
        paragraph: &Paragraph,
        position: Point,
        color: Color,
        clip: Rectangle,
    ) {
        self.scene.fill_paragraph(paragraph, position, color, clip);
    }

    fn fill_editor(&mut self, editor: &Editor, position: Point, color: Color, clip: Rectangle) {
        self.scene.fill_editor(editor, position, color, clip);
    }

    fn fill_text(&mut self, text: core::Text, position: Point, color: Color, clip: Rectangle) {
        self.scene.fill_text(text, position, color, clip);
    }
}

impl graphics::text::Renderer for Renderer {
    fn fill_raw(&mut self, raw: graphics::text::Raw) {
        self.scene.fill_raw(raw);
    }
}

impl geometry::Renderer for Renderer {
    type Geometry = skia::Geometry;
    type Frame = skia::geometry::Frame;

    fn new_frame(&self, bounds: Rectangle) -> Self::Frame {
        self.scene.new_frame(bounds)
    }

    fn draw_geometry(&mut self, geometry: Self::Geometry) {
        self.scene.draw_geometry(geometry);
    }
}

impl image::Renderer for Renderer {
    type Handle = image::Handle;

    fn load_image(&self, handle: &image::Handle) -> Result<image::Allocation, image::Error> {
        self.painter.images.load(handle)
    }

    fn measure_image(&self, handle: &image::Handle) -> Option<Size<u32>> {
        self.painter.images.measure(handle)
    }

    fn draw_image(&mut self, image: core::Image, bounds: Rectangle, clip: Rectangle) {
        self.scene.draw_image(image, bounds, clip);
    }
}

impl svg::Renderer for Renderer {
    fn measure_svg(&self, handle: &svg::Handle) -> Size<u32> {
        self.painter.vectors.measure_svg(handle)
    }

    fn draw_svg(&mut self, svg: core::Svg, bounds: Rectangle, clip: Rectangle) {
        self.scene.draw_svg(svg, bounds, clip);
    }
}

impl graphics::mesh::Renderer for Renderer {
    fn draw_mesh(&mut self, mesh: graphics::Mesh) {
        self.scene.draw_mesh(mesh);
    }

    fn draw_mesh_cache(&mut self, cache: graphics::mesh::Cache) {
        self.scene.draw_mesh_cache(cache);
    }
}
