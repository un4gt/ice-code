use iced::{
    Center, Element, Fill, Length, Pixels, Theme,
    widget::{container, row, scrollable, text},
};
use shadcn_iced::{
    icon::lucide,
    menu,
    primitive::{Align, Anchored, Pressable, listbox},
    scroll_area, tokens,
};

use super::{TEXT_SM, ellipsized::sized_label, rem};

mod typeahead;

pub(in crate::app) struct Select<'a, T, M> {
    selected: Option<T>,
    options: Vec<T>,
    on_select: Box<dyn Fn(T) -> M + 'a>,
    placeholder: String,
    width: Length,
    text_size: f32,
    disabled: bool,
}

pub(in crate::app) fn select<'a, T, M>(
    selected: Option<T>,
    on_select: impl Fn(T) -> M + 'a,
) -> Select<'a, T, M> {
    Select {
        selected,
        options: Vec::new(),
        on_select: Box::new(on_select),
        placeholder: String::new(),
        width: rem(11.0).into(),
        text_size: TEXT_SM,
        disabled: false,
    }
}

impl<T, M> Select<'_, T, M> {
    pub(in crate::app) fn options(mut self, options: impl IntoIterator<Item = T>) -> Self {
        self.options.extend(options);
        self
    }

    pub(in crate::app) fn placeholder(mut self, label: impl Into<String>) -> Self {
        self.placeholder = label.into();
        self
    }

    pub(in crate::app) fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub(in crate::app) fn wide(self) -> Self {
        self.width(rem(16.0))
    }

    pub(in crate::app) fn compact(self) -> Self {
        self.width(rem(5.5))
    }

    pub(in crate::app) fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    pub(in crate::app) fn text_size(mut self, size: f32) -> Self {
        self.text_size = size;
        self
    }
}

impl<'a, T: ToString + PartialEq + 'a, M: Clone + 'a> From<Select<'a, T, M>> for Element<'a, M> {
    fn from(select: Select<'a, T, M>) -> Self {
        let size = select.text_size;
        let unit = size / 0.875;
        let icon_size = unit * 0.875;
        let selected = select
            .options
            .iter()
            .position(|value| Some(value) == select.selected.as_ref());
        let label = selected
            .map(|i| select.options[i].to_string())
            .unwrap_or(select.placeholder);
        let trigger = Pressable::new(
            row![
                sized_label(&label, None, Fill, size),
                lucide::CHEVRON_DOWN.sized(icon_size)
            ]
            .align_y(Center)
            .height(Fill)
            .spacing(unit * 0.375),
        )
        .width(select.width)
        .height(unit * 1.75)
        .padding([0.0, unit * 0.625])
        .disabled(select.disabled)
        .focusable(true)
        .focus_style(move |theme, status, focused| {
            let mut style = shadcn_iced::select::trigger(theme, status, false);
            let t = tokens(theme);
            style.border.radius = t.radius_md().into();
            if focused {
                style.border.color = t.palette.ring;
            }
            if selected.is_none() && !select.disabled {
                style.text_color = t.palette.muted_foreground;
            }
            style
        });
        if select.disabled {
            return trigger.into();
        }

        let mut list = listbox::Listbox::new(menu::highlight)
            .highlighted(selected)
            .typeahead(true);
        let mut shortcuts = Vec::with_capacity(select.options.len());
        for (index, value) in select.options.into_iter().enumerate() {
            let label = value.to_string();
            let message = (select.on_select)(value);
            let check =
                container((selected == Some(index)).then(|| lucide::CHECK.sized(icon_size)))
                    .width(icon_size);
            list = list
                .item(
                    listbox::row(
                        text(label.clone())
                            .size(size)
                            .line_height(Pixels(unit * 1.25)),
                        Some(check.into()),
                    )
                    .spacing(unit * 0.5)
                    .padding([unit * 0.25, unit * 0.5]),
                    Some(message.clone()),
                )
                .text_value(label.clone());
            shortcuts.push((label, message));
        }
        let panel = container(listbox::region(
            scrollable(list.padding(unit * 0.25).width(Fill))
                .direction(scrollable::Direction::Vertical(scroll_area::scrollbar()))
                .style(scroll_area::style),
        ))
        .padding(1)
        .max_height(unit * 24.0)
        .style(menu::panel);
        let anchored = Anchored::new(trigger, menu::shadow(panel, false))
            .align(Align::End)
            .anchor_width(unit * 9.0)
            .offset(unit * 0.25)
            .outset(1.0)
            .focus_ring(|theme: &Theme| {
                let t = tokens(theme);
                shadcn_iced::style::focus_visible(&t, t.radius_md())
            })
            .menu_keys(true)
            .close_on_select(true)
            .modal(true);
        typeahead::trigger(anchored.into(), shortcuts, selected)
    }
}
