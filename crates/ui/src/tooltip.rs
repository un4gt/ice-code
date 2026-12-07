//! Theme-matched popover tooltip built on `shadcn-iced` primitives.
//!
//! Uses the active theme's popover surface and subtle border rather than an
//! inverted solid high-contrast bubble, with a gentle hover delay.

use iced::time::Duration;
use iced::widget::{container, text};
use iced::{Background, Border, Pixels, Theme, border};
use shadcn_iced::primitive::{Align, Anchored, Side, box_shadow};
use shadcn_iced::theme::alpha;
use shadcn_iced::{Element, style, tokens};

const DEFAULT_DELAY: Duration = Duration::from_millis(400);

/// A theme-matched tooltip anchored to a trigger element.
pub struct Tooltip<'a, Message> {
    trigger: Element<'a, Message>,
    content: Element<'a, Message>,
    side: Side,
    align: Align,
    offset: f32,
    delay: Duration,
}

/// Shows `content` near `trigger` while hovered or keyboard-focused.
pub fn tooltip<'a, Message: Clone + 'a>(
    trigger: impl Into<Element<'a, Message>>,
    content: impl text::IntoFragment<'a>,
) -> Tooltip<'a, Message> {
    let text_size = crate::ui_text_size();
    custom(
        trigger,
        text(content)
            .size(text_size)
            .font(crate::ui_font())
            .line_height(Pixels(crate::line_height_px(text_size))),
    )
}

/// Shows arbitrary content inside a theme-matched tooltip bubble.
pub fn custom<'a, Message: Clone + 'a>(
    trigger: impl Into<Element<'a, Message>>,
    content: impl Into<Element<'a, Message>>,
) -> Tooltip<'a, Message> {
    Tooltip {
        trigger: trigger.into(),
        content: content.into(),
        side: Side::Top,
        align: Align::Center,
        offset: 5.0,
        delay: DEFAULT_DELAY,
    }
}

impl<'a, Message: Clone + 'a> Tooltip<'a, Message> {
    /// Sets the side of the trigger the tooltip appears on.
    pub fn side(mut self, side: Side) -> Self {
        self.side = side;
        self
    }

    /// Sets the alignment along the chosen side.
    pub fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    /// Sets the gap between the trigger and the tooltip bubble.
    pub fn offset(mut self, offset: f32) -> Self {
        self.offset = offset;
        self
    }

    /// Sets how long the pointer must rest on the trigger before opening.
    pub fn delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }
}

/// The style of a theme-matched tooltip (`bg-popover border text-popover-foreground`).
pub fn style(theme: &Theme) -> container::Style {
    let t = tokens(theme);
    let p = &t.palette;
    let border_alpha = if t.is_dark() { 0.8 } else { 0.9 };
    container::Style {
        background: Some(Background::Color(p.popover)),
        text_color: Some(p.popover_foreground),
        border: Border {
            color: alpha(p.border, border_alpha),
            width: 1.0,
            radius: border::radius(t.radius_md()),
        },
        ..container::Style::default()
    }
}

impl<'a, Message: Clone + 'a> From<Tooltip<'a, Message>> for Element<'a, Message> {
    fn from(tooltip: Tooltip<'a, Message>) -> Self {
        let bubble = container(tooltip.content)
            .padding([4, 8])
            .max_width(320)
            .style(self::style);
        let framed = box_shadow(bubble, style::SHADOW_MD, |theme| tokens(theme).radius_md());

        Anchored::new(tooltip.trigger, framed)
            .hover(tooltip.delay, Duration::ZERO)
            .side(tooltip.side)
            .align(tooltip.align)
            .offset(tooltip.offset)
            .collision_padding(6.0)
            .into()
    }
}
