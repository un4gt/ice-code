use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    sync::LazyLock,
};

use crate::{
    button::{self, Button, Size, Variant},
    tooltip::tooltip,
};
use ice::environment::{
    Appearance as EnvironmentAppearance, ThemeFile, ThemePreferences, normalize_theme_id,
};
use iced::{
    Color, Element, Fill, Font, Padding, Shadow, Theme, Vector, border, color,
    widget::{Container, Space, container},
};
use serde::{Deserialize, Serialize};
use shadcn_iced::{
    Icon, Mode,
    theme::{self, tokens},
};

use ice_desktop_i18n::Locale;

pub mod ellipsized;
mod themes;

pub use crate::{rem, scaled, ui_font, ui_font_medium, ui_font_semibold, ui_scale, ui_text};
pub use themes::parse_color;

pub const TEXT_SM: f32 = crate::DEFAULT_TEXT_SIZE;
pub const TEXT_SIZE: u32 = 12;

pub fn text_size() -> f32 {
    scaled(TEXT_SIZE as f32)
}

pub fn text_2xs() -> f32 {
    text_base() * 0.6875
}

pub fn text_xs() -> f32 {
    text_base() * 0.75
}

pub fn text_sm() -> f32 {
    scaled(TEXT_SM)
}

pub fn text_base() -> f32 {
    scaled(f32::from(crate::DEFAULT_UI_SIZE))
}

/// Platform- and locale-aware UI regular font.
pub fn font_ui(locale: Locale) -> Font {
    crate::ui_font_family().with_locale_weight(locale, iced::font::Weight::Normal)
}

/// Platform- and locale-aware medium-emphasis UI font (nav items, buttons, active labels).
pub fn font_medium(locale: Locale) -> Font {
    crate::ui_font_family().with_locale_weight(locale, iced::font::Weight::Medium)
}

/// Platform- and locale-aware heading/display font (draft title, section headers, modals).
pub fn font_heading(locale: Locale) -> Font {
    crate::ui_font_family().with_locale_weight(locale, iced::font::Weight::Semibold)
}

/// Default application font passed to `iced::Settings::default_font`.
pub fn default_font(locale: Locale) -> Font {
    font_ui(locale)
}

/// Unified corner radius scale across chrome, cards, popovers, and modals.
pub struct Radius;

impl Radius {
    pub const XS: f32 = 4.0;
    pub const SM: f32 = 6.0;
    pub const MD: f32 = 8.0;
    pub const LG: f32 = 12.0;
    pub const XL: f32 = 16.0;
    pub const PILL: f32 = 999.0;
}

/// Elevation shadow tiers. Static panels use no shadow; floating chrome and modals step up cleanly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShadowLevel {
    Subtle,
    Floating,
    Modal,
}

pub fn shadow_alpha(level: ShadowLevel, dark: bool, alpha: f32) -> Shadow {
    let alpha = alpha.clamp(0.0, 1.0);
    if alpha <= 0.001 {
        return Shadow::default();
    }
    // iced_tiny_skia 0.14.1 paints the entire shadow on each partial redraw,
    // darkening the modal outside the updated region. Keep its border and backdrop.
    if level == ShadowLevel::Modal && iced_renderer::active_backend() == Some("tiny-skia") {
        return Shadow::default();
    }
    match (level, dark) {
        (ShadowLevel::Subtle, false) => Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.045 * alpha),
            offset: Vector::new(0.0, 1.0),
            blur_radius: 4.0,
        },
        (ShadowLevel::Subtle, true) => Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.28 * alpha),
            offset: Vector::new(0.0, 4.0),
            blur_radius: 14.0,
        },
        (ShadowLevel::Floating, false) => Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.085 * alpha),
            offset: Vector::new(0.0, 6.0),
            blur_radius: 20.0,
        },
        (ShadowLevel::Floating, true) => Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.46 * alpha),
            offset: Vector::new(0.0, 10.0),
            blur_radius: 28.0,
        },
        (ShadowLevel::Modal, false) => Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.14 * alpha),
            offset: Vector::new(0.0, 16.0),
            blur_radius: 44.0,
        },
        (ShadowLevel::Modal, true) => Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.62 * alpha),
            offset: Vector::new(0.0, 22.0),
            blur_radius: 56.0,
        },
    }
}

/// Blends `a` over `b` by factor `t` (`t = 0.0` yields `b`, `t = 1.0` yields `a`).
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color::from_rgba(
        b.r + (a.r - b.r) * t,
        b.g + (a.g - b.g) * t,
        b.b + (a.b - b.b) * t,
        b.a + (a.a - b.a) * t,
    )
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub enum Appearance {
    Forest,
    Graphite,
    #[default]
    Light,
}

