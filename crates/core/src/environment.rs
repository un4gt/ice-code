//! Stable identities for environments that host threads.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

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

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Preferences {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_thread_env_mode: Option<ThreadEnvironmentMode>,
    pub new_worktrees_start_from_origin: bool,
    pub enable_provider_update_checks: bool,
    pub background_activity: BackgroundActivity,
    pub source_control_writing_style: WritingStyle,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            default_thread_env_mode: None,
            new_worktrees_start_from_origin: true,
            enable_provider_update_checks: true,
            background_activity: BackgroundActivity::default(),
            source_control_writing_style: WritingStyle::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThreadEnvironmentMode {
    Local,
    Worktree,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
pub struct BackgroundActivity {
    pub profile: BackgroundProfile,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum BackgroundProfile {
    #[default]
    Balanced,
    Performance,
    BatterySaver,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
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

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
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
