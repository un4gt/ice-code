//! Compact select control built on `shadcn-iced` primitives.

use iced::widget::{Row, container, scrollable, text};
use iced::{Alignment, Background, Length, Padding, Pixels, Theme, border};
use shadcn_iced::icon::lucide;
use shadcn_iced::menu::{self, menu_tokens};
use shadcn_iced::primitive::{Align, Anchored, Pressable, Side, listbox};
use shadcn_iced::scroll_area;
pub use shadcn_iced::select::Size;
use shadcn_iced::theme::alpha;
use shadcn_iced::{Element, style, tokens};

use crate::ellipsized::sized_label;

mod typeahead;

enum Entry<T> {
    Option(T, String, bool),
    Label(String),
    Separator,
}

#[derive(Clone, Copy)]
enum WidthMode {
    Auto { min_rem: f32, max_rem: f32 },
    Explicit(Length),
}

/// A compact dropdown select control with configurable font size.
pub struct Select<'a, T, Message> {
    selected: Option<T>,
    entries: Vec<Entry<T>>,
    on_select: Box<dyn Fn(T) -> Message + 'a>,
    placeholder: String,
    width: WidthMode,
    size: Size,
    text_size: f32,
    disabled: bool,
    invalid: bool,
    align_item_with_trigger: bool,
    animate: bool,
}

/// Creates a compact [`Select`] with the given selected value.
pub fn select<'a, T: PartialEq + 'a, Message: Clone + 'a>(
    selected: Option<T>,
    on_select: impl Fn(T) -> Message + 'a,
) -> Select<'a, T, Message> {
    Select {
        selected,
        entries: Vec::new(),
        on_select: Box::new(on_select),
        placeholder: String::new(),
        width: WidthMode::Auto {
            min_rem: 6.5,
            max_rem: 16.0,
        },
        size: Size::Sm,
        text_size: crate::ui_text_size(),
        disabled: false,
        invalid: false,
        align_item_with_trigger: false,
        animate: false,
    }
}

impl<'a, T: PartialEq + 'a, Message: Clone + 'a> Select<'a, T, Message> {
    /// Appends an option with an explicit label.
    pub fn option(mut self, value: T, label: impl Into<String>) -> Self {
        self.entries.push(Entry::Option(value, label.into(), false));
        self
    }

    /// Appends options from an iterator, using [`ToString`] for labels.
    pub fn options(mut self, values: impl IntoIterator<Item = T>) -> Self
    where
        T: ToString,
    {
        for value in values {
            let label = value.to_string();
            self.entries.push(Entry::Option(value, label, false));
        }
        self
    }

    /// Appends a disabled option.
    pub fn disabled_option(mut self, value: T, label: impl Into<String>) -> Self {
        self.entries.push(Entry::Option(value, label.into(), true));
        self
    }

    /// Appends a non-interactive group label.
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.entries.push(Entry::Label(label.into()));
        self
    }

    /// Appends a horizontal separator.
    pub fn separator(mut self) -> Self {
        self.entries.push(Entry::Separator);
        self
    }

    /// Sets the placeholder shown when no option is selected.
    pub fn placeholder(mut self, placeholder: impl Into<String>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// Sets the width of the trigger.
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = WidthMode::Explicit(width.into());
        self
    }

    /// Uses the wide preset width bounds for settings controls while fitting option lengths.
    pub fn wide(mut self) -> Self {
        self.width = WidthMode::Auto {
            min_rem: 8.0,
            max_rem: 18.0,
        };
        self
    }

    /// Uses the compact preset width for short numeric or code options.
    pub fn compact(mut self) -> Self {
        self.width = WidthMode::Auto {
            min_rem: 4.5,
            max_rem: 8.0,
        };
        self
    }

    /// Sets the height density of the trigger.
    pub fn size(mut self, size: Size) -> Self {
        self.size = size;
        self
    }

    /// Sets the logical font size used in both the trigger and option rows.
    pub fn text_size(mut self, text_size: f32) -> Self {
        self.text_size = text_size;
        self
    }

    /// Disables interaction with the select.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Marks the select as invalid.
    pub fn invalid(mut self, invalid: bool) -> Self {
        self.invalid = invalid;
        self
    }

    /// Sets whether the popup aligns the selected option over the trigger.
    pub fn align_item_with_trigger(mut self, align: bool) -> Self {
        self.align_item_with_trigger = align;
        self
    }

    /// Sets whether the popup animates when opening and closing.
    pub fn animate(mut self, animate: bool) -> Self {
        self.animate = animate;
        self
    }
}

fn trigger_height(size: Size, text_size: f32) -> f32 {
    let base: f32 = match size {
        Size::Sm => 28.0,
        Size::Default => 32.0,
    };
    if crate::ui_scale() <= 1.0 && text_size <= crate::DEFAULT_TEXT_SIZE {
        base
    } else {
        base.max((crate::line_height_px(text_size) + 12.0).round())
    }
}

