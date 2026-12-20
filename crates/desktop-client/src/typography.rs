use crate::i18n;
use iced::{Font, font};
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct Typography {
    pub ui_font: TextFont,
    pub ui_size: u8,
    pub chat_font: TextFont,
    pub input_font: TextFont,
    pub chat_size: u8,
    pub input_size: u8,
    pub wrap_code: bool,
    pub render_math: bool,
}

impl Typography {
    pub const MIN_SIZE: u8 = 8;
    pub const MAX_SIZE: u8 = 24;
    pub const MIN_UI_SIZE: u8 = 9;
    pub const MAX_UI_SIZE: u8 = 20;
    pub const DEFAULT_UI_SIZE: u8 = ice_ui::DEFAULT_UI_SIZE;

    pub const DEFAULTS: Self = Self {
        ui_font: TextFont::Default,
        ui_size: Self::DEFAULT_UI_SIZE,
        chat_font: TextFont::Default,
        input_font: TextFont::Default,
        chat_size: 14,
        input_size: 14,
        wrap_code: true,
        render_math: true,
    };

    pub fn ui_size(self) -> f32 {
        f32::from(self.ui_size.clamp(Self::MIN_UI_SIZE, Self::MAX_UI_SIZE))
    }

    pub fn ui_scale(self) -> f32 {
        self.ui_size() / f32::from(Self::DEFAULT_UI_SIZE)
    }

    pub fn apply_ui(self) {
        let family = self.ui_font.into();
        let scale = self.ui_scale();
        #[cfg(test)]
        ice_ui::set_thread_ui_typography(family, scale);
        #[cfg(not(test))]
        ice_ui::set_ui_typography(family, scale);
    }

    pub fn chat_size(self) -> f32 {
        f32::from(self.chat_size.clamp(Self::MIN_SIZE, Self::MAX_SIZE))
    }

    pub fn input_size(self) -> f32 {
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
pub enum TextFont {
    #[default]
    Default,
    SansSerif,
    Serif,
    Monospace,
}

impl From<TextFont> for ice_ui::FontFamily {
    fn from(value: TextFont) -> Self {
        match value {
            TextFont::Default => Self::Default,
            TextFont::SansSerif => Self::SansSerif,
            TextFont::Serif => Self::Serif,
            TextFont::Monospace => Self::Monospace,
        }
    }
}

impl TextFont {
    pub const ALL: [Self; 4] = [Self::Default, Self::SansSerif, Self::Serif, Self::Monospace];

    pub fn font(self) -> Font {
        let family = match self {
            Self::Default => {
                return ice_ui::FontFamily::Default.with_weight(font::Weight::Normal);
            }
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
        let t = i18n::settings();
        formatter.write_str(match self {
            Self::Default => t.font_default,
            Self::SansSerif => t.font_sans,
            Self::Serif => t.font_serif,
            Self::Monospace => t.font_mono,
        })
    }
}
