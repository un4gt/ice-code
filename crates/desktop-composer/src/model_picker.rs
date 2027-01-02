use ice::provider::{ProviderCatalog, ProviderCatalogs, ProviderDriver};
use ice::{
    environment::Preferences,
    orchestration::{
        ModelSelection, ModelSpeed, PermissionMode, Project, ProviderModel, Thread, TurnOptions,
        Workspace,
    },
};
use ice_ui::Element;
use iced::{
    Task,
    widget::{operation, scrollable::AbsoluteOffset},
};

use crate::{i18n, style::Colors};

mod context_meter;
mod permissions;
mod view;

const SEARCH: &str = "model-picker:search";
const LIST: &str = "model-picker:models";
const ROW_HEIGHT: f32 = 34.0;

#[derive(Clone, Debug)]
pub enum Message {
    Toggle,
    ContextOpen(bool),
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
pub struct Defaults<'a> {
    project: Option<&'a Project>,
    environment: &'a Preferences,
}

impl<'a> Defaults<'a> {
    pub fn new(workspace: &'a Workspace, project: Option<&str>) -> Self {
        Self {
            project: project.and_then(|id| workspace.projects.get(id)),
            environment: &workspace.environment_preferences,
        }
    }

    pub fn worktree_by_default(self) -> bool {
        self.project
            .and_then(|project| project.default_thread_env_mode)
            .or(self.environment.default_thread_env_mode)
            == Some(ice::environment::ThreadEnvironmentMode::Worktree)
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

    fn project_id(self) -> Option<&'a str> {
        self.thread
            .map(|thread| thread.project_id.as_str())
            .or(self.defaults.project.map(|project| project.id.as_str()))
    }

    fn is_checking(self, id: &str) -> bool {
        self.catalogs.get(id).is_some_and(|catalog| {
            !catalog.available
                && catalog.error.is_none()
                && catalog.enabled_for(self.project_id())
                && !(catalog.driver == ProviderDriver::Antigravity
                    && catalog.runtime.auth == ice::provider::AuthStatus::Unauthenticated
                    && catalog.instance_settings.as_ref().is_some_and(|settings| {
                        settings.antigravity_auth
                            == ice::provider::instance::AntigravityAuth::GoogleAccount
                    }))
        })
    }

    fn permits(self, catalog: &ProviderCatalog) -> bool {
        catalog.available
            && catalog.enabled_for(self.project_id())
            && catalog
                .models
                .iter()
                .any(|model| self.current_or_visible(catalog, &model.slug))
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

#[derive(Default, Clone)]
pub(super) struct Selection {
    model: Option<ModelSelection>,
    options: TurnOptions,
}

impl Selection {
    pub(super) fn unavailable_provider<'a>(
        &self,
        context: &super::Context<'a>,
    ) -> Option<&'a ProviderCatalog> {
        let catalogs = context.catalog?;
        let selection = self
            .model
            .as_ref()
            .or_else(|| context.thread.map(|thread| &thread.model))
            .or_else(|| context.defaults.models().next());
        if let Some(model) = selection {
            return catalogs.get(&model.instance_id);
        }
        let project_id = context.defaults.project.map(|project| project.id.as_str());
        let mut enabled = catalogs
            .values()
            .filter(|catalog| catalog.enabled_for(project_id));
        let only = enabled.next()?;
        enabled.next().is_none().then_some(only)
    }

