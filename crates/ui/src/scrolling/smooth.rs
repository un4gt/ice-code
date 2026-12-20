//! Smooths discrete mouse-wheel scrolling (`ScrollDelta::Lines`) with frame-rate-independent
//! exponential decay while passing precision touchpad (`ScrollDelta::Pixels`) events straight
//! through and respecting the global `motion` setting.

use iced::{
    Element, Event, Length, Rectangle, Renderer, Size, Theme, Vector,
    advanced::{
        Clipboard, Layout, Shell, Widget, layout, mouse, overlay, renderer,
        widget::{Operation, Tree, tree},
    },
    keyboard,
    time::Instant,
    window,
};

use crate::motion;

/// Logical pixels scrolled per reported wheel line (3 lines/notch on Windows = 150px).
const PX_PER_LINE: f32 = 50.0;
/// Exponential decay rate (1/s): ~26% immediate response on frame 0, settles in ~220ms.
const DECAY_RATE: f32 = 18.0;
const FIRST_FRAME_DT: f32 = 1.0 / 60.0;
const MIN_DT: f32 = 1.0 / 240.0;
const MAX_DT: f32 = 1.0 / 20.0;
const MAX_REMAINING: f32 = 1800.0;
const SETTLE_EPSILON: f32 = 0.5;

pub fn smooth<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    Element::new(SmoothScroll {
        content: content.into(),
    })
}

struct SmoothScroll<'a, Message> {
    content: Element<'a, Message>,
}

#[derive(Default)]
struct State {
    remaining: Vector<f32>,
    cursor: mouse::Cursor,
    last_frame: Option<Instant>,
    shift_pressed: bool,
}

fn wheel_event(step: Vector<f32>) -> Event {
    Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Pixels {
            x: step.x,
            y: step.y,
        },
    })
}

impl State {
    fn wheel_input(&mut self, x: f32, y: f32, cursor: mouse::Cursor) -> Option<Event> {
        let (x, y) = if cfg!(target_os = "macos") && self.shift_pressed {
            (y, x)
        } else {
            (x, y)
        };
        let (dx, dy) = if self.shift_pressed { (y, x) } else { (x, y) };
        let impulse = Vector::new(dx * PX_PER_LINE, dy * PX_PER_LINE);
        if impulse.x == 0.0 && impulse.y == 0.0 {
            return None;
        }
        self.push_impulse(impulse);
        self.cursor = cursor;

        Some(wheel_event(self.take_step(FIRST_FRAME_DT)))
    }

    fn advance(&mut self, now: Instant) -> Option<Event> {
        if !self.has_remaining() {
            self.last_frame = None;
            return None;
        }
        if !motion::is_enabled() {
            self.reset();
            return None;
        }
        if let Some(prev) = self.last_frame
            && now <= prev
        {
            return None;
        }
        let dt = self.last_frame.map_or(FIRST_FRAME_DT, |prev| {
            now.saturating_duration_since(prev)
                .as_secs_f32()
                .clamp(MIN_DT, MAX_DT)
        });
        self.last_frame = Some(now);

        Some(wheel_event(self.take_step(dt)))
    }

    fn has_remaining(&self) -> bool {
        self.remaining.x.abs() > SETTLE_EPSILON || self.remaining.y.abs() > SETTLE_EPSILON
    }

    fn reset(&mut self) {
        self.remaining = Vector::ZERO;
        self.last_frame = None;
    }

    fn push_impulse(&mut self, impulse: Vector<f32>) {
        if impulse.x != 0.0
            && self.remaining.x != 0.0
            && self.remaining.x.signum() != impulse.x.signum()
        {
            self.remaining.x = 0.0;
        }
        if impulse.y != 0.0
            && self.remaining.y != 0.0
            && self.remaining.y.signum() != impulse.y.signum()
        {
            self.remaining.y = 0.0;
        }
        self.remaining.x = (self.remaining.x + impulse.x).clamp(-MAX_REMAINING, MAX_REMAINING);
        self.remaining.y = (self.remaining.y + impulse.y).clamp(-MAX_REMAINING, MAX_REMAINING);
    }

    fn take_step(&mut self, dt: f32) -> Vector<f32> {
        let factor = (1.0 - (-DECAY_RATE * dt).exp()).clamp(0.0, 1.0);
        let x = step_axis(&mut self.remaining.x, factor);
        let y = step_axis(&mut self.remaining.y, factor);
        Vector::new(x, y)
    }
}

