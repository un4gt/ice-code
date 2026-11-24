use iced::{
    Center, Color, Element, Theme, border, color,
    theme::Palette,
    widget::{Button, Container, button, container, rule, text, tooltip},
};
use serde::{Deserialize, Serialize};

mod icons;

pub(super) use icons::Icon;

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
    pub background: Color,
    pub sidebar: Color,
    pub surface: Color,
    pub composer: Color,
    pub selected: Color,
    pub line: Color,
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
                composer: color!(0x293b32),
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
                composer: color!(0x30353b),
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
                composer: color!(0xf3f0ef),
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
        let cs = self.colors();
        Theme::custom(
            self.to_string(),
            Palette {
                background: cs.background,
                text: cs.text,
                primary: cs.accent,
                success: cs.success,
                warning: color!(0xe8bd60),
                danger: cs.danger,
            },
        )
    }
}

pub(super) fn surface<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    fill: Color,
    line: Option<Color>,
    radius: f32,
) -> Container<'a, M> {
    container(content).style(move |_| container::Style {
        background: Some(fill.into()),
        border: match line {
            Some(line) => border::rounded(radius).width(1).color(line),
            None => border::rounded(radius),
        },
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

pub(super) fn control<'a, M: 'a>(
    label: impl Into<String>,
    cs: Colors,
    variant: ButtonStyle,
) -> Button<'a, M> {
    control_with(text(label.into()).size(14), cs, variant)
}

pub(super) fn control_with<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    cs: Colors,
    variant: ButtonStyle,
) -> Button<'a, M> {
    button(content).padding([7, 10]).style(move |_, status| {
        let (background, text_color) = match (status, variant) {
            (button::Status::Disabled, _) => (None, cs.muted.scale_alpha(0.65)),
            (button::Status::Pressed, ButtonStyle::Primary) => {
                (Some(cs.accent.scale_alpha(0.74)), cs.background)
            }
            (_, ButtonStyle::Primary) => (Some(cs.accent), cs.background),
            (button::Status::Hovered | button::Status::Pressed, _) => (Some(cs.selected), cs.text),
            (_, ButtonStyle::Selected) => (Some(cs.selected), cs.text),
            (_, ButtonStyle::Quiet) => (None, cs.muted),
            (_, ButtonStyle::Plain) => (None, cs.text),
        };
        button::Style {
            background: background.map(Into::into),
            text_color,
            border: border::rounded(7),
            ..Default::default()
        }
    })
}

pub(super) fn icon_button<'a, M: Clone + 'a>(
    icon: Icon,
    label: &'a str,
    cs: Colors,
    variant: ButtonStyle,
    on_press: Option<M>,
) -> Element<'a, M> {
    let color = match (variant, on_press.is_some()) {
        (_, false) => cs.muted.scale_alpha(0.55),
        (ButtonStyle::Primary, true) => cs.background,
        (ButtonStyle::Selected | ButtonStyle::Plain, true) => cs.text,
        (ButtonStyle::Quiet, true) => cs.muted,
    };
    let icon = icon.view(color, 16);
    let button = control_with(container(icon).align_x(Center).align_y(Center), cs, variant)
        .padding(7)
        .on_press_maybe(on_press);
    tooltip(
        button,
        text(label).size(12),
        tooltip::Position::FollowCursor,
    )
    .padding(7)
    .style(move |_| container::Style {
        background: Some(cs.background.into()),
        text_color: Some(cs.text),
        border: border::rounded(6).width(1).color(cs.line),
        ..Default::default()
    })
    .into()
}

pub(super) fn divider<'a>(cs: Colors) -> rule::Rule<'a> {
    rule::horizontal(1).style(move |_| rule::Style {
        color: cs.line,
        ..rule::default(&Theme::Light)
    })
}

pub(super) fn project_badge<'a, M: 'a>(name: &str, cs: Colors) -> Container<'a, M> {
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
    surface(
        text(initials).size(9).color(cs.accent),
        cs.selected,
        None,
        3.5,
    )
    .center(18)
}
