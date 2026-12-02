use super::*;
use t3coder_core::provider::inventory::Inventory;

type Entry = tokio::sync::Mutex<
    Option<(
        Instant,
        Option<Arc<t3coder_core::provider::mcp_environment::McpEnvironment>>,
        Inventory,
    )>,
>;
pub(super) type Cache = tokio::sync::Mutex<HashMap<(String, PathBuf), Arc<Entry>>>;

impl Orchestration {
    pub(crate) async fn upload_feedback(
        &self,
        thread: &str,
        reason: Option<&str>,
    ) -> io::Result<String> {
        let (instance, native, project) = self
            .read(|ws| {
                let thread = ws
                    .threads
                    .get(thread)
                    .filter(|thread| !thread.is_side_chat())?;
                Some((
                    thread.model.instance_id.clone(),
                    thread.native_id.clone()?,
                    thread.project_id.clone(),
                ))
            })?
            .ok_or_else(|| io::Error::other("Feedback requires a saved Codex session"))?;
        let config = registry::instances(&self.config)?
            .remove(&instance)
            .filter(|config| config.driver == ProviderDriver::Codex)
            .ok_or_else(|| io::Error::other("Feedback requires a Codex provider"))?;
        let environment = self.project_environment(&project)?;
        let mut client = self
            .connect_project_codex(
                &self.codex_command(config.command()),
                environment.as_deref(),
            )
            .await?;
        let result = client.feedback(&native, reason).await;
        let closed = client.shutdown().await;
        let id = result?;
        closed?;
        Ok(id)
    }

    pub(crate) async fn composer_inventory(
        &self,
        instance: &str,
        cwd: &Path,
        fresh: bool,
    ) -> io::Result<Inventory> {
        if !cwd.is_absolute() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Expected an absolute workspace directory",
            ));
        }
        let directory = t3coder_core::workspace::open_directory(cwd, cwd, false)?;
        let cwd = directory.as_path();
        let project = self
            .read(|ws| {
                ws.projects
                    .values()
                    .find(|project| project.root == cwd)
                    .map(|p| p.id.clone())
                    .or_else(|| {
                        ws.threads
                            .values()
                            .find(|t| t.metadata.worktree_path.as_deref() == Some(cwd))
                            .map(|t| t.project_id.clone())
                    })
            })?
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "Unknown workspace directory")
            })?;
        let enabled = self
            .catalog
            .borrow()
            .get(instance)
            .is_some_and(|c| c.enabled_for(Some(&project)));
        if !enabled {
            return Err(io::Error::other("Provider is disabled for this project"));
        }
        let key = (instance.to_owned(), cwd.to_owned());
        let entry = self
            .inventories
            .lock()
            .await
            .entry(key)
            .or_default()
            .clone();
        let mut cached = entry.lock().await;
        let environment = self.project_environment(&project)?;
        if !fresh
            && let Some((when, previous, inventory)) = cached.as_ref()
            && *previous == environment
            && when.elapsed() < Duration::from_secs(300)
        {
            return Ok(inventory.clone());
        }
        let config = registry::instances(&self.config)?
            .remove(instance)
            .ok_or_else(|| io::Error::other("Unknown provider instance"))?;
        let mut inventory = if config.driver == ProviderDriver::Codex {
            let mut client = self
                .connect_project_codex(
                    &self.codex_command(config.command()),
                    environment.as_deref(),
                )
                .await?;
            let result = client.inventory(cwd).await;
            let closed = client.shutdown().await;
            let inventory = result?;
            closed?;
            inventory
        } else {
            self.native_providers
                .inventory(&config, cwd, self.userdata(), instance)
                .await?
        };
        if self
            .catalog
            .borrow()
            .get(instance)
            .is_some_and(|c| c.runtime.usage_limits.is_some())
        {
            inventory.add_command("usage-limits", "Show this provider’s usage limits", None);
        }
        let mut names = std::collections::HashSet::new();
        inventory.skills.retain(|skill| {
            skill.enabled
                && skill.user_invocable != Some(false)
                && names.insert(skill.name.to_lowercase())
        });
        *cached = Some((Instant::now(), environment, inventory.clone()));
        Ok(inventory)
    }
}
