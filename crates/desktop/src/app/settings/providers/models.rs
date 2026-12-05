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

use super::super::{TEXT_XS, rem};
use super::{Change, Editor, Message, SettingsMessage, custom_model, message};
use crate::app::style::{self, ButtonStyle, Colors};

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
    let mut summary = match models.len() {
        1 => "1 model".into(),
        count => format!("{count} models"),
    };
    if favorite_count > 0 {
        summary.push_str(&format!(
            " · {favorite_count} favorite{}",
            if favorite_count == 1 { "" } else { "s" }
        ));
    }
    if hidden_count > 0 {
        summary.push_str(&format!(" · {hidden_count} hidden"));
    }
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
        style::control("Add custom model", ButtonStyle::Quiet)
            .icon(lucide::PLUS)
            .size(Size::Xs)
            .on_press_maybe(can_edit.then(|| message(Message::ModelInput(Some(String::new())))))
    });
    let toolbar = row![
        show_filter.then(|| input("Filter models", &editor.model_filter)
            .text_size(TEXT_XS)
            .width(rem(10.5))
            .padding([4, 8])
            .on_input(|value| message(Message::ModelFilter(value)))),
        Space::new().width(Fill),
        (builtins > 0).then(|| {
            let hide = hidden_count < builtins;
            style::control(
                if hide { "Disable all" } else { "Enable all" },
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
        text(summary).size(rem(0.6875)).color(cs.muted),
    ]
    .align_y(Center)
    .spacing(6);
    let header = column![
        text("Model preferences and custom models are saved on the selected environment and shared across connected devices.")
            .size(TEXT_XS)
            .color(cs.muted),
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
            ProviderDriver::Acp | ProviderDriver::Antigravity => "Custom model ID",
        };
        let mut field = input(placeholder, draft)
            .text_size(TEXT_XS)
            .width(Fill)
            .on_input_maybe(can_edit.then_some(|value| message(Message::ModelInput(Some(value)))));
        if let Some(submit) = &add {
            field = field.on_submit(submit.clone());
        }
        let mut add_block = column![
            row![
                field,
                style::control("Add", ButtonStyle::Outline)
                    .size(Size::Xs)
                    .on_press_maybe(add),
                style::control("Cancel", ButtonStyle::Quiet)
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
                text("That model is already in this provider.")
                    .size(TEXT_XS)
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
                Group::Favorites => Some("Favorites"),
                Group::Visible => (favorite_count > 0).then_some("All"),
                Group::Hidden => Some("Hidden from picker"),
            };
            if let Some(label) = label {
                content = content.push(
                    container(text(label).size(rem(0.6875)).color(cs.muted))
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
                "Custom models are always shown in the picker"
            } else if entry.visible {
                "Shown in picker"
            } else {
                "Hidden from picker"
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
                "Remove custom model",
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
                "Edit name and options",
            )
        });
        content = content.push(
            row![
                tooltip(
                    star,
                    if favorite {
                        "Remove from favorites"
                    } else {
                        "Add to favorites"
                    }
                ),
                tooltip(name, &model.slug),
                model
                    .supports_fast
                    .then(|| text("Fast mode").size(rem(0.6875)).color(cs.muted)),
                entry
                    .custom
                    .then(|| text("custom").size(rem(0.6875)).color(cs.muted)),
                show_reorder.then(|| move_button(
                    lucide::ARROW_UP,
                    "Move up",
                    index.checked_sub(1)
                )),
                show_reorder.then(|| move_button(lucide::ARROW_DOWN, "Move down", Some(index + 1))),
                custom_edit,
                custom_remove,
                visibility_toggle,
            ]
            .height(rem(1.75).max(Size::IconXs.height()))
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
                text(if filter.is_empty() {
                    "No models reported for this provider yet."
                } else {
                    "No models match."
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
