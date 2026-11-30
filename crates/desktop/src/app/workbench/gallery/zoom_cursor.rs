use iced::{
    Color, Point, Rectangle, Renderer, Theme, mouse,
    widget::{Action, canvas},
};

// Winit maps ZoomIn to IDC_ARROW on Windows. Draw the lens at the
// actual hit point while Iced hides the system cursor over the thumbnail.
pub(super) struct ZoomCursor;

impl<M> canvas::Program<M> for ZoomCursor {
    type State = ();

    fn update(
        &self,
        _: &mut (),
        event: &canvas::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<M>> {
        (matches!(
            event,
            canvas::Event::Mouse(mouse::Event::CursorMoved { .. })
        ) && cursor.is_over(bounds))
        .then(Action::request_redraw)
    }

    fn draw(
        &self,
        _: &(),
        renderer: &Renderer,
        _: &Theme,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let Some(center) = cursor.position_in(bounds) else {
            return Vec::new();
        };
        let at = |x, y| Point::new(center.x + x, center.y + y);
        let path = canvas::Path::new(|p| {
            p.circle(center, 6.0);
            p.move_to(at(4.5, 4.5));
            p.line_to(at(10.0, 10.0));
            p.move_to(at(-3.0, 0.0));
            p.line_to(at(3.0, 0.0));
            p.move_to(at(0.0, -3.0));
            p.line_to(at(0.0, 3.0));
        });
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        for (width, color) in [(3.5, Color::BLACK), (1.5, Color::WHITE)] {
            frame.stroke(
                &path,
                canvas::Stroke::default()
                    .with_width(width)
                    .with_color(color),
            );
        }
        vec![frame.into_geometry()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::{
        Font, Pixels, Size,
        advanced::{
            layout::{Layout, Limits},
            renderer::{self, Headless, Renderer as _},
            widget::Tree,
        },
        widget::Space,
    };

    #[tokio::test]
    async fn magnifier_tracks_the_pointer_and_disappears_on_leave() -> Result<(), &'static str> {
        let mut renderer =
            <Renderer as Headless>::new(Font::DEFAULT, Pixels(13.0), Some("tiny-skia"))
                .await
                .ok_or("renderer")?;
        let mut thumb = super::super::thumbnail(Space::new().width(64).height(64), ());
        let widget = thumb.as_widget_mut();
        let mut tree = Tree::new(&*widget);
        let bounds = Rectangle::with_size(Size::new(64.0, 64.0));
        let node = widget.layout(
            &mut tree,
            &renderer,
            &Limits::new(Size::ZERO, bounds.size()),
        );
        let mut frame = |cursor| {
            renderer.reset(bounds);
            widget.draw(
                &tree,
                &mut renderer,
                &Theme::Dark,
                &renderer::Style::default(),
                Layout::new(&node),
                cursor,
                &bounds,
            );
            renderer.screenshot(Size::new(64, 64), 1.0, Color::from_rgb8(40, 60, 80))
        };
        let idle = frame(mouse::Cursor::Unavailable);
        let first = frame(mouse::Cursor::Available(Point::new(15.0, 15.0)));
        let second = frame(mouse::Cursor::Available(Point::new(45.0, 45.0)));
        let hotspot = |at: usize| (at * 64 + at) * 4;
        for (at, hovered, elsewhere) in [(15, &first, &second), (45, &second, &first)] {
            let offset = hotspot(at);
            assert_ne!(hovered[offset], idle[offset]);
            assert_eq!(elsewhere[offset], idle[offset]);
        }
        Ok(())
    }
}
