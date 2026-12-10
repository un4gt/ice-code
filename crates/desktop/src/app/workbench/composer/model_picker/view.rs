use ice::orchestration::{ModelSpeed, ProviderModel, TurnOptions};
use ice::provider::ProviderDriver;
use ice_ui::{input::input, tooltip::tooltip};
use iced::{
    Center, Color, Element, Fill, Size as Viewport, Theme, border,
    widget::{Column, Space, column, container, row, text},
};
use shadcn_iced::{
    button::Size,
    icon::lucide,
    kbd::kbd,
    primitive::{Align, Anchored, Side, composition},
    separator::{separator, vertical_separator},
    tokens,
};

use super::{Context, LIST, Message, Model, ModelPicker, ROW_HEIGHT, SEARCH, Selection};
use crate::app::{
    brand::provider_icon,
    i18n, scrolling,
    style::{self, ButtonStyle, Colors, Radius, ShadowLevel, TypeScale},
    windows::Shortcut,
};

const PANEL_WIDTH: f32 = 560.0;
const MAX_BODY_HEIGHT: f32 = 352.0;

impl ModelPicker {
    pub(in crate::app::workbench::composer) fn view<'a>(
        &'a self,
        selection: &Selection,
        context: Option<Context<'a>>,
        viewport: Viewport,
        input_size: f32,
        cs: Colors,
    ) -> Element<'a, Message> {
        let locale = i18n::current();
        let ct = locale.composer();
        let width = viewport.width;
        let selected = context.and_then(|context| {
            let model = selection.model(context)?;
            Some((context, model, selection.options_for(model, context)))
        });
        let label = selected
            .as_ref()
            .map_or(ct.model_fallback, |(_, model, _)| model.entry.name.as_str());
        let short_label = selected.as_ref().and_then(|(_, model, _)| {
            let rest = match model.catalog.driver {
                ProviderDriver::Codex => label
                    .strip_prefix("GPT-")
                    .or_else(|| label.strip_prefix("GPT ")),
                ProviderDriver::Claude => label.strip_prefix("Claude "),
                _ => None,
            }?
            .trim();
            rest.split([' ', '-'])
                .any(|word| word.chars().any(char::is_alphabetic))
                .then(|| {
                    if rest.contains(' ') {
                        rest.to_owned()
                    } else {
                        rest.replace('-', " ")
                    }
                })
        });
        let effort = selected
            .as_ref()
            .and_then(|(_, _, options)| options.reasoning_effort.as_deref())
            .map(|effort| locale.effort_label(effort));
        let label_size = (input_size * 0.9).clamp(11.5, 15.0);
        let show_effort = width >= 380.0 && effort.is_some();
        let model_width = (width - if show_effort { 220.0 } else { 155.0 }).clamp(80.0, 230.0);
        let icon_color = if selected.is_some() {
            cs.accent
        } else {
            cs.muted
        };
        let trigger = style::bordered_surface(
            style::control_with(
                row![provider_icon(
                    selected.as_ref().map(|(_, model, _)| model.catalog.driver),
                    icon_color,
                    14
                )]
                .push((width >= 300.0).then(|| {
                    clipped_label(
                        short_label.as_deref().unwrap_or(label),
                        label_size,
                        model_width,
                        style::font_ui(locale),
                    )
                }))
                .push(effort.as_ref().filter(|_| show_effort).map(|label| {
                    row![
                        style::hairline_v(cs.border, 11.0),
                        text(label.clone())
                            .size((label_size - 0.5).max(11.0))
                            .font(style::font_ui(locale))
                            .color(cs.muted),
                    ]
                    .spacing(5)
                    .align_y(Center)
                }))
                .push(
                    selected
                        .as_ref()
                        .filter(|(_, _, opts)| opts.speed == Some(ModelSpeed::Fast))
                        .map(|_| lucide::ZAP.sized(label_size).color(cs.accent)),
                )
                .push(lucide::CHEVRON_DOWN.sized(11).color(cs.faint))
                .align_y(Center)
                .spacing(6),
                ButtonStyle::Plain,
            )
            .size(Size::Sm)
            .padding_x(9.0)
            .disabled(selected.is_none())
            .on_press_maybe(selected.is_some().then_some(Message::Toggle)),
            cs.surface_subtle,
            cs.border_subtle,
            Radius::MD,
        );

        let trigger = container(trigger).id("composer-model");
        let Some((context, model, options)) = selected else {
            return tooltip(trigger, ct.provider_models_unavailable).into();
        };
        let shortcut = Shortcut::MODEL_PICKER_LABEL;
        let description = match effort {
            Some(effort) => format!("{label} {effort} · {shortcut}"),
            None => format!("{label} · {shortcut}"),
        };
        let trigger = tooltip(trigger, description);
        // A centered draft leaves roughly half the window on either side of the trigger.
        // Reserve room for the trigger, the popup offset and its footer on short windows.
        let body_height = (viewport.height / 2.0 - 76.0).clamp(120.0, MAX_BODY_HEIGHT);
        let panel_size = Viewport::new(width.clamp(456.0, PANEL_WIDTH), body_height);
        let content = self.panel(selection, context, model, &options, panel_size, cs);
        Anchored::new(trigger, content)
            .open(self.open)
            .on_dismiss(Message::Close)
            .side(Side::Top)
            .align(Align::End)
            .offset(8.0)
            .modal(true)
            .animate(false)
            .focus_ring(|theme| {
                let tokens = tokens(theme);
                shadcn_iced::style::focus_visible(&tokens, tokens.radius_lg())
            })
            .into()
    }

    fn panel<'a>(
        &'a self,
        selection: &Selection,
        context: Context<'a>,
        model: Model<'a>,
        options: &TurnOptions,
        size: Viewport,
        cs: Colors,
    ) -> Element<'a, Message> {
        let width = size.width;
        let reasoning_width = (width * 0.35).round();
        let body = row![
            self.provider_rail(context, selection, cs),
            vertical_separator(),
            self.models(context, selection, model, cs),
            vertical_separator(),
            reasoning(model.entry, options, reasoning_width, cs),
        ]
        .height(size.height)
        .width(Fill);

        let footer = container(
            row![
                model
                    .entry
                    .supports_fast
                    .then(|| speed_selector(options.speed.unwrap_or(ModelSpeed::Standard), cs)),
                Space::new().width(Fill),
                self.permissions
                    .view(
                        super::permissions::Placement::ModelPicker,
                        selection.permission_mode(model, context),
                        model.catalog.driver.permissions(),
                        cs
                    )
                    .map(Message::Permissions),
            ]
            .align_y(Center),
        )
        .padding([6, 10])
        .width(Fill);

        container(column![body, separator(), footer])
            .width(width)
            .style(popover_style)
            .into()
    }

    fn provider_rail<'a>(
        &self,
        context: Context<'a>,
        selection: &Selection,
        cs: Colors,
    ) -> Element<'a, Message> {
        let favorites = rail_tab(
            lucide::STAR.sized(19),
            i18n::composer().favorites,
            self.favorites,
            Message::Favorites(true),
            cs,
        );
        let active = self.active_provider(context, selection);
        let mut options = column![favorites, separator()].spacing(4).width(37);
        for catalog in context.providers() {
            options = options.push(rail_tab(
                provider_icon(Some(catalog.driver), cs.text, 19),
                &catalog.display_name,
                !self.favorites
                    && active.is_some_and(|current| current.instance_id == catalog.instance_id),
                Message::Provider(catalog.instance_id.clone()),
                cs,
            ));
        }
        container(scrolling::vertical(options, |scroll| scroll.height(Fill)))
            .padding([8, 3])
            .height(Fill)
            .into()
    }

    fn models<'a>(
        &'a self,
        context: Context<'a>,
        selection: &Selection,
        selected: Model<'a>,
        cs: Colors,
    ) -> Element<'a, Message> {
        let ct = i18n::composer();
        let search = input(ct.search_models, &self.query)
            .id(SEARCH)
            .icon(lucide::SEARCH)
            .chromeless(true)
            .text_size(TypeScale::UI)
            .width(Fill)
            .on_input(Message::Search)
            .on_submit(Message::Submit)
            .into_text_input()
            .padding([7, 0]);
        let header = row![composition(search)]
            .push((!self.favorites).then(|| kbd(Shortcut::MODEL_PICKER_LABEL)))
            .align_y(Center)
            .spacing(5)
            .height(36);
        let models = self.visible_models(context, selection);
        let mut list = Column::new().width(Fill);
        if models.is_empty() {
            let message = if self.favorites && self.query.trim().is_empty() {
                ct.no_favorites
            } else {
                ct.no_matching_models
            };
            list = list.push(container(text(message).size(13).color(cs.muted)).padding([10, 4]));
        }
        for (index, model) in models.into_iter().enumerate() {
            list = list.push(model_row(
                model,
                index,
                context.is_favorite(model),
                self.keyboard_row == Some(index),
                selected.catalog.instance_id == model.catalog.instance_id
                    && selected.entry.slug == model.entry.slug,
                cs,
            ));
        }
        column![
            header,
            separator(),
            scrolling::vertical(list, |scroll| scroll.id(LIST).width(Fill).height(Fill)),
        ]
        .spacing(5)
        .padding([3, 11])
        .width(Fill)
        .height(Fill)
        .into()
    }
}

