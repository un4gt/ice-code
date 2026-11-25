use std::sync::LazyLock;

use iced::{
    Color, Element, Theme, border, color,
    widget::{Container, container},
};
use serde::{Deserialize, Serialize};
use shadcn_iced::{
    Icon, Mode,
    avatar::{Avatar, avatar},
    button::{self, Button, Size, Variant},
    theme::{self, tokens},
    tooltip::tooltip,
};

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
    surface: Color,
    pub(super) selected: Color,
    line: Color,
    pub text: Color,
    pub muted: Color,
    pub accent: Color,
    pub success: Color,
    pub danger: Color,
}

impl Appearance {
    pub(super) const ALL: [Self; 3] = [Self::Forest, Self::Graphite, Self::Light];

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
        let cs = self.colors();
        let mode = match self {
            Self::Light => Mode::Light,
            Self::Forest | Self::Graphite => Mode::Dark,
        };
        theme::zinc(mode)
            .name(format!("ice code {self}"))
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
    variant.apply(button::button(label)).text_size(14.0)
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

pub(super) fn project_icon(name: &str) -> Avatar {
    let initials: String = name
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .take(2)
        .flat_map(char::to_uppercase)
        .collect();
    let initials = if initials.is_empty() {
        "•".to_owned()
    } else {
        initials
    };
    avatar(initials).diameter(18.0)
}
