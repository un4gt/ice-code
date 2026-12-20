use std::sync::LazyLock;

use crate::tooltip::tooltip;
use iced::{
    Center, Color, Element, Fill, Length, Point, Rectangle, Renderer, Size as LayoutSize, Theme,
    advanced::{
        Layout, Renderer as _, Widget,
        image::{Image as RawImage, Renderer as _},
        layout::{Limits, Node},
        renderer::{self, Quad},
        widget::Tree,
    },
    color, mouse,
    widget::{Space, button, column, container, mouse_area, row},
    window::Direction,
};
use shadcn_iced::{
    Icon,
    button::Size,
    primitive::{Pressable, Side},
};

use super::{
    brand::SvgMask,
    style::{self, ButtonStyle, Colors},
};
use ice_desktop_i18n as i18n;

mod drag;

pub const HEIGHT: f32 = 42.0;
pub const RESIZE_BORDER: f32 = 5.0;
const WINDOW_BUTTON_WIDTH: f32 = 46.0;

#[derive(Clone, Copy, Debug)]
pub enum Message {
    Drag,
    Resize(Direction),
    Minimize,
    ToggleMaximize,
    Close,
}

pub fn drag_region<'a, M: Clone + 'a>(
    content: impl Into<Element<'a, M>>,
    message: fn(Message) -> M,
) -> Element<'a, M> {
    drag::region(
        content.into(),
        message(Message::Drag),
        message(Message::ToggleMaximize),
    )
}

pub fn brand<'a, M: 'a>(content: Element<'a, M>, width: f32, cs: Colors) -> Element<'a, M> {
    container(row![
        container(content).width(Fill).height(Fill),
        style::hairline_v(cs.sidebar_divider),
    ])
    .width(width)
    .height(Fill)
    .style(move |_| container::Style::default().background(cs.sidebar))
    .into()
}

pub fn brand_button<'a, M: Clone + 'a>(
    icon: Icon,
    label: &'a str,
    on_press: Option<M>,
) -> Element<'a, M> {
    tooltip(
        style::icon_control(icon, ButtonStyle::Quiet, on_press).size(Size::IconXs),
        label,
    )
    .side(Side::Bottom)
    .into()
}

pub fn panel_button<'a, M: Clone + 'a>(
    icon: Icon,
    label: &'a str,
    variant: ButtonStyle,
    on_press: Option<M>,
) -> Element<'a, M> {
    tooltip(style::icon_control(icon, variant, on_press), label)
        .side(Side::Bottom)
        .into()
}

pub fn divider<'a, M: 'a>(cs: Colors) -> Element<'a, M> {
    container(Space::new().width(1).height(14))
        .style(move |_| container::Style::default().background(cs.toolbar_border))
        .into()
}

pub fn window_buttons(maximized: bool, cs: Colors) -> Element<'static, Message> {
    let t = i18n::updates();
    let (glyph, label) = if maximized {
        (WindowGlyph::Restore, t.window_restore)
    } else {
        (WindowGlyph::Maximize, t.window_maximize)
    };
    row![
        window_button(
            WindowGlyph::Minimize,
            t.window_minimize,
            Message::Minimize,
            cs
        ),
        window_button(glyph, label, Message::ToggleMaximize, cs),
        window_button(WindowGlyph::Close, t.window_close, Message::Close, cs),
    ]
    .align_y(Center)
    .height(Fill)
    .into()
}

#[derive(Clone, Copy)]
enum WindowGlyph {
    Minimize,
    Maximize,
    Restore,
    Close,
}

struct WindowGlyphWidget {
    glyph: WindowGlyph,
    idle_fg: Color,
}

fn fill_bar(renderer: &mut Renderer, x: f32, y: f32, width: f32, height: f32, color: Color) {
    renderer.fill_quad(
        Quad {
            bounds: Rectangle::new(Point::new(x, y), LayoutSize::new(width, height)),
            ..Quad::default()
        },
        color,
    );
}

impl Widget<Message, Theme, Renderer> for WindowGlyphWidget {
    fn size(&self) -> LayoutSize<Length> {
        LayoutSize::new(Fill, Fill)
    }

    fn layout(&mut self, _tree: &mut Tree, _renderer: &Renderer, limits: &Limits) -> Node {
        Node::new(limits.resolve(Fill, Fill, LayoutSize::ZERO))
    }