    fn model<'a>(&self, context: Context<'a>) -> Option<Model<'a>> {
        let selection = self
            .model
            .as_ref()
            .or_else(|| context.thread.map(|thread| &thread.model));
        if let Some(selection) = selection {
            if let Some(model) = context.find_model(selection) {
                return Some(model);
            }
            if context.is_checking(&selection.instance_id) {
                return None;
            }
        }
        if context.thread.is_none() {
            for default in context.defaults.models() {
                if let Some(model) = context.find_model(default) {
                    return Some(model);
                }
                if context.is_checking(&default.instance_id) {
                    return None;
                }
            }
        }
        let catalog = selection
            .and_then(|selection| context.provider(&selection.instance_id))
            .or_else(|| context.provider("codex"));
        if catalog.is_none() && context.is_checking("codex") {
            return None;
        }
        let catalog = catalog.or_else(|| context.providers().next())?;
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

    pub(super) fn permission_error(&self, context: Context<'_>) -> Option<&'static str> {
        let model = self.model(context)?;
        let driver = model.catalog.driver;
        (!driver
            .permissions()
            .contains(&self.permission_mode(model, context)))
        .then_some(i18n::composer().choose_supported_permission)
    }

    fn options_for(&self, model: Model<'_>, context: Context<'_>) -> TurnOptions {
        let defaults = context
            .thread
            .is_none()
            .then(|| context.defaults.options(model))
            .flatten();
        let saved = context
            .thread
            .filter(|thread| model.matches(&thread.model))
            .and_then(|thread| thread.metadata.model_options.as_ref());
        let last_model = context
            .thread
            .and_then(|thread| thread.runs.last())
            .filter(|run| model.matches(&run.model));
        let reasoning_effort = [
            self.options.reasoning_effort.as_ref(),
            saved.and_then(|options| options.reasoning_effort.as_ref()),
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
                .or_else(|| saved.and_then(|options| options.speed))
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
        let supported = model.catalog.driver.permissions();
        self.options
            .permissions
            .or_else(|| {
                let saved = match context.thread {
                    Some(thread) => &thread.runs.last()?.options,
                    None => context.defaults.options(model)?,
                };
                saved.permissions.filter(|mode| supported.contains(mode))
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
    context_open: bool,
    id_prefix: Option<String>,
    favorites: bool,
    provider: Option<String>,
    query: String,
    keyboard_row: Option<usize>,
    permissions: permissions::Permissions,
}

impl ModelPicker {
    pub(super) fn with_id_prefix(prefix: impl Into<String>) -> Self {
        Self {
            id_prefix: Some(prefix.into()),
            ..Self::default()
        }
    }

    pub(super) fn search_id(&self) -> iced::widget::Id {
        match &self.id_prefix {
            Some(prefix) => iced::widget::Id::from(format!("{prefix}-{SEARCH}")),
            None => iced::widget::Id::from(SEARCH),
        }
    }

    pub(super) fn list_id(&self) -> iced::widget::Id {
        match &self.id_prefix {
            Some(prefix) => iced::widget::Id::from(format!("{prefix}-{LIST}")),
            None => iced::widget::Id::from(LIST),
        }
    }

    fn scroll_to(&self, y: f32) -> Task<Message> {
        operation::scroll_to(self.list_id(), AbsoluteOffset { x: 0.0, y })
    }
    pub(super) fn workspace_access(
        &self,
        selection: &Selection,
        context: Option<Context<'_>>,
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
                cs,
            )
            .map(Message::Permissions)
    }

    pub(super) fn close(&mut self) {
        self.open = false;
        self.context_open = false;
        self.permissions.close();
    }

    pub(super) fn update(
        &mut self,
        message: Message,
        selection: &mut Selection,
        context: Option<Context<'_>>,
    ) -> Action {
        if let Message::ContextOpen(open) = message {
            self.context_open = open;
            return Action::None;
        }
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
                self.context_open = false;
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
                return Action::Task(Task::batch([
                    operation::focus(self.search_id()),
                    self.scroll_to(0.0),
                ]));
            }
            Message::Close => self.close(),
            _ if !self.open => {}
            Message::Favorites(favorites) => {
                self.favorites = favorites;
                self.keyboard_row = None;
                return Action::Task(Task::batch([
                    operation::focus(self.search_id()),
                    self.scroll_to(0.0),
                ]));
            }
            Message::Provider(id) => {
                if context.provider(&id).is_some() {
                    self.provider = Some(id);
                    self.favorites = false;
                    self.keyboard_row = None;
                    return Action::Task(Task::batch([
                        operation::focus(self.search_id()),
                        self.scroll_to(0.0),
                    ]));
                }
            }
            Message::Search(query) => {
                self.query = query;
                self.keyboard_row = None;
                return Action::Task(self.scroll_to(0.0));
            }
            Message::Select(choice) => {
                if let Some(model) = context.find_model(&choice) {
                    selection.choose(context, model);
                    self.provider = Some(model.catalog.instance_id.clone());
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
                    return Action::Task(
                        self.scroll_to((index as f32 * ROW_HEIGHT - 130.0).max(0.0)),
                    );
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
            Message::Permissions(_) | Message::ContextOpen(_) => {}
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
        let searching = !query.is_empty();
        let active = self.active_provider(context, selection);
        context
            .providers()
            .filter(|catalog| {
                searching
                    || self.favorites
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
            .filter(|model| searching || !self.favorites || context.is_favorite(*model))
            .filter(|model| {
                !searching
                    || model.entry.name.to_lowercase().contains(&query)
                    || model.entry.slug.to_lowercase().contains(&query)
                    || model.catalog.display_name.to_lowercase().contains(&query)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ice_ui::{style::Appearance, test_interface::Interface};
    use iced::{Event, Size, mouse};
    use serde_json::json;

    #[test]
    fn selected_effort_precedes_saved_thread_effort_and_previous_run()
    -> Result<(), Box<dyn std::error::Error>> {
        let catalogs: ProviderCatalogs = serde_json::from_value(json!({"pi": {
            "instance_id": "pi", "display_name": "Pi", "driver": "pi",
            "enabled": true, "available": true, "installed": true, "checked_at": "",
            "models": [
                {"slug": "first", "name": "First", "is_default": true, "supports_fast": false,
                 "reasoning_efforts": ["low", "medium", "high"], "default_reasoning_effort": "medium"},
                {"slug": "other", "name": "Other", "is_default": false, "supports_fast": false,
                 "reasoning_efforts": ["low", "medium", "high"], "default_reasoning_effort": "medium"}
            ]
        }}))?;
        let mut workspace = Workspace::default();
        workspace.add_project("p".into(), Default::default(), "Project".into(), None)?;
        let model = |slug: &str| ModelSelection {
            instance_id: "pi".into(),
            model: slug.into(),
        };
        workspace.open_thread("t".into(), "p".into(), "Test".into(), model("first"))?;
        let thread = workspace.thread_mut("t")?;
        let options = |effort: &str| TurnOptions {
            reasoning_effort: Some(effort.into()),
            ..Default::default()
        };
        thread.begin_with_options("m1".into(), "Hello".into(), None, options("low"))?;
        thread
            .runs
            .last_mut()
            .ok_or("run")?
            .finish(ice::orchestration::RunStatus::Completed, None);
        thread.metadata.model_options = Some(options("high"));

        let thread = workspace.threads.get("t").ok_or("missing thread")?;
        let context = Context::available(
            Some(&catalogs),
            Some(thread),
            &[],
            Defaults::new(&workspace, Some("p")),
        )
        .ok_or("context")?;
        let mut selection = Selection::default();
        let effort = |selection: &Selection| selection.request(context)?.1.reasoning_effort;
        assert_eq!(effort(&selection).as_deref(), Some("high"));
        let mut picker = ModelPicker::default();
        let _ = picker.update(Message::Toggle, &mut selection, Some(context));
        let _ = picker.update(
            Message::Reasoning("low".into()),
            &mut selection,
            Some(context),
        );
        assert_eq!(effort(&selection).as_deref(), Some("low"));
        let _ = picker.update(
            Message::Select(model("other")),
            &mut selection,
            Some(context),
        );
        assert_eq!(effort(&selection).as_deref(), Some("medium"));
        Ok(())
    }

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
                picker.view(
                    &selection,
                    Some(context),
                    size,
                    13.0,
                    iced::widget::Id::from("composer-model"),
                    colors,
                ),
                None,
            );
            let point = labels.at(label).ok_or("missing speed button")?;
            for event in [
                mouse::Event::ButtonPressed(mouse::Button::Left),
                mouse::Event::ButtonReleased(mouse::Button::Left),
            ] {
                let (_, messages) = ui.prepare(
                    picker.view(
                        &selection,
                        Some(context),
                        size,
                        13.0,
                        iced::widget::Id::from("composer-model"),
                        colors,
                    ),
                    Some((Event::Mouse(event), point)),
                );
                for message in messages {
                    let _ = picker.update(message, &mut selection, Some(context));
                }
            }
            let (model, options) = selection.request(context).ok_or("selection")?;
            let config = ice::provider::catalog_model_config(&catalogs, &model, &options);
            assert_eq!(
                config["options"],
                json!([
                    {"id":"reasoningEffort","value":"high"}, {"id":"serviceTier","value":id}
                ])
            );
            let parsed = serde_json::from_value::<ice::provider::ModelConfig>(config)?
                .turn_options(options.permissions)?;
            assert_eq!(parsed.reasoning_effort, options.reasoning_effort);
            assert_eq!(parsed.speed, options.speed);
        }
        Ok(())
    }

    #[tokio::test]
    async fn started_thread_allows_cross_provider_pick_search_and_permission_fallback()
    -> Result<(), Box<dyn std::error::Error>> {
        let catalogs: ProviderCatalogs = serde_json::from_value(json!({
            "codex": {
                "instance_id": "codex", "display_name": "Codex", "driver": "codex",
                "enabled": true, "available": true, "installed": true, "checked_at": "",
                "models": [{"slug": "gpt-5.4", "name": "GPT-5.4", "is_default": true, "reasoning_efforts": [], "supports_fast": false}]
            },
            "claude": {
                "instance_id": "claude", "display_name": "Claude", "driver": "claude",
                "enabled": true, "available": true, "installed": true, "checked_at": "",
                "models": [{"slug": "claude-sonnet-4-6", "name": "Claude Sonnet 4.6", "is_default": true, "reasoning_efforts": [], "supports_fast": false}]
            },
            "acp": {
                "instance_id": "acp", "display_name": "Custom ACP", "driver": "acp",
                "enabled": true, "available": true, "installed": true, "checked_at": "",
                "models": [{"slug": "acp-default", "name": "ACP Agent", "is_default": true, "reasoning_efforts": [], "supports_fast": false}]
            },
            "pi": {
                "instance_id": "pi", "display_name": "Pi", "driver": "pi",
                "enabled": true, "available": true, "installed": true, "checked_at": "",
                "models": [{"slug": "pi-model", "name": "Pi Model", "is_default": true, "reasoning_efforts": [], "supports_fast": false}]
            }
        }))?;
        let mut workspace = Workspace::default();
        workspace.add_project(
            "p".into(),
            std::path::PathBuf::new(),
            "Project".into(),
            None,
        )?;
        workspace.open_thread(
            "t".into(),
            "p".into(),
            "Started thread".into(),
            ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-5.4".into(),
            },
        )?;
        let thread = workspace.thread_mut("t")?;
        thread.native_id = Some("codex-native".into());
        thread.begin_with_options(
            "m1".into(),
            "Hello".into(),
            None,
            TurnOptions {
                permissions: Some(PermissionMode::AutoAcceptEdits),
                ..Default::default()
            },
        )?;
        if let Some(run) = thread.runs.last_mut() {
            run.finish(ice::orchestration::RunStatus::Completed, None);
        }
        let thread = workspace.threads.get("t").ok_or("missing thread")?;
        let context = Context::available(
            Some(&catalogs),
            Some(thread),
            &[],
            Defaults::new(&workspace, Some("p")),
        )
        .ok_or("context")?;

        // All four providers must be offered on a started thread.
        let ids: Vec<_> = context
            .providers()
            .map(|catalog| catalog.instance_id.as_str())
            .collect();
        assert_eq!(ids.len(), 4);
        assert!(ids.contains(&"claude"));
        assert!(ids.contains(&"acp"));
        assert!(ids.contains(&"pi"));

        // Searching from Codex finds Claude models across providers.
        let mut picker = ModelPicker::default();
        let mut selection = Selection::default();
        let _ = picker.update(Message::Toggle, &mut selection, Some(context));
        let _ = picker.update(
            Message::Search("sonnet".into()),
            &mut selection,
            Some(context),
        );
        let found = picker.visible_models(context, &selection);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].catalog.instance_id, "claude");

        // Switching to Claude inherits supported AutoAcceptEdits with no permission error.
        let _ = picker.update(
            Message::Select(ModelSelection {
                instance_id: "claude".into(),
                model: "claude-sonnet-4-6".into(),
            }),
            &mut selection,
            Some(context),
        );
        assert!(selection.permission_error(context).is_none());
        let (model, options) = selection.request(context).ok_or("claude request")?;
        assert_eq!(model.instance_id, "claude");
        assert_eq!(options.permissions, Some(PermissionMode::AutoAcceptEdits));

        // Switching to ACP falls back to Supervised (unsupported AutoAcceptEdits does not block).
        let _ = picker.update(
            Message::Select(ModelSelection {
                instance_id: "acp".into(),
                model: "acp-default".into(),
            }),
            &mut selection,
            Some(context),
        );
        assert!(selection.permission_error(context).is_none());
        let (_, options) = selection.request(context).ok_or("acp request")?;
        assert_eq!(options.permissions, Some(PermissionMode::Supervised));

        // Pi inherits supported modes, and a fresh conversation defaults to supervision.
        let _ = picker.update(
            Message::Select(ModelSelection {
                instance_id: "pi".into(),
                model: "pi-model".into(),
            }),
            &mut selection,
            Some(context),
        );
        let ct = i18n::composer();
        assert!(selection.permission_error(context).is_none());
        let (_, options) = selection.request(context).ok_or("pi request")?;
        assert_eq!(options.permissions, Some(PermissionMode::AutoAcceptEdits));
        let context = Context {
            thread: None,
            ..context
        };
        let (_, options) = selection.request(context).ok_or("new pi request")?;
        assert_eq!(options.permissions, Some(PermissionMode::Supervised));
        let size = Size::new(830.0, 600.0);
        let colors = Appearance::Light.colors();
        let mut ui = Interface::new(size).await?;
        for placement in [
            permissions::Placement::ModelPicker,
            permissions::Placement::Composer,
        ] {
            selection.options.permissions = None;
            picker.permissions.close();
            let mut render = |picker: &ModelPicker, selection: &Selection, input| {
                let control = match placement {
                    permissions::Placement::Composer => {
                        picker.workspace_access(selection, Some(context), colors)
                    }
                    permissions::Placement::ModelPicker => picker.view(
                        selection,
                        Some(context),
                        size,
                        13.0,
                        iced::widget::Id::from("composer-model"),
                        colors,
                    ),
                };
                ui.prepare(control, input)
            };
            let (labels, _) = render(&picker, &selection, None);
            assert!(labels.at(ct.choose_permissions).is_none());
            let point = labels
                .at(ct.perm_supervised)
                .ok_or("missing Pi permission control")?;
            for event in [
                mouse::Event::ButtonPressed(mouse::Button::Left),
                mouse::Event::ButtonReleased(mouse::Button::Left),
            ] {
                let (_, messages) = render(&picker, &selection, Some((Event::Mouse(event), point)));
                for message in messages {
                    let _ = picker.update(message, &mut selection, Some(context));
                }
            }
            let (labels, _) = render(&picker, &selection, None);
            assert!(labels.at(ct.perm_supervised_desc).is_some());
            for &mode in ProviderDriver::Pi.permissions() {
                let _ = picker.update(
                    Message::Permissions(permissions::Message::Select(mode)),
                    &mut selection,
                    Some(context),
                );
                assert!(selection.permission_error(context).is_none());
                let (_, options) = selection.request(context).ok_or("pi request")?;
                assert_eq!(options.permissions, Some(mode));
            }
        }
        Ok(())
    }

    #[test]
    fn startup_probe_waits_for_checking_provider_instead_of_falling_back_to_pi()
    -> Result<(), Box<dyn std::error::Error>> {
        let catalogs: ProviderCatalogs = serde_json::from_value(json!({
            "codex": {
                "instance_id": "codex", "display_name": "Codex", "driver": "codex",
                "enabled": true, "available": false, "installed": false, "checked_at": "",
                "models": []
            },
            "pi": {
                "instance_id": "pi", "display_name": "Pi", "driver": "pi",
                "enabled": true, "available": true, "installed": true, "checked_at": "",
                "models": [{"slug": "pi-default", "name": "Pi default", "is_default": true, "reasoning_efforts": [], "supports_fast": false}]
            }
        }))?;
        let mut workspace = Workspace::default();
        workspace.add_project(
            "p".into(),
            std::path::PathBuf::new(),
            "Project".into(),
            None,
        )?;
        workspace.open_thread(
            "t".into(),
            "p".into(),
            "Codex thread".into(),
            ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.3-astra".into(),
            },
        )?;
        let thread = workspace.threads.get("t").ok_or("missing thread")?;
        let selection = Selection::default();

        // Wait for Codex to finish probing before choosing another provider.
        let thread_ctx = Context::available(
            Some(&catalogs),
            Some(thread),
            &[],
            Defaults::new(&workspace, Some("p")),
        )
        .ok_or("thread context")?;
        assert!(selection.request(thread_ctx).is_none());
        assert!(selection.permission_error(thread_ctx).is_none());

        // Same for a new draft waiting on default Codex probe.
        let draft_ctx = Context::available(
            Some(&catalogs),
            None,
            &[],
            Defaults::new(&workspace, Some("p")),
        )
        .ok_or("draft context")?;
        assert!(selection.request(draft_ctx).is_none());
        assert!(selection.permission_error(draft_ctx).is_none());

        // Once Codex probe finishes with an error and Claude is available, prefer Claude over Pi.
        let failed_codex: ProviderCatalogs = serde_json::from_value(json!({
            "codex": {
                "instance_id": "codex", "display_name": "Codex", "driver": "codex",
                "enabled": true, "available": false, "installed": false, "checked_at": "",
                "error": "Codex not found",
                "models": []
            },
            "claude": {
                "instance_id": "claude", "display_name": "Claude", "driver": "claude",
                "enabled": true, "available": true, "installed": true, "checked_at": "",
                "models": [{"slug": "claude-sonnet-4-6", "name": "Claude Sonnet 4.6", "is_default": true, "reasoning_efforts": [], "supports_fast": false}]
            },
            "pi": {
                "instance_id": "pi", "display_name": "Pi", "driver": "pi",
                "enabled": true, "available": true, "installed": true, "checked_at": "",
                "models": [{"slug": "pi-default", "name": "Pi default", "is_default": true, "reasoning_efforts": [], "supports_fast": false}]
            }
        }))?;
        let fallback_ctx = Context::available(
            Some(&failed_codex),
            Some(thread),
            &[],
            Defaults::new(&workspace, Some("p")),
        )
        .ok_or("fallback context")?;
        let (model, _) = selection.request(fallback_ctx).ok_or("fallback model")?;
        assert_eq!(model.instance_id, "claude");
        assert!(selection.permission_error(fallback_ctx).is_none());
        Ok(())
    }
}
