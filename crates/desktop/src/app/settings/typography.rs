use std::fmt;

use ice_ui::select::{Size, select};
use iced::{Element, Font, font, widget::column};
use serde::{Deserialize, Serialize};
use shadcn_iced::{separator::separator, switch::switch};

use super::{Message, group, setting_keyed};
use crate::app::i18n::Locale;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub(in crate::app) struct Typography {
    pub(in crate::app) chat_font: TextFont,
    pub(in crate::app) input_font: TextFont,
    pub(in crate::app) chat_size: u8,
    pub(in crate::app) input_size: u8,
    pub(in crate::app) wrap_code: bool,
}

impl Typography {
    const MIN_SIZE: u8 = 8;
    const MAX_SIZE: u8 = 24;

    pub(super) const DEFAULTS: Self = Self {
        chat_font: TextFont::Default,
        input_font: TextFont::Default,
        chat_size: 10,
        input_size: 11,
        wrap_code: true,
    };

    pub(in crate::app) fn chat_size(self) -> f32 {
        f32::from(self.chat_size.clamp(Self::MIN_SIZE, Self::MAX_SIZE))
    }

    pub(in crate::app) fn input_size(self) -> f32 {
        f32::from(self.input_size.clamp(Self::MIN_SIZE, Self::MAX_SIZE))
    }
}

impl Default for Typography {
    fn default() -> Self {
        Self::DEFAULTS
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(in crate::app) enum TextFont {
    #[default]
    Default,
    SansSerif,
    Serif,
    Monospace,
}

impl TextFont {
    const ALL: [Self; 4] = [Self::Default, Self::SansSerif, Self::Serif, Self::Monospace];

    pub(in crate::app) fn font(self) -> Font {
        let family = match self {
            Self::Default => return shadcn_iced::font::sans(),
            Self::SansSerif => font::Family::SansSerif,
            Self::Serif => font::Family::Serif,
            Self::Monospace => font::Family::Monospace,
        };
        Font {
            family,
            ..Font::DEFAULT
        }
    }
    pub(in crate::app) fn label(self, locale: Locale) -> &'static str {
        let t = locale.settings();
        match self {
            Self::Default => t.font_default,
            Self::SansSerif => t.font_sans,
            Self::Serif => t.font_serif,
            Self::Monospace => t.font_mono,
        }
    }
}

impl fmt::Display for TextFont {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.label(Locale::En))
    }
}

fn font_select(
    selected: TextFont,
    locale: Locale,
    on_select: fn(TextFont) -> Message,
) -> ice_ui::select::Select<'static, TextFont, Message> {
    TextFont::ALL
        .into_iter()
        .fold(select(Some(selected), on_select), |control, font| {
            control.option(font, font.label(locale))
        })
}

pub(super) fn view(preferences: Typography, locale: Locale) -> Element<'static, Message> {
    let t = locale.settings();
    group(
        t.typography_group,
        column![
            setting_keyed(
                "Chat font",
                t.chat_font_title,
                t.chat_font_desc,
                font_select(preferences.chat_font, locale, Message::ChatFont)
                    .width(136)
                    .size(Size::Sm)
            ),
            separator(),
            setting_keyed(
                "Chat font size",
                t.chat_font_size_title,
                t.chat_font_size_desc,
                select(Some(preferences.chat_size), Message::ChatFontSize)
                    .options(Typography::MIN_SIZE..=Typography::MAX_SIZE)
                    .width(136)
                    .size(Size::Sm)
            ),
            separator(),
            setting_keyed(
                "Input font",
                t.input_font_title,
                t.input_font_desc,
                font_select(preferences.input_font, locale, Message::InputFont)
                    .width(136)
                    .size(Size::Sm)
            ),
            separator(),
            setting_keyed(
                "Input font size",
                t.input_font_size_title,
                t.input_font_size_desc,
                select(Some(preferences.input_size), Message::InputFontSize)
                    .options(Typography::MIN_SIZE..=Typography::MAX_SIZE)
                    .width(136)
                    .size(Size::Sm)
            ),
            separator(),
            setting_keyed(
                "Word wrap",
                t.word_wrap_title,
                t.word_wrap_desc,
                switch(preferences.wrap_code).on_toggle(Message::WrapCode)
            ),
        ],
    )
}
