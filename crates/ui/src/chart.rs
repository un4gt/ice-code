//! Antialiased charts without multisampling the window surface.

use std::cell::OnceCell;

use iced::advanced::{
    Clipboard, Layout, Renderer as _, Shell, Widget, image,
    image::Renderer as _,
    layout, overlay, renderer,
    renderer::Headless,
    text::Renderer as _,
    widget::{Operation, Tree, tree},
};
use iced::{Color, Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector, mouse};
use shadcn_iced::chart::Chart;

/// Rasterize the chart at window resolution. The original widget owns hit
/// testing, keyboard navigation and the tooltip overlay on both renderers.
pub fn antialiased<'a, Message: 'a>(chart: Chart, scale_factor: f32) -> Element<'a, Message> {
    Element::new(Antialiased {
        chart: chart.into(),
        scale_factor,
        image: OnceCell::new(),
    })
}

struct Antialiased<'a, Message> {
    chart: Element<'a, Message>,
    scale_factor: f32,
    image: OnceCell<Result<image::Allocation, image::Error>>,
}

impl<'a, Message: 'a> Widget<Message, Theme, Renderer> for Antialiased<'a, Message> {
    fn tag(&self) -> tree::Tag {
        self.chart.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.chart.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.chart.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.chart.as_widget().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.chart.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.chart.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        // shadcn requests layout when the active category changes. Moving
        // within that category only repositions the live tooltip.
        self.image.take();
        self.chart.as_widget_mut().layout(tree, renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.chart
            .as_widget_mut()
            .operate(tree, layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.chart.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let chart = self.chart.as_widget();
        let local = Rectangle::with_size(bounds.size());
        let scale = self.scale_factor;
        let Some(physical) = (local * scale).snap() else {
            return;
        };
        let allocation = self.image.get_or_init(|| {
            let mut canvas = Renderer::Secondary(iced_tiny_skia::Renderer::new(
                renderer.default_font(),
                renderer.default_size(),
            ));
            canvas.reset(local);
            canvas.with_translation(-Vector::new(bounds.x, bounds.y), |canvas| {
                chart.draw(tree, canvas, theme, style, layout, cursor, &bounds);
            });

            let size = Size::new(physical.width, physical.height);
            let mut pixels = canvas.screenshot(size, scale, Color::TRANSPARENT);
            // tiny-skia stores premultiplied colors. iced images expect straight RGBA.
            for pixel in pixels.as_chunks_mut::<4>().0 {
                let alpha = u16::from(pixel[3]);
                if alpha != 0 && alpha != 255 {
                    for channel in &mut pixel[..3] {
                        *channel = ((u16::from(*channel) * 255 + alpha / 2) / alpha) as u8;
                    }
                }
            }
            // Keep the texture ready for this frame. An asynchronous upload
            // can leave large charts blank during hover or resize.
            renderer.load_image(&image::Handle::from_rgba(size.width, size.height, pixels))
        });
        let Ok(allocation) = allocation else {
            chart.draw(tree, renderer, theme, style, layout, cursor, viewport);
            return;
        };
        // The edges already have pixel coverage. Interpolating again at a
        // fractional DPI blurs text and mixes transparent pixels into grid lines.
        let image = image::Image::new(allocation.handle())
            .filter_method(image::FilterMethod::Nearest)
            .snap(true);
        renderer.draw_image(image, bounds, clip);
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.chart
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.chart
            .as_widget_mut()
            .overlay(tree, layout, renderer, viewport, translation)
    }
}