fn trigger_radius(size: Size, _tokens: &shadcn_iced::Tokens) -> f32 {
    match size {
        Size::Default => 8.0,
        Size::Sm => crate::ITEM_RADIUS,
    }
}

fn estimate_label_width(label: &str, text_size: f32) -> f32 {
    let ems: f32 = label
        .chars()
        .map(|ch| {
            if ch.is_ascii() {
                match ch {
                    ' ' | 'i' | 'l' | 'I' | '!' | '|' | '.' | ',' | ':' | ';' | '\'' => 0.32,
                    'f' | 'j' | 'r' | 't' | '(' | ')' | '[' | ']' | '-' | '/' => 0.42,
                    'm' | 'w' | 'M' | 'W' => 0.82,
                    c if c.is_ascii_uppercase() => 0.66,
                    _ => 0.55,
                }
            } else {
                1.02
            }
        })
        .sum();
    ems * text_size
}

fn fitted_width<T>(
    entries: &[Entry<T>],
    placeholder: &str,
    text_size: f32,
    icon_size: f32,
    min_rem: f32,
    max_rem: f32,
) -> f32 {
    let scale = crate::ui_scale().clamp(1.0, 1.35);
    let min_width = crate::rem(min_rem) * scale;
    let max_width = crate::rem(max_rem) * scale;
    let longest = entries
        .iter()
        .filter_map(|entry| match entry {
            Entry::Option(_, label, _) | Entry::Label(label) => Some(label.as_str()),
            Entry::Separator => None,
        })
        .chain(std::iter::once(placeholder))
        .map(|label| estimate_label_width(label, text_size))
        .fold(0.0f32, f32::max);
    // Horizontal chrome: trigger/menu paddings + gap + checkmark/chevron icon + small breathing room.
    let chrome = 10.0 + 8.0 + 8.0 + icon_size + 18.0;
    (longest + chrome).ceil().clamp(min_width, max_width)
}