impl std::fmt::Display for Appearance {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Forest => "Forest",
            Self::Graphite => "Graphite",
            Self::Light => "Light",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colors {
    pub dark: bool,
    pub mist_chat: bool,
    pub opacity: f32,
    pub background: Color,
    pub sidebar: Color,
    pub surface_subtle: Color,
    pub surface: Color,
    pub surface_raised: Color,
    pub surface_overlay: Color,
    pub elevated: Color,
    pub hover: Color,
    pub selected: Color,
    pub line: Color,
    pub border_subtle: Color,
    pub border: Color,
    pub border_strong: Color,
    pub text: Color,
    pub muted: Color,
    pub faint: Color,
    pub accent: Color,
    pub accent_foreground: Color,
    pub success: Color,
    pub warning: Color,
    pub warning_foreground: Color,
    pub warning_surface: Color,
    pub danger: Color,
    pub danger_solid: Color,
    pub danger_foreground: Color,
    pub error_foreground: Color,
    pub error_surface: Color,
    pub toolbar: Color,
    pub toolbar_foreground: Color,
    pub toolbar_border: Color,
    pub toolbar_control: Color,
    pub toolbar_control_foreground: Color,
    pub toolbar_control_hover: Color,
    pub secondary: Color,
    pub secondary_foreground: Color,
    pub muted_surface: Color,
    pub muted_foreground: Color,
    pub accent_surface: Color,
    pub accent_surface_foreground: Color,
    pub input: Color,
    pub focus: Color,
    pub message_surface: Color,
    pub message_foreground: Color,
    pub message_action: Color,
    pub message_action_foreground: Color,
    pub message_action_hover: Color,
    pub code_background: Color,
    pub code_foreground: Color,
    pub code_border: Color,
    pub inline_code_background: Color,
    pub inline_code_foreground: Color,
    pub composer_surface: Color,
    pub composer_border: Color,
    pub sidebar_foreground: Color,
    pub sidebar_muted: Color,
    pub sidebar_control_surface: Color,
    pub sidebar_row_hover: Color,
    pub sidebar_row_active: Color,
    pub sidebar_row_selected: Color,
    pub sidebar_border: Color,
    pub sidebar_divider: Color,
    pub search_match_background: Color,
    pub search_match_foreground: Color,
    pub search_match_active_background: Color,
    pub search_match_active_foreground: Color,
    pub terminal_background: Color,
    pub terminal_foreground: Color,
    pub terminal_cursor: Color,
    pub terminal_selection: Color,
}

impl Colors {
    fn from_palette(palette: themes::ThemePalette) -> Self {
        use themes::ThemeKind;

        let dark = palette.dark;
        let standard = palette.kind == ThemeKind::Standard;
        let berry = palette.kind == ThemeKind::Berry;

        let surface_subtle = match (palette.kind, dark) {
            (ThemeKind::Standard, false) => palette.secondary,
            (ThemeKind::Standard, true) => mix(palette.surface, palette.canvas, 0.72),
            _ => palette.code_background,
        };
        let selected = match (palette.kind, dark) {
            (ThemeKind::Standard, false) => palette.message_surface,
            (ThemeKind::Standard, true) => palette.message_surface,
            (ThemeKind::Berry, false) => palette.message_surface,
            (ThemeKind::Berry, true) => palette.accent_surface,
            _ => palette.sidebar_row_selected,
        };
        let border_subtle = match (palette.kind, dark) {
            (ThemeKind::Standard, false) => Color::from_rgba8(24, 24, 27, 0.085),
            (ThemeKind::Standard, true) => Color::from_rgba8(255, 255, 255, 0.08),
            (ThemeKind::Berry, _) => palette.border,
            (ThemeKind::Themed, false) => palette.border.scale_alpha(0.68),
            (ThemeKind::Themed, true) => palette.border.scale_alpha(0.48),
        };
        let border_strong = if standard && dark {
            Color::from_rgba8(255, 255, 255, 0.16)
        } else {
            palette.input
        };
        let code_border = match (palette.kind, dark) {
            (ThemeKind::Standard, false) => palette.border.scale_alpha(0.70),
            (ThemeKind::Standard, true) => Color::from_rgba8(255, 255, 255, 0.06),
            (ThemeKind::Berry, _) => palette.border,
            (ThemeKind::Themed, false) => palette.border.scale_alpha(0.75),
            (ThemeKind::Themed, true) => palette.border.scale_alpha(0.50),
        };
        let (inline_code_background, inline_code_foreground) = if berry && !dark {
            (palette.message_surface, palette.message_foreground)
        } else {
            (palette.text.scale_alpha(0.10), palette.text)
        };
        // Matches `ComposerSurface` `--glass-opacity: 80%` composited over `canvas`.
        let composer_surface = match (palette.kind, dark) {
            (ThemeKind::Standard, false) => palette.surface,
            (ThemeKind::Standard, true) => palette.surface_raised,
            _ => mix(palette.surface_raised, palette.canvas, 0.80),
        };
        let composer_border = match (palette.kind, dark) {
            (ThemeKind::Standard, false) => Color::from_rgba8(0, 0, 0, 0.08),
            (ThemeKind::Standard, true) => Color::from_rgba8(255, 255, 255, 0.05),
            (ThemeKind::Berry, true) => color!(0x241e28),
            (_, false) => palette.toolbar_border,
            (ThemeKind::Themed, true) => mix(palette.input, palette.canvas, 0.30),
        };
        let sidebar_divider = match (palette.kind, dark) {
            (ThemeKind::Standard, false) => palette.sidebar_border,
            (ThemeKind::Standard, true) => Color::from_rgba8(255, 255, 255, 0.08),
            (ThemeKind::Berry, true) => palette.sidebar_border,
            (_, false) => palette.sidebar_foreground.scale_alpha(0.10),
            (_, true) => palette.sidebar_foreground.scale_alpha(0.08),
        };
        let secondary = match (palette.kind, dark) {
            // Keep selected buttons/toggles visually distinguishable on white/black stock surfaces.
            (ThemeKind::Standard, false) => palette.accent_surface,
            (ThemeKind::Standard, true) => palette.sidebar_row_active,
            _ => palette.secondary,
        };
        let secondary_foreground = if standard {
            palette.text
        } else {
            palette.secondary_foreground
        };
        let muted_surface = if standard && !dark {
            palette.accent_surface
        } else {
            palette.muted
        };

        Self {
            dark,
            mist_chat: false,
            opacity: 1.0,
            background: palette.canvas,
            sidebar: palette.sidebar,
            surface_subtle,
            surface: palette.surface,
            surface_raised: palette.surface_raised,
            surface_overlay: palette.surface_overlay,
            elevated: palette.surface_overlay,
            hover: palette.accent_surface,
            selected,
            line: palette.border,
            border_subtle,
            border: palette.border,
            border_strong,
            text: palette.text,
            muted: palette.text_muted,
            faint: mix(palette.canvas, palette.text_muted, 0.34),
            accent: palette.accent,
            accent_foreground: legible_foreground(palette.accent, Some(palette.accent_foreground)),
            success: if dark {
                color!(0x00d492)
            } else {
                color!(0x007a55)
            },
            warning: palette.warning,
            warning_foreground: palette.warning_foreground,
            warning_surface: palette.warning_surface,
            danger: palette.error,
            danger_solid: palette.error,
            danger_foreground: legible_foreground(palette.error, Some(Color::WHITE)),
            error_foreground: palette.error_foreground,
            error_surface: palette.error_surface,
            toolbar: palette.toolbar,
            toolbar_foreground: palette.toolbar_foreground,
            toolbar_border: palette.toolbar_border,
            toolbar_control: palette.toolbar_control,
            toolbar_control_foreground: palette.toolbar_control_foreground,
            toolbar_control_hover: palette.toolbar_control_hover,
            secondary,
            secondary_foreground,
            muted_surface,
            muted_foreground: palette.muted_foreground,
            accent_surface: palette.accent_surface,
            accent_surface_foreground: palette.accent_surface_foreground,
            input: palette.input,
            focus: palette.focus,
            message_surface: palette.message_surface,
            message_foreground: palette.message_foreground,
            message_action: palette.message_action,
            message_action_foreground: legible_foreground(
                palette.message_action,
                Some(palette.message_action_foreground),
            ),
            message_action_hover: palette.message_action_hover,
            code_background: palette.code_background,
            code_foreground: palette.code_foreground,
            code_border,
            inline_code_background,
            inline_code_foreground,
            composer_surface,
            composer_border,
            sidebar_foreground: palette.sidebar_foreground,
            sidebar_muted: palette.sidebar_muted_foreground,
            sidebar_control_surface: palette.sidebar_control_surface,
            sidebar_row_hover: palette.sidebar_row_hover,
            sidebar_row_active: palette.sidebar_row_active,
            sidebar_row_selected: palette.sidebar_row_selected,
            sidebar_border: palette.sidebar_border,
            sidebar_divider,
            search_match_background: palette.search_match_background,
            search_match_foreground: palette.search_match_foreground,
            search_match_active_background: palette.search_match_active_background,
            search_match_active_foreground: palette.search_match_active_foreground,
            terminal_background: palette.terminal_background,
            terminal_foreground: palette.terminal_foreground,
            terminal_cursor: palette.terminal_cursor,
            terminal_selection: palette.terminal_selection,
        }
    }

