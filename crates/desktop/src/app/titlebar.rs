use std::sync::LazyLock;

use ice_ui::tooltip::tooltip;
use iced::{
    Border, Center, Color, Element, Fill, Length, Point, Rectangle, Renderer, Size as LayoutSize,
    Theme,
    advanced::{
        Layout, Renderer as _, Widget,
        image::{Image as RawImage, Renderer as _},
        layout::{Limits, Node},
        renderer::{self, Quad},
        widget::Tree,
    },
    border, color, mouse,
    widget::{Space, button, column, container, mouse_area, row},
    window::Direction,
};
use shadcn_iced::{
    Icon,
    button::Size,
    primitive::{Pressable, Side},
    separator::vertical_separator,
};

use super::{
    brand::SvgMask,
    i18n,
    style::{self, ButtonStyle, Colors},
};

mod drag;

pub(super) const HEIGHT: f32 = 42.0;
pub(super) const RESIZE_BORDER: f32 = 5.0;
const WINDOW_BUTTON_WIDTH: f32 = 46.0;

#[derive(Clone, Copy, Debug)]
pub(super) enum Message {
    Drag,
    Resize(Direction),
    Minimize,
    ToggleMaximize,
    Close,
}

pub(super) fn drag_region<'a, M: Clone + 'a>(
    content: impl Into<Element<'a, M>>,
    message: fn(Message) -> M,
) -> Element<'a, M> {
    drag::region(
        content.into(),
        message(Message::Drag),
        message(Message::ToggleMaximize),
    )
}

pub(super) fn brand<'a, M: 'a>(content: Element<'a, M>, width: f32, cs: Colors) -> Element<'a, M> {
    let strip = container(content)
        .width((width - 1.0).max(0.0))
        .height(Fill)
        .style(move |_| container::Style::default().background(cs.sidebar));
    row![strip, vertical_separator()]
        .width(width)
        .height(Fill)
        .into()
}

pub(super) fn brand_button<'a, M: Clone + 'a>(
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

pub(super) fn panel_button<'a, M: Clone + 'a>(
    icon: Icon,
    label: &'a str,
    variant: ButtonStyle,
    on_press: Option<M>,
) -> Element<'a, M> {
    tooltip(style::icon_control(icon, variant, on_press), label)
        .side(Side::Bottom)
        .into()
}

pub(super) fn divider<'a, M: 'a>(cs: Colors) -> Element<'a, M> {
    container(Space::new().width(1).height(16))
        .style(move |_| container::Style::default().background(cs.line))
        .into()
}

pub(super) fn window_buttons(maximized: bool, cs: Colors) -> Element<'static, Message> {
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
        match self.glyph {
            WindowGlyph::Minimize => {
                renderer.fill_quad(
                    Quad {
                        bounds: Rectangle::new(
                            Point::new(cx - 5.0, cy),
                            LayoutSize::new(10.0, 1.0),
                        ),
                        border: border::rounded(0.4),
                        ..Quad::default()
                    },
                    fg,
                );
            }
            WindowGlyph::Maximize => {
                renderer.fill_quad(
                    Quad {
                        bounds: Rectangle::new(
                            Point::new(cx - 5.0, cy - 5.0),
                            LayoutSize::new(10.0, 10.0),
                        ),
                        border: Border {
                            color: fg,
                            width: 1.0,
                            radius: 0.0.into(),
                        },
                        ..Quad::default()
                    },
                    Color::TRANSPARENT,
                );
            }
            WindowGlyph::Restore => {
                renderer.fill_quad(
                    Quad {
                        bounds: Rectangle::new(
                            Point::new(cx - 5.0, cy - 3.0),
                            LayoutSize::new(8.0, 8.0),
                        ),
                        border: Border {
                            color: fg,
                            width: 1.0,
                            radius: 0.0.into(),
                        },
                        ..Quad::default()
                    },
                    Color::TRANSPARENT,
                );
                renderer.fill_quad(
                    Quad {
                        bounds: Rectangle::new(
                            Point::new(cx - 3.0, cy - 5.0),
                            LayoutSize::new(8.0, 1.0),
                        ),
                        ..Quad::default()
                    },
                    fg,
                );
                renderer.fill_quad(
                    Quad {
                        bounds: Rectangle::new(
                            Point::new(cx + 4.0, cy - 4.0),
                            LayoutSize::new(1.0, 7.0),
                        ),
                        ..Quad::default()
                    },
                    fg,
                );
            }
            WindowGlyph::Close => {
                static CLOSE_MASK: LazyLock<SvgMask> = LazyLock::new(|| {
                    SvgMask::from_svg(
                        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="18 16 10 10"><path d="M18.7 16 23 20.3 27.3 16l.7.7-4.3 4.3 4.3 4.3-.7.7-4.3-4.3-4.3 4.3-.7-.7 4.3-4.3-4.3-4.3z" fill="#000"/></svg>"##,
                        24,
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

pub(super) fn resize_border() -> Element<'static, Message> {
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