fn step_axis(remaining: &mut f32, factor: f32) -> f32 {
    if remaining.abs() <= SETTLE_EPSILON {
        let flush = *remaining;
        *remaining = 0.0;
        return flush;
    }
    let step = *remaining * factor;
    let next = *remaining - step;
    if next.abs() <= SETTLE_EPSILON {
        let flush = *remaining;
        *remaining = 0.0;
        flush
    } else {
        *remaining = next;
        step
    }
}

impl<Message> Widget<Message, Theme, Renderer> for SmoothScroll<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let Some(child) = tree.children.first_mut() else {
            return layout::Node::new(Size::ZERO);
        };
        self.content.as_widget_mut().layout(child, renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        if let Some(child) = tree.children.first_mut() {
            self.content
                .as_widget_mut()
                .operate(child, layout, renderer, operation);
        }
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
        let Some(child) = tree.children.first_mut() else {
            return;
        };
        let state = tree.state.downcast_mut::<State>();

        match event {
            Event::Keyboard(keyboard::Event::ModifiersChanged(modifiers)) => {
                state.shift_pressed = modifiers.shift();
            }
            Event::Mouse(
                mouse::Event::ButtonPressed(_)
                | mouse::Event::WheelScrolled {
                    delta: mouse::ScrollDelta::Pixels { .. },
                },
            )
            | Event::Touch(_)
            | Event::Keyboard(keyboard::Event::KeyPressed { .. }) => {
                state.reset();
            }
            Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Lines { x, y },
            }) if !shell.is_event_captured()
                && motion::is_enabled()
                && cursor.is_over(layout.bounds()) =>
            {
                let Some(synthetic) = state.wheel_input(*x, *y, cursor) else {
                    return;
                };
                self.content.as_widget_mut().update(
                    child, &synthetic, layout, cursor, renderer, clipboard, shell, viewport,
                );
                if shell.is_event_captured() {
                    if state.has_remaining() {
                        state.last_frame = Some(Instant::now());
                        shell.request_redraw();
                    } else {
                        state.last_frame = None;
                    }
                } else {
                    state.reset();
                }
                return;
            }
            Event::Window(window::Event::RedrawRequested(now)) => {
                self.content.as_widget_mut().update(
                    child, event, layout, cursor, renderer, clipboard, shell, viewport,
                );
                let Some(synthetic) = state.advance(*now) else {
                    if state.has_remaining() {
                        shell.request_redraw();
                    }
                    return;
                };
                // Run the synthetic wheel tick in a sub-shell so RedrawRequested is never marked
                // captured for sibling widgets.
                let mut local_messages = Vec::new();
                let mut local_shell = Shell::new(&mut local_messages);
                self.content.as_widget_mut().update(
                    child,
                    &synthetic,
                    layout,
                    state.cursor,
                    renderer,
                    clipboard,
                    &mut local_shell,
                    viewport,
                );
                let captured = local_shell.is_event_captured();
                if local_shell.is_layout_invalid() {
                    shell.invalidate_layout();
                }
                if local_shell.are_widgets_invalid() {
                    shell.invalidate_widgets();
                }
                shell.request_redraw_at(local_shell.redraw_request());
                for message in local_messages {
                    shell.publish(message);
                }
                if captured && state.has_remaining() {
                    shell.request_redraw();
                } else if !captured {
                    state.reset();
                } else {
                    state.last_frame = None;
                }
                return;
            }
            _ => {}
        }

        self.content.as_widget_mut().update(
            child, event, layout, cursor, renderer, clipboard, shell, viewport,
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
        if let Some(child) = tree.children.first() {
            self.content
                .as_widget()
                .draw(child, renderer, theme, style, layout, cursor, viewport);
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        tree.children.first().map_or(mouse::Interaction::None, |c| {
            self.content
                .as_widget()
                .mouse_interaction(c, layout, cursor, viewport, renderer)
        })
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        tree.children.first_mut().and_then(|child| {
            self.content
                .as_widget_mut()
                .overlay(child, layout, renderer, viewport, translation)
        })
    }
}

#[cfg(test)]
mod tests {
    use iced::{
        Fill, Font, Pixels, Point, Rectangle, Renderer, Size, Vector,
        advanced::{
            Shell, clipboard,
            layout::{Layout, Limits},
            mouse,
            renderer::Headless,
            widget::{Operation, Tree, operation::Scrollable},
        },
        time::{Duration, Instant},
        widget::{Space, scrollable},
        window,
    };

    use super::*;

    #[derive(Default)]
    struct OffsetReader(Option<f32>);

    impl Operation for OffsetReader {
        fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
            operate(self);
        }

