use std::sync::Arc;

use ice::{
    environment::Preferences,
    orchestration::{ModelSelection, ProviderModel},
    provider::{ModelPreferencesPatch, VisibilityChange},
};
use ice_code_server::local::{ProviderCatalog, ProviderDriver};
use ice_ui::{input::input, tooltip::tooltip};
use iced::{
    Center, Element, Fill, Padding,
    widget::{Space, column, container, row, text},
};
use shadcn_iced::{button::Size, font, icon::lucide, switch};

use super::super::{rem, scaled, text_xs, ui_text};
use super::{Change, Editor, Message, SettingsMessage, custom_model, message};
use crate::app::{
    i18n,
    style::{self, ButtonStyle, Colors},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::app) enum Group {
    Favorites,
    Visible,
    Hidden,
}

struct ModelRow<'a> {
    model: &'a ProviderModel,
    group: Group,
    favorite: bool,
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
) -> Element<'a, SettingsMessage> {
    let locale = i18n::current();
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
            let favorite = favorites
                .iter()
                .any(|entry| entry.instance_id == *id && entry.model == model.slug);
            let natural_group = if favorite {
                Group::Favorites
            } else if visible {
                Group::Visible
            } else {
                Group::Hidden
            };
            let group = editor
                .held_groups
                .get(&model.slug)
                .copied()
                .unwrap_or(natural_group);
            ModelRow {
                model,
                group,
                favorite,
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
    let favorite_count = models.iter().filter(|entry| entry.favorite).count();
    let hidden_count = models.iter().filter(|entry| !entry.visible).count();
    let built_in_models: Vec<&ProviderModel> = models
        .iter()
        .filter(|entry| !entry.custom)
        .map(|entry| entry.model)
        .collect();
    let builtins = built_in_models.len();
    let summary = locale.models_summary(models.len(), favorite_count, hidden_count);
    let show_filter = models.len() > 8;
    let filter = if show_filter {
        editor.model_filter.trim().to_lowercase()
    } else {
        String::new()
    };
    let add_button = (!matches!(
        catalog.driver,
        ProviderDriver::Acp | ProviderDriver::Antigravity
    ) && editor.model_input.is_none())
    .then(|| {
        style::control(t.add_custom_model, ButtonStyle::Quiet)
            .icon(lucide::PLUS)
            .size(Size::Xs)
            .on_press_maybe(can_edit.then(|| message(Message::ModelInput(Some(String::new())))))
    });
    let toolbar = row![
        show_filter.then(|| input(t.filter_models_placeholder, &editor.model_filter)
            .text_size(text_xs())
            .width(rem(10.5))
            .padding([4, 8])
            .on_input(|value| message(Message::ModelFilter(value)))),
        Space::new().width(Fill),
        (builtins > 0).then(|| {
            let hide = hidden_count < builtins;
            style::control(
                if hide { t.disable_all } else { t.enable_all },
                ButtonStyle::Quiet,
            )
            .size(Size::Xs)
            .on_press_maybe(can_edit.then(|| {
                message(Message::BulkVisibility(ModelPreferencesPatch {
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
                }))
            }))
        }),
        ui_text(summary).size(scaled(rem(0.6875))).color(cs.muted),
    ]
    .align_y(Center)
    .spacing(6);
    let header = column![
        ui_text(t.models_saved_note).size(text_xs()).color(cs.muted),
        toolbar,
        add_button.map(|button| row![Space::new().width(Fill), button].align_y(Center)),
    ]
    .spacing(4)
    .padding(Padding::ZERO.bottom(4));
    let mut content = column![header];
    if let Some(draft) = &editor.model_input {
        let slug = draft.trim();
        let duplicate = !slug.is_empty() && order.iter().any(|entry| entry == slug);
        let add = (can_edit && !slug.is_empty() && !duplicate).then(|| {
            message(Message::Apply(Change::Custom(
                id.clone(),
                slug.into(),
                true,
            )))
        });
        let placeholder = match catalog.driver {
            ProviderDriver::Codex => "gpt-5-codex",
            ProviderDriver::Claude => "claude-sonnet-5",
            ProviderDriver::OpenCode => "openai/gpt-5",
            ProviderDriver::Pi => "anthropic/claude-sonnet-5",
            ProviderDriver::Acp | ProviderDriver::Antigravity => t.custom_model_id_placeholder,
        };
        let mut field = input(placeholder, draft)
            .text_size(text_xs())
            .width(Fill)
            .on_input_maybe(can_edit.then_some(|value| message(Message::ModelInput(Some(value)))));
        if let Some(submit) = &add {
            field = field.on_submit(submit.clone());
        }
        let mut add_block = column![
            row![
                field,
                style::control(common.add, ButtonStyle::Outline)
                    .size(Size::Xs)
                    .on_press_maybe(add),
                style::control(common.cancel, ButtonStyle::Quiet)
                    .size(Size::Xs)
                    .on_press_maybe(can_edit.then(|| message(Message::ModelInput(None)))),
            ]
            .align_y(Center)
            .spacing(4),
        ]
        .spacing(4)
        .padding([4, 0]);
        if duplicate {
            add_block = add_block.push(
                ui_text(t.custom_model_duplicate)
                    .size(text_xs())
                    .color(cs.danger),
            );
        }
        content = content.push(add_block);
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
                    container(ui_text(label).size(scaled(rem(0.6875))).color(cs.muted))
                        .padding(Padding::ZERO.top(12).bottom(4)),
                );
            }
            previous = Some(entry.group);
        }
        let favorite = entry.favorite;
        let current_group = entry.group;
        let star = style::control_with(
            lucide::STAR
                .sized(13)
                .color(if favorite { cs.accent } else { cs.muted }),
            ButtonStyle::Quiet,
        )
        .size(Size::IconXs)
        .on_press_maybe(can_edit.then(|| {
            message(Message::HoldModel(
                model.slug.clone(),
                current_group,
                Change::Preferences(ModelPreferencesPatch::favorite(
                    &ModelSelection {
                        instance_id: id.clone(),
                        model: model.slug.clone(),
                    },
                    !favorite,
                    device_favorites,
                )),
            ))
        }));
        let show_reorder = entry.group != Group::Hidden;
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
                ui_text(&model.name)
                    .size(text_xs())
                    .wrapping(text::Wrapping::None)
                    .color(if entry.visible { cs.text } else { cs.muted }),
                (model.name != model.slug).then(|| text(&model.slug)
                    .font(font::mono())
                    .size(scaled(rem(0.6875)))
                    .color(cs.muted)
                    .wrapping(text::Wrapping::None)),
            ]
            .align_y(Center)
            .spacing(6),
        )
        .width(Fill)
        .clip(true);
        let editing_draft = editor
            .custom_model
            .as_ref()
            .filter(|draft| entry.custom && draft.slug == model.slug);
        let visibility_toggle = tooltip(
            switch::switch(entry.visible)
                .size(switch::Size::Sm)
                .disabled(!can_edit || entry.custom)
                .on_toggle(move |visible| {
                    message(Message::HoldModel(
                        model.slug.clone(),
                        current_group,
                        Change::Preferences(ModelPreferencesPatch {
                            set_models_hidden: vec![VisibilityChange {
                                provider: id.clone(),
                                model: model.slug.clone(),
                                hidden: !visible,
                            }],
                            ..Default::default()
                        }),
                    ))
                }),
            if entry.custom {
                t.custom_model_always_shown
            } else if entry.visible {
                t.shown_in_picker
            } else {
                t.group_hidden
            },
        );
        let custom_remove = entry.custom.then(|| {
            tooltip(
                style::icon_control(
                    lucide::X,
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
        });
        let custom_edit = entry.custom.then(|| {
            let toggle_action = can_edit.then(|| {
                if editing_draft.is_some() {
                    message(Message::EditCustomModel(None))
                } else {
                    let custom_entry = catalog
                        .custom_models
                        .iter()
                        .find(|custom| custom.slug() == model.slug);
                    let draft = match custom_entry {
                        Some(custom) => {
                            custom_model::Draft::from_custom_model(custom, catalog.driver)
                        }
                        None => custom_model::Draft::from_custom_model(
                            &ice::provider::CustomModel::Slug(model.slug.clone()),
                            catalog.driver,
                        ),
                    };
                    message(Message::EditCustomModel(Some(draft)))
                }
            });
            tooltip(
                style::icon_control(lucide::PENCIL, ButtonStyle::Quiet, toggle_action)
                    .size(Size::IconXs),
                t.edit_custom_model_tooltip,
            )
        });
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
                model.supports_fast.then(|| ui_text(t.fast_mode)
                    .size(scaled(rem(0.6875)))
                    .color(cs.muted)),
                entry.custom.then(|| ui_text(t.custom_badge)
                    .size(scaled(rem(0.6875)))
                    .color(cs.muted)),
                show_reorder.then(|| move_button(
                    lucide::ARROW_UP,
                    t.move_up,
                    index.checked_sub(1)
                )),
                show_reorder.then(|| move_button(lucide::ARROW_DOWN, t.move_down, Some(index + 1))),
                custom_edit,
                custom_remove,
                visibility_toggle,
            ]
            .height(scaled(rem(1.75)).max(Size::IconXs.height()))
            .width(Fill)
            .spacing(4)
            .align_y(Center),
        );
        if let Some(draft) = editing_draft {
            content = content.push(custom_model::view(
                id,
                catalog.driver,
                draft,
                &built_in_models,
                can_edit,
                cs,
            ));
        }
    }
    if previous.is_none() {
        content = content.push(
            container(
                ui_text(if filter.is_empty() {
                    t.no_models_reported
                } else {
                    t.no_models_match
                })
                .size(text_xs())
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
