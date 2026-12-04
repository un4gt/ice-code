use std::sync::LazyLock;

use iced::{
    Color, Element, Theme, border, color,
    widget::{Container, container, text},
};
use serde::{Deserialize, Serialize};
use shadcn_iced::{
    Icon, Mode,
    button::{self, Button, Size, Variant},
    font,
    theme::{self, tokens},
    tooltip::tooltip,
};
use t3coder_core::environment::{Appearance as EnvironmentAppearance, ThemePreferences};

pub(super) mod ellipsized;
pub(super) mod select;

// Logical pixels. Iced applies the window DPI scale after layout.
pub(super) const fn rem(value: f32) -> f32 {
    12.8 * value
}
pub(super) const TEXT_SM: f32 = rem(0.875);

pub(super) const TEXT_SIZE: u32 = 10;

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

#[derive(Clone, Copy)]
pub(super) struct Colors {
    pub(super) background: Color,
    pub sidebar: Color,
    pub(super) surface: Color,
    pub(super) selected: Color,
    line: Color,
    pub text: Color,
    pub muted: Color,
    pub accent: Color,
    pub success: Color,
    pub danger: Color,
}

impl Appearance {
    pub(super) fn colors(self) -> Colors {
        match self {
            Self::Forest => Colors {
                background: color!(0x192720),
                sidebar: color!(0x20342a),
                surface: color!(0x273a30),
                selected: color!(0x335a46),
                line: color!(0x3d594b),
                text: color!(0xeff5ef),
                muted: color!(0xa5b8ac),
                accent: color!(0x87d5b0),
                success: color!(0x83d1a4),
                danger: color!(0xf2ac9f),
            },
            Self::Graphite => Colors {
                background: color!(0x202327),
                sidebar: color!(0x25292e),
                surface: color!(0x30353b),
                selected: color!(0x404b50),
                line: color!(0x444d54),
                text: color!(0xf1f3f5),
                muted: color!(0xa9b3bc),
                accent: color!(0x98d3c6),
                success: color!(0x8ed0aa),
                danger: color!(0xf2ac9f),
            },
            Self::Light => Colors {
                background: color!(0xf9f7f5),
                sidebar: color!(0xf1e9e5),
                surface: color!(0xeeeceb),
                selected: color!(0xebdad1),
                line: color!(0xe2d9d4),
                text: color!(0x332831),
                muted: color!(0x716670),
                accent: color!(0x804330),
                success: color!(0x087762),
                danger: color!(0xa13527),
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
        let custom = prefs.published.get(&prefs.default_theme);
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
            Some(EnvironmentAppearance::Dark) if prefs.default_theme == "grove" => Self::Forest,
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
                .or_else(|| builtin_color(&prefs.default_theme, role, dark));
            value.and_then(parse_color)
        };
        colors.background = get("canvas").unwrap_or(colors.background);
        colors.sidebar = get("sidebar")
            .or_else(|| get("chrome"))
            .unwrap_or(colors.sidebar);
        colors.surface = get("surface").unwrap_or(colors.surface);
        colors.selected = get("sidebarRowSelected")
            .or_else(|| get("secondary"))
            .unwrap_or(colors.selected);
        colors.line = get("border").unwrap_or(colors.line);
        colors.text = get("text").unwrap_or(colors.text);
        colors.muted = get("textMuted").unwrap_or(colors.muted);
        colors.accent = get("accent").unwrap_or(colors.accent);
        colors.danger = get("error").unwrap_or(colors.danger);
        (base, colors)
    }

    pub(super) fn environment_theme(
        self,
        prefs: &ThemePreferences,
        system: iced::theme::Mode,
    ) -> Theme {
        if prefs.default_theme.is_empty() && prefs.default_appearance.is_none() {
            return self.theme();
        }
        let (mode, colors) = self.environment(prefs, system);
        let name = prefs
            .published
            .get(&prefs.default_theme)
            .map(|theme| theme.name.as_str())
            .filter(|name| !name.is_empty())
            .unwrap_or("ice code");
        mode.build_palette(colors, name)
    }

    fn build_palette(self, cs: Colors, name: &str) -> Theme {
        let mode = match self {
            Self::Light => Mode::Light,
            Self::Forest | Self::Graphite => Mode::Dark,
        };
        theme::zinc(mode)
            .name(name.to_owned())
            .radius(9.0)
            .palette(|palette| {
                palette.background = cs.background;
                palette.foreground = cs.text;
                palette.card = cs.surface;
                palette.card_foreground = cs.text;
                palette.popover = cs.background;
                palette.popover_foreground = cs.text;
                palette.primary = cs.accent;
                palette.primary_foreground = cs.background;
                palette.secondary = cs.selected;
                palette.secondary_foreground = cs.text;
                palette.muted = cs.surface;
                palette.muted_foreground = cs.muted;
                palette.accent = cs.selected;
                palette.accent_foreground = cs.text;
                palette.destructive = cs.danger;
                palette.border = cs.line;
                palette.input = cs.line;
                palette.ring = cs.accent;
                palette.sidebar = cs.sidebar;
                palette.sidebar_foreground = cs.text;
                palette.sidebar_primary = cs.accent;
                palette.sidebar_primary_foreground = cs.background;
                palette.sidebar_accent = cs.selected;
                palette.sidebar_accent_foreground = cs.text;
                palette.sidebar_border = cs.line;
                palette.sidebar_ring = cs.accent;
                palette.chart = [cs.accent, cs.success, cs.muted, cs.text, cs.danger];
            })
            .build()
    }
}

pub(super) fn parse_color(value: &str) -> Option<Color> {
    if let Ok(color) = value.parse() {
        return Some(color);
    }
    let value = value.strip_prefix("oklch(")?.strip_suffix(')')?;
    let mut parts = value.split_whitespace();
    let lightness: f32 = parts.next()?.parse().ok()?;
    let chroma: f32 = parts.next()?.parse().ok()?;
    let hue: f32 = parts.next()?.parse().ok()?;
    if ![lightness, chroma, hue].into_iter().all(f32::is_finite) {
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
    Some(Color::from_rgb(
        gamma(4.076_742 * long - 3.307_712 * medium + 0.230_970 * short),
        gamma(-1.268_438 * long + 2.609_758 * medium - 0.341_319 * short),
        gamma(-0.004_196 * long - 0.703_419 * medium + 1.707_615 * short),
    ))
}

fn builtin_color(theme: &str, role: &str, dark: bool) -> Option<&'static str> {
    // Color roles used by the Iced workbench, from the pinned T3 Code palettes.
    let (light, night) = match (theme, role) {
        ("t3-chat", "canvas") => (
            "oklch(0.982446 0.010114 325.653)",
            "oklch(0.22813 0.020366 307.469)",
        ),
        ("t3-chat", "sidebar") => (
            "oklch(0.928886 0.031178 322.592)",
            "oklch(0.185778 0.019368 322.159)",
        ),
        ("t3-chat", "surface") => (
            "oklch(0.971835 0.012884 321.894)",
            "oklch(0.267101 0.02016 311.799)",
        ),
        ("t3-chat", "sidebarRowSelected") => (
            "oklch(0.978851 0.001321 106.424)",
            "oklch(0.23366 0.026081 338.196)",
        ),
        ("t3-chat", "border") => (
            "oklch(0.923531 0.021247 328.096)",
            "oklch(0.266943 0.015262 302.425)",
        ),
        ("t3-chat", "text") => (
            "oklch(0.325698 0.116116 325.037)",
            "oklch(0.980735 0.004092 301.426)",
        ),
        ("t3-chat", "textMuted") => (
            "oklch(0.494754 0.190937 354.544)",
            "oklch(0.880303 0.03077 342.696)",
        ),
        ("t3-chat", "accent") => (
            "oklch(0.591646 0.217985 0.584)",
            "oklch(0.460685 0.185347 4.099)",
        ),
        ("t3-chat", "error") => (
            "oklch(0.627117 0.248974 7.734)",
            "oklch(0.458704 0.169677 3.815)",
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
        ("grove", "error") => (
            "oklch(0.637823 0.237287 25.436)",
            "oklch(0.655108 0.221148 23.473)",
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
        ("ocean", "error") => (
            "oklch(0.637823 0.237287 25.436)",
            "oklch(0.655108 0.221148 23.473)",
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
        ("ember", "error") => (
            "oklch(0.637823 0.237287 25.436)",
            "oklch(0.655108 0.221148 23.473)",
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
        ("iris", "error") => (
            "oklch(0.637823 0.237287 25.436)",
            "oklch(0.655108 0.221148 23.473)",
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

#[derive(Clone, Copy)]
pub(super) enum ButtonStyle {
    Quiet,
    Plain,
    Selected,
    Primary,
}

impl ButtonStyle {
    fn apply<'a, M: Clone + 'a>(self, button: Button<'a, M>) -> Button<'a, M> {
        match self {
            Self::Quiet => button
                .variant(Variant::Ghost)
                .text_color(|theme| tokens(theme).palette.muted_foreground),
            Self::Plain => button.variant(Variant::Ghost),
            Self::Selected => button.variant(Variant::Secondary),
            Self::Primary => button.variant(Variant::Default),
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

pub(super) fn project_icon<'a, M: 'a>(name: &str) -> Container<'a, M> {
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
    let label_size = if initials.is_ascii() { 10 } else { 8 };
    container(
        text(initials)
            .size(label_size)
            .font(font::weight(font::mono(), iced::font::Weight::Semibold))
            .wrapping(text::Wrapping::None),
    )
    .center(16)
    .clip(true)
    .style(|theme| {
        let accent = tokens(theme).palette.sidebar_primary;
        container::Style {
            background: Some(accent.scale_alpha(0.12).into()),
            text_color: Some(accent),
            ..Default::default()
        }
    })
}