impl<'a, T: PartialEq + 'a, Message: Clone + 'a> From<Select<'a, T, Message>>
    for Element<'a, Message>
{
    fn from(select: Select<'a, T, Message>) -> Self {
        let selected_label = select.entries.iter().find_map(|entry| match entry {
            Entry::Option(value, label, _) if Some(value) == select.selected.as_ref() => {
                Some(label.clone())
            }
            _ => None,
        });

        let has_value = selected_label.is_some();
        let invalid = select.invalid;
        let size = select.size;
        let text_size = select.text_size;
        let unit = text_size / 0.875;
        let line_height = crate::line_height_px(text_size);
        let icon_size = crate::icon_size(text_size);
        let resolved_width = match select.width {
            WidthMode::Auto { min_rem, max_rem } => Length::Fixed(fitted_width(
                &select.entries,
                &select.placeholder,
                text_size,
                icon_size,
                min_rem,
                max_rem,
            )),
            WidthMode::Explicit(length) => length,
        };
        let opacity = if select.disabled {
            style::DISABLED_OPACITY
        } else {
            1.0
        };
        let label_width = if resolved_width == Length::Shrink {
            Length::Shrink
        } else {
            Length::Fill
        };
        let label_text = selected_label.unwrap_or(select.placeholder);

        let trigger = Pressable::new(
            Row::new()
                .push(sized_label(&label_text, None, label_width, text_size))
                .push(
                    lucide::CHEVRON_DOWN
                        .sized(icon_size)
                        .style(move |theme: &Theme| text::Style {
                            color: Some(alpha(tokens(theme).palette.muted_foreground, opacity)),
                        }),
                )
                .spacing(6)
                .align_y(Alignment::Center)
                .height(Length::Fill),
        )
        .width(resolved_width)
        .height(trigger_height(size, text_size))
        .padding(Padding {
            top: 0.0,
            right: 8.0,
            bottom: 0.0,
            left: 10.0,
        })
        .disabled(select.disabled)
        .focusable(true)
        .focus_style(move |theme, status, focused| {
            let t = tokens(theme);
            let mut appearance = shadcn_iced::select::trigger(theme, status, invalid);
            let hovered = matches!(
                status,
                iced::widget::button::Status::Hovered | iced::widget::button::Status::Pressed
            );
            if !t.is_dark() && hovered {
                appearance.background = Some(Background::Color(alpha(t.palette.muted, 0.85)));
            } else if t.is_dark() && !invalid {
                appearance.background = Some(Background::Color(if hovered {
                    alpha(t.palette.accent, 0.65)
                } else {
                    alpha(t.palette.card, 0.7)
                }));
                appearance.border.color = alpha(t.palette.border, 0.78);
            }
            appearance.border.radius = border::radius(trigger_radius(size, &t));
            if focused && !invalid {
                appearance.border.color = t.palette.ring;
            }
            if !has_value {
                appearance.text_color = alpha(t.palette.muted_foreground, opacity);
            }
            appearance
        })
        .ring(move |theme, _status, focused| {
            focused.then(|| {
                let t = tokens(theme);
                let radius = trigger_radius(size, &t);
                if invalid {
                    style::invalid_outset_ring(&t, radius)
                } else {
                    style::ring(&t, radius)
                }
            })
        });

        if select.disabled {
            return trigger.into();
        }

        let selected_index = select.entries.iter().position(|entry| {
            matches!(entry, Entry::Option(value, ..) if select.selected.as_ref() == Some(value))
        });

        let mut list = listbox::Listbox::new(menu::highlight)
            .highlighted(selected_index)
            .typeahead(true);
        let label_size = (text_size - 1.0).max(9.0);
        let label_leading = crate::line_height_px(label_size);
        let option_height = line_height + menu::ITEM_PADDING.top + menu::ITEM_PADDING.bottom;
        let label_height = label_leading + menu::ITEM_PADDING.top + menu::ITEM_PADDING.bottom;

        let mut item_top = 5.0;
        let mut aligned = None;
        let mut first = None;
        for entry in &select.entries {
            let entry_height = match entry {
                Entry::Option(value, ..) => {
                    let item = (item_top, option_height);
                    first.get_or_insert(item);
                    if select.selected.as_ref() == Some(value) {
                        aligned = Some(item);
                    }
                    option_height
                }
                Entry::Label(_) => label_height,
                Entry::Separator => 17.0,
            };
            item_top += entry_height;
        }
        let (aligned_top, aligned_height) = aligned.or(first).unwrap_or_default();

        let mut shortcuts = Vec::new();
        let mut selected_shortcut = None;

        for entry in select.entries {
            list = match entry {
                Entry::Option(value, label, disabled) => {
                    let is_selected = select.selected.as_ref() == Some(&value);
                    let text_value = label.clone();
                    let message = (!disabled).then(|| (select.on_select)(value));
                    if let Some(message) = &message {
                        if is_selected {
                            selected_shortcut = Some(shortcuts.len());
                        }
                        shortcuts.push((label.clone(), message.clone()));
                    }
                    let label = text(label)
                        .size(text_size)
                        .font(crate::ui_font())
                        .line_height(Pixels(line_height))
                        .wrapping(text::Wrapping::None)
                        .style(move |theme: &Theme| text::Style {
                            color: disabled.then(|| {
                                alpha(
                                    menu_tokens(theme).palette.popover_foreground,
                                    style::DISABLED_OPACITY,
                                )
                            }),
                        });
                    let check = container(is_selected.then(|| lucide::CHECK.sized(icon_size)))
                        .width(icon_size)
                        .into();

                    list.item(
                        listbox::row(label, Some(check))
                            .spacing(8.0)
                            .padding(menu::ITEM_PADDING.right(8)),
                        message,
                    )
                    .text_value(text_value)
                }
                Entry::Label(label) => list.push(
                    container(text(label).size(label_size).font(crate::ui_font()).style(
                        |theme: &Theme| text::Style {
                            color: Some(menu_tokens(theme).palette.muted_foreground),
                        },
                    ))
                    .padding(menu::ITEM_PADDING),
                ),
                Entry::Separator => list.push(container(menu::separator()).padding([4, 0])),
            };
        }

        let panel = container(listbox::region(
            scrollable(list.padding(5).width(Length::Fill))
                .width(Length::Fill)
                .direction(scrollable::Direction::Vertical(scroll_area::scrollbar()))
                .style(scroll_area::style),
        ))
        .padding(1)
        .style(crate::floating_panel);

        let panel = if select.align_item_with_trigger {
            panel
        } else {
            panel.max_height(360)
        };

        let min_popup_width = match resolved_width {
            Length::Fixed(w) => w.min(unit * 9.0),
            _ => unit * 9.0,
        };
        let anchored = Anchored::new(trigger, panel)
            .side(Side::Bottom)
            .align(Align::End)
            .anchor_width(min_popup_width)
            .offset(4.0)
            .outset(1.0)
            .close_on_select(true)
            .menu_keys(true)
            .modal(true)
            .animate(select.animate)
            .focus_ring(move |theme| {
                let t = tokens(theme);
                style::focus_visible(&t, trigger_radius(size, &t))
            });

        let element = if select.align_item_with_trigger {
            anchored.align_item(aligned_top, aligned_height).into()
        } else {
            anchored.into()
        };

        typeahead::trigger(element, shortcuts, selected_shortcut)
    }
}
