//! Compact desktop breadcrumb built on `shadcn-iced` primitives.
//!
//! Uses a subtle text `/` separator by default instead of the wide 45-degree
//! Lucide slash icon so header trails keep the same upright cadence as text.

use iced::widget::button::{Status, Style};
use iced::widget::{Row, Text, container, text};
use iced::{Alignment, Pixels, Theme};
use shadcn_iced::icon::{Icon, lucide};
use shadcn_iced::primitive::Pressable;
use shadcn_iced::theme::alpha;
use shadcn_iced::{Element, style, tokens};

const SEPARATOR_ALPHA: f32 = 0.65;

enum Item<'a, Message> {
    Link(String, Option<Message>),
    Page(String),
    Ellipsis,
    Custom(Element<'a, Message>),
}

enum Separator {
    Text(&'static str),
    Icon(Icon),
}

/// A breadcrumb trail with a text `/` separator by default.
pub struct Breadcrumb<'a, Message> {
    items: Vec<Item<'a, Message>>,
    separator: Separator,
    text_size: f32,
    spacing: f32,
}

/// Creates an empty [`Breadcrumb`] separated by a `/` text glyph.
pub fn breadcrumb<'a, Message: Clone + 'a>() -> Breadcrumb<'a, Message> {
    Breadcrumb {
        items: Vec::new(),
        separator: Separator::Text("/"),
        text_size: crate::ui_text_size(),
        spacing: 8.0,
    }
}

/// Renders a muted `/` breadcrumb separator matching surrounding text size.
pub fn slash<'a>(size: impl Into<Pixels>) -> Text<'a> {
    text("/")
        .size(size)
        .font(crate::ui_font())
        .style(separator_style)
}

impl<'a, Message: Clone + 'a> Breadcrumb<'a, Message> {
    /// Appends a clickable link.
    pub fn link(mut self, label: impl Into<String>, on_press: Message) -> Self {
        self.items.push(Item::Link(label.into(), Some(on_press)));
        self
    }

    /// Appends the current page (the last item).
    pub fn page(mut self, label: impl Into<String>) -> Self {
        self.items.push(Item::Page(label.into()));
        self
    }

    /// Appends an ellipsis, for collapsed items.
    pub fn ellipsis(mut self) -> Self {
        self.items.push(Item::Ellipsis);
        self
    }

    /// Appends a custom item, e.g. a dropdown menu.
    pub fn item(mut self, element: impl Into<Element<'a, Message>>) -> Self {
        self.items.push(Item::Custom(element.into()));
        self
    }

    /// Sets the separator to an icon.
    pub fn separator(mut self, icon: Icon) -> Self {
        self.separator = Separator::Icon(icon);
        self
    }

    /// Sets the separator to a text glyph.
    pub fn separator_text(mut self, label: &'static str) -> Self {
        self.separator = Separator::Text(label);
        self
    }

    /// Sets the font size for text items and text separators.
    pub fn text_size(mut self, size: f32) -> Self {
        self.text_size = size;
        self
    }

    /// Sets the horizontal spacing between items and separators.
    pub fn spacing(mut self, spacing: f32) -> Self {
        self.spacing = spacing;
        self
    }
}

fn link_style(theme: &Theme, status: Status) -> Style {
    let p = tokens(theme).palette;

    Style {
        background: None,
        text_color: match status {
            Status::Hovered | Status::Pressed => p.foreground,
            _ => p.muted_foreground,
        },
        ..Style::default()
    }
}

fn separator_style(theme: &Theme) -> text::Style {
    text::Style {
        color: Some(alpha(
            tokens(theme).palette.muted_foreground,
            SEPARATOR_ALPHA,
        )),
    }
}

fn muted_style(theme: &Theme) -> text::Style {
    text::Style {
        color: Some(tokens(theme).palette.muted_foreground),
    }
}

impl<'a, Message: Clone + 'a> From<Breadcrumb<'a, Message>> for Element<'a, Message> {
    fn from(breadcrumb: Breadcrumb<'a, Message>) -> Self {
        let mut row = Row::new()
            .spacing(breadcrumb.spacing)
            .align_y(Alignment::Center);
        let text_size = breadcrumb.text_size;
        let line_height = Pixels(crate::line_height_px(text_size));
        let count = breadcrumb.items.len();

        for (index, item) in breadcrumb.items.into_iter().enumerate() {
            let element: Element<'a, Message> = match item {
                Item::Link(label, on_press) => {
                    let interactive = on_press.is_some();
                    let link = Pressable::new(
                        text(label)
                            .size(text_size)
                            .font(crate::ui_font())
                            .line_height(line_height),
                    )
                    .on_press_maybe(on_press)
                    .style(link_style);

                    if interactive {
                        crate::blur_pointer_focus(link.focusable(true).ring(
                            |theme, _status, focused| {
                                focused.then(|| {
                                    let t = tokens(theme);
                                    style::ring(&t, t.radius_sm())
                                })
                            },
                        ))
                    } else {
                        link.into()
                    }
                }
                Item::Page(label) => text(label)
                    .size(text_size)
                    .font(crate::ui_font())
                    .line_height(line_height)
                    .style(|theme: &Theme| text::Style {
                        color: Some(tokens(theme).palette.foreground),
                    })
                    .into(),
                Item::Ellipsis => container(
                    lucide::ELLIPSIS
                        .sized(crate::icon_size(text_size))
                        .style(muted_style),
                )
                .center(20)
                .into(),
                Item::Custom(element) => element,
            };

            row = row.push(element);

            if index + 1 < count {
                let sep: Element<'a, Message> = match breadcrumb.separator {
                    Separator::Text(label) => text(label)
                        .size(text_size)
                        .font(crate::ui_font())
                        .style(separator_style)
                        .into(),
                    Separator::Icon(icon) => icon
                        .sized(crate::icon_size(text_size))
                        .style(separator_style)
                        .into(),
                };
                row = row.push(sep);
            }
        }

        row.wrap().vertical_spacing(6).into()
    }
}