        fn scrollable(
            &mut self,
            _: Option<&iced::widget::Id>,
            _: Rectangle,
            _: Rectangle,
            translation: Vector,
            _: &mut dyn Scrollable,
        ) {
            self.0 = Some(translation.y);
        }
    }

    fn read_offset<M>(
        element: &mut Element<'_, M>,
        tree: &mut Tree,
        renderer: &Renderer,
        viewport: Size,
    ) -> f32 {
        tree.diff(element.as_widget());
        let node =
            element
                .as_widget_mut()
                .layout(tree, renderer, &Limits::new(Size::ZERO, viewport));
        let mut reader = OffsetReader::default();
        element
            .as_widget_mut()
            .operate(tree, Layout::new(&node), renderer, &mut reader);
        reader.0.unwrap_or(0.0)
    }

    struct DispatchResult<M> {
        captured: bool,
        messages: Vec<M>,
        redraw: window::RedrawRequest,
    }

    fn dispatch_with_shell<M>(
        element: &mut Element<'_, M>,
        tree: &mut Tree,
        renderer: &Renderer,
        viewport: Size,
        event: Event,
        cursor: Point,
    ) -> DispatchResult<M> {
        tree.diff(element.as_widget());
        let node =
            element
                .as_widget_mut()
                .layout(tree, renderer, &Limits::new(Size::ZERO, viewport));
        let mut messages = Vec::new();
        let mut shell = Shell::new(&mut messages);
        element.as_widget_mut().update(
            tree,
            &event,
            Layout::new(&node),
            mouse::Cursor::Available(cursor),
            renderer,
            &mut clipboard::Null,
            &mut shell,
            &Rectangle::with_size(viewport),
        );
        let captured = shell.is_event_captured();
        let redraw = shell.redraw_request();
        DispatchResult {
            captured,
            messages,
            redraw,
        }
    }

    fn dispatch(
        element: &mut Element<'_, ()>,
        tree: &mut Tree,
        renderer: &Renderer,
        viewport: Size,
        event: Event,
        cursor: Point,
    ) -> bool {
        dispatch_with_shell(element, tree, renderer, viewport, event, cursor).captured
    }

    #[tokio::test]
    async fn smooth_scroll_interpolates_lines_and_keeps_redraw_uncaptured()
    -> Result<(), Box<dyn std::error::Error>> {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(14.0), Some("tiny-skia"))
            .await
            .ok_or("tiny-skia renderer")?;
        let viewport = Size::new(400.0, 300.0);
        let center = Point::new(200.0, 150.0);
        let make = || {
            smooth(
                scrollable(Space::new().width(Fill).height(3000.0))
                    .width(Fill)
                    .height(Fill),
            )
        };

        // Motion disabled: discrete wheel passes straight through in a single frame.
        motion::with_enabled_for_test(false, || {
            let mut tree = Tree::empty();
            let mut el = make();
            let captured = dispatch(
                &mut el,
                &mut tree,
                &renderer,
                viewport,
                Event::Mouse(mouse::Event::WheelScrolled {
                    delta: mouse::ScrollDelta::Lines { x: 0.0, y: -3.0 },
                }),
                center,
            );
            assert!(captured);
            assert!((read_offset(&mut el, &mut tree, &renderer, viewport) - 180.0).abs() < 1.0);
        });

        // Motion enabled: spreads 3-line notch (150px) smoothly across redraw frames without
        // capturing RedrawRequested.
        motion::with_enabled_for_test(true, || {
            let mut tree = Tree::empty();
            let mut el = make();
            let captured = dispatch(
                &mut el,
                &mut tree,
                &renderer,
                viewport,
                Event::Mouse(mouse::Event::WheelScrolled {
                    delta: mouse::ScrollDelta::Lines { x: 0.0, y: -3.0 },
                }),
                center,
            );
            assert!(captured);
            let first = read_offset(&mut el, &mut tree, &renderer, viewport);
            assert!(
                first > 20.0 && first < 60.0,
                "expected responsive partial first step, got {first}"
            );

            let mut now = Instant::now();
            let mut prev = first;
            for _ in 0..30 {
                now += Duration::from_millis(16);
                let redraw_captured = dispatch(
                    &mut el,
                    &mut tree,
                    &renderer,
                    viewport,
                    Event::Window(window::Event::RedrawRequested(now)),
                    center,
                );
                assert!(
                    !redraw_captured,
                    "RedrawRequested must not be captured for sibling widgets"
                );
                let cur = read_offset(&mut el, &mut tree, &renderer, viewport);
                assert!(cur >= prev - 1e-3, "monotonic progress: {prev} -> {cur}");
                prev = cur;
            }
            assert!(
                (prev - 150.0).abs() < 1.0,
                "expected settled offset ~150px, got {prev}"
            );

            // Precision touchpad pixel events still apply immediately.
            let _ = dispatch(
                &mut el,
                &mut tree,
                &renderer,
                viewport,
                Event::Mouse(mouse::Event::WheelScrolled {
                    delta: mouse::ScrollDelta::Pixels { x: 0.0, y: -42.0 },
                }),
                center,
            );
            let after_pixels = read_offset(&mut el, &mut tree, &renderer, viewport);
            assert!((after_pixels - (prev + 42.0)).abs() < 1.0);
        });
        Ok(())
    }

    #[tokio::test]
    async fn smooth_scroll_ignores_duplicate_same_instant_redraw_and_keeps_animating()
    -> Result<(), Box<dyn std::error::Error>> {
        let renderer = <Renderer as Headless>::new(Font::DEFAULT, Pixels(14.0), Some("tiny-skia"))
            .await
            .ok_or("tiny-skia renderer")?;
        let viewport = Size::new(400.0, 300.0);
        let center = Point::new(200.0, 150.0);
        let make = || {
            smooth(
                scrollable(Space::new().width(Fill).height(3000.0))
                    .width(Fill)
                    .height(Fill)
                    .on_scroll(|vp| vp.absolute_offset().y),
            )
        };

        motion::with_enabled_for_test(true, || {
            let mut tree = Tree::empty();
            let mut el = make();
            let wheel = dispatch_with_shell(
                &mut el,
                &mut tree,
                &renderer,
                viewport,
                Event::Mouse(mouse::Event::WheelScrolled {
                    delta: mouse::ScrollDelta::Lines { x: 0.0, y: -3.0 },
                }),
                center,
            );
            assert!(wheel.captured);
            assert_eq!(wheel.messages.len(), 1);
            assert_eq!(wheel.redraw, window::RedrawRequest::NextFrame);

            let mut now = Instant::now();
            let mut prev = read_offset(&mut el, &mut tree, &renderer, viewport);
            for frame in 0..30 {
                now += Duration::from_millis(16);
                let first_pass = dispatch_with_shell(
                    &mut el,
                    &mut tree,
                    &renderer,
                    viewport,
                    Event::Window(window::Event::RedrawRequested(now)),
                    center,
                );
                assert!(!first_pass.captured);
                let after_first = read_offset(&mut el, &mut tree, &renderer, viewport);
                assert!(
                    after_first >= prev - 1e-3,
                    "frame {frame} regressed: {prev} -> {after_first}"
                );

                // iced_winit re-dispatches RedrawRequested with the exact same Instant after
                // handling on_scroll messages; this pass must not step again or emit messages,
                // while still keeping NextFrame requested if momentum remains.
                let duplicate_pass = dispatch_with_shell(
                    &mut el,
                    &mut tree,
                    &renderer,
                    viewport,
                    Event::Window(window::Event::RedrawRequested(now)),
                    center,
                );
                assert!(!duplicate_pass.captured);
                assert!(
                    duplicate_pass.messages.is_empty(),
                    "frame {frame} duplicate same-Instant RedrawRequested must not publish messages"
                );
                let after_duplicate = read_offset(&mut el, &mut tree, &renderer, viewport);
                assert!(
                    (after_duplicate - after_first).abs() < 1e-3,
                    "frame {frame} duplicate RedrawRequested moved offset: {after_first} -> {after_duplicate}"
                );
                if frame == 0 {
                    assert_eq!(
                        first_pass.messages.len(),
                        1,
                        "first animation frame should emit one scroll message"
                    );
                    assert_eq!(
                        duplicate_pass.redraw,
                        window::RedrawRequest::NextFrame,
                        "duplicate same-Instant pass must keep requesting NextFrame while momentum remains"
                    );
                }
                prev = after_duplicate;
            }

            assert!(
                (prev - 150.0).abs() < 1.0,
                "expected settled offset ~150px across frames, got {prev}"
            );

            now += Duration::from_millis(16);
            let settled = dispatch_with_shell(
                &mut el,
                &mut tree,
                &renderer,
                viewport,
                Event::Window(window::Event::RedrawRequested(now)),
                center,
            );
            assert!(settled.messages.is_empty());
            assert_eq!(settled.redraw, window::RedrawRequest::Wait);
        });
        Ok(())
    }
}
