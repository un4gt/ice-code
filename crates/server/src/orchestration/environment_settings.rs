use std::io;

use serde::{Deserialize, Serialize};
use t3coder_core::{
    config::ConfigFile,
    environment::{Preferences, ThemePreferences},
    orchestration::Workspace,
};

use super::Orchestration;

const SECTION: &str = "environment";
const THEMES: &str = "themes";

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub(crate) struct EnvironmentSettings {
    #[serde(flatten)]
    pub(crate) preferences: Preferences,
    pub(crate) review_guides_enabled: bool,
}

impl EnvironmentSettings {
    fn from_workspace(workspace: &Workspace) -> Self {
        Self {
            preferences: workspace.environment_preferences.clone(),
            review_guides_enabled: workspace.review_guides_enabled,
        }
    }

    fn apply(self, workspace: &mut Workspace) {
        workspace.environment_preferences = self.preferences;
        workspace.review_guides_enabled = self.review_guides_enabled;
    }
}

pub(super) fn load(config: &ConfigFile, workspace: &mut Workspace) -> io::Result<()> {
    let settings = match config.read_section(SECTION)? {
        Some(settings) => settings,
        None => {
            config
                .update_section(
                    SECTION,
                    EnvironmentSettings::from_workspace(workspace),
                    |_| Ok(()),
                )?
                .0
        }
    };
    settings.apply(workspace);
    workspace.themes = match config.read_section(THEMES)? {
        Some(themes) => themes,
        None => {
            config
                .update_section(THEMES, workspace.themes.clone(), |_| Ok(()))?
                .0
        }
    };
    Ok(())
}

impl Orchestration {
    pub(crate) fn update_themes<R>(
        &self,
        edit: impl FnOnce(&Workspace, &mut ThemePreferences) -> io::Result<R>,
    ) -> io::Result<R> {
        let mut store = self.lock()?;
        let (themes, result) =
            self.config
                .update_section(THEMES, store.workspace.themes.clone(), |themes| {
                    edit(&store.workspace, themes)
                })?;
        let mut draft = store.workspace.clone();
        draft.themes = themes;
        draft.sequence = draft.sequence.saturating_add(1);
        draft.settings_revision = draft.settings_revision.saturating_add(1);
        self.publish(&mut store, draft);
        Ok(result)
    }

    pub(crate) fn update_environment<R>(
        &self,
        edit: impl FnOnce(&Workspace, &mut EnvironmentSettings) -> io::Result<R>,
    ) -> io::Result<R> {
        let mut store = self.lock()?;
        let initial = EnvironmentSettings::from_workspace(&store.workspace);
        let (settings, result) = self.config.update_section(SECTION, initial, |settings| {
            edit(&store.workspace, settings)
        })?;
        let mut draft = store.workspace.clone();
        settings.apply(&mut draft);
        draft.sequence = draft.sequence.saturating_add(1);
        draft.settings_revision = draft.settings_revision.saturating_add(1);
        self.publish(&mut store, draft);
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_legacy_themes_and_reloads_the_toml_selection() -> io::Result<()> {
        let directory = tempfile::tempdir()?;
        let config = ConfigFile::new(directory.path().join("config.toml"));
        let mut workspace = Workspace::default();
        workspace.themes.default_theme = "grove".to_owned();
        load(&config, &mut workspace)?;
        let themes: ThemePreferences = config
            .read_section(THEMES)?
            .ok_or_else(|| io::Error::other("Missing themes in config.toml"))?;
        assert_eq!(themes.default_theme, "grove");

        config.update_section(THEMES, themes, |themes| {
            themes.default_theme = "iris".to_owned();
            Ok(())
        })?;
        load(&config, &mut workspace)?;
        assert_eq!(workspace.themes.default_theme, "iris");
        Ok(())
    }
}
