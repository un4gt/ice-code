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
    time::{Duration, Instant},
    window,
};

use crate::Event;

const SPINNER_FPS: u32 = 30;
const SPINNER_ARC: f32 = 0.8;

#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Ring,
    Spinner,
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

    pub fn spinner<'a>(fill: Color) -> Element<'a, Event> {
        Element::new(Self {
            fraction: SPINNER_ARC,
            track: Color::TRANSPARENT,
            fill,
            shape: Shape::Spinner,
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

    // Draw both states in the same 20px coordinate system. The inner and
    // outer edges fall on pixel boundaries at 1x. A closed track has no caps.
    fn arc(fraction: f32, angle: u32) -> svg::Handle {
        let arc = if fraction >= 1.0 {
            r#"<circle cx="10" cy="10" r="8"/>"#.to_owned()
        } else {
            let (sin, cos) = (TAU * fraction).sin_cos();
            let x = 10.0 + 8.0 * sin;
            let y = 10.0 - 8.0 * cos;
            let large = u8::from(fraction > 0.5);
            format!(r#"<path d="M 10 2 A 8 8 0 {large} 1 {x:.4} {y:.4}"/>"#)
        };
        let source = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="20" viewBox="0 0 20 20"
                fill="none" stroke="white" stroke-width="2" stroke-linecap="round">
              <g transform="rotate({angle} 10 10)">{arc}</g>
            </svg>"#
        );
        svg::Handle::from_memory(source.into_bytes())
    }

    fn spinner_frame(started: Instant) -> svg::Handle {
        // Rasterize at the target angle so the stroke stays crisp during rotation.
        static FRAMES: LazyLock<[svg::Handle; SPINNER_FPS as usize]> = LazyLock::new(|| {
            std::array::from_fn(|i| Meter::arc(SPINNER_ARC, 90 + 360 * i as u32 / SPINNER_FPS))
        });
        let index = if shadcn_iced::animation::enabled() {
            started.elapsed().subsec_millis() * SPINNER_FPS / 1000
        } else {
            0
        };
        FRAMES[index as usize].clone()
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
        // A spinner's arc length is not usage. Recreate the meter with its
        // reported value on the first frame after compaction.
        match self.shape {
            Shape::Spinner => tree::Tag::of::<Instant>(),
            Shape::Ring | Shape::Bar => tree::Tag::of::<State>(),
        }
    }

    fn state(&self) -> tree::State {
        if self.shape == Shape::Spinner {
            return tree::State::new(Instant::now());
        }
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
            Shape::Ring | Shape::Spinner => Size::new(20.into(), 20.into()),
            Shape::Bar => Size::new(Length::Fill, 6.into()),
        }
    }

    fn layout(&mut self, _: &mut Tree, _: &Renderer, limits: &layout::Limits) -> layout::Node {
        let size = self.size();
        let mut size = limits.resolve(size.width, size.height, Size::ZERO);
        if self.shape != Shape::Bar {
            let side = size.width.min(size.height);
            size = Size::new(side, side);
        }
        layout::Node::new(size)
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &iced::Event,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Event>,
        viewport: &Rectangle,
    ) {
        let iced::Event::Window(window::Event::RedrawRequested(now)) = event else {
            return;
        };
        if self.shape == Shape::Spinner {
            if shadcn_iced::animation::enabled() && viewport.intersects(&layout.bounds()) {
                shell.request_redraw_at(*now + Duration::from_secs(1) / SPINNER_FPS);
            }
            return;
        }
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
        match self.shape {
            Shape::Ring | Shape::Spinner => {
                // Apply opacity at composition time. Baking it into the SVG makes
                // WGPU multiply the translucent track's RGB by alpha twice.
                static TRACK: LazyLock<svg::Handle> = LazyLock::new(|| Meter::arc(1.0, 0));
                let mut paint = |handle: svg::Handle, color: Color| {
                    let svg = svg::Svg::new(handle)
                        .color(Color { a: 1.0, ..color })
                        .opacity(color.a);
                    renderer.draw_svg(svg, bounds, clip);
                };
                if self.shape == Shape::Spinner {
                    let started = *tree.state.downcast_ref::<Instant>();
                    paint(Self::spinner_frame(started), self.fill);
                    return;
                }
                let state = tree.state.downcast_ref::<State>();
                let fraction = state.current;
                paint(TRACK.clone(), self.track);
                if fraction <= 0.0 {
                    return;
                }
                let mut cached = state.ring.borrow_mut();
                let handle = match cached.as_ref() {
                    Some((key, handle)) if *key == fraction => handle.clone(),
                    _ => {
                        let handle = Self::arc(fraction, 0);
                        *cached = Some((fraction, handle.clone()));
                        handle
                    }
                };
                paint(handle, self.fill);
            }
            Shape::Bar => {
                let fraction = tree.state.downcast_ref::<State>().current;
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
