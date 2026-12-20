//! Flexible desktop button built on `shadcn-iced` primitives.
//!
//! Preserves the `shadcn_iced::button` API while allowing explicit/shrink
//! heights (for multi-line cards and compact list rows), custom padding, and
//! refined dark/light outline and ghost states.

use iced::alignment::Horizontal;
use iced::widget::button::{Status, Style};
use iced::widget::{Row, container, text};
use iced::{Alignment, Background, Border, Color, Length, Padding, Theme};
pub use shadcn_iced::button::{Size, Variant, disabled, disabled_over};
use shadcn_iced::icon::Icon;
use shadcn_iced::primitive::{Pressable, underline};
use shadcn_iced::theme::{alpha, mix};
use shadcn_iced::{Element, Tokens, style, tokens};

enum Content<'a, Message> {
    Label(String),
    Icon(Icon),
    Custom(Element<'a, Message>),
}

/// A desktop button supporting both fixed `Size` heights and flexible heights
/// (e.g. `Length::Shrink` for multi-line cards).
pub struct Button<'a, Message> {
    content: Content<'a, Message>,
    leading: Option<Icon>,
    trailing: Option<Icon>,
    inline_start: bool,
    inline_end: bool,
    text_color: Option<fn(&Theme) -> Color>,
    on_press: Option<Message>,
    variant: Variant,
    size: Size,
    disabled: bool,
    width: Option<Length>,
    height: Option<Length>,
    align_x: Option<Horizontal>,
    text_size: Option<f32>,
    padding: Option<Padding>,
    padding_x: Option<f32>,
    position: style::Position,
    vertical: bool,
    rounded: bool,
    expanded: bool,
    draw_background: bool,
}

/// Creates a [`Button`] with a text label.
pub fn button<'a, Message: Clone + 'a>(label: impl Into<String>) -> Button<'a, Message> {
    Button::from_content(Content::Label(label.into()))
}

/// Creates an icon-only [`Button`] (`Size::Icon`).
pub fn icon_button<'a, Message: Clone + 'a>(icon: Icon) -> Button<'a, Message> {
    Button::from_content(Content::Icon(icon)).size(Size::Icon)
}

impl<'a, Message: Clone + 'a> Button<'a, Message> {
    fn from_content(content: Content<'a, Message>) -> Self {
        Self {
            content,
            leading: None,
            trailing: None,
            inline_start: false,
            inline_end: false,
            text_color: None,
            on_press: None,
            variant: Variant::Default,
            size: Size::Default,
            disabled: false,
            width: None,
            height: None,
            align_x: None,
            text_size: None,
            padding: None,
            padding_x: None,
            position: style::Position::Alone,
            vertical: false,
            rounded: false,
            expanded: false,
            draw_background: true,
        }
    }

    /// Creates a [`Button`] with arbitrary content.
    pub fn new(content: impl Into<Element<'a, Message>>) -> Self {
        Self::from_content(Content::Custom(content.into()))
    }

    /// Sets the message produced when the button is pressed.
    pub fn on_press(mut self, message: Message) -> Self {
        self.on_press = Some(message);
        self
    }

    /// Sets the message produced when the button is pressed, if any.
    pub fn on_press_maybe(mut self, message: Option<Message>) -> Self {
        self.on_press = message;
        self
    }

    /// Sets the visual variant.
    pub fn variant(mut self, variant: Variant) -> Self {
        self.variant = variant;
        self
    }

    /// Sets the density preset.
    pub fn size(mut self, size: Size) -> Self {
        self.size = size;
        self
    }

    /// Adds a leading icon before the label.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.leading = Some(icon);
        self
    }

    /// Adds a trailing icon after the label.
    pub fn trailing_icon(mut self, icon: Icon) -> Self {
        self.trailing = Some(icon);
        self
    }

    /// Narrows leading horizontal padding for custom content starting with an icon.
    pub fn inline_start(mut self, inline_start: bool) -> Self {
        self.inline_start = inline_start;
        self
    }

    /// Narrows trailing horizontal padding for custom content ending with an icon.
    pub fn inline_end(mut self, inline_end: bool) -> Self {
        self.inline_end = inline_end;
        self
    }

    /// Overrides the resting text color (hover and press still follow the variant).
    pub fn text_color(mut self, color: fn(&Theme) -> Color) -> Self {
        self.text_color = Some(color);
        self
    }

    /// Disables the button.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Sets the position in a joined button group.
    pub fn position(mut self, position: style::Position, vertical: bool) -> Self {
        self.position = position;
        self.vertical = vertical;
        self
    }

    /// Makes the button fully pill-rounded.
    pub fn rounded(mut self, rounded: bool) -> Self {
        self.rounded = rounded;
        self
    }

    /// Marks the button as triggering an open panel or popup.
    pub fn expanded(mut self, expanded: bool) -> Self {
        self.expanded = expanded;
        self
    }

    /// Let a containing row paint the background, keeping this button's focus and press feedback.
    pub fn without_background(mut self) -> Self {
        self.draw_background = false;
        self
    }

    /// Overrides the label font size.
    pub fn text_size(mut self, size: f32) -> Self {
        self.text_size = Some(size);
        self
    }

    /// Overrides horizontal padding inside the 1px border.
    pub fn padding_x(mut self, padding: f32) -> Self {
        self.padding_x = Some(padding);
        self
    }

    /// Overrides all four padding sides inside the 1px border.
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = Some(padding.into());
        self
    }

    /// Sets the button width.
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = Some(width.into());
        self
    }

    /// Overrides the fixed [`Size`] height (e.g. `Length::Shrink` for cards).
    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = Some(height.into());
        self
    }

    /// Sets horizontal alignment of content when width is larger than content.
    pub fn align_x(mut self, align: Horizontal) -> Self {
        self.align_x = Some(align);
        self
    }
}

