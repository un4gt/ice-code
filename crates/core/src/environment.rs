//! Stable identities for environments that host threads.

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf, sync::LazyLock};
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

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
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

    pub fn thread_markdown_link(&self, thread_id: &str, title: &str) -> String {
        let clean = title
            .replace(['\r', '\n'], " ")
            .replace('[', "\\[")
            .replace(']', "\\]");
        let label = clean.trim();
        let label = if label.is_empty() { thread_id } else { label };
        format!("[{label}]({})", self.thread_reference(thread_id))
    }
}

/// Parse an `ice-thread://v1/<env>/<thread>` or `t3-thread://v2/<env>/<thread>` URI
/// into `(environment_id, decoded_thread_id)`.
pub fn parse_thread_reference(uri: &str) -> Option<(Option<String>, String)> {
    let rest = uri
        .trim()
        .strip_prefix("ice-thread://")
        .or_else(|| uri.trim().strip_prefix("t3-thread://"))?;
    let mut parts = rest.splitn(3, '/');
    let version = parts.next()?;
    if !matches!(version, "v1" | "v2") {
        return None;
    }
    let env_or_thread = parts.next()?;
    let (env, raw_thread) = match parts.next() {
        Some(thread) => (
            (!env_or_thread.is_empty()).then(|| env_or_thread.to_owned()),
            thread,
        ),
        None => (None, env_or_thread),
    };
    let decoded = percent_decode_str(raw_thread).decode_utf8().ok()?;
    (!decoded.is_empty()).then(|| (env, decoded.into_owned()))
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

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct ThemePreferences {
    #[serde(default, deserialize_with = "deserialize_theme_id")]
    pub default_theme: String,
    pub default_theme_set_at: String,
    pub default_appearance: Option<Appearance>,
    pub default_appearance_set_at: String,
    pub published: BTreeMap<String, ThemeFile>,
}

pub const DEFAULT_THEME_ID: &str = "ice-code";
pub const LEGACY_DEFAULT_THEME_ID: &str = "t3-code";
pub const LEGACY_BERRY_THEME_ID: &str = "t3-chat";

const MIST_ID: &str = "ice-mist";
static MIST: LazyLock<ThemeFile> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../../assets/themes/mist.json"))
        .expect("embedded Mist theme must be a valid ThemeFile")
});

pub const BUILT_IN_THEMES: &[(&str, &str)] = &[
    (DEFAULT_THEME_ID, "Ice Code"),
    ("berry", "Berry"),
    ("grove", "Grove"),
    ("ocean", "Ocean"),
    ("ember", "Ember"),
    ("iris", "Iris"),
    (MIST_ID, "Mist"),
];

pub fn migrate_theme_id(id: &str) -> &str {
    match id {
        LEGACY_DEFAULT_THEME_ID => DEFAULT_THEME_ID,
        LEGACY_BERRY_THEME_ID => "berry",
        _ => id,
    }
}

pub fn normalize_theme_id(id: &str) -> &str {
    let migrated = migrate_theme_id(id);
    if migrated.is_empty() {
        DEFAULT_THEME_ID
    } else {
        migrated
    }
}

pub fn is_built_in_theme(id: &str) -> bool {
    let id = normalize_theme_id(id);
    BUILT_IN_THEMES.iter().any(|(built_in, _)| *built_in == id)
}

fn deserialize_theme_id<'de, D>(deserializer: D) -> Result<String, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = String::deserialize(deserializer)?;
    Ok(migrate_theme_id(&raw).to_owned())
}

impl ThemePreferences {
    pub fn selected_theme_file(&self) -> Option<&ThemeFile> {
        let id = normalize_theme_id(&self.default_theme);
        self.published
            .get(&self.default_theme)
            .or_else(|| self.published.get(id))
            .or_else(|| (id == MIST_ID).then(|| &*MIST))
    }

    /// Web clients ship the original palettes. Send Mist alongside user themes
    /// without writing it to the user's editable theme library.
    pub fn environment_themes(&self) -> impl Iterator<Item = (&str, &ThemeFile)> {
        let mist = (!self.published.contains_key(MIST_ID)).then(|| (MIST_ID, &*MIST));
        self.published
            .iter()
            .map(|(id, file)| (id.as_str(), file))
            .chain(mist)
    }

    pub fn selected_appearance(&self) -> Option<Appearance> {
        if self.default_theme_set_at > self.default_appearance_set_at {
            let theme_id = normalize_theme_id(&self.default_theme);
            self.selected_theme_file()
                .map(|theme| theme.appearance)
                .or(match theme_id {
                    "grove" | "ocean" | "ember" | "iris" | "berry" => Some(Appearance::Light),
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

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrates_legacy_built_in_theme_ids_while_preserving_unset_empty_id()
    -> Result<(), serde_json::Error> {
        assert_eq!(normalize_theme_id(""), "ice-code");
        assert_eq!(normalize_theme_id("t3-code"), "ice-code");
        assert_eq!(normalize_theme_id("t3-chat"), "berry");
        assert!(is_built_in_theme("t3-code"));
        assert!(is_built_in_theme("t3-chat"));

        let berry: ThemePreferences = serde_json::from_str(
            r#"{"defaultTheme":"t3-chat","defaultThemeSetAt":"2026-01-01T00:00:00Z"}"#,
        )?;
        assert_eq!(berry.default_theme, "berry");
        assert_eq!(berry.selected_appearance(), Some(Appearance::Light));

        let default_theme: ThemePreferences =
            serde_json::from_str(r#"{"defaultTheme":"t3-code"}"#)?;
        assert_eq!(default_theme.default_theme, "ice-code");

        let unset: ThemePreferences = serde_json::from_str(r#"{"defaultTheme":""}"#)?;
        assert_eq!(unset.default_theme, "");
        Ok(())
    }
}
