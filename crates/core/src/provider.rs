pub mod antigravity;
pub mod claude;
pub mod failure;
pub mod instance;
pub mod inventory;
pub mod mcp_environment;

use std::{collections::BTreeMap, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::orchestration::{
    ModelSelection, ModelSpeed, PermissionMode, ProviderModel, TurnOptions,
};
use serde_json::{Value, json};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelConfig {
    #[serde(flatten)]
    pub selection: ModelSelection,
    #[serde(default, deserialize_with = "model_options")]
    options: Vec<ModelOption>,
}

#[derive(Deserialize)]
struct ModelOption {
    id: String,
    value: Value,
}

fn model_options<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<ModelOption>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Options {
        List(Vec<ModelOption>),
        Map(BTreeMap<String, Value>),
    }
    Ok(match Option::<Options>::deserialize(deserializer)? {
        Some(Options::List(list)) => list,
        Some(Options::Map(map)) => map
            .into_iter()
            .map(|(id, value)| ModelOption { id, value })
            .collect(),
        None => Vec::new(),
    })
}

impl ModelConfig {
    pub fn turn_options(
        &self,
        permissions: Option<PermissionMode>,
    ) -> std::io::Result<TurnOptions> {
        self.decode_options(permissions, true)
    }

    /// A remote provider may report additional traits that this client cannot edit.
    pub fn reported_options(
        &self,
        permissions: Option<PermissionMode>,
    ) -> std::io::Result<TurnOptions> {
        self.decode_options(permissions, false)
    }

    fn decode_options(
        &self,
        permissions: Option<PermissionMode>,
        strict: bool,
    ) -> std::io::Result<TurnOptions> {
        let mut result = TurnOptions {
            permissions,
            ..Default::default()
        };
        for option in &self.options {
            match (option.id.as_str(), &option.value) {
                (id, Value::String(effort)) if is_reasoning_option(id) => {
                    result.reasoning_effort = Some(effort.clone());
                }
                ("serviceTier", Value::String(tier))
                    if matches!(tier.as_str(), "fast" | "priority" | "default") =>
                {
                    result.speed = Some(if tier == "default" {
                        ModelSpeed::Standard
                    } else {
                        ModelSpeed::Fast
                    });
                }
                ("fastMode", Value::Bool(fast)) => {
                    result.speed = Some(if *fast {
                        ModelSpeed::Fast
                    } else {
                        ModelSpeed::Standard
                    })
                }
                _ if !strict => continue,
                _ => {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!("Unsupported model option: {}", option.id),
                    ));
                }
            }
        }
        Ok(result)
    }
}

pub fn model_config(selection: &ModelSelection, options: &TurnOptions) -> Value {
    config_with_tier(selection, options, None)
}

pub fn catalog_model_config(
    catalogs: &ProviderCatalogs,
    selection: &ModelSelection,
    options: &TurnOptions,
) -> Value {
    let model = catalogs.get(&selection.instance_id).and_then(|catalog| {
        catalog
            .models
            .iter()
            .find(|m| m.matches_slug(&selection.model))
    });
    let tier = model.and_then(|m| m.fast_service_tier.as_ref());
    if let Some(model) = model
        && model.slug != selection.model
    {
        let base = ModelSelection {
            model: model.slug.clone(),
            ..selection.clone()
        };
        let mut options = options.clone();
        options.speed.get_or_insert(ModelSpeed::Fast);
        return config_with_tier(&base, &options, tier);
    }
    config_with_tier(selection, options, tier)
}