fn size_padding(size: Size, leading: bool, trailing: bool) -> Padding {
    let (base, icon_side) = match size {
        Size::Xs => (8.0, 6.0),
        Size::Sm => (10.0, 6.0),
        Size::Default | Size::Lg => (10.0, 8.0),
        _ => (0.0, 0.0),
    };
    Padding {
        left: 1.0 + if leading { icon_side } else { base },
        right: 1.0 + if trailing { icon_side } else { base },
        ..Padding::ZERO
    }
}

fn size_gap(size: Size) -> f32 {
    match size {
        Size::Xs | Size::Sm => 4.0,
        _ => 6.0,
    }
}

fn size_line_height(size: Size, text_size: f32) -> text::LineHeight {
    match size {
        Size::Sm | Size::IconSm => {
            text::LineHeight::Absolute(iced::Pixels(20.0_f32.max(crate::line_height_px(text_size))))
        }
        _ => text::LineHeight::default(),
    }
}

impl<'a, Message: Clone + 'a> From<Button<'a, Message>> for Element<'a, Message> {
    fn from(button: Button<'a, Message>) -> Self {
        let size = button.size;
        let icon_size = size.icon_size();
        let scale = crate::ui_scale();
        let text_size = button.text_size.unwrap_or_else(|| size.text_size() * scale);
        let default_height = if size.is_icon() {
            size.height()
        } else {
            size.height()
                .max((crate::line_height_px(text_size) + 8.0).round())
        };
        let padding = if let Some(custom) = button.padding {
            Padding {
                top: custom.top + 1.0,
                right: custom.right + 1.0,
                bottom: custom.bottom + 1.0,
                left: custom.left + 1.0,
            }
        } else if let Some(px) = button.padding_x {
            Padding::from([0.0, 1.0 + px])
        } else {
            size_padding(
                size,
                button.leading.is_some() || button.inline_start,
                button.trailing.is_some() || button.inline_end,
            )
        };

        let label = match button.content {
            Content::Label(label) => text(label)
                .size(text_size)
                .line_height(size_line_height(size, text_size))
                .font(crate::ui_font_medium())
                .wrapping(text::Wrapping::None)
                .into(),
            Content::Icon(icon) => icon.sized(icon_size).into(),
            Content::Custom(element) => element,
        };

        let joined = matches!(
            button.position,
            style::Position::Middle | style::Position::Last
        );
        let grow = |vertical: bool| {
            if joined && button.vertical == vertical {
                1.0
            } else {
                0.0
            }
        };

        let width = button.width.unwrap_or(if size.is_icon() {
            Length::Fixed(default_height + grow(false))
        } else {
            Length::Shrink
        });
        let height = button
            .height
            .unwrap_or_else(|| Length::Fixed(default_height + grow(true)));
        let inner_height = match height {
            Length::Shrink => Length::Shrink,
            _ => Length::Fill,
        };

        let content = Row::new()
            .push(button.leading.map(|icon| icon.sized(icon_size)))
            .push(label)
            .push(button.trailing.map(|icon| icon.sized(icon_size)))
            .spacing(size_gap(size))
            .align_y(Alignment::Center)
            .height(inner_height);

        let align_x = button.align_x.unwrap_or(Horizontal::Center);
        let content: Element<'a, Message> = if size.is_icon() || width != Length::Shrink {
            container(content)
                .width(Length::Fill)
                .height(inner_height)
                .align_x(align_x)
                .into()
        } else {
            content.into()
        };

