use std::{collections::BTreeSet, sync::LazyLock};

use ice_ui::Element;
use iced::{
    Center, Color, Fill,
    font::Weight,
    widget::{Space, Text, container, image, row, text},
};
use shadcn_iced::{
    button::Size,
    font,
    icon::lucide,
    menu,
    primitive::{Align, Anchored, Side, listbox},
    theme::tokens,
};

use super::data::{Environment, Environments, Provider};
use super::{ButtonStyle, Colors, i18n, style};

pub(super) fn text_medium<'a>(
    value: impl iced::widget::text::IntoFragment<'a>,
    size: u32,
) -> Text<'a> {
    text(value)
        .size(size)
        .font(font::weight(font::sans(), Weight::Medium))
}

pub(super) fn divider<M: 'static>(opacity: f32) -> Element<'static, M> {
    container(Space::new())
        .width(Fill)
        .height(1)
        .style(move |theme| {
            container::Style::default()
                .background(tokens(theme).palette.border.scale_alpha(opacity))
        })
        .into()
}

pub(super) fn segmented<M: Clone + 'static, T: Copy + Eq, const N: usize>(
    options: [(T, &'static str); N],
    selected: T,
    message: fn(T) -> M,
    cs: Colors,
) -> Element<'static, M> {
    let row = options
        .into_iter()
        .fold(row![].spacing(2), |row, (value, label)| {
            let active = value == selected;
            let foreground = if active { cs.text } else { cs.muted };
            let button =
                style::control_with(text_medium(label, 12).color(foreground), ButtonStyle::Plain)
                    .size(Size::Xs)
                    .padding_x(10.0)
                    .on_press(message(value));
            if active {
                row.push(style::surface(button, cs.background, 6.0))
            } else {
                row.push(button)
            }
        });
    container(row)
        .padding(2)
        .style(move |theme| {
            container::Style::default()
                .background(tokens(theme).palette.input.scale_alpha(0.4 * cs.opacity))
                .border(iced::border::rounded(8))
        })
        .into()
}

pub(super) fn dropdown<'a, M: Clone + 'a>(
    label: String,
    open: bool,
    toggle: M,
    dismiss: M,
    menu: impl Into<Element<'a, M>>,
    single_choice: bool,
    cs: Colors,
) -> Element<'a, M> {
    let anchor = style::control_with(
        row![
            text(label).size(ice_ui::DEFAULT_TEXT_SIZE),
            lucide::CHEVRON_DOWN.sized(14).color(cs.muted)
        ]
        .spacing(style::rem(0.375))
        .align_y(Center),
        ButtonStyle::Plain,
    )
    .size(Size::Xs)
    .padding_x(4.0)
    .on_press(toggle);
    Anchored::new(anchor, menu)
        .open(open)
        .on_dismiss(dismiss)
        .side(Side::Bottom)
        .align(if single_choice {
            Align::End
        } else {
            Align::Start
        })
        .offset(4.0)
        .close_on_select(single_choice)
        .menu_keys(true)
        .modal(true)
        .animate(false)
        .into()
}

pub(super) fn checked_row<'a, M: 'a>(
    content: impl Into<Element<'a, M>>,
    checked: bool,
    trailing: Option<Element<'a, M>>,
) -> listbox::ItemRow<'a, M> {
    let check = container(checked.then(|| lucide::CHECK.sized(14))).center(14);
    listbox::row(
        row![check, content.into()].spacing(8).align_y(Center),
        trailing,
    )
    .spacing(12.0)
    .padding([style::rem(0.25), style::rem(0.5)])
}

