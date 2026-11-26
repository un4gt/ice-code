use iced::{
    Element, Task,
    widget::{operation, scrollable::AbsoluteOffset},
};
use t3coder_core::orchestration::{
    ModelSelection, ModelSpeed, PermissionMode, ProviderModel, Thread, TurnOptions,
};
use t3coder_server::local::ProviderCatalog;

use crate::app::style::Colors;

mod permissions;
mod view;

const SEARCH: &str = "model-picker:search";
const LIST: &str = "model-picker:models";
const ROW_HEIGHT: f32 = 34.0;

#[derive(Clone, Debug)]
pub(in crate::app) enum Message {
    Toggle,
    Close,
    Favorites(bool),
    Search(String),
    Select(String),
    ToggleFavorite(String),
    Step(bool),
    Jump(u8),
    Submit,
    Reasoning(String),
    Speed(ModelSpeed),
    Permissions(permissions::Message),
}

pub(super) enum Action {
    None,
    Task(Task<Message>),
    ToggleFavorite(ModelSelection),
}

#[derive(Clone, Copy)]
pub(super) struct Context<'a> {
    pub(super) catalog: &'a ProviderCatalog,
    pub(super) thread: Option<&'a Thread>,
    pub(super) favorites: &'a [ModelSelection],
}

impl<'a> Context<'a> {
    pub(super) fn available(
        catalog: Option<&'a ProviderCatalog>,
        thread: Option<&'a Thread>,
        favorites: &'a [ModelSelection],
    ) -> Option<Self> {
        Some(Self {
            catalog: catalog.filter(|catalog| catalog.available && !catalog.models.is_empty())?,
            thread,
            favorites,
        })
    }

    fn model_selection(&self, model: &ProviderModel) -> ModelSelection {
        ModelSelection {
            instance_id: self.catalog.instance_id.to_owned(),
            model: model.slug.clone(),
        }
    }

    fn is_favorite(&self, model: &ProviderModel) -> bool {
        self.favorites.iter().any(|favorite| {
            favorite.instance_id == self.catalog.instance_id && favorite.model == model.slug
        })
    }
}

#[derive(Default)]
pub(super) struct Selection {
    model: Option<ModelSelection>,
    options: TurnOptions,
}

impl Selection {
    fn model<'a>(
        &self,
        catalog: &'a ProviderCatalog,
        thread: Option<&Thread>,
    ) -> Option<&'a ProviderModel> {
        self.model
            .as_ref()
            .or_else(|| thread.map(|thread| &thread.model))
            .filter(|model| model.instance_id == catalog.instance_id)
            .and_then(|model| {
                catalog
                    .models
                    .iter()
                    .find(|entry| entry.slug == model.model)
            })
            .or_else(|| catalog.models.iter().find(|model| model.is_default))
            .or_else(|| catalog.models.first())
    }

    pub(super) fn request(&self, context: Context<'_>) -> Option<(ModelSelection, TurnOptions)> {
        let model = self.model(context.catalog, context.thread)?;
        Some((
            context.model_selection(model),
            self.options_for(model, context),
        ))
    }

    fn options_for(&self, model: &ProviderModel, context: Context<'_>) -> TurnOptions {
        let last_model = context
            .thread
            .and_then(|thread| thread.runs.last())
            .filter(|run| {
                run.model.instance_id == context.catalog.instance_id
                    && run.model.model == model.slug
            });
        let reasoning_effort = [
            self.options.reasoning_effort.as_ref(),
            last_model.and_then(|run| run.options.reasoning_effort.as_ref()),
            model.default_reasoning_effort.as_ref(),
        ]
        .into_iter()
        .flatten()
        .find(|effort| model.reasoning_efforts.contains(effort))
        .cloned();
        let speed = if model.supports_fast {
            self.options
                .speed
                .or_else(|| last_model.and_then(|run| run.options.speed))
                .unwrap_or(ModelSpeed::Standard)
        } else {
            ModelSpeed::Standard
        };
        TurnOptions {
            reasoning_effort,
            speed: Some(speed),
            permissions: Some(self.permission_mode(context.thread)),
            interaction_mode: last_model
                .map_or(Default::default(), |run| run.options.interaction_mode),
        }
    }

    fn permission_mode(&self, thread: Option<&Thread>) -> PermissionMode {
        self.options
            .permissions
            .or_else(|| thread.and_then(|thread| thread.runs.last()?.options.permissions))
            .unwrap_or(PermissionMode::AutoAcceptEdits)
    }

    fn choose(&mut self, context: Context<'_>, model: &ProviderModel) {
        if self
            .model(context.catalog, context.thread)
            .map(|model| &model.slug)
            != Some(&model.slug)
        {
            self.options.reasoning_effort = None;
            self.options.speed = None;
        }
        self.model = Some(context.model_selection(model));
    }
}

