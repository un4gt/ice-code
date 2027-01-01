use std::{collections::BTreeMap, io, sync::Arc};

use ice::provider::ProjectProviderPatch;

use crate::provider::{claude::setup, native::claude_config, registry};
use registry::ProviderDriver;

use super::Orchestration;

pub(super) struct Installation {
    cancel: tokio::sync::watch::Sender<bool>,
    done: tokio::sync::watch::Receiver<Option<Result<(), String>>>,
}

impl Orchestration {
    async fn install_antigravity(
        self: &Arc<Self>,
        config: &registry::ProviderInstanceConfig,
    ) -> io::Result<()> {
        use crate::provider::antigravity::installation;
        let mut slot = self.antigravity_install.lock().await;
        let mut done = if let Some(job) = slot.as_ref() {
            job.done.clone()
        } else {
            if !installation::present(self.userdata()) {
                if config.command().is_some() {
                    return Err(io::Error::other(
                        "Clear the configured binary path before installing",
                    ));
                }
                match installation::resolve(None, self.userdata()).await {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                    Ok(_) => {
                        return Err(io::Error::other(
                            "Antigravity was discovered in this environment",
                        ));
                    }
                }
            }
            let (cancel, mut cancelled) = tokio::sync::watch::channel(false);
            let (finished, done) = tokio::sync::watch::channel(None);
            *slot = Some(Installation {
                cancel,
                done: done.clone(),
            });
            let service = self.clone();
            tokio::spawn(async move {
                let progress = |bytes| {
                    service.catalog.send_modify(|catalogs| {
                        for c in catalogs
                            .values_mut()
                            .filter(|c| c.driver == registry::ProviderDriver::Antigravity)
                        {
                            c.runtime.install_bytes = bytes;
                        }
                    })
                };
                progress(Some(0));
                let result = tokio::select! {
                    _=cancelled.changed()=>Err(io::Error::new(io::ErrorKind::Interrupted,"Antigravity installation cancelled")),
                    r=installation::install(service.userdata(),|bytes|progress(Some(bytes)))=>r,
                };
                progress(None);
                let mut slot = service.antigravity_install.lock().await;
                *slot = None;
                finished.send_replace(Some(result.map_err(|e| e.to_string())));
            });
            done
        };
        drop(slot);
        let result = done
            .wait_for(|r| r.is_some())
            .await
            .map_err(io::Error::other)?
            .clone();
        result
            .ok_or_else(|| io::Error::other("Installation ended unexpectedly"))?
            .map_err(io::Error::other)
    }

