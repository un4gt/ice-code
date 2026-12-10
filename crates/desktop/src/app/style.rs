use std::{
    collections::hash_map::DefaultHasher,
    hash::{Hash, Hasher},
    sync::LazyLock,
};

use ice::environment::{Appearance as EnvironmentAppearance, ThemePreferences, normalize_theme_id};
use ice_ui::{
    button::{self, Button, Size, Variant},
    tooltip::tooltip,
};
use iced::{
    Color, Element, Fill, Font, Padding, Shadow, Theme, Vector, border, color,
    widget::{Container, Space, button as iced_button, container, text},
};
use serde::{Deserialize, Serialize};
use shadcn_iced::{
    Icon, Mode, font,
    primitive::Pressable,
    theme::{self, tokens},
};

use super::i18n::Locale;

pub(super) mod ellipsized;

pub(super) use ice_ui::{
    rem, scaled, ui_font, ui_font_medium, ui_font_semibold, ui_scale, ui_text,
};

pub(super) const TEXT_SM: f32 = ice_ui::DEFAULT_TEXT_SIZE;
pub(super) const TEXT_SIZE: u32 = 10;

pub(super) fn text_size() -> f32 {
    scaled(TEXT_SIZE as f32)
}

pub(super) fn text_sm() -> f32 {
    scaled(TEXT_SM)
}

pub(super) fn text_xs() -> f32 {
    scaled(rem(0.75))
}

/// Unified typography scale aligned with the Alpine Craft V2 desktop specification.
pub(super) struct TypeScale;

#[allow(dead_code)]
impl TypeScale {
    pub(super) const MICRO: f32 = 11.0;
    pub(super) const CAPTION: f32 = 12.0;
    pub(super) const UI: f32 = 13.0;
    pub(super) const BODY: f32 = 14.0;
    pub(super) const MONO: f32 = 13.0;
    pub(super) const SUBTITLE: f32 = 15.5;
    pub(super) const TITLE: f32 = 20.0;
    pub(super) const DISPLAY: f32 = 26.0;
    pub(super) const KPI: f32 = 30.0;
}

/// Platform- and locale-aware UI regular font.
/// On Windows with Simplified Chinese, selects `Microsoft YaHei UI` directly so
/// CJK and Latin glyphs share crisp metrics and hinting instead of falling back
/// from a Latin-only font.
#[allow(dead_code)]
pub(super) fn font_ui(locale: Locale) -> Font {
    if ice_ui::ui_font_family() != ice_ui::FontFamily::Default {
        return ui_font();
    }
    #[cfg(windows)]
    if matches!(locale, Locale::ZhCn) {
        return Font::with_name("Microsoft YaHei UI");
    }
    let _ = locale;
    font::sans()
}

/// Platform- and locale-aware medium-emphasis UI font (nav items, buttons, active labels).
/// On Windows with Simplified Chinese, `Microsoft YaHei UI` ships 300/400/700 weights
/// (no 500/600), so mapping to `Weight::Bold` hits crisp `msyhbd.ttc` bold glyphs
/// instead of silently falling back to Regular 400.
#[allow(dead_code)]
pub(super) fn font_medium(locale: Locale) -> Font {
    if ice_ui::ui_font_family() != ice_ui::FontFamily::Default {
        return ui_font_medium();
    }
    #[cfg(windows)]
    if matches!(locale, Locale::ZhCn) {
        return Font {
            weight: iced::font::Weight::Bold,
            ..Font::with_name("Microsoft YaHei UI")
        };
    }
    let _ = locale;
    font::medium()
}

/// Platform- and locale-aware heading/display font (draft title, section headers, modals).
#[allow(dead_code)]
pub(super) fn font_heading(locale: Locale) -> Font {
    if ice_ui::ui_font_family() != ice_ui::FontFamily::Default {
        return ui_font_semibold();
    }
    #[cfg(windows)]
    if matches!(locale, Locale::ZhCn) {
        return Font {
            weight: iced::font::Weight::Bold,
            ..Font::with_name("Microsoft YaHei UI")
        };
    }
    let _ = locale;
    font::semibold()
}

/// Default application font passed to `iced::Settings::default_font`.
#[allow(dead_code)]
pub(super) fn default_font(locale: Locale) -> Font {
    font_ui(locale)
}

/// Unified corner radius scale across chrome, cards, popovers, and modals.
pub(super) struct Radius;

#[allow(dead_code)]
impl Radius {
    pub(super) const XS: f32 = 4.0;
    pub(super) const SM: f32 = 6.0;
    pub(super) const MD: f32 = 8.0;
    pub(super) const LG: f32 = 12.0;
    pub(super) const XL: f32 = 16.0;
    pub(super) const PILL: f32 = 999.0;
}

/// Elevation shadow tiers. Static panels use `None`; floating chrome and modals step up cleanly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(super) enum ShadowLevel {
    None,
    Subtle,
    Floating,
    Modal,
}

#[allow(dead_code)]
pub(super) fn shadow(level: ShadowLevel, dark: bool) -> Shadow {
    shadow_alpha(level, dark, 1.0)
}

