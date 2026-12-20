use std::sync::LazyLock;

use ice_ui::select::select;
use iced::{Element, widget::column};
use shadcn_iced::switch::switch;

use super::{Message, Settings, group, separator, setting_keyed};
use crate::i18n;
pub use ice_desktop_client::typography::*;

// Use the same database as the renderer, including per-user and bundled fonts.
static MONOSPACE_FONTS: LazyLock<Vec<String>> = LazyLock::new(|| {
    let mut fonts = iced::advanced::graphics::text::font_system()
        .write()
        .unwrap_or_else(|error| error.into_inner());
    let mut families: Vec<_> = fonts
        .raw()
        .db()
        .faces()
        .filter(|face| face.monospaced)
        .filter_map(|face| face.families.first())
        .filter(|(name, _)| !name.starts_with("Symbols Nerd Font"))
        .map(|(name, _)| name.clone())
        .collect();
    families.sort_unstable();
    families.dedup();
    families
});

impl Settings {
    pub fn terminal_font(&self) -> Option<&'static str> {
        let saved = self.terminal_font.as_ref()?;
        let index = MONOSPACE_FONTS.binary_search(saved).ok()?;
        Some(&MONOSPACE_FONTS[index])
    }
}

pub(super) fn view(
    preferences: Typography,
    terminal_font: Option<&'static str>,
) -> Element<'static, Message> {
    let t = i18n::settings();
    let mut terminal_fonts = select(Some(terminal_font), |font| {
        Message::TerminalFont(font.map(str::to_owned))
    })
    .option(None, t.font_default)
    .wide();
    for family in MONOSPACE_FONTS.iter() {
        terminal_fonts = terminal_fonts.option(Some(family.as_str()), family.as_str());
    }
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
                "Terminal font",
                t.terminal_font_title,
                t.terminal_font_desc,
                terminal_fonts
            ),
            separator(),
            setting_keyed(
                "Word wrap",
                t.word_wrap_title,
                t.word_wrap_desc,
                switch(preferences.wrap_code).on_toggle(Message::WrapCode)
            ),
            separator(),
            setting_keyed(
                "Render math",
                t.render_math_title,
                t.render_math_desc,
                switch(preferences.render_math).on_toggle(Message::RenderMath)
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
        for size in Typography::MIN_UI_SIZE..=Typography::MAX_UI_SIZE {
            Typography {
                ui_size: size,
                ..custom
            }
            .apply_ui();
            let root = f32::from(size);
            assert!((ice_ui::style::text_base() - root).abs() < 1e-4);
            assert!((ice_ui::style::text_sm() - root * 0.875).abs() < 1e-4);
            assert!((ice_ui::style::text_xs() - root * 0.75).abs() < 1e-4);
            assert!((crate::navigation::sidebar_width() - root * 15.0).abs() < 1e-4);
        }
        let preferences = Typography {
            ui_size: 13,
            ..custom
        };
        preferences.apply_ui();
        let viewport = iced::Size::new(1536.0, 864.0);
        let size = crate::dialog_size(viewport, 32.5, 1.25);
        assert_eq!(size.width * 1.25, 1300.0);
        assert_eq!(size.height * 1.25, 974.0);
        assert_eq!(preferences.chat_size(), 14.0);
        assert_eq!(preferences.input_size(), 14.0);
        Ok(())
    }
}
