use std::{collections::BTreeMap, io, sync::Arc};

use t3coder_core::provider::ProjectProviderPatch;

use crate::provider::registry;

use super::Orchestration;

impl Orchestration {
    pub(crate) async fn set_provider_enabled(
        self: &Arc<Self>,
        id: &str,
        enabled: bool,
    ) -> io::Result<()> {
        registry::set_instance_enabled(&self.config, id, enabled)?;
        self.publish_provider_settings().await
    }

    pub(crate) async fn configure_provider(
        self: &Arc<Self>,
        id: &str,
        edit: registry::InstanceEdit,
    ) -> io::Result<()> {
        registry::update_instance(&self.config, id, edit)?;
        self.publish_provider_settings().await
    }

    pub(crate) async fn publish_provider_settings(self: &Arc<Self>) -> io::Result<()> {
        self.update_environment(|_, _| Ok(()))?;
        self.reload_catalog().await;
        Ok(())
    }

    pub(crate) async fn set_project_provider(
        self: &Arc<Self>,
        projects: &[String],
        id: &str,
        enabled: Option<bool>,
    ) -> io::Result<()> {
        if !registry::instances(&self.config)?.contains_key(id) {
            return Err(io::Error::new(io::ErrorKind::NotFound, "Unknown provider"));
        }
        self.update_environment(|workspace, settings| {
            for project in projects {
                if !workspace.projects.contains_key(project) {
                    return Err(io::Error::new(io::ErrorKind::NotFound, "Unknown project"));
                }
                let overrides = &mut settings.preferences.project_settings_overrides;
                let record = overrides.entry(project.clone()).or_default();
                record.set_enabled(id, enabled);
                if record.is_empty() {
                    overrides.remove(project);
                }
            }
            Ok(())
        })?;
        self.reload_catalog().await;
        Ok(())
    }

    pub(crate) async fn patch_project_providers(
        self: &Arc<Self>,
        patch: BTreeMap<String, Option<ProjectProviderPatch>>,
    ) -> io::Result<()> {
        self.update_environment(|workspace, settings| {
            for (project, entry) in patch {
                if !workspace.projects.contains_key(&project) {
                    return Err(io::Error::new(io::ErrorKind::NotFound, "Unknown project"));
                }
                let overrides = &mut settings.preferences.project_settings_overrides;
                if let Some(entry) = entry {
                    entry.apply(overrides.entry(project).or_default());
                } else {
                    overrides.remove(&project);
                }
            }
            Ok(())
        })?;
        self.reload_catalog().await;
        Ok(())
    }
}
