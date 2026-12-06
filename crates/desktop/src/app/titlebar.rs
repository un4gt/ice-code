use iced::{
    Color, Element, Fill, Gradient, Length, Theme, color, gradient, mouse,
    widget::{Space, button, column, container, mouse_area, row},
    window::Direction,
};
use shadcn_iced::{
    Icon,
    button::Size,
    icon::lucide,
    primitive::{Pressable, Side},
    theme::tokens,
    tooltip::tooltip,
};

use super::{
    i18n::Locale,
    style::{self, Appearance, ButtonStyle},
};

mod drag;

pub(super) const HEIGHT: f32 = style::TEXT_SIZE as f32 * 4.2;
pub(super) const RESIZE_BORDER: f32 = 5.0;
pub(super) const BRAND_TEXT: Color = color!(0xf3f8f5);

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
    appearance: Appearance,
) -> iced::widget::Container<'a, M> {
    let (shade, glow, edge) = match appearance {
        Appearance::Light => (color!(0x19362e), color!(0x284a3f), color!(0x36594c)),
        Appearance::Forest => (color!(0x152720), color!(0x315c4a), color!(0x628a72)),
        Appearance::Graphite => (color!(0x171c26), color!(0x34485e), color!(0x638199)),
    };
    let backdrop = Gradient::Linear(
        gradient::Linear::new(2.18)
            .add_stop(0.0, shade)
            .add_stop(0.67, glow)
            .add_stop(1.0, edge),
    );
    container(content)
        .width(width)
        .height(Fill)
        .style(move |_| container::Style::default().background(backdrop))
}

pub(super) fn brand_button<'a, M: Clone + 'a>(
    icon: Icon,
    label: &'a str,
    on_press: Option<M>,
) -> Element<'a, M> {
    tooltip(
        style::icon_control(icon, ButtonStyle::Plain, on_press)
            .size(Size::IconXs)
            .text_color(|_| BRAND_TEXT),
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

pub(super) fn window_buttons(maximized: bool, locale: Locale) -> Element<'static, Message> {
    let t = locale.updates();
    let (icon, label) = if maximized {
        (lucide::COPY, t.window_restore)
    } else {
        (lucide::SQUARE, t.window_maximize)
    };
    row![
        window_button(lucide::MINUS, t.window_minimize, Message::Minimize),
        window_button(icon, label, Message::ToggleMaximize),
        window_button(lucide::X, t.window_close, Message::Close),
    ]
    .height(Fill)
    .into()
}

fn window_button(icon: Icon, label: &'static str, message: Message) -> Element<'static, Message> {
    let control = Pressable::new(container(icon.sized(15)).center(Fill))
        .width(HEIGHT)
        .height(Fill)
        .on_press(message)
        .style(move |theme: &Theme, status| {
            let palette = tokens(theme).palette;
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            let (background, text_color) = match (hovered, message) {
                (true, Message::Close) => (Some(color!(0xc42b1c)), Color::WHITE),
                (true, _) => (Some(palette.accent), palette.accent_foreground),
                (false, _) => (None, palette.foreground),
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
