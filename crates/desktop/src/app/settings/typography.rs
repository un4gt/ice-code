use std::fmt;

use ice_ui::select::select;
use iced::{Element, Font, font, widget::column};
use serde::{Deserialize, Serialize};
use shadcn_iced::switch::switch;

use super::{Message, group, separator, setting_keyed};
use crate::app::i18n;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub(in crate::app) struct Typography {
    pub(in crate::app) ui_font: TextFont,
    pub(in crate::app) ui_size: u8,
    pub(in crate::app) chat_font: TextFont,
    pub(in crate::app) input_font: TextFont,
    pub(in crate::app) chat_size: u8,
    pub(in crate::app) input_size: u8,
    pub(in crate::app) wrap_code: bool,
}

impl Typography {
    const MIN_SIZE: u8 = 8;
    const MAX_SIZE: u8 = 24;
    pub(in crate::app) const MIN_UI_SIZE: u8 = 9;
    pub(in crate::app) const MAX_UI_SIZE: u8 = 20;
    pub(in crate::app) const DEFAULT_UI_SIZE: u8 = 11;

    pub(super) const DEFAULTS: Self = Self {
        ui_font: TextFont::Default,
        ui_size: Self::DEFAULT_UI_SIZE,
        chat_font: TextFont::Default,
        input_font: TextFont::Default,
        chat_size: 14,
        input_size: 14,
        wrap_code: true,
    };

    pub(in crate::app) fn ui_size(self) -> f32 {
        f32::from(self.ui_size.clamp(Self::MIN_UI_SIZE, Self::MAX_UI_SIZE))
    }

    pub(in crate::app) fn ui_scale(self) -> f32 {
        self.ui_size() / f32::from(Self::DEFAULT_UI_SIZE)
    }

    pub(in crate::app) fn apply_ui(self) {
        let family = self.ui_font.into();
        let scale = self.ui_scale();
        #[cfg(test)]
        ice_ui::set_thread_ui_typography(family, scale);
        #[cfg(not(test))]
        ice_ui::set_ui_typography(family, scale);
    }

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
    const ALL: [Self; 4] = [Self::Default, Self::SansSerif, Self::Serif, Self::Monospace];

    pub(in crate::app) fn font(self) -> Font {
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

    #[allow(dead_code)]
    pub(in crate::app) fn font_for(self, locale: i18n::Locale) -> Font {
        match self {
            Self::Default => crate::app::style::font_ui(locale),
            other => other.font(),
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

pub(super) fn view(preferences: Typography) -> Element<'static, Message> {
    let t = i18n::settings();
    group(
        t.typography_group,
        column![
            setting_keyed(
                "Interface font",
                t.ui_font_title,
                t.ui_font_desc,
                select(Some(preferences.ui_font), Message::UiFont).options(TextFont::ALL)
            ),
            separator(),
            setting_keyed(
                "Interface font size",
                t.ui_font_size_title,
                t.ui_font_size_desc,
                select(Some(preferences.ui_size), Message::UiFontSize)
                    .options(Typography::MIN_UI_SIZE..=Typography::MAX_UI_SIZE)
                    .compact()
            ),
            separator(),
            setting_keyed(
                "Chat font",
                t.chat_font_title,
                t.chat_font_desc,
                select(Some(preferences.chat_font), Message::ChatFont).options(TextFont::ALL)
            ),
            separator(),
            setting_keyed(
                "Chat font size",
                t.chat_font_size_title,
                t.chat_font_size_desc,
                select(Some(preferences.chat_size), Message::ChatFontSize)
                    .options(Typography::MIN_SIZE..=Typography::MAX_SIZE)
                    .compact()
            ),
            separator(),
            setting_keyed(
                "Input font",
                t.input_font_title,
                t.input_font_desc,
                select(Some(preferences.input_font), Message::InputFont).options(TextFont::ALL)
            ),
            separator(),
            setting_keyed(
                "Input font size",
                t.input_font_size_title,
                t.input_font_size_desc,
                select(Some(preferences.input_size), Message::InputFontSize)
                    .options(Typography::MIN_SIZE..=Typography::MAX_SIZE)
                    .compact()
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

#[cfg(test)]
mod tests {
    use super::*;

    struct ResetUiTypography;

    impl Drop for ResetUiTypography {
        fn drop(&mut self) {
            Typography::DEFAULTS.apply_ui();
        }
    }

    #[test]
    fn ui_typography_defaults_deserialize_clamps_and_applies()
    -> Result<(), Box<dyn std::error::Error>> {
        let _reset = ResetUiTypography;
        assert_eq!(Typography::DEFAULTS.ui_font, TextFont::Default);
        assert_eq!(Typography::DEFAULTS.ui_size, Typography::DEFAULT_UI_SIZE);
        assert!((Typography::DEFAULTS.ui_scale() - 1.0).abs() < f32::EPSILON);

        // Existing configs without ui_font / ui_size must keep loading with defaults.
        let legacy: Typography = serde_json::from_str(
            r#"{"chat_font":"serif","input_font":"monospace","chat_size":14,"input_size":13,"wrap_code":false}"#,
        )?;
        assert_eq!(legacy.ui_font, TextFont::Default);
        assert_eq!(legacy.ui_size, Typography::DEFAULT_UI_SIZE);
        assert_eq!(legacy.chat_font, TextFont::Serif);
        assert_eq!(legacy.input_font, TextFont::Monospace);

        let clamped_low = Typography {
            ui_size: 2,
            ..Typography::DEFAULTS
        };
        assert_eq!(clamped_low.ui_size(), f32::from(Typography::MIN_UI_SIZE));
        let clamped_high = Typography {
            ui_size: 99,
            ..Typography::DEFAULTS
        };
        assert_eq!(clamped_high.ui_size(), f32::from(Typography::MAX_UI_SIZE));

        let custom = Typography {
            ui_font: TextFont::Serif,
            ui_size: 16,
            ..Typography::DEFAULTS
        };
        custom.apply_ui();
        assert_eq!(ice_ui::ui_font_family(), ice_ui::FontFamily::Serif);
        assert!((ice_ui::ui_scale() - (16.0 / 11.0)).abs() < 1e-5);
        assert!((ice_ui::scaled(11.0) - 16.0).abs() < 1e-4);
        Ok(())
    }
}
