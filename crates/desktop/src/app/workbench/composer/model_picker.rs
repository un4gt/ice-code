use ice_code_server::local::{ProviderCatalog, ProviderCatalogs, ProviderDriver};
use iced::{
    Element, Task,
    widget::{operation, scrollable::AbsoluteOffset},
};
use t3coder_core::{
    environment::Preferences,
    orchestration::{
        ModelSelection, ModelSpeed, PermissionMode, Project, ProviderModel, Thread, TurnOptions,
        Workspace,
    },
};

use crate::app::{i18n::Locale, style::Colors};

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
    Provider(String),
    Search(String),
    Select(ModelSelection),
    ToggleFavorite(ModelSelection),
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
    pub(super) catalogs: &'a ProviderCatalogs,
    pub(super) thread: Option<&'a Thread>,
    pub(super) favorites: &'a [ModelSelection],
    defaults: Defaults<'a>,
}

#[derive(Clone, Copy)]
pub(in crate::app::workbench) struct Defaults<'a> {
    project: Option<&'a Project>,
    environment: &'a Preferences,
}

impl<'a> Defaults<'a> {
    pub(in crate::app::workbench) fn new(workspace: &'a Workspace, project: Option<&str>) -> Self {
        Self {
            project: project.and_then(|id| workspace.projects.get(id)),
            environment: &workspace.environment_preferences,
        }
    }

    fn options(self, selected: Model<'_>) -> Option<&'a TurnOptions> {
        self.project
            .filter(|project| {
                project
                    .default_model
                    .as_ref()
                    .is_some_and(|m| selected.matches(m))
            })
            .and_then(|project| project.default_model_options.as_ref())
            .or_else(|| {
                self.environment
                    .default_thread_model
                    .as_ref()
                    .filter(|model| selected.matches(&model.selection))
                    .map(|model| &model.options)
            })
    }

    fn models(self) -> impl Iterator<Item = &'a ModelSelection> {
        self.project
            .and_then(|project| project.default_model.as_ref())
            .into_iter()
            .chain(
                self.environment
                    .default_thread_model
                    .as_ref()
                    .map(|model| &model.selection),
            )
            .chain(self.environment.fallback_thread_model.as_ref())
    }
}

#[derive(Clone, Copy)]
struct Model<'a> {
    catalog: &'a ProviderCatalog,
    entry: &'a ProviderModel,
    selected_fast_alias: bool,
}

impl Model<'_> {
    fn matches(self, selection: &ModelSelection) -> bool {
        self.catalog.instance_id == selection.instance_id
            && self.entry.matches_slug(&selection.model)
    }

    fn selection(self) -> ModelSelection {
        ModelSelection {
            instance_id: self.catalog.instance_id.clone(),
            model: self.entry.slug.clone(),
        }
    }
}

impl<'a> Context<'a> {
    pub(super) fn available(
        catalogs: Option<&'a ProviderCatalogs>,
        thread: Option<&'a Thread>,
        favorites: &'a [ModelSelection],
        defaults: Defaults<'a>,
    ) -> Option<Self> {
        let context = Self {
            catalogs: catalogs?,
            thread,
            favorites: defaults
                .environment
                .favorites
                .as_deref()
                .unwrap_or(favorites),
            defaults,
        };
        context.providers().next().is_some().then_some(context)
    }

    fn visible(self, catalog: &ProviderCatalog, slug: &str) -> bool {
        self.defaults
            .environment
            .provider_model_preferences
            .as_ref()
            .and_then(|prefs| prefs.get(&catalog.instance_id))
            .is_none_or(|prefs| prefs.visible(catalog, slug))
    }

    fn current_or_visible(self, catalog: &ProviderCatalog, slug: &str) -> bool {
        self.visible(catalog, slug)
            || self.thread.is_some_and(|thread| {
                thread.model.instance_id == catalog.instance_id && thread.model.model == slug
            })
    }

    fn permits(self, catalog: &ProviderCatalog) -> bool {
        catalog.available
            && catalog.enabled_for(
                self.thread
                    .map(|thread| thread.project_id.as_str())
                    .or(self.defaults.project.map(|project| project.id.as_str())),
            )
            && catalog
                .models
                .iter()
                .any(|model| self.current_or_visible(catalog, &model.slug))
            && self.thread.is_none_or(|thread| {
                (thread.native_id.is_none() && super::active_run(Some(thread)).is_none())
                    || (super::active_run(Some(thread)).is_none()
                        && catalog.driver == t3coder_core::provider::ProviderDriver::Antigravity
                        && self
                            .catalogs
                            .get(&thread.model.instance_id)
                            .is_some_and(|c| c.driver == catalog.driver))
                    || thread.model.instance_id == catalog.instance_id
            })
    }