pub(super) fn shadow_alpha(level: ShadowLevel, dark: bool, alpha: f32) -> Shadow {
    let alpha = alpha.clamp(0.0, 1.0);
    if alpha <= 0.001 {
        return Shadow::default();
    }
    match (level, dark) {
        (ShadowLevel::None, _) => Shadow::default(),
        (ShadowLevel::Subtle, false) => Shadow {
            color: Color::from_rgba8(15, 23, 42, 0.05 * alpha),
            offset: Vector::new(0.0, 1.5),
            blur_radius: 6.0,
        },
        (ShadowLevel::Subtle, true) => Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.28 * alpha),
            offset: Vector::new(0.0, 4.0),
            blur_radius: 14.0,
        },
        (ShadowLevel::Floating, false) => Shadow {
            color: Color::from_rgba8(15, 23, 42, 0.10 * alpha),
            offset: Vector::new(0.0, 8.0),
            blur_radius: 24.0,
        },
        (ShadowLevel::Floating, true) => Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.46 * alpha),
            offset: Vector::new(0.0, 10.0),
            blur_radius: 28.0,
        },
        (ShadowLevel::Modal, false) => Shadow {
            color: Color::from_rgba8(15, 23, 42, 0.16 * alpha),
            offset: Vector::new(0.0, 18.0),
            blur_radius: 48.0,
        },
        (ShadowLevel::Modal, true) => Shadow {
            color: Color::from_rgba8(0, 0, 0, 0.62 * alpha),
            offset: Vector::new(0.0, 22.0),
            blur_radius: 56.0,
        },
    }
}