fn config_with_tier(
    selection: &ModelSelection,
    options: &TurnOptions,
    tier: Option<&crate::orchestration::FastServiceTier>,
) -> Value {
    let mut values = Vec::new();
    if let Some(effort) = &options.reasoning_effort {
        values.push(json!({"id":"reasoningEffort","value":effort}));
    }
    if let Some(speed) = options.speed {
        values.push(match tier {
            Some(tier) => json!({"id":"serviceTier","value":tier.id_for(speed)}),
            None => json!({"id":"fastMode","value":speed == ModelSpeed::Fast}),
        });
    }
    json!({"instanceId": selection.instance_id, "model": selection.model, "options": values})
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ProviderDriver {
    Codex,
    #[serde(alias = "claudeAgent")]
    Claude,
    OpenCode,
    Antigravity,
    Pi,
    #[serde(alias = "acpRegistry")]
    Acp,
}

/// Reading saved Ice messages and writing a provider-native copy are separate capabilities.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionExports {
    pub markdown: bool,
    pub codex_copy: bool,
}

/// Request types the adapter can surface and answer during a live turn.
/// The selected permission mode still decides which tools require approval.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InteractionCapabilities {
    pub command_approval: bool,
    pub file_change_approval: bool,
    pub apply_patch_approval: bool,
    pub structured_questions: bool,
}

pub struct InstanceEdit {
    pub driver: ProviderDriver,
    pub display_name: String,
    pub command: String,
    pub enabled: bool,
    pub create: bool,
    pub custom_models: Option<Vec<CustomModel>>,
    pub instance_settings: Option<instance::Settings>,
}

impl ProviderDriver {
    pub fn supports_native_handoff(self) -> bool {
        matches!(self, Self::Codex)
    }

    pub fn supports_session_migration(self) -> bool {
        matches!(
            self,
            Self::Codex | Self::Claude | Self::Pi | Self::OpenCode | Self::Antigravity
        )
    }

    pub fn session_exports(self) -> SessionExports {
        match self {
            Self::Codex => SessionExports {
                markdown: true,
                codex_copy: true,
            },
            Self::Claude | Self::Pi | Self::OpenCode | Self::Antigravity => SessionExports {
                markdown: true,
                codex_copy: false,
            },
            Self::Acp => SessionExports::default(),
        }
    }

    pub fn has_launch_settings(self) -> bool {
        matches!(self, Self::Claude | Self::Pi | Self::Antigravity)
    }

    pub fn interaction_capabilities(self) -> InteractionCapabilities {
        let approvals = InteractionCapabilities {
            command_approval: true,
            file_change_approval: true,
            apply_patch_approval: false,
            structured_questions: false,
        };
        match self {
            Self::Codex => InteractionCapabilities {
                apply_patch_approval: true,
                structured_questions: true,
                ..approvals
            },
            Self::Claude | Self::OpenCode | Self::Pi | Self::Antigravity => {
                InteractionCapabilities {
                    structured_questions: true,
                    ..approvals
                }
            }
            // Generic ACP handles permission requests but does not negotiate elicitation.
            Self::Acp => approvals,
        }
    }

    pub fn supports_steer(self) -> bool {
        matches!(
            self,
            Self::Codex | Self::Claude | Self::OpenCode | Self::Pi | Self::Antigravity
        )
    }

    pub fn permission_change_requires_new_turn(
        self,
        active: &TurnOptions,
        next: &TurnOptions,
    ) -> bool {
        // Claude and Pi cannot change tool policy through a steer. Both run
        // supervised when the native turn request omits its permission mode.
        let changed = active.permissions.unwrap_or(PermissionMode::Supervised)
            != next.permissions.unwrap_or(PermissionMode::Supervised);
        match self {
            Self::Claude => changed || active.interaction_mode != next.interaction_mode,
            Self::Pi => changed,
            _ => false,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude",
            Self::OpenCode => "OpenCode",
            Self::Pi => "Pi",
            Self::Acp => "ACP",
            Self::Antigravity => "Antigravity",
        }
    }

    pub fn default_enabled(self) -> bool {
        !matches!(self, Self::Pi | Self::OpenCode | Self::Antigravity)
    }