        let content = if button.variant == Variant::Link && !button.disabled {
            underline(content)
                .text_size(text_size)
                .hover_area(Padding {
                    left: padding.left,
                    right: padding.right,
                    ..Padding::ZERO
                })
                .into()
        } else {
            content
        };

        let variant = button.variant;
        let position = button.position;
        let vertical = button.vertical;
        let rounded = button.rounded;
        let expanded = button.expanded;
        let draw_background = button.draw_background;
        let text_color = button.text_color;
        let radius = move |t: &Tokens| {
            if rounded {
                f32::MAX
            } else if position != style::Position::Alone {
                t.radius_lg()
            } else {
                size.radius(t)
            }
        };

        let pressable = Pressable::new(content)
            .on_press_maybe(button.on_press)
            .disabled(button.disabled)
            .focusable(true)
            .width(width)
            .height(height)
            .padding(padding)
            .press_offset(1.0)
            .clip_background(true)
            .focus_style(move |theme, status, focused| {
                let t = tokens(theme);
                let mut button_style = self::style(theme, status, variant);
                let radius = radius(&t);

                if let Some(color) = text_color
                    && !matches!(status, Status::Hovered | Status::Pressed)
                {
                    button_style.text_color = color(theme);
                }

                if expanded
                    && status != Status::Disabled
                    && matches!(variant, Variant::Outline | Variant::Ghost)
                {
                    button_style.background = Some(Background::Color(t.palette.muted));
                    button_style.text_color = t.palette.foreground;
                }

                if !draw_background {
                    button_style.background = None;
                }

                if focused {
                    button_style.border.color = if variant == Variant::Destructive {
                        alpha(t.palette.destructive, 0.5)
                    } else {
                        t.palette.ring
                    };
                }

                button_style.border.radius = if vertical {
                    position.vertical_radius(radius)
                } else {
                    position.radius(radius)
                };

                button_style
            });

        crate::blur_pointer_focus(pressable)
    }
}

/// The style of a [`Button`] for a given [`Variant`].
pub fn style(theme: &Theme, status: Status, variant: Variant) -> Style {
    let t = tokens(theme);
    let p = &t.palette;
    let dark = t.is_dark();
    let hovered = matches!(status, Status::Hovered | Status::Pressed);
    let radius = t.radius_lg();

    let mut style = match variant {
        Variant::Default => Style {
            background: Some(Background::Color(if hovered {
                alpha(p.primary, 0.85)
            } else {
                p.primary
            })),
            text_color: p.primary_foreground,
            border: transparent_border(radius),
            ..Style::default()
        },
        Variant::Destructive => Style {
            background: Some(Background::Color(alpha(
                p.destructive,
                match (dark, hovered) {
                    (false, false) => 0.1,
                    (false, true) | (true, false) => 0.2,
                    (true, true) => 0.3,
                },
            ))),
            text_color: p.destructive,
            border: transparent_border(radius),
            ..Style::default()
        },
        Variant::Outline => Style {
            background: Some(Background::Color(match (dark, hovered) {
                (false, false) => p.card,
                (false, true) => p.accent,
                (true, false) => alpha(p.card, 0.65),
                (true, true) => alpha(p.accent, 0.72),
            })),
            text_color: p.foreground,
            border: Border {
                color: if dark {
                    alpha(p.border, 0.75)
                } else {
                    p.border
                },
                width: 1.0,
                radius: iced::border::radius(radius),
            },
            ..Style::default()
        },
        Variant::Secondary => Style {
            background: Some(Background::Color(if hovered {
                mix(p.secondary, p.foreground, 0.05)
            } else {
                p.secondary
            })),
            text_color: p.secondary_foreground,
            border: transparent_border(radius),
            ..Style::default()
        },
        Variant::Ghost => Style {
            background: hovered.then(|| {
                Background::Color(if dark {
                    alpha(p.accent, 0.75)
                } else {
                    p.accent
                })
            }),
            text_color: p.foreground,
            border: transparent_border(radius),
            ..Style::default()
        },
        Variant::Link => Style {
            background: None,
            text_color: p.primary,
            border: transparent_border(radius),
            ..Style::default()
        },
    };

    if status == Status::Disabled {
        style = disabled_over(style, p.background);
    }

    style
}

fn transparent_border(radius: f32) -> Border {
    Border {
        width: 1.0,
        ..style::border(Color::TRANSPARENT, radius)
    }
}

#[cfg(test)]
mod tests {
    use iced::advanced::layout::{Layout, Limits};
    use iced::advanced::renderer::Headless;
    use iced::advanced::widget::Tree;
    use iced::advanced::{Shell, clipboard};
    use iced::keyboard::{self, Modifiers, key::Named};
    use iced::widget::{Space, column, text};
    use iced::{Event, Font, Length, Pixels, Point, Rectangle, Size as Viewport, mouse};
    use shadcn_iced::primitive::focus;

