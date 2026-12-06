use std::sync::Arc;

use ice_code_server::local::{ProviderCatalog, ProviderDriver};
use iced::{
    Center, Element, Fill, Padding,
    widget::{column, container, row, text},
};
use shadcn_iced::{button::Size, font, icon::lucide, input::input, switch, tooltip::tooltip};
use t3coder_core::{
    environment::Preferences,
    orchestration::{ModelSelection, ProviderModel},
    provider::{ModelPreferencesPatch, VisibilityChange},
};

use super::super::{TEXT_XS, rem};
use super::{Change, Editor, Message, SettingsMessage, message};
use crate::app::{
    i18n::Locale,
    style::{self, ButtonStyle, Colors},
};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    Favorites,
    Visible,
    Hidden,
}

struct ModelRow<'a> {
    model: &'a ProviderModel,
    group: Group,
    custom: bool,
    visible: bool,
}

pub(super) fn view<'a>(
    catalog: &'a ProviderCatalog,
    editor: &'a Editor,
    can_edit: bool,
    preferences: &Preferences,
    device_favorites: &[ModelSelection],
    cs: Colors,
    locale: Locale,
) -> Element<'a, SettingsMessage> {
    let t = locale.providers();
    let common = locale.common();
    let id = &catalog.instance_id;
    let prefs = preferences
        .provider_model_preferences
        .as_ref()
        .and_then(|map| map.get(id));
    let favorites = preferences.favorites.as_deref().unwrap_or(device_favorites);
    let mut models: Vec<_> = catalog
        .models
        .iter()
        .map(|model| {
            let custom = catalog
                .custom_models
                .iter()
                .any(|entry| entry.slug() == model.slug);
            let visible = prefs.is_none_or(|p| p.visible(catalog, &model.slug));
            let group = if favorites
                .iter()
                .any(|entry| entry.instance_id == *id && entry.model == model.slug)
            {
                Group::Favorites
            } else if visible {
                Group::Visible
            } else {
                Group::Hidden
            };
            ModelRow {
                model,
                group,
                custom,
                visible,
            }
        })
        .collect();
    models.sort_by_key(|entry| (entry.group, prefs.map(|p| p.position(&entry.model.slug))));
    let order: Arc<[String]> = models
        .iter()
        .map(|entry| entry.model.slug.clone())
        .collect();
    let favorite_count = models
        .iter()
        .filter(|entry| entry.group == Group::Favorites)
        .count();
    let hidden_count = models.iter().filter(|entry| !entry.visible).count();
    let builtins = models.iter().filter(|entry| !entry.custom).count();
    let summary = locale.models_summary(models.len(), favorite_count, hidden_count);
    let show_filter = models.len() > 8;
    let filter = if show_filter {
        editor.model_filter.trim().to_lowercase()
    } else {
        String::new()
    };
    let toolbar = row![
        show_filter.then(|| input(t.filter_models_placeholder, &editor.model_filter)
            .text_size(TEXT_XS)
            .width(rem(10.125))
            .padding([4, 8])
            .on_input(|value| message(Message::ModelFilter(value)))),
        (builtins > 0).then(|| {
            let hide = hidden_count < builtins;
            style::control(
                if hide { t.disable_all } else { t.enable_all },
                ButtonStyle::Quiet,
            )
            .size(Size::Xs)
            .on_press_maybe(can_edit.then(|| {
                message(Message::Apply(Change::Preferences(ModelPreferencesPatch {
                    set_models_hidden: models
                        .iter()
                        .filter(|entry| !entry.custom && entry.visible == hide)
                        .map(|entry| VisibilityChange {
                            provider: id.clone(),
                            model: entry.model.slug.clone(),
                            hidden: hide,
                        })
                        .collect(),
                    ..Default::default()
                })))
            }))
        }),
        text(summary).size(rem(0.6875)).color(cs.muted),
        (!matches!(
            catalog.driver,
            ProviderDriver::Acp | ProviderDriver::Antigravity
        ) && editor.model_input.is_none())
        .then(|| {
            style::control(t.add_custom_model, ButtonStyle::Quiet)
                .icon(lucide::PLUS)
                .size(Size::Xs)
                .on_press_maybe(can_edit.then(|| message(Message::ModelInput(Some(String::new())))))
        }),
    ]
    .align_y(Center)
    .spacing(6)
    .wrap();
    let mut content = column![
        text(t.models_saved_note).size(TEXT_XS).color(cs.muted),
        toolbar
    ];
    if let Some(draft) = &editor.model_input {
        let slug = draft.trim();
        let add =
            (can_edit && !slug.is_empty() && !order.iter().any(|entry| entry == slug)).then(|| {
                message(Message::Apply(Change::Custom(
                    id.clone(),
                    slug.into(),
                    true,
                )))
            });
        let mut field = input(t.custom_model_id_placeholder, draft)
            .text_size(TEXT_XS)
            .width(Fill)
            .on_input_maybe(can_edit.then_some(|value| message(Message::ModelInput(Some(value)))));
        if let Some(submit) = &add {
            field = field.on_submit(submit.clone());
        }
        content = content.push(
            row![
                field,
                style::control(common.add, ButtonStyle::Quiet)
                    .size(Size::Xs)
                    .on_press_maybe(add),
                style::control(common.cancel, ButtonStyle::Quiet)
                    .size(Size::Xs)
                    .on_press_maybe(can_edit.then(|| message(Message::ModelInput(None)))),
            ]
            .align_y(Center)
            .spacing(4)
            .padding([4, 0]),
        );
    }
    let mut previous = None;
    for (index, entry) in models.iter().enumerate() {
        let model = entry.model;
        if !filter.is_empty()
            && !model.name.to_lowercase().contains(&filter)
            && !model.slug.to_lowercase().contains(&filter)
        {
            continue;
        }
        if previous != Some(entry.group) {
            let label = match entry.group {
                Group::Favorites => Some(t.group_favorites),
                Group::Visible => (favorite_count > 0).then_some(common.all),
                Group::Hidden => Some(t.group_hidden),
            };
            if let Some(label) = label {
                content = content.push(
                    container(text(label).size(rem(0.6875)).color(cs.muted))
                        .padding(Padding::ZERO.top(12).bottom(4)),
                );
            }
            previous = Some(entry.group);
        }
        let favorite = entry.group == Group::Favorites;
        let star = style::control_with(
            text(if favorite { "★" } else { "☆" })
                .size(14)
                .color(if favorite { cs.accent } else { cs.muted }),
            ButtonStyle::Quiet,
        )
        .size(Size::IconXs)
        .on_press_maybe(can_edit.then(|| {
            message(Message::Apply(Change::Preferences(
                ModelPreferencesPatch::favorite(
                    &ModelSelection {
                        instance_id: id.clone(),
                        model: model.slug.clone(),
                    },
                    !favorite,
                    device_favorites,
                ),
            )))
        }));
        let move_button = |icon, label, other: Option<usize>| {
            let action = other
                .filter(|&i| {
                    can_edit
                        && filter.is_empty()
                        && models.get(i).is_some_and(|m| m.group == entry.group)
                })
                .map(|other| {
                    message(Message::MoveModel {
                        provider: id.clone(),
                        order: order.clone(),
                        index,
                        other,
                    })
                });
            tooltip(
                style::icon_control(icon, ButtonStyle::Quiet, action).size(Size::IconXs),
                label,
            )
        };
        let name = container(
            row![
                text(&model.name)
                    .size(TEXT_XS)
                    .wrapping(text::Wrapping::None)
                    .color(if entry.visible { cs.text } else { cs.muted }),
                (model.name != model.slug).then(|| text(&model.slug)
                    .font(font::mono())
                    .size(rem(0.6875))
                    .color(cs.muted)
                    .wrapping(text::Wrapping::None)),
            ]
            .align_y(Center)
            .spacing(6),
        )
        .width(Fill)
        .clip(true);
        if let Some((slug, name)) = editor
            .model_label
            .as_ref()
            .filter(|(s, _)| s == &model.slug && entry.custom)
        {
            let key = slug.clone();
            let save = message(Message::Apply(Change::NameCustom(
                id.clone(),
                slug.clone(),
                name.clone(),
            )));
            content = content.push(
                row![
                    input(t.display_name_title, name)
                        .width(Fill)
                        .text_size(TEXT_XS)
                        .on_input_maybe(can_edit.then_some(move |v| message(Message::ModelLabel(
                            Some((key.clone(), v))
                        ))))
                        .on_submit(save.clone()),
                    style::control(common.save, ButtonStyle::Quiet)
                        .size(Size::Xs)
                        .on_press_maybe(can_edit.then_some(save)),
                    style::control(common.cancel, ButtonStyle::Quiet)
                        .size(Size::Xs)
                        .on_press(message(Message::ModelLabel(None)))
                ]
                .spacing(4),
            );
            continue;
        }
        let visibility: Element<'_, SettingsMessage> = if entry.custom {
            tooltip(
                style::icon_control(
                    lucide::TRASH_2,
                    ButtonStyle::Quiet,
                    can_edit.then(|| {
                        message(Message::Apply(Change::Custom(
                            id.clone(),
                            model.slug.clone(),
                            false,
                        )))
                    }),
                )
                .size(Size::IconXs),
                t.remove_custom_model_tooltip,
            )
            .into()
        } else {
            tooltip(
                switch::switch(entry.visible)
                    .size(switch::Size::Sm)
                    .disabled(!can_edit)
                    .on_toggle(move |visible| {
                        message(Message::Apply(Change::Preferences(ModelPreferencesPatch {
                            set_models_hidden: vec![VisibilityChange {
                                provider: id.clone(),
                                model: model.slug.clone(),
                                hidden: !visible,
                            }],
                            ..Default::default()
                        })))
                    }),
                if entry.visible {
                    t.shown_in_picker
                } else {
                    t.group_hidden
                },
            )
            .into()
        };
        content = content.push(
            row![
                tooltip(
                    star,
                    if favorite {
                        t.remove_from_favorites
                    } else {
                        t.add_to_favorites
                    }
                ),
                tooltip(name, &model.slug),
                model
                    .supports_fast
                    .then(|| text(t.fast_mode).size(rem(0.6875)).color(cs.muted)),
                entry
                    .custom
                    .then(|| text(t.custom_badge).size(rem(0.6875)).color(cs.muted)),
                entry.custom.then(|| style::icon_control(
                    lucide::PENCIL,
                    ButtonStyle::Quiet,
                    can_edit.then(|| message(Message::ModelLabel(Some((
                        model.slug.clone(),
                        model.name.clone()
                    )))))
                )
                .size(Size::IconXs)),
                move_button(lucide::ARROW_UP, t.move_up, index.checked_sub(1)),
                move_button(lucide::ARROW_DOWN, t.move_down, Some(index + 1)),
                visibility,
            ]
            .height(rem(1.75).max(Size::IconXs.height()))
            .width(Fill)
            .spacing(4)
            .align_y(Center),
        );
    }
    if previous.is_none() {
        content = content.push(
            container(
                text(if filter.is_empty() {
                    t.no_models_reported
                } else {
                    t.no_models_match
                })
                .size(TEXT_XS)
                .color(cs.muted),
            )
            .padding([8, 0]),
        );
    }
    container(content)
        .width(Fill)
        .padding([rem(0.25), rem(1.0)])
        .into()
}