    /// Scales every explicit color token and the tracked opacity uniformly so
    /// containers/text styled via `Colors` fade in lockstep with `theme.faded`.
    pub fn with_alpha(self, alpha: f32) -> Self {
        let alpha = alpha.clamp(0.0, 1.0);
        if alpha >= 0.999 {
            return self;
        }
        Self {
            dark: self.dark,
            mist_chat: self.mist_chat,
            opacity: (self.opacity * alpha).clamp(0.0, 1.0),
            background: self.background.scale_alpha(alpha),
            sidebar: self.sidebar.scale_alpha(alpha),
            surface_subtle: self.surface_subtle.scale_alpha(alpha),
            surface: self.surface.scale_alpha(alpha),
            surface_raised: self.surface_raised.scale_alpha(alpha),
            surface_overlay: self.surface_overlay.scale_alpha(alpha),
            elevated: self.elevated.scale_alpha(alpha),
            hover: self.hover.scale_alpha(alpha),
            selected: self.selected.scale_alpha(alpha),
            line: self.line.scale_alpha(alpha),
            border_subtle: self.border_subtle.scale_alpha(alpha),
            border: self.border.scale_alpha(alpha),
            border_strong: self.border_strong.scale_alpha(alpha),
            text: self.text.scale_alpha(alpha),
            muted: self.muted.scale_alpha(alpha),
            faint: self.faint.scale_alpha(alpha),
            accent: self.accent.scale_alpha(alpha),
            accent_foreground: self.accent_foreground.scale_alpha(alpha),
            success: self.success.scale_alpha(alpha),
            warning: self.warning.scale_alpha(alpha),
            warning_foreground: self.warning_foreground.scale_alpha(alpha),
            warning_surface: self.warning_surface.scale_alpha(alpha),
            danger: self.danger.scale_alpha(alpha),
            danger_solid: self.danger_solid.scale_alpha(alpha),
            danger_foreground: self.danger_foreground.scale_alpha(alpha),
            error_foreground: self.error_foreground.scale_alpha(alpha),
            error_surface: self.error_surface.scale_alpha(alpha),
            toolbar: self.toolbar.scale_alpha(alpha),
            toolbar_foreground: self.toolbar_foreground.scale_alpha(alpha),
            toolbar_border: self.toolbar_border.scale_alpha(alpha),
            toolbar_control: self.toolbar_control.scale_alpha(alpha),
            toolbar_control_foreground: self.toolbar_control_foreground.scale_alpha(alpha),
            toolbar_control_hover: self.toolbar_control_hover.scale_alpha(alpha),
            secondary: self.secondary.scale_alpha(alpha),
            secondary_foreground: self.secondary_foreground.scale_alpha(alpha),
            muted_surface: self.muted_surface.scale_alpha(alpha),
            muted_foreground: self.muted_foreground.scale_alpha(alpha),
            accent_surface: self.accent_surface.scale_alpha(alpha),
            accent_surface_foreground: self.accent_surface_foreground.scale_alpha(alpha),
            input: self.input.scale_alpha(alpha),
            focus: self.focus.scale_alpha(alpha),
            message_surface: self.message_surface.scale_alpha(alpha),
            message_foreground: self.message_foreground.scale_alpha(alpha),
            message_action: self.message_action.scale_alpha(alpha),
            message_action_foreground: self.message_action_foreground.scale_alpha(alpha),
            message_action_hover: self.message_action_hover.scale_alpha(alpha),
            code_background: self.code_background.scale_alpha(alpha),
            code_foreground: self.code_foreground.scale_alpha(alpha),
            code_border: self.code_border.scale_alpha(alpha),
            inline_code_background: self.inline_code_background.scale_alpha(alpha),
            inline_code_foreground: self.inline_code_foreground.scale_alpha(alpha),
            composer_surface: self.composer_surface.scale_alpha(alpha),
            composer_border: self.composer_border.scale_alpha(alpha),
            sidebar_foreground: self.sidebar_foreground.scale_alpha(alpha),
            sidebar_muted: self.sidebar_muted.scale_alpha(alpha),
            sidebar_control_surface: self.sidebar_control_surface.scale_alpha(alpha),
            sidebar_row_hover: self.sidebar_row_hover.scale_alpha(alpha),
            sidebar_row_active: self.sidebar_row_active.scale_alpha(alpha),
            sidebar_row_selected: self.sidebar_row_selected.scale_alpha(alpha),
            sidebar_border: self.sidebar_border.scale_alpha(alpha),
            sidebar_divider: self.sidebar_divider.scale_alpha(alpha),
            search_match_background: self.search_match_background.scale_alpha(alpha),
            search_match_foreground: self.search_match_foreground.scale_alpha(alpha),
            search_match_active_background: self.search_match_active_background.scale_alpha(alpha),
            search_match_active_foreground: self.search_match_active_foreground.scale_alpha(alpha),
            terminal_background: self.terminal_background.scale_alpha(alpha),
            terminal_foreground: self.terminal_foreground.scale_alpha(alpha),
            terminal_cursor: self.terminal_cursor.scale_alpha(alpha),
            terminal_selection: self.terminal_selection.scale_alpha(alpha),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct ThemeKey {
    local: Appearance,
    system: iced::theme::Mode,
    preferences: ThemePreferences,
}

pub struct AppTheme {
    key: ThemeKey,
    appearance: Appearance,
    colors: Colors,
    theme: Theme,
}

impl AppTheme {
    pub fn new(
        local: Appearance,
        preferences: &ThemePreferences,
        system: iced::theme::Mode,
    ) -> Self {
        let key = ThemeKey {
            local,
            system,
            preferences: preferences.clone(),
        };
        let (appearance, colors, theme) = resolve_theme(local, preferences, system);
        Self {
            key,
            appearance,
            colors,
            theme,
        }
    }

    pub fn sync(
        &mut self,
        local: Appearance,
        preferences: &ThemePreferences,
        system: iced::theme::Mode,
    ) {
        if self.key.local == local
            && self.key.system == system
            && self.key.preferences == *preferences
        {
            return;
        }
        self.key.local = local;
        self.key.system = system;
        self.key.preferences.clone_from(preferences);
        let (appearance, colors, theme) = resolve_theme(local, preferences, system);
        self.appearance = appearance;
        self.colors = colors;
        self.theme = theme;
    }

    pub fn appearance(&self) -> Appearance {
        self.appearance
    }

    pub fn colors(&self) -> Colors {
        self.colors
    }

    pub fn theme(&self) -> Theme {
        self.theme.clone()
    }
}

fn resolve_theme(
    local: Appearance,
    prefs: &ThemePreferences,
    system: iced::theme::Mode,
) -> (Appearance, Colors, Theme) {
    if prefs.default_theme.is_empty() && prefs.default_appearance.is_none() {
        return (local, local.colors(), local.theme());
    }
    let (appearance, colors) = local.environment(prefs, system);
    let theme_id = normalize_theme_id(&prefs.default_theme);
    let base_name = prefs
        .selected_theme_file()
        .map(|theme| theme.name.as_str())
        .filter(|name| !name.is_empty())
        .or_else(|| (!prefs.default_theme.is_empty()).then_some(theme_id))
        .unwrap_or("ice code");
    let theme = appearance.build_palette(colors, base_name);
    (appearance, colors, theme)
}

pub fn is_supported_theme_role(role: &str) -> bool {
    themes::is_known_role(role)
}

impl Appearance {
    pub fn colors(self) -> Colors {
        let palette = match self {
            Self::Forest => themes::built_in_palette("grove", true),
            Self::Graphite => themes::built_in_palette("ice-code", true),
            Self::Light => themes::built_in_palette("ice-code", false),
        };
        Colors::from_palette(palette)
    }

    pub fn theme(self) -> Theme {
        static FOREST: LazyLock<Theme> = LazyLock::new(|| Appearance::Forest.build_theme());
        static GRAPHITE: LazyLock<Theme> = LazyLock::new(|| Appearance::Graphite.build_theme());
        static LIGHT: LazyLock<Theme> = LazyLock::new(|| Appearance::Light.build_theme());

        match self {
            Self::Forest => &*FOREST,
            Self::Graphite => &*GRAPHITE,
            Self::Light => &*LIGHT,
        }
        .clone()
    }

    fn build_theme(self) -> Theme {
        self.build_palette(self.colors(), &format!("ice code {self}"))
    }

    pub fn environment(
        self,
        prefs: &ThemePreferences,
        system: iced::theme::Mode,
    ) -> (Self, Colors) {
        let theme_id = normalize_theme_id(&prefs.default_theme);
        let mode = match prefs.selected_appearance() {
            Some(EnvironmentAppearance::System) => match system {
                iced::theme::Mode::Light => Some(EnvironmentAppearance::Light),
                iced::theme::Mode::Dark => Some(EnvironmentAppearance::Dark),
                iced::theme::Mode::None => None,
            },
            selection => selection,
        };
        let base = match mode {
            Some(EnvironmentAppearance::Light) => Self::Light,
            Some(EnvironmentAppearance::Dark) if theme_id == "grove" => Self::Forest,
            Some(EnvironmentAppearance::Dark) => Self::Graphite,
            Some(EnvironmentAppearance::System) | None => self,
        };
        let dark = base != Self::Light;
        let palette = match prefs.selected_theme_file() {
            Some(file) => resolve_custom_palette(file, dark),
            None => themes::built_in_palette(theme_id, dark),
        };
        let mut colors = Colors::from_palette(palette);
        colors.mist_chat = cfg!(windows) && theme_id == "ice-mist";
        (base, colors)
    }

    fn build_palette(self, cs: Colors, name: &str) -> Theme {
        let mode = match self {
            Self::Light => Mode::Light,
            Self::Forest | Self::Graphite => Mode::Dark,
        };
        let unique_name = unique_theme_name(name, self, cs);
        theme::zinc(mode)
            .name(unique_name)
            .radius(9.0)
            .palette(|palette| {
                palette.background = cs.background;
                palette.foreground = cs.text;
                palette.card = cs.surface;
                palette.card_foreground = cs.text;
                palette.popover = cs.surface_overlay;
                palette.popover_foreground = cs.text;
                palette.primary = cs.message_action;
                palette.primary_foreground = cs.message_action_foreground;
                palette.secondary = cs.selected;
                palette.secondary_foreground =
                    legible_foreground(cs.selected, Some(cs.secondary_foreground));
                palette.muted = cs.muted_surface;
                palette.muted_foreground = cs.muted_foreground;
                palette.accent = cs.accent_surface;
                palette.accent_foreground = cs.accent_surface_foreground;
                palette.destructive = cs.danger;
                palette.border = cs.border;
                palette.input = cs.input;
                palette.ring = cs.focus;
                palette.sidebar = cs.sidebar;
                palette.sidebar_foreground = cs.sidebar_foreground;
                palette.sidebar_primary = cs.message_action;
                palette.sidebar_primary_foreground = cs.message_action_foreground;
                palette.sidebar_accent = cs.sidebar_row_selected;
                palette.sidebar_accent_foreground = cs.sidebar_foreground;
                palette.sidebar_border = cs.sidebar_divider;
                palette.sidebar_ring = cs.focus;
                palette.chart = [cs.message_action, cs.success, cs.muted, cs.text, cs.danger];
            })
            .build()
    }
}

fn resolve_custom_palette(theme: &ThemeFile, dark: bool) -> themes::ThemePalette {
    let mode_key = if dark { "dark" } else { "light" };
    let base_is_dark = theme.appearance == EnvironmentAppearance::Dark;
    let is_base_mode = dark == base_is_dark;
    let overrides = if is_base_mode {
        Some(&theme.colors)
    } else {
        theme.variants.get(mode_key)
    };

    let seed_canvas = if is_base_mode {
        theme
            .canvas
            .as_deref()
            .or_else(|| overrides.and_then(|map| map.get("canvas").map(String::as_str)))
    } else {
        overrides.and_then(|map| map.get("canvas").map(String::as_str))
    }
    .and_then(parse_color);

    let seed_accent = if is_base_mode {
        theme
            .accent
            .as_deref()
            .or_else(|| overrides.and_then(|map| map.get("accent").map(String::as_str)))
    } else {
        overrides.and_then(|map| map.get("accent").map(String::as_str))
    }
    .and_then(parse_color);

    let explicit_vivid_seed = is_base_mode && theme.canvas.is_some() && theme.accent.is_some();
    let simple_editor_seed = overrides.is_some_and(|map| {
        map.contains_key("canvas")
            && map.contains_key("accent")
            && map
                .keys()
                .all(|key| matches!(key.as_str(), "canvas" | "accent"))
    });

    let mut palette = if (explicit_vivid_seed || simple_editor_seed)
        && let (Some(canvas), Some(accent)) = (seed_canvas, seed_accent)
    {
        themes::create_vivid_theme_palette(dark, canvas, accent)
    } else {
        themes::built_in_palette("ice-code", dark)
    };

    let Some(map) = overrides else {
        return palette;
    };

    if let Some(canvas) = map.get("canvas").and_then(|value| parse_color(value)) {
        palette.canvas = canvas;
        if !map.contains_key("chrome") {
            palette.chrome = canvas;
        }
        if !map.contains_key("toolbar") {
            palette.toolbar = canvas;
        }
        if !map.contains_key("terminalBackground") {
            palette.terminal_background = canvas;
        }
    }
    if let Some(text) = map.get("text").and_then(|value| parse_color(value)) {
        palette.text = text;
        for (role, target) in [
            ("toolbarForeground", &mut palette.toolbar_foreground),
            (
                "toolbarControlForeground",
                &mut palette.toolbar_control_foreground,
            ),
            ("sidebarForeground", &mut palette.sidebar_foreground),
            ("messageForeground", &mut palette.message_foreground),
            ("codeForeground", &mut palette.code_foreground),
            ("terminalForeground", &mut palette.terminal_foreground),
        ] {
            if !map.contains_key(role) {
                *target = text;
            }
        }
    }
    if let Some(muted) = map.get("textMuted").and_then(|value| parse_color(value)) {
        palette.text_muted = muted;
        for (role, target) in [
            ("mutedForeground", &mut palette.muted_foreground),
            ("placeholder", &mut palette.placeholder),
            ("secondaryLabel", &mut palette.secondary_label),
            ("iconMuted", &mut palette.icon_muted),
            (
                "sidebarMutedForeground",
                &mut palette.sidebar_muted_foreground,
            ),
        ] {
            if !map.contains_key(role) {
                *target = muted;
            }
        }
    }
    if let Some(border) = map.get("border").and_then(|value| parse_color(value)) {
        palette.border = border;
        if !map.contains_key("toolbarBorder") {
            palette.toolbar_border = border;
        }
        if !map.contains_key("sidebarBorder") {
            palette.sidebar_border = border;
        }
    }
    if let Some(accent) = map.get("accent").and_then(|value| parse_color(value)) {
        palette.accent = accent;
        if !map.contains_key("focus") {
            palette.focus = accent;
        }
        if !map.contains_key("terminalCursor") {
            palette.terminal_cursor = accent;
        }
        if !map.contains_key("messageAction") && !explicit_vivid_seed && !simple_editor_seed {
            palette.message_action = accent;
        }
    }
    if let Some(selected) = map
        .get("sidebarRowSelected")
        .and_then(|value| parse_color(value))
    {
        palette.sidebar_row_selected = selected;
        if !map.contains_key("sidebarRowActive") {
            palette.sidebar_row_active = selected;
        }
        if !map.contains_key("sidebarRowHover") {
            palette.sidebar_row_hover = mix(selected, palette.sidebar, 0.55);
        }
    }
    for (role, raw) in map {
        if let Some(color) = parse_color(raw) {
            palette.apply_role(role, color);
        }
    }
    palette
}

fn unique_theme_name(base_name: &str, appearance: Appearance, cs: Colors) -> String {
    let mut hasher = DefaultHasher::new();
    base_name.hash(&mut hasher);
    (appearance as u8).hash(&mut hasher);
    for color in [
        cs.background,
        cs.sidebar,
        cs.surface_subtle,
        cs.surface,
        cs.surface_raised,
        cs.surface_overlay,
        cs.selected,
        cs.secondary,
        cs.accent_surface,
        cs.line,
        cs.border,
        cs.input,
        cs.text,
        cs.muted,
        cs.accent,
        cs.accent_foreground,
        cs.focus,
        cs.message_surface,
        cs.message_action,
        cs.message_action_foreground,
        cs.code_background,
        cs.composer_surface,
        cs.sidebar_row_selected,
        cs.sidebar_divider,
        cs.success,
        cs.danger,
    ] {
        color.into_rgba8().hash(&mut hasher);
    }
    format!("{base_name} #{:016x}", hasher.finish())
}

pub fn mix_color(a: Color, b: Color, weight: f32) -> Color {
    let t = weight.clamp(0.0, 1.0);
    Color {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

pub fn is_dark(surface: Color) -> bool {
    relative_luminance(surface) < 0.35
}

fn relative_luminance(color: Color) -> f32 {
    let linearize = |channel: f32| {
        let c = channel.clamp(0.0, 1.0);
        if c <= 0.040_45 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linearize(color.r) + 0.7152 * linearize(color.g) + 0.0722 * linearize(color.b)
}

fn contrast_ratio(a: Color, b: Color) -> f32 {
    let l1 = relative_luminance(a);
    let l2 = relative_luminance(b);
    let (lighter, darker) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
    (lighter + 0.05) / (darker + 0.05)
}

fn legible_foreground(background: Color, preferred: Option<Color>) -> Color {
    if let Some(candidate) = preferred
        && contrast_ratio(background, candidate) >= 4.5
    {
        return candidate;
    }
    let dark_ink = color!(0x18181b);
    if contrast_ratio(background, Color::WHITE) >= contrast_ratio(background, dark_ink) {
        Color::WHITE
    } else {
        dark_ink
    }
}

pub fn surface<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    fill: Color,
    radius: f32,
) -> Container<'a, M> {
    container(content).style(move |_| container::Style {
        background: Some(fill.into()),
        border: border::rounded(radius),
        ..Default::default()
    })
}

pub fn bordered_surface<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    fill: Color,
    stroke: Color,
    radius: f32,
) -> Container<'a, M> {
    container(content).style(move |_| container::Style {
        background: Some(fill.into()),
        border: border::rounded(radius).width(1).color(stroke),
        ..Default::default()
    })
}

pub fn elevated_surface<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    fill: Color,
    stroke: Color,
    radius: f32,
    level: ShadowLevel,
    dark: bool,
) -> Container<'a, M> {
    elevated_surface_alpha(content, fill, stroke, radius, level, dark, 1.0)
}

pub fn elevated_surface_alpha<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    fill: Color,
    stroke: Color,
    radius: f32,
    level: ShadowLevel,
    dark: bool,
    alpha: f32,
) -> Container<'a, M> {
    container(content).style(move |_| container::Style {
        background: Some(fill.into()),
        border: border::rounded(radius).width(1).color(stroke),
        shadow: shadow_alpha(level, dark, alpha),
        ..Default::default()
    })
}

