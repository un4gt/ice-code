//! Both fill lengths ease over 500 ms. The app disables window-wide MSAA, so
//! use an SVG for the small ring and native rounded quads for the progress bar.
use std::{cell::RefCell, f32::consts::TAU, sync::LazyLock};

use iced::{
    Color, Element, Length, Rectangle, Renderer, Size, Theme,
    advanced::{
        Clipboard, Layout, Renderer as _, Shell, Widget, layout, renderer,
        svg::{self, Renderer as _},
        widget::{Tree, tree},
    },
    border, mouse,
    time::Instant,
    window,
};

use crate::Event;

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Ring,
    Bar,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Meter {
    fraction: f32,
    track: Color,
    fill: Color,
    shape: Shape,
}

impl Meter {
    pub fn ring<'a>(fraction: f32, track: Color, fill: Color) -> Element<'a, Event> {
        Element::new(Self {
            fraction,
            track,
            fill,
            shape: Shape::Ring,
        })
    }

    pub fn bar<'a>(fraction: f32, track: Color, fill: Color) -> Element<'a, Event> {
        Element::new(Self {
            fraction,
            track,
            fill,
            shape: Shape::Bar,
        })
    }

    fn arc(fraction: f32) -> svg::Handle {
        let arc_length = TAU * 9.75 * fraction;
        let source = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">
              <circle cx="12" cy="12" r="9.75" transform="rotate(-90 12 12)" fill="none"
                stroke="white" stroke-width="3" stroke-linecap="round" stroke-dasharray="{arc_length:.3} 62"/>
            </svg>"#
        );
        svg::Handle::from_memory(source.into_bytes())
    }
}

struct State {
    from: f32,
    current: f32,
    target: f32,
    started: Instant,
    ring: RefCell<Option<(f32, svg::Handle)>>,
}

impl Widget<Event, Theme, Renderer> for Meter {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State {
            from: self.fraction,
            current: self.fraction,
            target: self.fraction,
            started: Instant::now(),
            ring: RefCell::new(None),
        })
    }

    fn size(&self) -> Size<Length> {
        match self.shape {
            Shape::Ring => Size::new(20.into(), 20.into()),
            Shape::Bar => Size::new(Length::Fill, 6.into()),
        }
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        let size = self.size();
        layout::Node::new(limits.resolve(size.width, size.height, Size::ZERO))
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &iced::Event,
        _: Layout<'_>,
        _: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Event>,
        _: &Rectangle,
    ) {
        let iced::Event::Window(window::Event::RedrawRequested(now)) = event else {
            return;
        };
        let motion = tree.state.downcast_mut::<State>();
        if motion.target != self.fraction {
            motion.started = *now;
            motion.from = motion.current;
            motion.target = self.fraction;
        }
        if motion.current == motion.target {
            return;
        }
        let elapsed = now.saturating_duration_since(motion.started).as_secs_f32();
        let t = (elapsed / 0.5).min(1.0);
        motion.current = motion.target + (motion.from - motion.target) * (1.0 - t).powi(3);
        if t < 1.0 {
            shell.request_redraw();
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        _: &Theme,
        _: &renderer::Style,
        layout: Layout<'_>,
        _: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let Some(clip) = bounds.intersection(viewport) else {
            return;
        };
        let state = tree.state.downcast_ref::<State>();
        let fraction = state.current;
        match self.shape {
            Shape::Ring => {
                // Apply opacity at composition time. Baking it into the SVG makes
                // WGPU multiply the translucent track's RGB by alpha twice.
                static TRACK: LazyLock<svg::Handle> = LazyLock::new(|| Meter::arc(1.0));
                let mut paint = |handle: svg::Handle, color: Color| {
                    let svg = svg::Svg::new(handle)
                        .color(Color { a: 1.0, ..color })
                        .opacity(color.a);
                    renderer.draw_svg(svg, bounds, clip);
                };
                paint(TRACK.clone(), self.track);
                if fraction <= 0.0 {
                    return;
                }
                let mut cached = state.ring.borrow_mut();
                let handle = match cached.as_ref() {
                    Some((key, handle)) if *key == fraction => handle.clone(),
                    _ => {
                        let handle = Self::arc(fraction);
                        *cached = Some((fraction, handle.clone()));
                        handle
                    }
                };
                paint(handle, self.fill);
            }
            Shape::Bar => {
                let track = renderer::Quad {
                    bounds,
                    border: border::rounded(3),
                    ..Default::default()
                };
                renderer.fill_quad(track, self.track);
                if fraction > 0.0 {
                    let width = (fraction * bounds.width)
                        .max(bounds.height)
                        .min(bounds.width);
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: Rectangle { width, ..bounds },
                            ..track
                        },
                        self.fill,
                    );
                }
            }
        }
    }
}