    pub(crate) async fn antigravity_action(
        self: &Arc<Self>,
        id: &str,
        action: ice::provider::antigravity::Action,
        owner: Option<&str>,
    ) -> io::Result<Option<ice::provider::antigravity::SignIn>> {
        use crate::provider::{
            acp::Acp,
            antigravity::{Launch, installation},
            registry::ProviderDriver,
        };
        use ice::provider::{antigravity::Action, instance::AntigravityAuth};
        // Claim the quota revision together with the settings snapshot, just like
        // a full probe. A later configuration or login change invalidates it.
        let quota_guard = if matches!(action, Action::RefreshQuota) {
            Some(self.probe_revisions.lock().await)
        } else {
            None
        };
        let configs = registry::instances(&self.config)?;
        let config = configs
            .get(id)
            .filter(|c| c.driver == ProviderDriver::Antigravity)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "Antigravity instance unavailable")
            })?;
        let quota_revision = if let Some(mut revisions) = quota_guard {
            if self.probe_cancellations.lock().await.contains_key(id) {
                return Err(io::Error::other("Provider check already in progress"));
            }
            let revision = uuid::Uuid::new_v4();
            revisions.insert(id.to_owned(), revision);
            Some(revision)
        } else {
            None
        };
        let shared_runtime = matches!(action, Action::Install | Action::RemoveRuntime);
        match action {
            Action::Refresh => {}
            Action::RefreshQuota => {
                let limits = crate::provider::antigravity::refresh_quota(
                    &crate::provider::native::antigravity_config(config)?,
                    self.userdata(),
                    id,
                )
                .await?;
                let revisions = self.probe_revisions.lock().await;
                if revisions.get(id).copied() != quota_revision {
                    return Err(io::Error::other("Antigravity quota refresh superseded"));
                }
                let published = self.catalog.send_if_modified(|entries| {
                    let Some(catalog) = entries.get_mut(id) else {
                        return false;
                    };
                    catalog.runtime.usage_limits = Some(limits);
                    catalog.runtime.usage_status = None;
                    true
                });
                if !published {
                    return Err(io::Error::other("Antigravity instance unavailable"));
                }
                return Ok(None);
            }
            Action::Install => self.install_antigravity(config).await?,
            Action::CancelInstall => {
                let slot = self.antigravity_install.lock().await;
                if let Some(job) = slot.as_ref() {
                    job.cancel.send_replace(true);
                }
                return Ok(None);
            }
            Action::RemoveRuntime => {
                if self
                    .catalog
                    .borrow()
                    .values()
                    .any(|c| c.driver == ProviderDriver::Antigravity && c.enabled_in_any_project())
                {
                    return Err(io::Error::other(
                        "Disable Antigravity instances before removing the shared runtime",
                    ));
                }
                installation::remove(
                    self.userdata(),
                    configs
                        .values()
                        .filter(|c| c.driver == ProviderDriver::Antigravity)
                        .filter_map(|c| c.command()),
                )?;
            }
            Action::RemoveInstance => {
                self.stop_antigravity(id).await?;
                crate::provider::antigravity::reset_profile(self.userdata(), id, || {
                    registry::remove_antigravity(&self.config, id)
                })
                .await?;
                self.edit(|workspace| {
                    let affected: Vec<_> = workspace
                        .threads
                        .summaries()
                        .filter(|thread| thread.model.instance_id == id)
                        .map(|thread| thread.id.clone())
                        .collect();
                    for thread_id in affected {
                        let thread = workspace.thread_mut(&thread_id)?;
                        thread.native_id = None;
                        thread.subagents.clear();
                    }
                    Ok(())
                })?;
                self.update_environment(|_, environment| {
                    for record in environment
                        .preferences
                        .project_settings_overrides
                        .values_mut()
                    {
                        record.provider_instances.remove(id);
                    }
                    environment
                        .preferences
                        .project_settings_overrides
                        .retain(|_, record| !record.is_empty());
                    Ok(())
                })?;
                if id == "antigravity" {
                    self.refresh_instance(id).await;
                } else {
                    self.inventories
                        .lock()
                        .await
                        .retain(|(instance, _), _| instance != id);
                    self.catalog.send_modify(|entries| {
                        entries.remove(id);
                    });
                }
                return Ok(None);
            }
            Action::Cancel { flow } => {
                self.antigravity_logins
                    .finish(id, &flow, None, owner)
                    .await?;
            }
            Action::Complete { flow, response } => {
                self.antigravity_logins
                    .finish(id, &flow, Some(response), owner)
                    .await?;
            }
            Action::Login | Action::Logout => {
                if config.instance_settings().antigravity_auth != AntigravityAuth::GoogleAccount {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        "Browser sign-in is only available for Google Account",
                    ));
                }
                self.stop_antigravity(id).await?;
                let result = async {
                    let launch = Launch::for_auth_change(
                        &crate::provider::native::antigravity_config(config)?,
                        self.userdata(),
                        id,
                        matches!(action, Action::Login),
                    )
                    .await?;
                    if matches!(action, Action::Login) {
                        return self
                            .antigravity_logins
                            .start(id, &launch, owner)
                            .await
                            .map(Some);
                    }
                    let cwd = tempfile::tempdir()?;
                    let mut acp =
                        Acp::connect(&launch.config(), cwd.path(), self.userdata(), id).await?;
                    let logout = acp.logout().await;
                    let closed = acp.shutdown().await;
                    logout.and(closed)?;
                    Ok(None)
                }
                .await;
                if !matches!(result, Ok(Some(_))) {
                    self.refresh_instance(id).await;
                }
                return result;
            }
        }
        if shared_runtime {
            for (instance, _) in configs
                .iter()
                .filter(|(_, c)| c.driver == ProviderDriver::Antigravity)
            {
                self.refresh_instance(instance).await;
            }
        } else {
            self.refresh_instance(id).await;
        }
        Ok(None)
    }

    async fn stop_antigravity(&self, id: &str) -> io::Result<()> {
        {
            let mut revisions = self.probe_revisions.lock().await;
            revisions.remove(id);
            self.probe_cancellations.lock().await.remove(id);
            self.catalog.send_modify(|entries| {
                if let Some(catalog) = entries.get_mut(id) {
                    catalog.available = false;
                    catalog.runtime.usage_limits = None;
                    catalog.runtime.usage_status = None;
                    catalog.runtime.auth = ice::provider::AuthStatus::Unknown;
                }
            });
        }
        self.antigravity_logins.stop(id).await;
        let runs: Vec<_> = {
            let store = self.lock()?;
            store
                .workspace
                .threads
                .values()
                .flat_map(|t| &t.runs)
                .filter(|run| run.model.instance_id == id && store.active.contains_key(&run.id))
                .map(|run| run.id)
                .collect()
        };
        {
            let store = self.lock()?;
            for run in &runs {
                if let Some(active) = store.active.get(run) {
                    active.stop.send_replace(true);
                }
            }
        }
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            while runs.iter().any(|run| {
                self.lock()
                    .is_ok_and(|store| store.active.contains_key(run))
            }) {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
        })
        .await
        .map_err(|_| io::Error::other("Antigravity sessions are still stopping"))?;
        self.stop_idle_native(id).await?;
        Ok(())
    }

    async fn stop_idle_native(&self, id: &str) -> io::Result<()> {
        let idle: Vec<_> = self
            .lock()?
            .idle_native
            .extract_if(|_, live| live.instance == id)
            .collect();
        futures_util::future::join_all(
            idle.into_iter()
                .map(|(thread, live)| live.close(thread, "provider_settings")),
        )
        .await;
        Ok(())
    }

    pub(crate) async fn set_provider_enabled(
        self: &Arc<Self>,
        id: &str,
        enabled: bool,
    ) -> io::Result<()> {
        registry::set_instance_enabled(&self.config, id, enabled)?;
        if enabled {
            self.start_claude_setup(id)?;
        } else if let Some(driver) = registry::instances(&self.config)?.get(id).map(|c| c.driver) {
            match driver {
                ProviderDriver::Antigravity => self.stop_antigravity(id).await?,
                ProviderDriver::OpenCode => self.native_providers.stop_opencode(id).await,
                ProviderDriver::Acp | ProviderDriver::Claude => self.stop_idle_native(id).await?,
                _ => {}
            }
        }
        self.publish_provider_settings(id).await
    }

    pub(crate) async fn configure_provider(
        self: &Arc<Self>,
        id: &str,
        edit: registry::InstanceEdit,
    ) -> io::Result<()> {
        let previous = if matches!(
            edit.driver,
            ProviderDriver::Claude | ProviderDriver::Antigravity
        ) {
            registry::instances(&self.config)?.remove(id)
        } else {
            None
        };
        let enable_claude = edit.enabled
            && edit.driver == ProviderDriver::Claude
            && !previous.as_ref().is_some_and(|instance| instance.enabled());
        let antigravity = edit.driver == ProviderDriver::Antigravity;
        let disabling = !edit.enabled;
        let driver = edit.driver;
        let disabling_antigravity = antigravity && disabling;
        let change_antigravity_auth = antigravity
            && previous
                .as_ref()
                .zip(edit.instance_settings.as_ref())
                .is_some_and(|(p, s)| p.instance_settings().antigravity_auth != s.antigravity_auth);
        registry::update_instance(&self.config, id, edit)?;
        if enable_claude {
            self.start_claude_setup(id)?;
        }
        if disabling_antigravity || change_antigravity_auth {
            self.stop_antigravity(id).await?;
        } else if disabling {
            match driver {
                ProviderDriver::OpenCode => self.native_providers.stop_opencode(id).await,
                ProviderDriver::Acp | ProviderDriver::Claude => self.stop_idle_native(id).await?,
                _ => {}
            }
        }
        self.publish_provider_settings(id).await
    }

    pub(crate) async fn remove_provider(self: &Arc<Self>, id: &str) -> io::Result<()> {
        if ice::provider::is_builtin_instance_id(id) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Built-in providers cannot be removed",
            ));
        }
        let driver = registry::instances(&self.config)?
            .get(id)
            .map(|instance| instance.driver);
        if driver == Some(ProviderDriver::Antigravity) {
            self.antigravity_action(id, ice::provider::antigravity::Action::RemoveInstance, None)
                .await?;
            return Ok(());
        }
        registry::remove_instance(&self.config, id)?;
        match driver {
            Some(ProviderDriver::OpenCode) => self.native_providers.stop_opencode(id).await,
            Some(ProviderDriver::Acp) => self.stop_idle_native(id).await?,
            _ => {}
        }
        self.update_environment(|_, environment| {
            for record in environment
                .preferences
                .project_settings_overrides
                .values_mut()
            {
                record.provider_instances.remove(id);
            }
            environment
                .preferences
                .project_settings_overrides
                .retain(|_, record| !record.is_empty());
            Ok(())
        })?;
        self.inventories
            .lock()
            .await
            .retain(|(instance, _), _| instance != id);
        let mut revisions = self.probe_revisions.lock().await;
        revisions.remove(id);
        self.probe_cancellations.lock().await.remove(id);
        self.catalog.send_modify(|entries| {
            entries.remove(id);
        });
        Ok(())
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
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Cannot update project settings. The selected provider is missing from this environment. Refresh the provider list.",
            ));
        }
        self.update_environment(|workspace, settings| {
            for project in projects {
                if !workspace.projects.contains_key(project) {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        "Cannot update provider settings. The project was not found in the current environment.",
                    ));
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
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        "Cannot update provider settings. The project was not found in the current environment.",
                    ));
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
