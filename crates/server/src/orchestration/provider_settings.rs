use std::{collections::BTreeMap, io, sync::Arc};

use t3coder_core::provider::ProjectProviderPatch;

use crate::provider::{claude::setup, native::claude_config, registry};
use registry::ProviderDriver;

use super::Orchestration;

impl Orchestration {
    pub(crate) async fn set_provider_enabled(
        self: &Arc<Self>,
        id: &str,
        enabled: bool,
    ) -> io::Result<()> {
        registry::set_instance_enabled(&self.config, id, enabled)?;
        if enabled {
            self.start_claude_setup(id)?;
        }
        self.publish_provider_settings(id).await
    }

    pub(crate) async fn configure_provider(
        self: &Arc<Self>,
        id: &str,
        edit: registry::InstanceEdit,
    ) -> io::Result<()> {
        let enable_claude = edit.enabled
            && edit.driver == ProviderDriver::Claude
            && !registry::instances(&self.config)?
                .get(id)
                .is_some_and(|instance| instance.enabled());
        registry::update_instance(&self.config, id, edit)?;
        if enable_claude {
            self.start_claude_setup(id)?;
        }
        self.publish_provider_settings(id).await
    }

    pub(crate) async fn install_claude_runtime(self: &Arc<Self>, id: &str) -> io::Result<()> {
        if !self
            .catalog
            .borrow()
            .get(id)
            .is_some_and(|c| c.driver == ProviderDriver::Claude && c.enabled_in_any_project())
        {
            return Err(io::Error::other(
                "Enable the Claude instance before installing its runtime.",
            ));
        }
        self.start_claude_setup(id)?;
        self.refresh_instance(id).await;
        Ok(())
    }

    fn start_claude_setup(self: &Arc<Self>, id: &str) -> io::Result<()> {
        let Some(instance) = registry::instances(&self.config)?.remove(id) else {
            return Ok(());
        };
        if instance.driver != ProviderDriver::Claude {
            return Ok(());
        }
        let config = claude_config(&instance, self.userdata())?;
        if !setup::needed(&config) {
            return Ok(());
        }
        let Some(root) = config.managed_runtime.clone() else {
            return Ok(());
        };
        {
            let mut store = self.lock()?;
            if store
                .claude_setup
                .insert(id.into(), setup::Status::Installing)
                == Some(setup::Status::Installing)
            {
                return Ok(());
            }
        }
        let service = Arc::clone(self);
        let id = id.to_owned();
        self.runtime.spawn(async move {
            let result = setup::install(&config, &root).await;
            if let Ok(mut store) = service.lock() {
                match result {
                    Ok(()) => {
                        store.claude_setup.remove(&id);
                    }
                    Err(reason) => {
                        store
                            .claude_setup
                            .insert(id.clone(), setup::Status::Failed(reason));
                    }
                }
            }
            service.refresh_instance(&id).await;
        });
        Ok(())
    }

    pub(crate) async fn publish_provider_settings(self: &Arc<Self>, id: &str) -> io::Result<()> {
        self.update_environment(|_, _| Ok(()))?;
        self.refresh_instance(id).await;
        Ok(())
    }

    async fn refresh_instance(self: &Arc<Self>, id: &str) {
        self.inventories
            .lock()
            .await
            .retain(|(instance, _), _| instance != id);
        self.refresh_instances(Some(id)).await;
        self.resume_provider_queues();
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
        if enabled == Some(true) {
            self.start_claude_setup(id)?;
        }
        self.refresh_instance(id).await;
        Ok(())
    }

    pub(crate) async fn patch_project_providers(
        self: &Arc<Self>,
        patch: BTreeMap<String, Option<ProjectProviderPatch>>,
    ) -> io::Result<()> {
        let changed = self.update_environment(|workspace, settings| {
            let mut changed = BTreeMap::new();
            for (project, entry) in patch {
                if !workspace.projects.contains_key(&project) {
                    return Err(io::Error::new(io::ErrorKind::NotFound, "Unknown project"));
                }
                let overrides = &mut settings.preferences.project_settings_overrides;
                let previous = overrides.get(&project).cloned().unwrap_or_default();
                if let Some(entry) = entry {
                    entry.apply(overrides.entry(project.clone()).or_default());
                } else {
                    overrides.remove(&project);
                }
                let next = overrides.get(&project);
                for id in previous.provider_instances.keys().chain(
                    next.into_iter()
                        .flat_map(|record| record.provider_instances.keys()),
                ) {
                    let enabled = next
                        .and_then(|r| r.provider_instances.get(id))
                        .and_then(|v| v.enabled);
                    if previous.provider_instances.get(id).and_then(|v| v.enabled) != enabled {
                        *changed.entry(id.clone()).or_insert(false) |= enabled == Some(true);
                    }
                }
            }
            Ok(changed)
        })?;
        let mut refresh = Vec::new();
        for (id, enable) in &changed {
            if *enable {
                self.start_claude_setup(id)?;
            }
            refresh.push(self.refresh_instance(id));
        }
        futures_util::future::join_all(refresh).await;
        Ok(())
    }
}