fn rail_tab<'a>(
    icon: impl Into<Element<'a, Message>>,
    label: &'a str,
    active: bool,
    action: Message,
    cs: Colors,
) -> Element<'a, Message> {
    let button = style::control_with(icon, selection_style(active))
        .size(Size::IconSm)
        .on_press(action);
    let marker = style::surface(
        Space::new().width(2).height(18),
        if active {
            cs.accent
        } else {
            Color::TRANSPARENT
        },
        1.0,
    );
    row![tooltip(button, label), marker]
        .spacing(3)
        .align_y(Center)
        .into()
}

fn model_row<'a>(
    model: Model<'a>,
    index: usize,
    favorite: bool,
    highlighted: bool,
    selected: bool,
    cs: Colors,
) -> Element<'a, Message> {
    let locale = i18n::current();
    let ct = locale.composer();
    let name = container(
        text(&model.entry.name)
            .size(TypeScale::UI)
            .font(style::font_medium(locale))
            .wrapping(text::Wrapping::None),
    )
    .width(Fill)
    .clip(true);
    let label = row![
        provider_icon(Some(model.catalog.driver), cs.muted, 15),
        name
    ]
    .push(selected.then(|| lucide::CHECK.sized(13).color(cs.accent)))
    .push((index < 9).then(|| kbd(format!("Ctrl+{}", index + 1))))
    .align_y(Center)
    .spacing(7);
    let model_button = style::control_with(label, selection_style(highlighted || selected))
        .size(Size::Sm)
        .padding_x(7.0)
        .width(Fill)
        .on_press(Message::Select(model.selection()));
    let favorite_button = style::icon_button(
        lucide::STAR,
        if favorite {
            ct.remove_favorite
        } else {
            ct.add_favorite
        },
        if favorite {
            ButtonStyle::Selected
        } else {
            ButtonStyle::Quiet
        },
        Some(Message::ToggleFavorite(model.selection())),
    );
    row![model_button, favorite_button]
        .align_y(Center)
        .spacing(2)
        .height(ROW_HEIGHT)
        .into()
}