    fn provider(self, id: &str) -> Option<&'a ProviderCatalog> {
        self.catalogs
            .get(id)
            .filter(|catalog| self.permits(catalog))
    }

    fn providers(self) -> impl Iterator<Item = &'a ProviderCatalog> {
        self.catalogs
            .values()
            .filter(move |catalog| self.permits(catalog))
    }

    fn find_model(self, choice: &ModelSelection) -> Option<Model<'a>> {
        let catalog = self.provider(&choice.instance_id)?;
        let entry = catalog.models.iter().find(|entry| {
            entry.matches_slug(&choice.model) && self.current_or_visible(catalog, &choice.model)
        })?;
        Some(Model {
            catalog,
            entry,
            selected_fast_alias: entry.slug != choice.model,
        })
    }

    fn is_favorite(self, model: Model<'_>) -> bool {
        self.favorites
            .iter()
            .any(|favorite| model.matches(favorite))
    }
}

#[derive(Default)]
pub(super) struct Selection {
    model: Option<ModelSelection>,
    options: TurnOptions,
}

impl Selection {
    fn model<'a>(&self, context: Context<'a>) -> Option<Model<'a>> {
        let selection = self
            .model
            .as_ref()
            .or_else(|| context.thread.map(|thread| &thread.model));
        if let Some(model) = selection.and_then(|selection| context.find_model(selection)) {
            return Some(model);
        }
        if context.thread.is_none()
            && let Some(model) = context
                .defaults
                .models()
                .find_map(|selection| context.find_model(selection))
        {
            return Some(model);
        }
        let catalog = selection
            .and_then(|selection| context.provider(&selection.instance_id))
            .or_else(|| context.provider("codex"))
            .or_else(|| context.providers().next())?;
        let entry = catalog
            .models
            .iter()
            .find(|model| model.is_default && context.visible(catalog, &model.slug))
            .or_else(|| {
                catalog
                    .models
                    .iter()
                    .find(|model| context.visible(catalog, &model.slug))
            })?;
        Some(Model {
            catalog,
            entry,
            selected_fast_alias: false,
        })
    }

    pub(super) fn request(&self, context: Context<'_>) -> Option<(ModelSelection, TurnOptions)> {
        let model = self.model(context)?;
        Some((model.selection(), self.options_for(model, context)))
    }

    pub(super) fn permission_error(
        &self,
        context: Context<'_>,
        locale: Locale,
    ) -> Option<&'static str> {
        let model = self.model(context)?;
        let driver = model.catalog.driver;
        let ct = locale.composer();
        (!driver
            .permissions()
            .contains(&self.permission_mode(model, context)))
        .then_some(if driver == ProviderDriver::Pi {
            ct.pi_requires_full_access
        } else {
            ct.choose_supported_permission
        })
    }

    fn options_for(&self, model: Model<'_>, context: Context<'_>) -> TurnOptions {
        let defaults = context
            .thread
            .is_none()
            .then(|| context.defaults.options(model))
            .flatten();
        let last_model = context
            .thread
            .and_then(|thread| thread.runs.last())
            .filter(|run| model.matches(&run.model));
        let reasoning_effort = [
            self.options.reasoning_effort.as_ref(),
            last_model.and_then(|run| run.options.reasoning_effort.as_ref()),
            defaults.and_then(|options| options.reasoning_effort.as_ref()),
            model.entry.default_reasoning_effort.as_ref(),
        ]
        .into_iter()
        .flatten()
        .find(|effort| model.entry.reasoning_efforts.contains(effort))
        .cloned();
        let speed = model.entry.supports_fast.then(|| {
            self.options
                .speed
                .or_else(|| {
                    context
                        .thread
                        .filter(|thread| model.matches(&thread.model))
                        .and_then(|thread| thread.metadata.model_options.as_ref()?.speed)
                })
                .or_else(|| last_model.and_then(|run| run.options.speed))
                .or_else(|| defaults.and_then(|options| options.speed))
                .or(model.selected_fast_alias.then_some(ModelSpeed::Fast))
                .or_else(|| {
                    model
                        .entry
                        .fast_service_tier
                        .as_ref()
                        .map(|tier| tier.default_speed())
                })
                .unwrap_or(ModelSpeed::Standard)
        });
        TurnOptions {
            reasoning_effort,
            speed,
            permissions: Some(self.permission_mode(model, context)),
            interaction_mode: last_model
                .map_or(Default::default(), |run| run.options.interaction_mode),
        }
    }

    fn permission_mode(&self, model: Model<'_>, context: Context<'_>) -> PermissionMode {
        self.options
            .permissions
            .or_else(|| {
                context
                    .thread
                    .and_then(|thread| thread.runs.last()?.options.permissions)
            })
            .or_else(|| {
                if context.thread.is_some() {
                    return None;
                }
                context.defaults.options(model)?.permissions
            })
            .unwrap_or_else(|| model.catalog.driver.default_permission())
    }

    fn choose(&mut self, context: Context<'_>, model: Model<'_>) {
        let next = model.selection();
        let current = self.model(context);
        if current.is_none_or(|model| model.selection() != next) {
            self.options.reasoning_effort = None;
            self.options.speed = None;
            if current
                .is_some_and(|current| current.catalog.instance_id != model.catalog.instance_id)
            {
                self.options.permissions = None;
            }
        }
        self.model = Some(next);
    }
}