pub fn hairline_h<'a, M: 'a>(color: Color, inset_x: f32) -> Element<'a, M> {
    container(
        container(Space::new())
            .width(Fill)
            .height(1)
            .style(move |_| container::Style::default().background(color)),
    )
    .width(Fill)
    .padding(Padding::ZERO.left(inset_x).right(inset_x))
    .into()
}

pub fn hairline_v<'a, M: 'a>(color: Color) -> Element<'a, M> {
    container(Space::new())
        .width(1)
        .height(Fill)
        .style(move |_| container::Style::default().background(color))
        .into()
}

#[derive(Clone, Copy)]
pub enum ButtonStyle {
    Quiet,
    Plain,
    Outline,
    Selected,
    Primary,
    Destructive,
}

impl ButtonStyle {
    fn apply<'a, M: Clone + 'a>(self, button: Button<'a, M>) -> Button<'a, M> {
        match self {
            Self::Quiet => button
                .variant(Variant::Ghost)
                .text_color(|theme| tokens(theme).palette.muted_foreground),
            Self::Plain => button.variant(Variant::Ghost),
            Self::Outline => button.variant(Variant::Outline),
            Self::Selected => button.variant(Variant::Secondary),
            Self::Primary => button.variant(Variant::Default),
            Self::Destructive => button.variant(Variant::Destructive),
        }
    }
}

pub fn control<'a, M: Clone + 'a>(label: impl Into<String>, variant: ButtonStyle) -> Button<'a, M> {
    variant
        .apply(button::button(label))
        .text_size(TEXT_SIZE as f32)
}