    pub fn driver_kind(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claudeAgent",
            Self::OpenCode => "opencode",
            Self::Pi => "pi",
            Self::Acp => "acpRegistry",
            Self::Antigravity => "antigravity",
        }
    }

    pub fn permissions(self) -> &'static [PermissionMode] {
        use PermissionMode::*;
        match self {
            Self::Codex | Self::Claude | Self::Antigravity => {
                &[Supervised, AutoAcceptEdits, Auto, FullAccess]
            }
            Self::OpenCode | Self::Pi => &[Supervised, AutoAcceptEdits, FullAccess],
            Self::Acp => &[Supervised],
        }
    }

    pub fn default_permission(self) -> PermissionMode {
        match self {
            Self::Pi | Self::Acp | Self::Antigravity => PermissionMode::Supervised,
            _ => PermissionMode::AutoAcceptEdits,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageLimits {
    pub checked_at: String,
    pub windows: Vec<UsageWindow>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageWindow {
    pub id: String,
    pub kind: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub used_percent: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_duration_mins: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProviderRuntime {
    #[serde(default)]
    pub inventory: inventory::Inventory,
    #[serde(default)]
    pub usage_limits: Option<UsageLimits>,
    #[serde(default)]
    pub usage_status: Option<String>,
    #[serde(default)]
    pub runtime_missing: bool,
    #[serde(default)]
    pub managed_runtime: bool,
    #[serde(default)]
    pub install_bytes: Option<u64>,
    pub resolved_path: Option<PathBuf>,
    pub version: Option<String>,
    pub discovery_source: Option<String>,
    #[serde(default)]
    pub auth: AuthStatus,
    #[serde(default)]
    pub auth_label: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub environment_auth: bool,
    #[serde(skip)]
    pub claude_model_routes: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProviderCatalog {
    pub instance_id: String,
    pub display_name: String,
    pub driver: ProviderDriver,
    pub enabled: bool,
    #[serde(default)]
    pub project_enabled: BTreeMap<String, bool>,
    #[serde(default)]
    pub custom_models: Vec<CustomModel>,
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_settings: Option<instance::Settings>,
    #[serde(flatten)]
    pub runtime: ProviderRuntime,
    pub models: Vec<ProviderModel>,
    pub installed: bool,
    pub available: bool,
    pub checked_at: String,
    pub error: Option<String>,
}

pub type ProviderCatalogs = BTreeMap<String, ProviderCatalog>;

impl ProviderCatalog {
    pub fn enabled_in_any_project(&self) -> bool {
        self.enabled || self.project_enabled.values().any(|enabled| *enabled)
    }

    pub fn enabled_for(&self, project: Option<&str>) -> bool {
        project
            .and_then(|id| self.project_enabled.get(id))
            .copied()
            .unwrap_or(self.enabled)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ProjectProviderSettings {
    pub provider_instances: BTreeMap<String, ProviderOverride>,
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

impl ProjectProviderSettings {
    pub fn set_enabled(&mut self, id: &str, enabled: Option<bool>) {
        let provider = self.provider_instances.entry(id.to_owned()).or_default();
        provider.enabled = enabled;
        if enabled.is_none() && provider.other.is_empty() {
            self.provider_instances.remove(id);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.provider_instances.is_empty() && self.other.is_empty()
    }
}

/// A missing providerInstances field keeps overrides written by a newer client.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectProviderPatch {
    pub provider_instances: Option<BTreeMap<String, ProviderOverride>>,
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

impl ProjectProviderPatch {
    pub fn apply(self, record: &mut ProjectProviderSettings) {
        if let Some(instances) = self.provider_instances {
            record.provider_instances = instances;
        }
        record.other.extend(self.other);
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderOverride {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(flatten)]
    pub other: BTreeMap<String, serde_json::Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct ModelPreferences {
    pub follow_up: FollowUp,
    pub hidden_models: Vec<String>,
    pub model_order: Vec<String>,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FollowUp {
    #[default]
    Steer,
    Restart,
    Queue,
}

impl FollowUp {
    pub fn available(driver: ProviderDriver) -> &'static [Self] {
        if driver.supports_steer() {
            &[Self::Steer, Self::Queue, Self::Restart]
        } else {
            &[Self::Queue, Self::Restart]
        }
    }

    pub fn effective(self, driver: ProviderDriver) -> Self {
        if self == Self::Steer && !driver.supports_steer() {
            Self::Queue
        } else {
            self
        }
    }
}

impl std::fmt::Display for FollowUp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Steer => "Steer",
            Self::Queue => "Queue",
            Self::Restart => "Interrupt & send",
        })
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum DispatchMode {
    StartImmediately,
    SteerActive { target_run_id: uuid::Uuid },
    RestartActive { target_run_id: uuid::Uuid },
    QueueAfterActive,
}

impl ModelPreferences {
    pub fn visible(&self, catalog: &ProviderCatalog, slug: &str) -> bool {
        catalog
            .custom_models
            .iter()
            .any(|custom| custom.slug() == slug)
            || !self.hidden_models.iter().any(|hidden| hidden == slug)
    }

    pub fn position(&self, slug: &str) -> usize {
        self.model_order
            .iter()
            .position(|entry| entry == slug)
            .unwrap_or(usize::MAX)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct ModelPreferencesPatch {
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub set_provider_follow_up: BTreeMap<String, FollowUp>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub set_model_favorites: Vec<FavoriteChange>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub set_models_hidden: Vec<VisibilityChange>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set_provider_model_order: Option<ModelOrder>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub favorites: Option<Vec<ModelFavorite>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_model_preferences: Option<BTreeMap<String, ModelPreferences>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub migrate_model_preferences: Option<LegacyModelPreferences>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LegacyModelPreferences {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub favorites: Option<Vec<ModelFavorite>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_model_preferences: Option<BTreeMap<String, ModelPreferences>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelFavorite {
    pub provider: String,
    pub model: String,
}

impl From<ModelFavorite> for crate::orchestration::ModelSelection {
    fn from(value: ModelFavorite) -> Self {
        Self {
            instance_id: value.provider,
            model: value.model,
        }
    }
}

impl From<&crate::orchestration::ModelSelection> for ModelFavorite {
    fn from(value: &crate::orchestration::ModelSelection) -> Self {
        Self {
            provider: value.instance_id.clone(),
            model: value.model.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FavoriteChange {
    #[serde(flatten)]
    pub model: ModelFavorite,
    pub favorite: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VisibilityChange {
    pub provider: String,
    pub model: String,
    pub hidden: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelOrder {
    pub provider: String,
    pub model_order: Vec<String>,
}

impl ModelPreferencesPatch {
    pub fn apply(self, settings: &mut crate::environment::Preferences) {
        let legacy = self.migrate_model_preferences.unwrap_or_default();
        if let Some(models) = self
            .favorites
            .or_else(|| legacy.favorites.filter(|_| settings.favorites.is_none()))
        {
            settings.favorites = Some(models.into_iter().map(Into::into).collect());
        }
        if let Some(preferences) = self.provider_model_preferences.or_else(|| {
            legacy
                .provider_model_preferences
                .filter(|_| settings.provider_model_preferences.is_none())
        }) {
            settings.provider_model_preferences = Some(preferences);
        }
        for change in self.set_model_favorites {
            let selection = change.model.into();
            set_member(
                settings.favorites.get_or_insert_with(Vec::new),
                selection,
                change.favorite,
            );
        }
        for (id, mode) in self.set_provider_follow_up {
            settings
                .provider_model_preferences
                .get_or_insert_with(BTreeMap::new)
                .entry(id)
                .or_default()
                .follow_up = mode;
        }
        for change in self.set_models_hidden {
            let prefs = settings
                .provider_model_preferences
                .get_or_insert_with(BTreeMap::new)
                .entry(change.provider)
                .or_default();
            set_member(&mut prefs.hidden_models, change.model, change.hidden);
        }
        if let Some(order) = self.set_provider_model_order {
            settings
                .provider_model_preferences
                .get_or_insert_with(BTreeMap::new)
                .entry(order.provider)
                .or_default()
                .model_order = order.model_order;
        }
    }
}

fn set_member<T: PartialEq>(items: &mut Vec<T>, value: T, present: bool) {
    if present {
        if !items.contains(&value) {
            items.push(value);
        }
    } else {
        items.retain(|item| item != &value);
    }
}

pub fn is_builtin_instance_id(id: &str) -> bool {
    matches!(id, "codex" | "claude" | "opencode" | "pi" | "antigravity")
}

fn is_reasoning_option(id: &str) -> bool {
    matches!(
        id,
        "reasoningEffort" | "effort" | "thinking" | "variant" | "reasoning"
    )
}

pub fn is_reasoning_descriptor(item: &Value) -> bool {
    item["type"] == "select" && item["id"].as_str().is_some_and(is_reasoning_option)
}

pub fn apply_option_descriptors(capabilities: &Value, model: &mut ProviderModel) {
    let Some(descriptors) = capabilities
        .get("optionDescriptors")
        .and_then(Value::as_array)
    else {
        return;
    };
    let effort = descriptors
        .iter()
        .find(|item| is_reasoning_descriptor(item));
    if let Some(effort) = effort {
        let choices = effort["options"].as_array();
        model.reasoning_efforts = choices
            .into_iter()
            .flatten()
            .filter_map(|option| option["id"].as_str().map(str::to_owned))
            .collect();
        model.default_reasoning_effort = effort["currentValue"]
            .as_str()
            .or_else(|| choices?.iter().find(|option| option["isDefault"] == true)?["id"].as_str())
            .map(str::to_owned);
    }
    let tier = descriptors
        .iter()
        .find(|item| item["id"] == "serviceTier" && item["type"] == "select");
    let fast_service_tier = tier.and_then(|tier| {
        let choices = tier["options"].as_array()?;
        let default = tier["currentValue"]
            .as_str()
            .or_else(|| choices.iter().find(|choice| choice["isDefault"] == true)?["id"].as_str());
        crate::orchestration::FastServiceTier::from_catalog(
            choices.iter().filter_map(|choice| choice["id"].as_str()),
            default,
        )
    });
    let has_fast_mode = descriptors
        .iter()
        .any(|item| item["id"] == "fastMode" && item["type"] == "boolean");
    // A reasoning-only override must not discard a discovered service tier.
    if tier.is_some() || has_fast_mode {
        model.supports_fast = fast_service_tier.is_some() || has_fast_mode;
        model.fast_service_tier = fast_service_tier;
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum CustomModel {
    Slug(String),
    Named {
        slug: String,
        name: Option<String>,
        capabilities: Option<serde_json::Value>,
    },
}

impl CustomModel {
    pub fn set_display_name(&mut self, name: &str) {
        let capabilities = self.capabilities().cloned();
        self.update(name, capabilities);
    }

    pub fn update(&mut self, name: &str, capabilities: Option<serde_json::Value>) {
        let name = (!name.trim().is_empty()).then(|| name.trim().to_owned());
        let slug = self.slug().to_owned();
        if name.is_none() && capabilities.is_none() {
            *self = Self::Slug(slug);
        } else {
            *self = Self::Named {
                slug,
                name,
                capabilities,
            };
        }
    }

    pub fn slug(&self) -> &str {
        match self {
            Self::Slug(slug) | Self::Named { slug, .. } => slug,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Named {
                name: Some(name), ..
            } => name,
            _ => self.slug(),
        }
    }

    pub fn capabilities(&self) -> Option<&serde_json::Value> {
        match self {
            Self::Named { capabilities, .. } => capabilities.as_ref(),
            Self::Slug(_) => None,
        }
    }

    pub fn to_provider_model(&self) -> ProviderModel {
        let mut model = ProviderModel {
            slug: self.slug().to_owned(),
            name: self.name().to_owned(),
            is_default: false,
            reasoning_efforts: Vec::new(),
            default_reasoning_effort: None,
            supports_fast: false,
            fast_service_tier: None,
        };
        if let Some(capabilities) = self.capabilities() {
            apply_option_descriptors(capabilities, &mut model);
        }
        model
    }
}

impl ModelPreferencesPatch {
    pub fn favorite(
        model: &crate::orchestration::ModelSelection,
        favorite: bool,
        device: &[crate::orchestration::ModelSelection],
    ) -> Self {
        Self {
            set_model_favorites: vec![FavoriteChange {
                model: model.into(),
                favorite,
            }],
            migrate_model_preferences: Some(LegacyModelPreferences {
                favorites: Some(device.iter().map(Into::into).collect()),
                ..Default::default()
            }),
            ..Default::default()
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuthStatus {
    #[default]
    Unknown,
    Authenticated,
    Unauthenticated,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_queued_steer_requires_the_same_live_query_policy() {
        use crate::orchestration::{InteractionMode, QueuedRun, Run, RunStatus};
        let mut active = Run::new(
            ModelSelection {
                instance_id: "claude".into(),
                model: "sonnet".into(),
            },
            TurnOptions::default(),
            "first".into(),
            "start".into(),
            Vec::new(),
        );
        let mut queued = QueuedRun {
            hold: None,
            run: Run::new(
                active.model.clone(),
                TurnOptions::default(),
                "second".into(),
                "follow up".into(),
                Vec::new(),
            ),
            fresh_context: false,
        };
        let driver = ProviderDriver::Claude;
        active.status = RunStatus::Running;
        active.provider_turn_id = Some("native-turn".into());
        assert!(queued.can_steer(&active, driver));
        queued.run.options.permissions = Some(PermissionMode::AutoAcceptEdits);
        assert!(!queued.can_steer(&active, driver));
        active.options.permissions = queued.run.options.permissions;
        assert!(queued.can_steer(&active, driver));
        queued.run.options.interaction_mode = InteractionMode::Plan;
        assert!(!queued.can_steer(&active, driver));
        active.options.interaction_mode = InteractionMode::Plan;
        assert!(queued.can_steer(&active, driver));
        active.stop_requested = true;
        assert!(!queued.can_steer(&active, driver));
    }

    #[test]
    fn custom_model_capabilities_populate_provider_model_options() {
        let mut custom = CustomModel::Slug("deepseek-r1".into());
        custom.update(
            "DeepSeek R1",
            Some(json!({
                "optionDescriptors": [
                    {
                        "id": "effort",
                        "label": "Reasoning",
                        "type": "select",
                        "currentValue": "high",
                        "options": [
                            {"id": "low", "label": "Low"},
                            {"id": "high", "label": "High", "isDefault": true}
                        ]
                    },
                    {
                        "id": "fastMode",
                        "label": "Fast Mode",
                        "type": "boolean"
                    }
                ]
            })),
        );
        let model = custom.to_provider_model();
        assert_eq!(model.slug, "deepseek-r1");
        assert_eq!(model.name, "DeepSeek R1");
        assert_eq!(model.reasoning_efforts, vec!["low", "high"]);
        assert_eq!(model.default_reasoning_effort.as_deref(), Some("high"));
        assert!(model.supports_fast);
        assert!(model.fast_service_tier.is_none());
    }

    #[test]
    fn custom_model_service_tier_sets_fast_service_tier() {
        let custom = CustomModel::Named {
            slug: "gpt-custom".into(),
            name: None,
            capabilities: Some(json!({
                "optionDescriptors": [
                    {
                        "id": "serviceTier",
                        "label": "Speed",
                        "type": "select",
                        "options": [
                            {"id": "default", "label": "Standard"},
                            {"id": "fast", "label": "Fast", "isDefault": true}
                        ]
                    }
                ]
            })),
        };
        let model = custom.to_provider_model();
        assert_eq!(model.name, "gpt-custom");
        assert!(model.supports_fast);
        let tier = model.fast_service_tier.expect("fast service tier");
        assert_eq!(tier.id, "fast");
        assert!(tier.is_default);
    }
}
