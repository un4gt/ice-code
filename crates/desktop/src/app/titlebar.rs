use std::sync::LazyLock;

use ice_ui::tooltip::tooltip;
use iced::{
    Center, Color, Element, Fill, Length, Theme, color, mouse,
    widget::{
        Space, Stack, button, column, container, mouse_area, row,
        svg::{Handle, Style as SvgStyle, Svg},
    },
    window::Direction,
};
use shadcn_iced::{
    Icon,
    button::Size,
    primitive::{Pressable, Side},
    separator::{separator, vertical_separator},
};

use super::{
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

pub(super) fn brand<'a, M: 'a>(
    content: Element<'a, M>,
    width: f32,
    sidebar_width: f32,
    cs: Colors,
) -> Element<'a, M> {
    let strip_w = sidebar_width.clamp(0.0, width);
    let bg: Element<'a, M> = if strip_w > 1.0 {
        let sidebar_bg = container(Space::new())
            .width((strip_w - 1.0).max(0.0))
            .height(Fill)
            .style(move |_| container::Style::default().background(cs.sidebar));
        let rest = container(Space::new())
            .width(Fill)
            .height(Fill)
            .style(move |_| container::Style::default().background(cs.background));
        row![sidebar_bg, vertical_separator(), rest]
            .width(width)
            .height(Fill)
            .into()
    } else {
        container(Space::new())
            .width(width)
            .height(Fill)
            .style(move |_| container::Style::default().background(cs.background))
            .into()
    };
    let foreground = container(content).width(width).height(Fill).align_y(Center);
    let body = Stack::new()
        .push(bg)
        .push(foreground)
        .width(width)
        .height(Fill);
    if strip_w >= width - 0.5 {
        body.into()
    } else {
        column![
            body,
            row![
                Space::new().width(strip_w),
                container(separator()).width(Fill),
            ]
        ]
        .width(width)
        .height(Fill)
        .into()
    }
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

impl WindowGlyph {
    fn handle(self) -> Handle {
        match self {
            Self::Minimize => {
                static ICON: LazyLock<Handle> = LazyLock::new(|| {
                    Handle::from_memory(
                        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 46 42"><rect x="18" y="20.5" width="10" height="1" rx="0.4" fill="#000"/></svg>"##
                            .as_slice(),
                    )
                });
                ICON.clone()
            }
            Self::Maximize => {
                static ICON: LazyLock<Handle> = LazyLock::new(|| {
                    Handle::from_memory(
                        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 46 42"><path fill-rule="evenodd" d="M18 16h10v10H18V16zm1 1v8h8v-8h-8z" fill="#000"/></svg>"##
                            .as_slice(),
                    )
                });
                ICON.clone()
            }
            Self::Restore => {
                static ICON: LazyLock<Handle> = LazyLock::new(|| {
                    Handle::from_memory(
                        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 46 42"><path fill-rule="evenodd" d="M20 16h8v8h-1v-7h-7v-1zM18 18h8v8h-8v-8zm1 1v6h6v-6h-6z" fill="#000"/></svg>"##
                            .as_slice(),
                    )
                });
                ICON.clone()
            }
            Self::Close => {
                static ICON: LazyLock<Handle> = LazyLock::new(|| {
                    Handle::from_memory(
                        br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 46 42"><path d="M18.7 16 23 20.3 27.3 16l.7.7-4.3 4.3 4.3 4.3-.7.7-4.3-4.3-4.3 4.3-.7-.7 4.3-4.3-4.3-4.3z" fill="#000"/></svg>"##
                            .as_slice(),
                    )
                });
                ICON.clone()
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
    let icon = Svg::new(glyph.handle())
        .width(Fill)
        .height(Fill)
        .style(move |_: &Theme, status| {
            let hovered = matches!(status, iced::widget::svg::Status::Hovered);
            let fg = if hovered && matches!(message, Message::Close) {
                Color::WHITE
            } else if hovered {
                cs.text
            } else {
                idle_fg
            };
            SvgStyle { color: Some(fg) }
        });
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