pub fn control_with<'a, M: Clone + 'a>(
    content: impl Into<Element<'a, M>>,
    variant: ButtonStyle,
) -> Button<'a, M> {
    variant.apply(Button::new(content))
}

pub fn icon_button<'a, M: Clone + 'a>(
    icon: Icon,
    label: &'a str,
    variant: ButtonStyle,
    on_press: Option<M>,
) -> Element<'a, M> {
    tooltip(icon_control(icon, variant, on_press), label).into()
}

pub fn icon_control<'a, M: Clone + 'a>(
    icon: Icon,
    variant: ButtonStyle,
    on_press: Option<M>,
) -> Button<'a, M> {
    variant
        .apply(button::icon_button(icon))
        .size(Size::IconSm)
        .disabled(on_press.is_none())
        .on_press_maybe(on_press)
}

mod project_icon;
pub use project_icon::{project_icon, project_icon_for};

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ice::environment::{Appearance as EnvironmentAppearance, ThemePreferences};

    use super::{AppTheme, Appearance, contrast_ratio, parse_color};

    #[test]
    fn parse_color_supports_oklch_percent_and_alpha() {
        let solid = parse_color("oklch(0.5 0.12 240)");
        let percent = parse_color("oklch(50% 0.12 240deg)");
        let translucent = parse_color("oklch(50% 0.12 240 / 50%)");
        assert!(solid.is_some());
        assert_eq!(
            solid.map(|c| c.into_rgba8()),
            percent.map(|c| c.into_rgba8())
        );
        assert_eq!(translucent.map(|c| (c.a * 100.0).round() as u32), Some(50));
    }

    #[test]
    fn app_theme_caches_arc_and_separates_light_and_dark_names() {
        let mut prefs = ThemePreferences {
            default_theme: "ocean".to_owned(),
            default_theme_set_at: "2026-01-01T00:00:00Z".to_owned(),
            default_appearance: Some(EnvironmentAppearance::Light),
            default_appearance_set_at: "2026-01-02T00:00:00Z".to_owned(),
            ..Default::default()
        };
        let mut cached = AppTheme::new(Appearance::Light, &prefs, iced::theme::Mode::Light);
        let first = cached.theme();
        cached.sync(Appearance::Light, &prefs, iced::theme::Mode::Light);
        let second = cached.theme();
        match (&first, &second) {
            (iced::Theme::Custom(a), iced::Theme::Custom(b)) => assert!(Arc::ptr_eq(a, b)),
            _ => panic!("expected custom theme"),
        }

        prefs.default_appearance = Some(EnvironmentAppearance::Dark);
        cached.sync(Appearance::Light, &prefs, iced::theme::Mode::Dark);
        let dark = cached.theme();
        assert_ne!(
            iced::theme::Base::name(&first),
            iced::theme::Base::name(&dark)
        );
        assert_ne!(cached.colors().surface_raised, cached.colors().background);
        assert_eq!(
            cached.colors().terminal_background,
            cached.colors().background
        );
    }

    #[test]
    fn berry_dark_primary_foreground_has_readable_contrast() {
        let prefs = ThemePreferences {
            default_theme: "berry".to_owned(),
            default_theme_set_at: "2026-01-01T00:00:00Z".to_owned(),
            default_appearance: Some(EnvironmentAppearance::Dark),
            default_appearance_set_at: "2026-01-02T00:00:00Z".to_owned(),
            ..Default::default()
        };
        let (_, colors) = Appearance::Light.environment(&prefs, iced::theme::Mode::Dark);
        assert!(contrast_ratio(colors.accent, colors.accent_foreground) >= 4.5);

        let legacy = ThemePreferences {
            default_theme: "t3-chat".to_owned(),
            ..prefs
        };
        let (_, legacy_colors) = Appearance::Light.environment(&legacy, iced::theme::Mode::Dark);
        assert_eq!(legacy_colors.accent, colors.accent);
        assert_eq!(legacy_colors.background, colors.background);
    }

    #[test]
    fn default_ice_palettes_meet_contrast_thresholds() {
        for appearance in [Appearance::Light, Appearance::Graphite, Appearance::Forest] {
            let cs = appearance.colors();
            assert!(contrast_ratio(cs.background, cs.text) >= 7.0);
            assert!(contrast_ratio(cs.sidebar, cs.text) >= 7.0);
            assert!(contrast_ratio(cs.background, cs.muted) >= 4.5);
            assert!(contrast_ratio(cs.accent, cs.accent_foreground) >= 4.5);
            assert!(contrast_ratio(cs.message_action, cs.message_action_foreground) >= 4.5);
        }
    }

    #[test]
    fn all_built_in_themes_match_reference_parity_and_contrast() {
        for (id, _) in ice::environment::BUILT_IN_THEMES {
            for mode in [EnvironmentAppearance::Light, EnvironmentAppearance::Dark] {
                let prefs = ThemePreferences {
                    default_theme: (*id).to_owned(),
                    default_theme_set_at: "2026-01-01T00:00:00Z".to_owned(),
                    default_appearance: Some(mode),
                    default_appearance_set_at: "2026-01-02T00:00:00Z".to_owned(),
                    ..Default::default()
                };
                let (_, cs) = Appearance::Light.environment(&prefs, iced::theme::Mode::None);
                assert_eq!(cs.mist_chat, cfg!(windows) && *id == "ice-mist");
                assert!(
                    contrast_ratio(cs.background, cs.text) >= 7.0,
                    "{id}/{mode:?} text contrast too low"
                );
                assert!(
                    contrast_ratio(cs.sidebar, cs.sidebar_foreground) >= 4.5,
                    "{id}/{mode:?} sidebar foreground contrast too low"
                );
                assert!(
                    contrast_ratio(cs.message_surface, cs.message_foreground) >= 4.5,
                    "{id}/{mode:?} user bubble contrast too low"
                );
                assert!(
                    contrast_ratio(cs.message_action, cs.message_action_foreground) >= 4.5,
                    "{id}/{mode:?} primary CTA contrast too low"
                );
                assert!(
                    contrast_ratio(cs.code_background, cs.code_foreground) >= 4.5,
                    "{id}/{mode:?} code block contrast too low"
                );
                assert!(
                    contrast_ratio(cs.background, cs.selected) >= 1.12,
                    "{id}/{mode:?} selected surface must stand out from canvas"
                );
            }
        }

        // Verify exact reference highlights: pure black OLED stock dark, Berry light inline code,
        // Berry dark branded pink sidebar divider, and distinct action hue on Grove/Ocean/Ember/Iris.
        let stock_dark = Appearance::Graphite.colors();
        assert_eq!(stock_dark.background.into_rgba8(), [0, 0, 0, 255]);
        assert_eq!(stock_dark.sidebar.into_rgba8(), [0, 0, 0, 255]);
        assert_eq!(
            stock_dark.message_surface.into_rgba8(),
            [0x1e, 0x1e, 0x1e, 255]
        );

        let stock_light = Appearance::Light.colors();
        assert_eq!(stock_light.background.into_rgba8(), [0xfc, 0xfc, 0xfc, 255]);
        assert_eq!(stock_light.sidebar.into_rgba8(), [0xfa, 0xfa, 0xfa, 255]);
        assert_eq!(
            stock_light.message_surface.into_rgba8(),
            [0xeb, 0xeb, 0xed, 255]
        );
        assert_eq!(
            stock_light.composer_surface.into_rgba8(),
            [0xff, 0xff, 0xff, 255]
        );

        let berry_light_prefs = ThemePreferences {
            default_theme: "berry".to_owned(),
            default_appearance: Some(EnvironmentAppearance::Light),
            default_appearance_set_at: "2026-01-02T00:00:00Z".to_owned(),
            ..Default::default()
        };
        let (_, berry_light) =
            Appearance::Light.environment(&berry_light_prefs, iced::theme::Mode::Light);
        assert_eq!(
            berry_light.inline_code_background,
            berry_light.message_surface
        );

        let berry_dark_prefs = ThemePreferences {
            default_theme: "berry".to_owned(),
            default_appearance: Some(EnvironmentAppearance::Dark),
            default_appearance_set_at: "2026-01-02T00:00:00Z".to_owned(),
            ..Default::default()
        };
        let (_, berry_dark) =
            Appearance::Light.environment(&berry_dark_prefs, iced::theme::Mode::Dark);
        assert_eq!(berry_dark.sidebar_divider, berry_dark.sidebar_border);
        assert_eq!(
            berry_dark.composer_border.into_rgba8(),
            [0x24, 0x1e, 0x28, 255]
        );

        let grove_dark = Appearance::Forest.colors();
        assert_ne!(grove_dark.message_action, grove_dark.accent);

        // A missing bundled theme would silently fall back to the stock palette,
        // which also satisfies the contrast checks above.
        let mist = ThemePreferences {
            default_theme: "ice-mist".to_owned(),
            default_theme_set_at: "2026-01-01T00:00:00Z".to_owned(),
            ..Default::default()
        };
        let (_, colors) = Appearance::Graphite.environment(&mist, iced::theme::Mode::Dark);
        assert_eq!(colors.background.into_rgba8(), [0xe4, 0xe7, 0xe6, 255]);
        assert_eq!(colors.text.into_rgba8(), [0x24, 0x2a, 0x2e, 255]);
        assert!(mist.environment_themes().any(|(id, file)| {
            id == mist.default_theme && Some(file) == mist.selected_theme_file()
        }));
    }

    #[test]
    fn custom_seed_theme_generates_vivid_palette() {
        let mut published = std::collections::BTreeMap::new();
        published.insert(
            "midnight-teal".to_owned(),
            ice::environment::ThemeFile {
                version: Some(1),
                name: "Midnight Teal".to_owned(),
                appearance: EnvironmentAppearance::Dark,
                canvas: Some("#101b20".to_owned()),
                accent: Some("#2dd4bf".to_owned()),
                colors: Default::default(),
                variants: Default::default(),
                css: None,
            },
        );
        let prefs = ThemePreferences {
            default_theme: "midnight-teal".to_owned(),
            default_theme_set_at: "2026-01-02T00:00:00Z".to_owned(),
            default_appearance: Some(EnvironmentAppearance::Dark),
            default_appearance_set_at: "2026-01-02T00:00:00Z".to_owned(),
            published,
        };
        let (_, cs) = Appearance::Light.environment(&prefs, iced::theme::Mode::Dark);
        assert!(cs.dark);
        assert!(contrast_ratio(cs.background, cs.text) >= 7.0);
        assert!(contrast_ratio(cs.message_action, cs.message_action_foreground) >= 4.5);
        assert_ne!(cs.sidebar, cs.background);
        assert_ne!(cs.message_action, cs.accent);
    }
}