#[derive(Default)]
pub(super) struct ModelPicker {
    pub(super) open: bool,
    favorites: bool,
    provider: Option<String>,
    query: String,
    keyboard_row: Option<usize>,
    permissions: permissions::Permissions,
}

impl ModelPicker {
    pub(super) fn workspace_access(
        &self,
        selection: &Selection,
        context: Option<Context<'_>>,
        locale: Locale,
        cs: Colors,
    ) -> Element<'static, Message> {
        let model = context.and_then(|context| Some((selection.model(context)?, context)));
        let driver = model.map_or(ProviderDriver::Codex, |(model, _)| model.catalog.driver);
        let mode = model.map_or_else(
            || driver.default_permission(),
            |(model, context)| selection.permission_mode(model, context),
        );
        self.permissions
            .view(
                permissions::Placement::Composer,
                mode,
                driver.permissions(),
                locale,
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
            if let Some(mode) = self.permissions.update(message)
                && context
                    .and_then(|context| selection.model(context))
                    .is_none_or(|model| model.catalog.driver.permissions().contains(&mode))
            {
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
                    .favorites
                    .iter()
                    .any(|favorite| context.find_model(favorite).is_some());
                self.provider = selection
                    .model(context)
                    .map(|model| model.catalog.instance_id.clone());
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
            Message::Provider(id) => {
                if context.provider(&id).is_some() {
                    self.provider = Some(id);
                    self.favorites = false;
                    self.keyboard_row = None;
                    return Action::Task(Task::batch([operation::focus(SEARCH), scroll_to(0.0)]));
                }
            }
            Message::Search(query) => {
                self.query = query;
                self.keyboard_row = None;
                return Action::Task(scroll_to(0.0));
            }
            Message::Select(choice) => {
                if let Some(model) = context.find_model(&choice) {
                    selection.choose(context, model);
                    self.keyboard_row = None;
                }
            }
            Message::ToggleFavorite(choice) => {
                if context.find_model(&choice).is_some() {
                    self.keyboard_row = None;
                    return Action::ToggleFavorite(choice);
                }
            }
            Message::Step(forward) => {
                let count = self.visible_models(context, selection).len();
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
                if let Some(&model) = self
                    .visible_models(context, selection)
                    .get(usize::from(index))
                {
                    selection.choose(context, model);
                    self.close();
                }
            }
            Message::Submit => {
                if let Some(&model) = self
                    .visible_models(context, selection)
                    .get(self.keyboard_row.unwrap_or(0))
                {
                    selection.choose(context, model);
                    self.close();
                }
            }
            Message::Reasoning(effort) => {
                if selection
                    .model(context)
                    .is_some_and(|model| model.entry.reasoning_efforts.contains(&effort))
                {
                    selection.options.reasoning_effort = Some(effort);
                }
            }
            Message::Speed(speed) => {
                if speed == ModelSpeed::Standard
                    || selection
                        .model(context)
                        .is_some_and(|model| model.entry.supports_fast)
                {
                    selection.options.speed = Some(speed);
                }
            }
            Message::Permissions(_) => {}
        }
        Action::None
    }