#[derive(Default)]
pub(super) struct ModelPicker {
    pub(super) open: bool,
    favorites: bool,
    query: String,
    keyboard_row: Option<usize>,
    permissions: permissions::Permissions,
}

impl ModelPicker {
    pub(super) fn workspace_access(
        &self,
        selection: &Selection,
        cs: Colors,
    ) -> Element<'static, Message> {
        self.permissions
            .view(
                permissions::Placement::Composer,
                selection.permission_mode(None),
                cs,
            )
            .map(Message::Permissions)
    }

    pub(super) fn close(&mut self) {
        self.open = false;
        self.permissions.close();
    }

    pub(super) fn update(
        &mut self,
        message: Message,
        selection: &mut Selection,
        context: Option<Context<'_>>,
    ) -> Action {
        if let Message::Permissions(message) = message {
            if let Some(mode) = self.permissions.update(message) {
                selection.options.permissions = Some(mode);
            }
            return Action::None;
        }
        let Some(context) = context else {
            self.close();
            return Action::None;
        };
        match message {
            Message::Toggle if self.open => self.close(),
            Message::Toggle => {
                self.permissions.close();
                self.open = true;
                self.favorites = context
                    .catalog
                    .models
                    .iter()
                    .any(|model| context.is_favorite(model));
                self.query.clear();
                self.keyboard_row = None;
                return Action::Task(Task::batch([operation::focus(SEARCH), scroll_to(0.0)]));
            }
            Message::Close => self.close(),
            _ if !self.open => {}
            Message::Favorites(favorites) => {
                self.favorites = favorites;
                self.keyboard_row = None;
                return Action::Task(Task::batch([operation::focus(SEARCH), scroll_to(0.0)]));
            }
            Message::Search(query) => {
                self.query = query;
                self.keyboard_row = None;
                return Action::Task(scroll_to(0.0));
            }
            Message::Select(slug) => {
                if let Some(model) = context
                    .catalog
                    .models
                    .iter()
                    .find(|model| model.slug == slug)
                {
                    selection.choose(context, model);
                    self.keyboard_row = None;
                }
            }
            Message::ToggleFavorite(slug) => {
                if let Some(model) = context
                    .catalog
                    .models
                    .iter()
                    .find(|model| model.slug == slug)
                {
                    self.keyboard_row = None;
                    return Action::ToggleFavorite(context.model_selection(model));
                }
            }
            Message::Step(forward) => {
                let count = self.visible_models(context).len();
                if count > 0 {
                    let index = match self.keyboard_row {
                        Some(index) if forward => (index + 1) % count,
                        Some(index) if index > 0 => (index - 1).min(count - 1),
                        _ if forward => 0,
                        _ => count - 1,
                    };
                    self.keyboard_row = Some(index);
                    return Action::Task(scroll_to((index as f32 * ROW_HEIGHT - 130.0).max(0.0)));
                }
            }
            Message::Jump(index) => {
                if let Some(model) = self.visible_models(context).get(usize::from(index)) {
                    selection.choose(context, model);
                    self.close();
                }
            }
            Message::Submit => {
                if let Some(model) = self
                    .visible_models(context)
                    .get(self.keyboard_row.unwrap_or(0))
                {
                    selection.choose(context, model);
                    self.close();
                }
            }
            Message::Reasoning(effort) => {
                if selection
                    .model(context.catalog, context.thread)
                    .is_some_and(|model| model.reasoning_efforts.contains(&effort))
                {
                    selection.options.reasoning_effort = Some(effort);
                }
            }
            Message::Speed(speed) => {
                if speed == ModelSpeed::Standard
                    || selection
                        .model(context.catalog, context.thread)
                        .is_some_and(|model| model.supports_fast)
                {
                    selection.options.speed = Some(speed);
                }
            }
            Message::Permissions(_) => {}
        }
        Action::None
    }

    fn visible_models<'a>(&self, context: Context<'a>) -> Vec<&'a ProviderModel> {
        let query = self.query.trim().to_lowercase();
        context
            .catalog
            .models
            .iter()
            .filter(|model| !self.favorites || context.is_favorite(model))
            .filter(|model| {
                query.is_empty()
                    || model.name.to_lowercase().contains(&query)
                    || model.slug.to_lowercase().contains(&query)
            })
            .collect()
    }
}

fn scroll_to(y: f32) -> Task<Message> {
    operation::scroll_to(LIST, AbsoluteOffset { x: 0.0, y })
}