fn reasoning<'a>(
    model: &'a ProviderModel,
    options: &TurnOptions,
    width: f32,
    cs: Colors,
) -> Element<'a, Message> {
    let locale = i18n::current();
    let ct = locale.composer();
    let header = row![
        text(ct.reasoning)
            .size(TypeScale::CAPTION)
            .font(style::font_heading(locale))
            .color(cs.muted),
        Space::new().width(Fill),
        clipped_label(
            &model.name,
            TypeScale::CAPTION,
            width - 92.0,
            style::font_ui(locale),
        ),
    ]
    .height(36)
    .align_y(Center);
    let mut list = Column::new().width(Fill).spacing(2);
    if model.reasoning_efforts.is_empty() {
        list = list.push(
            container(
                text(ct.no_reasoning_settings)
                    .size(TypeScale::CAPTION)
                    .color(cs.muted),
            )
            .padding([9, 4]),
        );
    }
    for effort in &model.reasoning_efforts {
        let selected = options.reasoning_effort.as_ref() == Some(effort);
        let default = model.default_reasoning_effort.as_ref() == Some(effort);
        let label = row![
            text(locale.effort_label(effort))
                .size(TypeScale::UI)
                .font(if selected {
                    style::font_medium(locale)
                } else {
                    style::font_ui(locale)
                }),
            Space::new().width(Fill)
        ]
        .push(default.then(|| {
            text(ct.default_badge)
                .size(TypeScale::MICRO)
                .color(cs.faint)
        }))
        .push(selected.then(|| lucide::CHECK.sized(13).color(cs.accent)))
        .align_y(Center)
        .spacing(5);
        list = list.push(
            style::control_with(label, selection_style(selected))
                .size(Size::Sm)
                .padding_x(7.0)
                .width(Fill)
                .on_press(Message::Reasoning(effort.clone())),
        );
    }
    column![
        header,
        separator(),
        scrolling::vertical(list, |scroll| scroll.width(Fill).height(Fill)),
    ]
    .spacing(5)
    .padding([3, 11])
    .width(width)
    .height(Fill)
    .into()
}