    fn draw(
        &self,
        _tree: &Tree,
        renderer: &mut Renderer,
        _theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let cx = (bounds.x + bounds.width * 0.5).floor();
        let cy = (bounds.y + bounds.height * 0.5).floor();
        let fg = style.text_color;
        // Draw all orthogonal strokes with solid 1px quads (never `Quad::border`)
        // so Windows & Linux fractional DPI scales (125% / 150%) keep uniform stroke
        // thickness across Minimize, Maximize, and both layers of Restore.
        match self.glyph {
            WindowGlyph::Minimize => {
                fill_bar(renderer, cx - 5.0, cy, 10.0, 1.0, fg);
            }
            WindowGlyph::Maximize => {
                fill_bar(renderer, cx - 5.0, cy - 5.0, 10.0, 1.0, fg);
                fill_bar(renderer, cx - 5.0, cy + 4.0, 10.0, 1.0, fg);
                fill_bar(renderer, cx - 5.0, cy - 4.0, 1.0, 8.0, fg);
                fill_bar(renderer, cx + 4.0, cy - 4.0, 1.0, 8.0, fg);
            }
            WindowGlyph::Restore => {
                // Front 8x8 frame (x: -5..+3, y: -3..+5)
                fill_bar(renderer, cx - 5.0, cy - 3.0, 8.0, 1.0, fg);
                fill_bar(renderer, cx - 5.0, cy + 4.0, 8.0, 1.0, fg);
                fill_bar(renderer, cx - 5.0, cy - 2.0, 1.0, 6.0, fg);
                fill_bar(renderer, cx + 2.0, cy - 2.0, 1.0, 6.0, fg);
                // Back 8x8 frame visible segments (x: -3..+5, y: -5..+3)
                fill_bar(renderer, cx - 3.0, cy - 5.0, 8.0, 1.0, fg);
                fill_bar(renderer, cx - 3.0, cy - 4.0, 1.0, 1.0, fg);
                fill_bar(renderer, cx + 4.0, cy - 4.0, 1.0, 7.0, fg);
                fill_bar(renderer, cx + 3.0, cy + 2.0, 1.0, 1.0, fg);
            }
            WindowGlyph::Close => {
                // Kept on the image pipeline (not Canvas/triangle) so MSAA targets stay
                // lazily unallocated until a chart/canvas is actually rendered.
                static CLOSE_MASK: LazyLock<SvgMask> = LazyLock::new(|| {
                    SvgMask::from_svg(
                        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><path d="M0.9 0.9 L9.1 9.1 M9.1 0.9 L0.9 9.1" stroke="#000" stroke-width="0.9" stroke-linecap="butt" fill="none"/></svg>"##,
                        40,
                    )
                });
                let close_fg = if cursor.is_over(bounds) {
                    Color::WHITE
                } else {
                    self.idle_fg
                };
                let handle = CLOSE_MASK.tinted("titlebar/close", close_fg);
                renderer.draw_image(
                    RawImage::new(handle).opacity(close_fg.a.clamp(0.0, 1.0)),
                    Rectangle::new(Point::new(cx - 5.0, cy - 5.0), LayoutSize::new(10.0, 10.0)),
                    *viewport,
                );
            }
        }
    }
}

fn window_button(
    glyph: WindowGlyph,
    label: &'static str,
    message: Message,
    cs: Colors,
) -> Element<'static, Message> {
    let dark = style::is_dark(cs.background);
    let hover_bg = if dark {
        Color::WHITE.scale_alpha(0.08)
    } else {
        cs.text.scale_alpha(0.07)
    };
    let press_bg = if dark {
        Color::WHITE.scale_alpha(0.13)
    } else {
        cs.text.scale_alpha(0.12)
    };
    let idle_fg = style::mix_color(cs.text, cs.muted, 0.35);
    let icon: Element<'static, Message> = Element::new(WindowGlyphWidget { glyph, idle_fg });
    let control = Pressable::new(icon)
        .width(WINDOW_BUTTON_WIDTH)
        .height(Fill)
        .on_press(message)
        .style(move |_: &Theme, status| {
            let (background, text_color) = match (status, message) {
                (button::Status::Pressed, Message::Close) => (Some(color!(0xb32619)), Color::WHITE),
                (button::Status::Hovered, Message::Close) => (Some(color!(0xc42b1c)), Color::WHITE),
                (button::Status::Pressed, _) => (Some(press_bg), cs.text),
                (button::Status::Hovered, _) => (Some(hover_bg), cs.text),
                _ => (None, idle_fg),
            };
            button::Style {
                background: background.map(Into::into),
                text_color,
                ..Default::default()
            }
        });
    tooltip(control, label)
        .side(Side::Bottom)
        .delay(std::time::Duration::from_millis(550))
        .into()
}

pub fn resize_border() -> Element<'static, Message> {
    let edge = Length::Fixed(RESIZE_BORDER);
    column![
        row![
            grip(Direction::NorthWest, edge, edge),
            grip(Direction::North, Fill, edge),
            grip(Direction::NorthEast, edge, edge),
        ],
        row![
            grip(Direction::West, edge, Fill),
            Space::new().width(Fill).height(Fill),
            grip(Direction::East, edge, Fill),
        ]
        .height(Fill),
        row![
            grip(Direction::SouthWest, edge, edge),
            grip(Direction::South, Fill, edge),
            grip(Direction::SouthEast, edge, edge),
        ],
    ]
    .width(Fill)
    .height(Fill)
    .into()
}

fn grip(direction: Direction, width: Length, height: Length) -> Element<'static, Message> {
    let cursor = match direction {
        Direction::North | Direction::South => mouse::Interaction::ResizingVertically,
        Direction::West | Direction::East => mouse::Interaction::ResizingHorizontally,
        Direction::NorthEast | Direction::SouthWest => mouse::Interaction::ResizingDiagonallyUp,
        Direction::NorthWest | Direction::SouthEast => mouse::Interaction::ResizingDiagonallyDown,
    };
    mouse_area(Space::new().width(width).height(height))
        .interaction(cursor)
        .on_press(Message::Resize(direction))
        .into()
}
