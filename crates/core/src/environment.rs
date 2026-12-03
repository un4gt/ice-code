//! Stable identities for environments that host threads.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};
use uuid::Uuid;

use crate::orchestration::{ModelSelection, TurnOptions};

const PATH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

pub trait EnvironmentSource: Send + Sync {
    fn identity(&self) -> &EnvironmentIdentity;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvironmentIdentity {
    pub id: Uuid,
    pub name: String,
}

impl EnvironmentIdentity {
    pub fn thread_reference(&self, thread_id: &str) -> String {
        let encode_set = match thread_id {
            "." | ".." => NON_ALPHANUMERIC,
            _ => PATH_SEGMENT,
        };
        let thread_id = utf8_percent_encode(thread_id, encode_set);
        format!("ice-thread://v1/{}/{thread_id}", self.id)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct Preferences {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_thread_model: Option<ThreadModel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub favorites: Option<Vec<ModelSelection>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_model_preferences: Option<BTreeMap<String, crate::provider::ModelPreferences>>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub project_settings_overrides: BTreeMap<String, crate::provider::ProjectProviderSettings>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_thread_model: Option<ModelSelection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_thread_env_mode: Option<ThreadEnvironmentMode>,
    pub new_worktrees_start_from_origin: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree_directory: Option<PathBuf>,
    pub enable_provider_update_checks: bool,
    pub include_other_provider_usage: bool,
    pub idle_compaction: crate::provider::claude::IdleCompaction,
    pub background_activity: BackgroundActivity,
    pub source_control_writing_style: WritingStyle,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            default_thread_model: None,
            favorites: None,
            provider_model_preferences: None,
            project_settings_overrides: BTreeMap::new(),
            fallback_thread_model: None,
            default_thread_env_mode: None,
            new_worktrees_start_from_origin: true,
            worktree_directory: None,
            enable_provider_update_checks: true,
            include_other_provider_usage: false,
            idle_compaction: crate::provider::claude::IdleCompaction::OnReturn,
            background_activity: BackgroundActivity::default(),
            source_control_writing_style: WritingStyle::default(),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ThreadModel {
    pub selection: ModelSelection,
    pub options: TurnOptions,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThreadEnvironmentMode {
    Local,
    Worktree,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct BackgroundActivity {
    pub profile: BackgroundProfile,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum BackgroundProfile {
    #[default]
    Balanced,
    Performance,
    BatterySaver,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct WritingStyle {
    pub mode: WritingStyleMode,
    pub custom_instructions: String,
    pub follow_change_request_templates: bool,
}

impl Default for WritingStyle {
    fn default() -> Self {
        Self {
            mode: WritingStyleMode::RepoConventions,
            custom_instructions: String::new(),
            follow_change_request_templates: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WritingStyleMode {
    RepoConventions,
    ConventionalCommits,
    Custom,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ThemePreferences {
    pub default_theme: String,
    pub default_theme_set_at: String,
    pub default_appearance: Option<Appearance>,
    pub default_appearance_set_at: String,
    pub published: BTreeMap<String, ThemeFile>,
}

pub const BUILT_IN_THEMES: &[(&str, &str)] = &[
    ("t3-code", "T3 Code"),
    ("t3-chat", "T3 Chat"),
    ("grove", "Grove"),
    ("ocean", "Ocean"),
    ("ember", "Ember"),
    ("iris", "Iris"),
];

impl ThemePreferences {
    pub fn selected_appearance(&self) -> Option<Appearance> {
        if self.default_theme_set_at > self.default_appearance_set_at {
            self.published
                .get(&self.default_theme)
                .map(|theme| theme.appearance)
                .or(match self.default_theme.as_str() {
                    "grove" | "ocean" | "ember" | "iris" | "t3-chat" => Some(Appearance::Light),
                    _ => None,
                })
                .or(self.default_appearance)
        } else {
            self.default_appearance
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    Light,
    Dark,
    System,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ThemeFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u8>,
    pub name: String,
    pub appearance: Appearance,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canvas: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub colors: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub variants: BTreeMap<String, BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub css: Option<String>,
}