    use super::*;

    fn key_pressed(key: keyboard::Key, modifiers: Modifiers) -> Event {
        Event::Keyboard(keyboard::Event::KeyPressed {
            modified_key: key.clone(),
            key,
            physical_key: keyboard::key::Physical::Unidentified(
                keyboard::key::NativeCode::Unidentified,
            ),
            location: keyboard::Location::Standard,
            modifiers,
            text: None,
            repeat: false,
        })
    }

    #[tokio::test]
    async fn shrink_height_allows_multiline_card_content_to_expand() -> Result<(), &'static str> {
        let mut card: Element<'_, ()> = Button::new(
            column![
                Space::new().width(Length::Fill).height(42.0),
                text("Ocean").size(13),
            ]
            .spacing(5),
        )
        .width(Length::Fixed(160.0))
        .height(Length::Shrink)
        .padding([8, 8])
        .into();

        let mut tree = Tree::new(&card);
        let renderer = <iced::Renderer as Headless>::new(
            Font::DEFAULT,
            Pixels(crate::DEFAULT_TEXT_SIZE),
            Some("tiny-skia"),
        )
        .await
        .ok_or("headless renderer")?;
        let limits = Limits::new(Viewport::ZERO, Viewport::new(300.0, 300.0));
        let layout = card.as_widget_mut().layout(&mut tree, &renderer, &limits);
        assert!(
            layout.size().height > 60.0,
            "expected card height > 60px, got {}",
            layout.size().height
        );
        Ok(())
    }

    #[tokio::test]
    async fn pointer_click_releases_focus_while_keyboard_focus_still_activates()
    -> Result<(), &'static str> {
        let mut element: Element<'_, ()> = button("Copy").on_press(()).into();
        let mut tree = Tree::new(&element);
        let renderer = <iced::Renderer as Headless>::new(
            Font::DEFAULT,
            Pixels(crate::DEFAULT_TEXT_SIZE),
            Some("tiny-skia"),
        )
        .await
        .ok_or("headless renderer")?;
        let viewport = Rectangle::with_size(Viewport::new(200.0, 80.0));
        let node = element.as_widget_mut().layout(
            &mut tree,
            &renderer,
            &Limits::new(Viewport::ZERO, viewport.size()),
        );
        let layout = Layout::new(&node);
        let center = layout.bounds().center();

        let mut messages = Vec::new();
        for event in [
            Event::Mouse(mouse::Event::CursorMoved { position: center }),
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
        ] {
            element.as_widget_mut().update(
                &mut tree,
                &event,
                layout,
                mouse::Cursor::Available(center),
                &renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut messages),
                &viewport,
            );
        }
        assert_eq!(messages.len(), 1);

        // Subsequent keypresses (e.g. Ctrl+V or Enter) must not light up or re-trigger the button.
        let mut key_messages = Vec::new();
        for event in [
            key_pressed(keyboard::Key::Character("v".into()), Modifiers::CTRL),
            key_pressed(keyboard::Key::Named(Named::Enter), Modifiers::empty()),
        ] {
            element.as_widget_mut().update(
                &mut tree,
                &event,
                layout,
                mouse::Cursor::Available(Point::new(190.0, 70.0)),
                &renderer,
                &mut clipboard::Null,
                &mut Shell::new(&mut key_messages),
                &viewport,
            );
        }
        assert!(key_messages.is_empty());

        let mut any_focused = false;
        let mut any_visible = false;
        focus::for_each_control(&mut element, &mut tree, layout, &renderer, |_, control| {
            any_focused |= control.is_focused();
            any_visible |= control.is_visible();
        });
        assert!(!any_focused);
        assert!(!any_visible);

        // Keyboard focus (`Tab`) still shows visible focus and activates on Enter.
        focus::for_each_control(&mut element, &mut tree, layout, &renderer, |_, control| {
            control.focus_with_keyboard();
        });
        let enter = key_pressed(keyboard::Key::Named(Named::Enter), Modifiers::empty());
        let mut keyboard_messages = Vec::new();
        element.as_widget_mut().update(
            &mut tree,
            &enter,
            layout,
            mouse::Cursor::Unavailable,
            &renderer,
            &mut clipboard::Null,
            &mut Shell::new(&mut keyboard_messages),
            &viewport,
        );
        assert_eq!(keyboard_messages.len(), 1);

        let mut visible_after_keyboard = false;
        focus::for_each_control(&mut element, &mut tree, layout, &renderer, |_, control| {
            visible_after_keyboard |= control.is_visible();
        });
        assert!(visible_after_keyboard);
        Ok(())
    }
}