pub(super) fn filter_label(label: impl iced::widget::text::IntoFragment<'static>) -> Text<'static> {
    text(label)
        .size(style::text_sm())
        .font(style::ui_font())
        .wrapping(iced::widget::text::Wrapping::None)
}

pub(super) fn environment_menu<M: Clone + 'static>(
    selected: &BTreeSet<Environment>,
    available: &Environments,
    status: Option<&'static str>,
    toggle: fn(Option<Environment>) -> M,
    cs: Colors,
) -> listbox::Listbox<'static, M> {
    let all_label = i18n::usage().all_environments;
    let options = listbox::Listbox::new(menu::highlight)
        .min_width(style::rem(if status.is_some() { 16.0 } else { 12.0 }))
        .typeahead(true)
        .item(
            checked_row(
                filter_label(all_label),
                !available.is_empty() && selected.len() == available.len(),
                None,
            ),
            Some(toggle(None)),
        )
        .text_value(all_label)
        .push(menu::separator());
    available.iter().fold(options, |menu, (environment, name)| {
        menu.item(
            checked_row(
                filter_label(name.clone()),
                selected.contains(environment),
                status.map(|status| {
                    text(status)
                        .size(style::text_xs())
                        .font(style::ui_font())
                        .wrapping(iced::widget::text::Wrapping::None)
                        .color(cs.muted)
                        .into()
                }),
            ),
            Some(toggle(Some(*environment))),
        )
        .text_value(name.clone())
    })
}

pub(super) fn environment_label(
    selected: &BTreeSet<Environment>,
    available: &Environments,
) -> String {
    let locale = i18n::current();
    let ut = locale.usage();
    match selected.len() {
        0 => ut.no_environments.to_owned(),
        count if count == available.len() => ut.all_environments.to_owned(),
        1 => selected
            .first()
            .and_then(|id| available.get(id))
            .cloned()
            .unwrap_or_default(),
        count => locale.usage_environments_count(count),
    }
}

pub(super) fn toggle<T: Copy + Ord>(
    selected: &mut BTreeSet<T>,
    value: Option<T>,
    all: impl ExactSizeIterator<Item = T>,
) {
    if let Some(value) = value {
        if !selected.remove(&value) {
            selected.insert(value);
        }
    } else if selected.len() == all.len() {
        selected.clear();
    } else {
        *selected = all.collect();
    }
}

pub(super) fn dot<M: 'static>(color: Color, size: u32) -> Element<'static, M> {
    style::surface(Space::new(), color, size as f32 / 2.0)
        .width(size)
        .height(size)
        .into()
}

pub(super) fn provider_mark<M: 'static>(
    provider: Provider,
    size: u32,
    cs: Colors,
) -> Element<'static, M> {
    use Provider::*;
    macro_rules! color_mark {
        ($name:literal) => {{
            static HANDLE: LazyLock<image::Handle> = LazyLock::new(|| {
                ice_ui::brand::svg_rgba(
                    include_bytes!(concat!("../../../assets/providers/", $name, ".svg")),
                    36,
                )
            });
            HANDLE.clone()
        }};
    }
    macro_rules! tinted_mark {
        ($name:literal) => {{
            static MASK: LazyLock<ice_ui::brand::SvgMask> = LazyLock::new(|| {
                ice_ui::brand::SvgMask::from_svg(
                    include_bytes!(concat!("../../../assets/providers/", $name, ".svg")),
                    36,
                )
            });
            MASK.tinted(concat!("usage/", $name), cs.text)
        }};
    }
    let handle = match provider {
        Codex => tinted_mark!("codex"),
        Claude => color_mark!("claude"),
        Grok => tinted_mark!("grok"),
        Cursor => tinted_mark!("cursor"),
        OpenCode => tinted_mark!("opencode"),
        Pi => tinted_mark!("pi"),
        Muse => color_mark!("muse"),
        Acp | FreeHand => {
            return ice_ui::brand::provider_icon(
                Some(ice::provider::ProviderDriver::Acp),
                super::data::provider_color(provider, cs),
                size,
            );
        }
        Antigravity => return ice_ui::brand::antigravity_icon(size, cs.opacity),
    };
    image::Image::new(handle)
        .width(size)
        .height(size)
        .opacity(cs.opacity.clamp(0.0, 1.0))
        .into()
}