    fn active_provider<'a>(
        &self,
        context: Context<'a>,
        selection: &Selection,
    ) -> Option<&'a ProviderCatalog> {
        self.provider
            .as_deref()
            .and_then(|id| context.provider(id))
            .or_else(|| selection.model(context).map(|model| model.catalog))
    }

    fn visible_models<'a>(&self, context: Context<'a>, selection: &Selection) -> Vec<Model<'a>> {
        let query = self.query.trim().to_lowercase();
        let active = self.active_provider(context, selection);
        context
            .providers()
            .filter(|catalog| {
                self.favorites
                    || active.is_some_and(|active| active.instance_id == catalog.instance_id)
            })
            .flat_map(|catalog| {
                let mut models: Vec<_> = catalog
                    .models
                    .iter()
                    .filter(|entry| context.visible(catalog, &entry.slug))
                    .map(|entry| Model {
                        catalog,
                        entry,
                        selected_fast_alias: false,
                    })
                    .collect();
                if let Some(prefs) = context
                    .defaults
                    .environment
                    .provider_model_preferences
                    .as_ref()
                    .and_then(|prefs| prefs.get(&catalog.instance_id))
                {
                    models.sort_by_key(|model| prefs.position(&model.entry.slug));
                }
                models
            })
            .filter(|model| !self.favorites || context.is_favorite(*model))
            .filter(|model| {
                query.is_empty()
                    || model.entry.name.to_lowercase().contains(&query)
                    || model.entry.slug.to_lowercase().contains(&query)
            })
            .collect()
    }
}

fn scroll_to(y: f32) -> Task<Message> {
    operation::scroll_to(LIST, AbsoluteOffset { x: 0.0, y })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{style::Appearance, workbench::interaction_tests::Interface};
    use iced::{Event, Size, mouse};
    use serde_json::json;

    #[tokio::test]
    async fn clicking_fast_then_standard_changes_the_submitted_tier()
    -> Result<(), Box<dyn std::error::Error>> {
        let catalogs: ProviderCatalogs = serde_json::from_value(json!({"codex":{
            "instance_id":"codex","display_name":"Codex","driver":"codex","enabled":true,
            "available":true,"installed":true,"checked_at":"",
            "models":[{"slug":"m","name":"Model","is_default":true,"reasoning_efforts":["high"],"default_reasoning_effort":"high",
                "supports_fast":true,"fast_service_tier":{"id":"priority","is_default":false}}]
        }}))?;
        let workspace = Workspace::default();
        let context =
            Context::available(Some(&catalogs), None, &[], Defaults::new(&workspace, None))
                .ok_or("catalog")?;
        let mut picker = ModelPicker::default();
        let mut selection = Selection::default();
        let _ = picker.update(Message::Toggle, &mut selection, Some(context));
        let size = Size::new(830.0, 600.0);
        let mut ui = Interface::new(size).await?;
        let colors = Appearance::Light.colors();
        for (label, id) in [("Fast", "priority"), ("Standard", "default")] {
            let (labels, _) = ui.prepare(
                picker.view(&selection, Some(context), size, 13.0, Locale::En, colors),
                None,
            );
            let point = labels.at(label).ok_or("missing speed button")?;
            for event in [
                mouse::Event::ButtonPressed(mouse::Button::Left),
                mouse::Event::ButtonReleased(mouse::Button::Left),
            ] {
                let (_, messages) = ui.prepare(
                    picker.view(&selection, Some(context), size, 13.0, Locale::En, colors),
                    Some((Event::Mouse(event), point)),
                );
                for message in messages {
                    let _ = picker.update(message, &mut selection, Some(context));
                }
            }
            let (model, options) = selection.request(context).ok_or("selection")?;
            let config = t3coder_core::provider::catalog_model_config(&catalogs, &model, &options);
            assert_eq!(
                config["options"],
                json!([
                    {"id":"reasoningEffort","value":"high"}, {"id":"serviceTier","value":id}
                ])
            );
            let parsed = serde_json::from_value::<t3coder_core::provider::ModelConfig>(config)?
                .turn_options(options.permissions)?;
            assert_eq!(parsed.reasoning_effort, options.reasoning_effort);
            assert_eq!(parsed.speed, options.speed);
        }
        Ok(())
    }
}
