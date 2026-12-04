use std::{collections::BTreeSet, sync::LazyLock};

use iced::{
    Center, Color, Element, Fill, Pixels,
    font::Weight,
    widget::{Space, Text, container, image, row, svg, text},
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
use super::{ButtonStyle, Colors, style};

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
        .style(|theme| {
            container::Style::default()
                .background(tokens(theme).palette.input.scale_alpha(0.4))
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
            text(label).size(style::TEXT_SM),
            lucide::CHEVRON_DOWN
                .sized(style::rem(0.875))
                .color(cs.muted)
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
    let check =
        container(checked.then(|| lucide::CHECK.sized(style::rem(1.0)))).center(style::rem(1.0));
    listbox::row(
        row![check, content.into()].spacing(8).align_y(Center),
        trailing,
    )
    .spacing(12.0)
    .padding([style::rem(0.25), style::rem(0.5)])
}

pub(super) fn filter_label(label: impl iced::widget::text::IntoFragment<'static>) -> Text<'static> {
    text(label)
        .size(style::TEXT_SM)
        .line_height(Pixels(style::rem(1.25)))
}

pub(super) fn environment_menu<M: Clone + 'static>(
    selected: &BTreeSet<Environment>,
    available: &Environments,
    status: Option<&'static str>,
    toggle: fn(Option<Environment>) -> M,
    cs: Colors,
) -> listbox::Listbox<'static, M> {
    let options = listbox::Listbox::new(menu::highlight)
        .width(style::rem(if status.is_some() { 14.0 } else { 11.0 }))
        .typeahead(true)
        .item(
            checked_row(
                filter_label("All environments"),
                !available.is_empty() && selected.len() == available.len(),
                None,
            ),
            Some(toggle(None)),
        )
        .text_value("All environments")
        .push(menu::separator());
    available.iter().fold(options, |menu, (environment, name)| {
        menu.item(
            checked_row(
                filter_label(name.clone()),
                selected.contains(environment),
                status.map(|status| text(status).size(12).color(cs.muted).into()),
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
    match selected.len() {
        0 => "No environments".to_owned(),
        count if count == available.len() => "All environments".to_owned(),
        1 => selected
            .first()
            .and_then(|id| available.get(id))
            .cloned()
            .unwrap_or_default(),
        count => format!("{count} environments"),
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
    macro_rules! mark {
        ($name:literal) => {{
            static HANDLE: LazyLock<svg::Handle> = LazyLock::new(|| {
                svg::Handle::from_memory(
                    include_bytes!(concat!("../../../../../assets/providers/", $name, ".svg"))
                        .as_slice(),
                )
            });
            HANDLE.clone()
        }};
    }
    let mark = match provider {
        Codex => mark!("codex"),
        Claude => mark!("claude"),
        Grok => mark!("grok"),
        Cursor => mark!("cursor"),
        OpenCode => mark!("opencode"),
        Pi => mark!("pi"),
        Muse => mark!("muse"),
        Antigravity => {
            static MARK: LazyLock<image::Handle> = LazyLock::new(|| {
                image::Handle::from_bytes(
                    include_bytes!("../../../../../assets/providers/antigravity.png").as_slice(),
                )
            });
            return image::Image::new(MARK.clone())
                .width(size)
                .height(size)
                .into();
        }
    };
    svg::Svg::new(mark)
        .width(size)
        .height(size)
        .style(move |_, _| svg::Style {
            color: (!matches!(provider, Claude | Muse)).then_some(cs.text),
        })
        .into()
}
