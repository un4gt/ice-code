use std::fmt;

use iced::{Element, Font, font, widget::column};
use serde::{Deserialize, Serialize};
use shadcn_iced::{
    select::{Size, select},
    separator::separator,
    switch::switch,
};

use super::{Message, group, setting};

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
}

impl fmt::Display for TextFont {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Default => "Default",
            Self::SansSerif => "Sans serif",
            Self::Serif => "Serif",
            Self::Monospace => "Monospace",
        })
    }
}

pub(super) fn view(preferences: Typography) -> Element<'static, Message> {
    group(
        "Typography",
        column![
            setting(
                "Chat font",
                "Conversation messages.",
                select(Some(preferences.chat_font), Message::ChatFont)
                    .options(TextFont::ALL)
                    .width(136)
                    .size(Size::Sm)
            ),
            separator(),
            setting(
                "Chat font size",
                "Size of text in conversation messages.",
                select(Some(preferences.chat_size), Message::ChatFontSize)
                    .options(Typography::MIN_SIZE..=Typography::MAX_SIZE)
                    .width(136)
                    .size(Size::Sm)
            ),
            separator(),
            setting(
                "Input font",
                "The composer’s font family.",
                select(Some(preferences.input_font), Message::InputFont)
                    .options(TextFont::ALL)
                    .width(136)
                    .size(Size::Sm)
            ),
            separator(),
            setting(
                "Input font size",
                "Size of text in the composer.",
                select(Some(preferences.input_size), Message::InputFontSize)
                    .options(Typography::MIN_SIZE..=Typography::MAX_SIZE)
                    .width(136)
                    .size(Size::Sm)
            ),
            separator(),
            setting(
                "Word wrap",
                "Wrap long lines in conversation code blocks.",
                switch(preferences.wrap_code).on_toggle(Message::WrapCode)
            ),
        ],
    )
}