fn speed_selector(speed: ModelSpeed, cs: Colors) -> Element<'static, Message> {
    let ct = i18n::composer();
    let standard = style::control(
        ct.speed_standard,
        selection_style(speed == ModelSpeed::Standard),
    )
    .size(Size::Sm)
    .text_size(12.0)
    .padding_x(7.0)
    .on_press(Message::Speed(ModelSpeed::Standard));
    let fast = style::control_with(
        row![lucide::ZAP.sized(13), text(ct.speed_fast).size(12)]
            .align_y(Center)
            .spacing(4),
        selection_style(speed == ModelSpeed::Fast),
    )
    .size(Size::Sm)
    .padding_x(7.0)
    .on_press(Message::Speed(ModelSpeed::Fast));
    style::bordered_surface(
        row![standard, fast].spacing(2),
        cs.surface_subtle,
        cs.border_subtle,
        Radius::MD,
    )
    .padding(2)
    .into()
}

fn selection_style(selected: bool) -> ButtonStyle {
    if selected {
        ButtonStyle::Selected
    } else {
        ButtonStyle::Plain
    }
}

fn clipped_label<Message>(
    label: &str,
    size: f32,
    width: f32,
    font: iced::Font,
) -> container::Container<'static, Message> {
    container(
        text(label.to_owned())
            .size(size)
            .font(font)
            .wrapping(text::Wrapping::None),
    )
    .max_width(width)
    .clip(true)
}

pub(super) fn popover_style(theme: &Theme) -> container::Style {
    let palette = tokens(theme).palette;
    let dark = theme.extended_palette().is_dark;
    container::Style {
        background: Some(palette.popover.into()),
        text_color: Some(palette.popover_foreground),
        border: border::rounded(Radius::LG).width(1.0).color(palette.border),
        shadow: style::shadow(ShadowLevel::Floating, dark),
        ..Default::default()
    }
}