/// Blends `a` over `b` by factor `t` (`t = 0.0` yields `b`, `t = 1.0` yields `a`).
#[allow(dead_code)]
pub(super) fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    Color::from_rgba(
        b.r + (a.r - b.r) * t,
        b.g + (a.g - b.g) * t,
        b.b + (a.b - b.b) * t,
        b.a + (a.a - b.a) * t,
    )
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub(super) enum Appearance {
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
#[allow(dead_code)]
pub(super) struct Colors {
    pub dark: bool,
    pub opacity: f32,
    pub(super) background: Color,
    pub sidebar: Color,
    pub surface_subtle: Color,
    pub(super) surface: Color,
    pub(super) surface_raised: Color,
    pub(super) surface_overlay: Color,
    pub elevated: Color,
    pub hover: Color,
    pub(super) selected: Color,
    pub(super) line: Color,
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
    pub danger: Color,
    pub danger_solid: Color,
    pub danger_foreground: Color,
    pub(super) terminal_background: Color,
    pub(super) terminal_foreground: Color,
    pub(super) terminal_cursor: Color,
    pub(super) terminal_selection: Color,
}

impl Colors {
    /// Layer 0 unified outer frame & sidebar background (`chrome` role).
    #[allow(dead_code)]
    pub(super) const fn chrome(self) -> Color {
        self.sidebar
    }

    /// Layer 1 inset paper workspace canvas background (`canvas` role).
    #[allow(dead_code)]
    pub(super) const fn canvas(self) -> Color {
        self.background
    }

    /// Scales every explicit color token and the tracked opacity uniformly so
    /// containers/text styled via `Colors` fade in lockstep with `theme.faded`.
    pub(super) fn with_alpha(self, alpha: f32) -> Self {
        let alpha = alpha.clamp(0.0, 1.0);
        if alpha >= 0.999 {
            return self;
        }
        Self {
            dark: self.dark,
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
            danger: self.danger.scale_alpha(alpha),
            danger_solid: self.danger_solid.scale_alpha(alpha),
            danger_foreground: self.danger_foreground.scale_alpha(alpha),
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

pub(super) struct AppTheme {
    key: ThemeKey,
    appearance: Appearance,
    colors: Colors,
    theme: Theme,
}

impl AppTheme {
    pub(super) fn new(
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

    pub(super) fn sync(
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

    pub(super) fn appearance(&self) -> Appearance {
        self.appearance
    }

    pub(super) fn colors(&self) -> Colors {
        self.colors
    }

    pub(super) fn theme(&self) -> Theme {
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
        .published
        .get(&prefs.default_theme)
        .or_else(|| prefs.published.get(theme_id))
        .map(|theme| theme.name.as_str())
        .filter(|name| !name.is_empty())
        .or_else(|| (!prefs.default_theme.is_empty()).then_some(theme_id))
        .unwrap_or("ice code");
    let theme = appearance.build_palette(colors, base_name);
    (appearance, colors, theme)
}

impl Appearance {
    pub(super) fn colors(self) -> Colors {
        match self {
            Self::Forest => Colors {
                dark: true,
                opacity: 1.0,
                sidebar: color!(0x0e1713),
                background: color!(0x13201a),
                surface_subtle: color!(0x182720),
                surface: color!(0x1b2d25),
                surface_raised: color!(0x1b2d25),
                surface_overlay: color!(0x22382e),
                elevated: color!(0x22382e),
                hover: Color::from_rgba8(232, 248, 240, 0.06),
                selected: Color::from_rgba8(94, 212, 178, 0.14),
                line: Color::from_rgba8(220, 245, 232, 0.15),
                border_subtle: Color::from_rgba8(220, 245, 232, 0.085),
                border: Color::from_rgba8(220, 245, 232, 0.15),
                border_strong: Color::from_rgba8(220, 245, 232, 0.24),
                text: color!(0xebf4ef),
                muted: color!(0x96b0a2),
                faint: color!(0x6c8779),
                accent: color!(0x5ed4b2),
                accent_foreground: color!(0x0b1d16),
                success: color!(0x68dda6),
                warning: color!(0xecc268),
                danger: color!(0xf28880),
                danger_solid: color!(0xcf4646),
                danger_foreground: Color::WHITE,
                terminal_background: color!(0x13201a),
                terminal_foreground: color!(0xebf4ef),
                terminal_cursor: color!(0x5ed4b2),
                terminal_selection: Color::from_rgba8(94, 212, 178, 0.24),
            },
            Self::Graphite => Colors {
                dark: true,
                opacity: 1.0,
                sidebar: color!(0x101216),
                background: color!(0x16191f),
                surface_subtle: color!(0x1c2028),
                surface: color!(0x1f242d),
                surface_raised: color!(0x1f242d),
                surface_overlay: color!(0x262c37),
                elevated: color!(0x262c37),
                hover: Color::from_rgba8(255, 255, 255, 0.055),
                selected: Color::from_rgba8(86, 194, 236, 0.14),
                line: Color::from_rgba8(255, 255, 255, 0.13),
                border_subtle: Color::from_rgba8(255, 255, 255, 0.075),
                border: Color::from_rgba8(255, 255, 255, 0.13),
                border_strong: Color::from_rgba8(255, 255, 255, 0.21),
                text: color!(0xeef1f5),
                muted: color!(0x98a2b3),
                faint: color!(0x6f7a8c),
                accent: color!(0x56c2ec),
                accent_foreground: color!(0x0a1822),
                success: color!(0x4fd198),
                warning: color!(0xf0b95b),
                danger: color!(0xf27b74),
                danger_solid: color!(0xd64545),
                danger_foreground: Color::WHITE,
                terminal_background: color!(0x16191f),
                terminal_foreground: color!(0xeef1f5),
                terminal_cursor: color!(0x56c2ec),
                terminal_selection: Color::from_rgba8(86, 194, 236, 0.24),
            },
            Self::Light => Colors {
                dark: false,
                opacity: 1.0,
                sidebar: color!(0xf2f3f5),
                background: color!(0xffffff),
                surface_subtle: color!(0xf5f6f8),
                surface: color!(0xffffff),
                surface_raised: color!(0xffffff),
                surface_overlay: color!(0xffffff),
                elevated: color!(0xffffff),
                hover: Color::from_rgba8(22, 24, 29, 0.045),
                selected: Color::from_rgba8(11, 132, 184, 0.095),
                line: Color::from_rgba8(22, 24, 29, 0.12),
                border_subtle: Color::from_rgba8(22, 24, 29, 0.075),
                border: Color::from_rgba8(22, 24, 29, 0.12),
                border_strong: Color::from_rgba8(22, 24, 29, 0.19),
                text: color!(0x16181d),
                muted: color!(0x4b525e),
                faint: color!(0x6e7685),
                accent: color!(0x0978a8),
                accent_foreground: Color::WHITE,
                success: color!(0x108a5e),
                warning: color!(0xc67a0d),
                danger: color!(0xc82e3d),
                danger_solid: color!(0xd93644),
                danger_foreground: Color::WHITE,
                terminal_background: color!(0xffffff),
                terminal_foreground: color!(0x16181d),
                terminal_cursor: color!(0x0978a8),
                terminal_selection: Color::from_rgba8(11, 132, 184, 0.18),
            },
        }
    }

    pub(super) fn theme(self) -> Theme {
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

    pub(super) fn environment(
        self,
        prefs: &ThemePreferences,
        system: iced::theme::Mode,
    ) -> (Self, Colors) {
        let theme_id = normalize_theme_id(&prefs.default_theme);
        let custom = prefs
            .published
            .get(&prefs.default_theme)
            .or_else(|| prefs.published.get(theme_id));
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
        let mut colors = base.colors();
        let dark = base != Self::Light;
        let mode = if dark { "dark" } else { "light" };
        let get = |role: &str| {
            let value = custom
                .and_then(|file| {
                    file.variants
                        .get(mode)
                        .and_then(|colors| colors.get(role))
                        .or_else(|| file.colors.get(role))
                        .map(String::as_str)
                        .or(match role {
                            "canvas" => file.canvas.as_deref(),
                            "accent" => file.accent.as_deref(),
                            _ => None,
                        })
                })
                .or_else(|| builtin_color(theme_id, role, dark));
            value.and_then(parse_color)
        };
        let custom_canvas = get("canvas");
        let surface_token = get("surface");
        let custom_border = get("border");
        let custom_text = get("text");
        let custom_muted = get("textMuted");
        let custom_accent = get("accent");
        let custom_danger = get("error");

        colors.background = custom_canvas.unwrap_or(colors.background);
        colors.sidebar = get("sidebar")
            .or_else(|| get("chrome"))
            .unwrap_or(colors.sidebar);
        colors.selected = get("sidebarRowSelected")
            .or_else(|| get("secondary"))
            .unwrap_or(colors.selected);
        colors.text = custom_text.unwrap_or(colors.text);
        colors.muted = custom_muted.unwrap_or(colors.muted);
        colors.accent = custom_accent.unwrap_or(colors.accent);
        colors.danger = custom_danger.unwrap_or(colors.danger);

        // Derive clear positive surface steps whenever an environment theme omits `surface`
        // or sets it identical to `canvas` (such as grove/ocean/ember/iris).
        let flat_surface = surface_token.is_none_or(|surface| {
            (surface.r - colors.background.r).abs() < 0.005
                && (surface.g - colors.background.g).abs() < 0.005
                && (surface.b - colors.background.b).abs() < 0.005
        });
        if custom_canvas.is_some() || surface_token.is_some() {
            if flat_surface {
                if dark {
                    colors.surface_subtle = mix(Color::WHITE, colors.background, 0.025);
                    colors.surface = mix(Color::WHITE, colors.background, 0.05);
                    colors.elevated = mix(Color::WHITE, colors.background, 0.085);
                } else {
                    colors.surface_subtle = mix(colors.text, colors.background, 0.04);
                    colors.surface = mix(Color::WHITE, colors.background, 0.92);
                    colors.elevated = Color::WHITE;
                }
            } else if let Some(surface) = surface_token {
                colors.surface = surface;
                colors.surface_subtle = mix(surface, colors.background, 0.55);
                colors.elevated = if dark {
                    mix(Color::WHITE, surface, 0.045)
                } else {
                    mix(Color::WHITE, surface, 0.75)
                };
            }
        }

        colors.surface_raised = get("surfaceRaised").unwrap_or_else(|| {
            if let Some(surface) = surface_token
                && surface != colors.background
            {
                surface
            } else if dark {
                mix_color(colors.background, colors.text, 0.08)
            } else {
                Color::WHITE
            }
        });
        colors.surface_overlay = get("surfaceOverlay").unwrap_or_else(|| {
            if dark {
                mix_color(colors.surface_raised, colors.text, 0.04)
            } else {
                Color::WHITE
            }
        });
        if get("surfaceOverlay").is_some() {
            colors.elevated = colors.surface_overlay;
        }

        if custom_border.is_some() || custom_text.is_some() {
            let ink = if dark { Color::WHITE } else { colors.text };
            colors.border_subtle = ink.scale_alpha(0.075);
            colors.border = ink.scale_alpha(0.13);
            colors.border_strong = ink.scale_alpha(0.21);
            colors.line = custom_border.unwrap_or(colors.border);
            colors.hover = ink.scale_alpha(if dark { 0.055 } else { 0.045 });
        }
        if custom_muted.is_some() || custom_canvas.is_some() {
            colors.faint = mix(colors.background, colors.muted, 0.34);
        }
        colors.accent_foreground = legible_foreground(
            colors.accent,
            get("accentForeground").or_else(|| get("messageActionForeground")),
        );
        if custom_danger.is_some() {
            colors.danger_solid = if dark {
                mix(color!(0x220808), colors.danger, 0.22)
            } else {
                colors.danger
            };
            colors.danger_foreground = Color::WHITE;
        }

        colors.terminal_background = get("terminalBackground").unwrap_or(colors.background);
        colors.terminal_foreground = get("terminalForeground").unwrap_or(colors.text);
        colors.terminal_cursor = get("terminalCursor").unwrap_or(colors.accent);
        colors.terminal_selection = get("terminalSelection").unwrap_or(colors.selected);
        (base, colors)
    }

    #[allow(dead_code)]
    pub(super) fn environment_theme(
        self,
        prefs: &ThemePreferences,
        system: iced::theme::Mode,
    ) -> Theme {
        resolve_theme(self, prefs, system).2
    }

    fn build_palette(self, cs: Colors, name: &str) -> Theme {
        let mode = match self {
            Self::Light => Mode::Light,
            Self::Forest | Self::Graphite => Mode::Dark,
        };
        let dark = self != Self::Light;
        let muted_surface = if cs.surface_subtle == cs.background {
            mix_color(cs.background, cs.text, if dark { 0.06 } else { 0.04 })
        } else {
            cs.surface_subtle
        };
        let unique_name = unique_theme_name(name, self, cs);
        theme::zinc(mode)
            .name(unique_name)
            .radius(Radius::MD)
            .palette(|palette| {
                palette.background = cs.background;
                palette.foreground = cs.text;
                palette.card = cs.surface_raised;
                palette.card_foreground = cs.text;
                palette.popover = cs.surface_overlay;
                palette.popover_foreground = cs.text;
                palette.primary = cs.accent;
                palette.primary_foreground = cs.accent_foreground;
                palette.secondary = cs.selected;
                palette.secondary_foreground = cs.text;
                palette.muted = muted_surface;
                palette.muted_foreground = cs.muted;
                palette.accent = cs.hover;
                palette.accent_foreground = cs.text;
                palette.destructive = cs.danger_solid;
                palette.border = cs.border;
                palette.input = cs.border;
                palette.ring = cs.accent;
                palette.sidebar = cs.sidebar;
                palette.sidebar_foreground = cs.text;
                palette.sidebar_primary = cs.accent;
                palette.sidebar_primary_foreground = cs.accent_foreground;
                palette.sidebar_accent = cs.hover;
                palette.sidebar_accent_foreground = cs.text;
                palette.sidebar_border = cs.border_subtle;
                palette.sidebar_ring = cs.accent;
                palette.chart = [cs.accent, cs.success, cs.warning, cs.text, cs.danger];
            })
            .build()
    }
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
        cs.line,
        cs.border,
        cs.text,
        cs.muted,
        cs.accent,
        cs.accent_foreground,
        cs.success,
        cs.danger,
    ] {
        color.into_rgba8().hash(&mut hasher);
    }
    format!("{base_name} #{:016x}", hasher.finish())
}

pub(super) fn mix_color(a: Color, b: Color, weight: f32) -> Color {
    let t = weight.clamp(0.0, 1.0);
    Color {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

pub(super) fn is_dark(surface: Color) -> bool {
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

pub(super) fn parse_color(value: &str) -> Option<Color> {
    let value = value.trim();
    if let Ok(color) = value.parse() {
        return Some(color);
    }
    let inner = value.strip_prefix("oklch(")?.strip_suffix(')')?.trim();
    let (channels, alpha_part) = match inner.split_once('/') {
        Some((left, right)) => (left.trim(), Some(right.trim())),
        None => (inner, None),
    };
    let mut parts = channels.split_whitespace();
    let lightness = parse_unit_or_percent(parts.next()?)?;
    let chroma: f32 = parts.next()?.parse().ok()?;
    let hue_token = parts.next()?;
    let hue: f32 = hue_token
        .strip_suffix("deg")
        .unwrap_or(hue_token)
        .parse()
        .ok()?;
    if parts.next().is_some() {
        return None;
    }
    let alpha = match alpha_part {
        Some(raw) => parse_unit_or_percent(raw)?.clamp(0.0, 1.0),
        None => 1.0,
    };
    if ![lightness, chroma, hue, alpha]
        .into_iter()
        .all(f32::is_finite)
    {
        return None;
    }
    let a = chroma * hue.to_radians().cos();
    let b = chroma * hue.to_radians().sin();
    let long = (lightness + 0.396_338 * a + 0.215_804 * b).powi(3);
    let medium = (lightness - 0.105_561 * a - 0.063_854 * b).powi(3);
    let short = (lightness - 0.089_484 * a - 1.291_486 * b).powi(3);
    let gamma = |value: f32| {
        let value = value.clamp(0.0, 1.0);
        if value <= 0.003_130_8 {
            12.92 * value
        } else {
            1.055 * value.powf(1.0 / 2.4) - 0.055
        }
    };
    Some(Color::from_rgba(
        gamma(4.076_742 * long - 3.307_712 * medium + 0.230_970 * short),
        gamma(-1.268_438 * long + 2.609_758 * medium - 0.341_319 * short),
        gamma(-0.004_196 * long - 0.703_419 * medium + 1.707_615 * short),
        alpha,
    ))
}

fn parse_unit_or_percent(token: &str) -> Option<f32> {
    if let Some(percent) = token.strip_suffix('%') {
        percent.parse::<f32>().ok().map(|value| value / 100.0)
    } else {
        token.parse::<f32>().ok()
    }
}

fn builtin_color(theme: &str, role: &str, dark: bool) -> Option<&'static str> {
    // Color roles used by the Iced workbench built-in palettes.
    let (light, night) = match (theme, role) {
        ("berry", "canvas") => (
            "oklch(0.982446 0.010114 325.653)",
            "oklch(0.22813 0.020366 307.469)",
        ),
        ("berry", "sidebar") => (
            "oklch(0.928886 0.031178 322.592)",
            "oklch(0.185778 0.019368 322.159)",
        ),
        ("berry", "surface") => (
            "oklch(0.971835 0.012884 321.894)",
            "oklch(0.267101 0.02016 311.799)",
        ),
        ("berry", "surfaceRaised") => (
            "oklch(0.988235 0.005049 325.615)",
            "oklch(0.279864 0.021572 309.532)",
        ),
        ("berry", "surfaceOverlay") => ("oklch(1 0 0)", "oklch(0.154761 0.01316 338.901)"),
        ("berry", "sidebarRowSelected") => (
            "oklch(0.978851 0.001321 106.424)",
            "oklch(0.23366 0.026081 338.196)",
        ),
        ("berry", "border") => (
            "oklch(0.923531 0.021247 328.096)",
            "oklch(0.266943 0.015262 302.425)",
        ),
        ("berry", "text") => (
            "oklch(0.325698 0.116116 325.037)",
            "oklch(0.980735 0.004092 301.426)",
        ),
        ("berry", "textMuted") => (
            "oklch(0.494754 0.190937 354.544)",
            "oklch(0.880303 0.03077 342.696)",
        ),
        ("berry", "accent") => (
            "oklch(0.591646 0.217985 0.584)",
            "oklch(0.460685 0.185347 4.099)",
        ),
        ("berry", "accentForeground") => ("oklch(1 0 0)", "oklch(0.901233 0.057189 343.694)"),
        ("berry", "error") => (
            "oklch(0.627117 0.248974 7.734)",
            "oklch(0.458704 0.169677 3.815)",
        ),
        ("berry", "terminalBackground") => (
            "oklch(0.982446 0.010114 325.653)",
            "oklch(0.22813 0.020366 307.469)",
        ),
        ("berry", "terminalForeground") => (
            "oklch(0.325698 0.116116 325.037)",
            "oklch(0.980735 0.004092 301.426)",
        ),
        ("berry", "terminalCursor") => (
            "oklch(0.591646 0.217985 0.584)",
            "oklch(0.591646 0.217985 0.584)",
        ),
        ("berry", "terminalSelection") => (
            "oklch(0.869588 0.06751 334.899)",
            "oklch(0.313674 0.030572 310.061)",
        ),
        ("grove", "canvas") => (
            "oklch(0.972369 0.005497 157.15)",
            "oklch(0.260865 0.02152 162.75)",
        ),
        ("grove", "sidebar") => (
            "oklch(0.936464 0.014601 163.554)",
            "oklch(0.309925 0.032827 160.944)",
        ),
        ("grove", "surface") => (
            "oklch(0.972369 0.005497 157.15)",
            "oklch(0.260865 0.02152 162.75)",
        ),
        ("grove", "surfaceRaised") => (
            "oklch(0.949276 0.004496 159.002)",
            "oklch(0.363192 0.016572 165.32)",
        ),
        ("grove", "surfaceOverlay") => (
            "oklch(0.932695 0.003778 160.944)",
            "oklch(0.411828 0.014378 166.627)",
        ),
        ("grove", "sidebarRowSelected") => (
            "oklch(0.836654 0.040284 165.149)",
            "oklch(0.437466 0.060406 158.958)",
        ),
        ("grove", "border") => (
            "oklch(0.864831 0.01312 167.255)",
            "oklch(0.457475 0.044046 160.971)",
        ),
        ("grove", "text") => (
            "oklch(0.222003 0.03479 328.979)",
            "oklch(0.990339 0.008411 325.64)",
        ),
        ("grove", "textMuted") => (
            "oklch(0.540472 0.014944 326.176)",
            "oklch(0.666747 0.004239 187.292)",
        ),
        ("grove", "accent") => (
            "oklch(0.523295 0.112292 158.089)",
            "oklch(0.796228 0.133058 157.319)",
        ),
        ("grove", "accentForeground") => (
            "oklch(0.990339 0.008411 325.64)",
            "oklch(0.222003 0.03479 328.979)",
        ),
        ("grove", "error") => (
            "oklch(0.637823 0.237287 25.436)",
            "oklch(0.655108 0.221148 23.473)",
        ),
        ("grove", "terminalBackground") => (
            "oklch(0.972369 0.005497 157.15)",
            "oklch(0.260865 0.02152 162.75)",
        ),
        ("grove", "terminalForeground") => (
            "oklch(0.222003 0.03479 328.979)",
            "oklch(0.990339 0.008411 325.64)",
        ),
        ("grove", "terminalCursor") => (
            "oklch(0.523295 0.112292 158.089)",
            "oklch(0.796228 0.133058 157.319)",
        ),
        ("grove", "terminalSelection") => (
            "oklch(0.891377 0.026164 164.929)",
            "oklch(0.464636 0.066083 158.72)",
        ),
        ("ocean", "canvas") => (
            "oklch(0.974199 0.002856 241.597)",
            "oklch(0.242641 0.024125 250.573)",
        ),
        ("ocean", "sidebar") => (
            "oklch(0.939254 0.01193 241.729)",
            "oklch(0.290387 0.032043 247.274)",
        ),
        ("ocean", "surface") => (
            "oklch(0.974199 0.002856 241.597)",
            "oklch(0.242641 0.024125 250.573)",
        ),
        ("ocean", "surfaceRaised") => (
            "oklch(0.951058 0.002962 258.339)",
            "oklch(0.348439 0.019942 253.696)",
        ),
        ("ocean", "surfaceOverlay") => (
            "oklch(0.934442 0.003181 269.1)",
            "oklch(0.398517 0.018232 255.72)",
        ),
        ("ocean", "sidebarRowSelected") => (
            "oklch(0.842113 0.037689 242.174)",
            "oklch(0.413744 0.051943 243.848)",
        ),
        ("ocean", "border") => (
            "oklch(0.867646 0.013482 252.362)",
            "oklch(0.438653 0.039496 245.44)",
        ),
        ("ocean", "text") => (
            "oklch(0.222003 0.03479 328.979)",
            "oklch(0.990339 0.008411 325.64)",
        ),
        ("ocean", "textMuted") => (
            "oklch(0.541555 0.017468 323.531)",
            "oklch(0.652227 0.01149 273.31)",
        ),
        ("ocean", "accent") => (
            "oklch(0.536684 0.120219 247.01)",
            "oklch(0.758933 0.105833 241.548)",
        ),
        ("ocean", "accentForeground") => (
            "oklch(0.990339 0.008411 325.64)",
            "oklch(0.222003 0.03479 328.979)",
        ),
        ("ocean", "error") => (
            "oklch(0.637823 0.237287 25.436)",
            "oklch(0.655108 0.221148 23.473)",
        ),
        ("ocean", "terminalBackground") => (
            "oklch(0.974199 0.002856 241.597)",
            "oklch(0.242641 0.024125 250.573)",
        ),
        ("ocean", "terminalForeground") => (
            "oklch(0.222003 0.03479 328.979)",
            "oklch(0.990339 0.008411 325.64)",
        ),
        ("ocean", "terminalCursor") => (
            "oklch(0.536684 0.120219 247.01)",
            "oklch(0.758933 0.105833 241.548)",
        ),
        ("ocean", "terminalSelection") => (
            "oklch(0.895373 0.023469 241.913)",
            "oklch(0.439946 0.0561 243.479)",
        ),
        ("ember", "canvas") => (
            "oklch(0.976527 0.002685 60.725)",
            "oklch(0.245899 0.019144 42.044)",
        ),
        ("ember", "sidebar") => (
            "oklch(0.942267 0.01151 50.785)",
            "oklch(0.293349 0.029554 46.882)",
        ),
        ("ember", "surface") => (
            "oklch(0.976527 0.002685 60.725)",
            "oklch(0.245899 0.019144 42.044)",
        ),
        ("ember", "surfaceRaised") => (
            "oklch(0.953321 0.002701 42.266)",
            "oklch(0.351262 0.01565 37.592)",
        ),
        ("ember", "surfaceOverlay") => (
            "oklch(0.936659 0.002879 29.96)",
            "oklch(0.401111 0.014308 34.896)",
        ),
        ("ember", "sidebarRowSelected") => (
            "oklch(0.84723 0.037292 48.403)",
            "oklch(0.416477 0.055442 50.489)",
        ),
        ("ember", "border") => (
            "oklch(0.870631 0.013204 39.431)",
            "oklch(0.44099 0.040202 48.807)",
        ),
        ("ember", "text") => (
            "oklch(0.222003 0.03479 328.979)",
            "oklch(0.990339 0.008411 325.64)",
        ),
        ("ember", "textMuted") => (
            "oklch(0.543023 0.017316 331.964)",
            "oklch(0.654017 0.009505 13.287)",
        ),
        ("ember", "accent") => (
            "oklch(0.552831 0.129438 44.656)",
            "oklch(0.762174 0.124117 52.082)",
        ),
        ("ember", "accentForeground") => (
            "oklch(0.990339 0.008411 325.64)",
            "oklch(0.222003 0.03479 328.979)",
        ),
        ("ember", "error") => (
            "oklch(0.637823 0.237287 25.436)",
            "oklch(0.655108 0.221148 23.473)",
        ),
        ("ember", "terminalBackground") => (
            "oklch(0.976527 0.002685 60.725)",
            "oklch(0.245899 0.019144 42.044)",
        ),
        ("ember", "terminalForeground") => (
            "oklch(0.222003 0.03479 328.979)",
            "oklch(0.990339 0.008411 325.64)",
        ),
        ("ember", "terminalCursor") => (
            "oklch(0.552831 0.129438 44.656)",
            "oklch(0.762174 0.124117 52.082)",
        ),
        ("ember", "terminalSelection") => (
            "oklch(0.899296 0.022939 49.163)",
            "oklch(0.442681 0.0608 50.795)",
        ),
        ("iris", "canvas") => (
            "oklch(0.976531 0.003855 303.226)",
            "oklch(0.225975 0.031062 293.741)",
        ),
        ("iris", "sidebar") => (
            "oklch(0.941387 0.014687 300.474)",
            "oklch(0.266743 0.044689 294.138)",
        ),
        ("iris", "surface") => (
            "oklch(0.976531 0.003855 303.226)",
            "oklch(0.225975 0.031062 293.741)",
        ),
        ("iris", "surfaceRaised") => (
            "oklch(0.953326 0.004536 307.676)",
            "oklch(0.335291 0.026008 296.394)",
        ),
        ("iris", "surfaceOverlay") => (
            "oklch(0.936665 0.005041 310.132)",
            "oklch(0.386739 0.024023 297.509)",
        ),
        ("iris", "sidebarRowSelected") => (
            "oklch(0.843236 0.045818 299.198)",
            "oklch(0.372806 0.078525 294.203)",
        ),
        ("iris", "border") => (
            "oklch(0.869608 0.018226 303.859)",
            "oklch(0.40874 0.058536 295.893)",
        ),
        ("iris", "text") => (
            "oklch(0.222003 0.03479 328.979)",
            "oklch(0.990339 0.008411 325.64)",
        ),
        ("iris", "textMuted") => (
            "oklch(0.543042 0.018894 325.652)",
            "oklch(0.640465 0.016197 304.171)",
        ),
        ("iris", "accent") => (
            "oklch(0.525348 0.15373 294.176)",
            "oklch(0.671712 0.169136 293.929)",
        ),
        ("iris", "accentForeground") => (
            "oklch(0.990339 0.008411 325.64)",
            "oklch(0.222003 0.03479 328.979)",
        ),
        ("iris", "error") => (
            "oklch(0.637823 0.237287 25.436)",
            "oklch(0.655108 0.221148 23.473)",
        ),
        ("iris", "terminalBackground") => (
            "oklch(0.976531 0.003855 303.226)",
            "oklch(0.225975 0.031062 293.741)",
        ),
        ("iris", "terminalForeground") => (
            "oklch(0.222003 0.03479 328.979)",
            "oklch(0.990339 0.008411 325.64)",
        ),
        ("iris", "terminalCursor") => (
            "oklch(0.525348 0.15373 294.176)",
            "oklch(0.671712 0.169136 293.929)",
        ),
        ("iris", "terminalSelection") => (
            "oklch(0.897143 0.028558 299.758)",
            "oklch(0.395417 0.085554 294.182)",
        ),
        _ => return None,
    };
    Some(if dark { night } else { light })
}

pub(super) fn surface<'a, M: 'a>(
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

#[allow(dead_code)]
pub(super) fn bordered_surface<'a, M: 'a>(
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

#[allow(dead_code)]
pub(super) fn elevated_surface<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    fill: Color,
    stroke: Color,
    radius: f32,
    level: ShadowLevel,
    dark: bool,
) -> Container<'a, M> {
    elevated_surface_alpha(content, fill, stroke, radius, level, dark, 1.0)
}

pub(super) fn elevated_surface_alpha<'a, M: 'a>(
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

#[allow(dead_code)]
pub(super) fn hairline_h<'a, M: 'a>(color: Color, inset_x: f32) -> Element<'a, M> {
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

#[allow(dead_code)]
pub(super) fn hairline_v<'a, M: 'a>(color: Color, height: f32) -> Element<'a, M> {
    container(Space::new())
        .width(1)
        .height(height)
        .style(move |_| container::Style::default().background(color))
        .into()
}

#[derive(Clone, Copy)]
pub(super) enum ButtonStyle {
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

pub(super) fn control<'a, M: Clone + 'a>(
    label: impl Into<String>,
    variant: ButtonStyle,
) -> Button<'a, M> {
    variant
        .apply(button::button(label))
        .text_size(TEXT_SIZE as f32)
}

pub(super) fn control_with<'a, M: Clone + 'a>(
    content: impl Into<Element<'a, M>>,
    variant: ButtonStyle,
) -> Button<'a, M> {
    variant.apply(Button::new(content))
}

pub(super) fn icon_button<'a, M: Clone + 'a>(
    icon: Icon,
    label: &'a str,
    variant: ButtonStyle,
    on_press: Option<M>,
) -> Element<'a, M> {
    tooltip(icon_control(icon, variant, on_press), label).into()
}

pub(super) fn icon_control<'a, M: Clone + 'a>(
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

/// Soft V2 chrome/toolbar icon button (28×28, 7px radius).
/// Selected state uses a light `accent@12%` tint + `1px accent@24%` hairline border
/// and crisp `accent` foreground icon instead of a heavy opaque block.
pub(super) fn soft_icon_button<'a, M: Clone + 'a>(
    icon: Icon,
    selected: bool,
    on_press: Option<M>,
) -> Element<'a, M> {
    let disabled = on_press.is_none();
    Pressable::new(container(icon.sized(15)).center(Fill))
        .width(28)
        .height(28)
        .on_press_maybe(on_press)
        .style(move |theme: &Theme, status| {
            let palette = tokens(theme).palette;
            let accent = palette.primary;
            let radius = Radius::SM + 1.0;
            if disabled {
                return iced_button::Style {
                    background: None,
                    text_color: palette.muted_foreground.scale_alpha(0.42),
                    border: border::rounded(radius),
                    ..Default::default()
                };
            }
            if selected {
                let bg_alpha = match status {
                    iced_button::Status::Hovered => 0.17,
                    iced_button::Status::Pressed => 0.22,
                    _ => 0.12,
                };
                return iced_button::Style {
                    background: Some(accent.scale_alpha(bg_alpha).into()),
                    text_color: accent,
                    border: border::rounded(radius)
                        .width(1)
                        .color(accent.scale_alpha(0.26)),
                    ..Default::default()
                };
            }
            let (background, text_color) = match status {
                iced_button::Status::Hovered => (Some(palette.accent), palette.foreground),
                iced_button::Status::Pressed => (
                    Some(
                        palette
                            .accent
                            .scale_alpha((palette.accent.a * 1.6).min(0.2)),
                    ),
                    palette.foreground,
                ),
                _ => (None, palette.muted_foreground),
            };
            iced_button::Style {
                background: background.map(Into::into),
                text_color,
                border: border::rounded(radius),
                ..Default::default()
            }
        })
        .into()
}

#[allow(dead_code)]
pub(super) fn project_icon<'a, M: 'a>(name: &str) -> Container<'a, M> {
    project_icon_with_emphasis(name, 18.0, true)
}

#[allow(dead_code)]
pub(super) fn project_icon_subtle<'a, M: 'a>(name: &str, active: bool) -> Container<'a, M> {
    project_icon_with_emphasis(name, 18.0, active)
}

pub(super) fn project_icon_sized<'a, M: 'a>(name: &str, size: f32) -> Container<'a, M> {
    project_icon_with_emphasis(name, size, true)
}

fn project_icon_with_emphasis<'a, M: 'a>(
    name: &str,
    size: f32,
    emphasized: bool,
) -> Container<'a, M> {
    let initials: String = name
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_uppercase)
        .take(2)
        .collect();
    let initials = if initials.is_empty() {
        "•".to_owned()
    } else {
        initials
    };
    let label_size = if initials.is_ascii() {
        (size * 0.56).round().max(8.5)
    } else {
        (size * 0.46).round().max(7.5)
    };
    let radius = (size * 0.28).clamp(4.0, Radius::SM);
    container(
        text(initials)
            .size(label_size)
            .font(font::weight(font::mono(), iced::font::Weight::Semibold))
            .wrapping(text::Wrapping::None),
    )
    .center(size)
    .clip(true)
    .style(move |theme| {
        let palette = tokens(theme).palette;
        if emphasized {
            let accent = palette.sidebar_primary;
            container::Style {
                background: Some(accent.scale_alpha(0.13).into()),
                text_color: Some(accent),
                border: border::rounded(radius)
                    .width(1)
                    .color(accent.scale_alpha(0.22)),
                ..Default::default()
            }
        } else {
            container::Style {
                background: Some(palette.muted_foreground.scale_alpha(0.10).into()),
                text_color: Some(palette.muted_foreground),
                border: border::rounded(radius)
                    .width(1)
                    .color(palette.muted_foreground.scale_alpha(0.16)),
                ..Default::default()
            }
        }
    })
}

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
        }
    }
}
