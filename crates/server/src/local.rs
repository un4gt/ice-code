//! Typed in-process access to the same application service used by Actix.

use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

use ice::{
    config::ConfigFile,
    environment::{
        EnvironmentIdentity, Preferences, ThemePreferences, ThreadEnvironmentMode, ThreadModel,
    },
    orchestration::{
        ModelSelection, Project, ScheduledTaskSettings, Subagent, Thread, ThreadMutation,
        TurnOptions, Workspace, timestamp,
    },
    workspace,
};
use time::OffsetDateTime;
use tokio::sync::watch;
use uuid::Uuid;

use crate::mcp::worktrees;
use crate::orchestration::{CODEX_INSTANCE, NewThread, Orchestration, Prompt};

pub use crate::mcp::peer::{HandoffDecision, LinkDecision};
pub use crate::orchestration::SecretAnswer;
pub use crate::provider::registry::InstanceEdit;
pub use crate::provider::registry::{
    ProviderCatalog, ProviderCatalogs, ProviderDriver, ProviderInstanceConfig,
};

pub(crate) mod attachments;
pub mod diff;
mod editors;
pub mod files;
mod git_repository;
pub(crate) mod project_folders;
pub mod pull_request;
pub(super) mod repository;
mod side_chat;
mod terminal;
pub mod visualization;

pub use crate::terminal::Attachment as TerminalAttachment;
pub use attachments::{MAX_ATTACHMENT_BYTES, MAX_ATTACHMENTS};
pub use editors::{Editor, installed_editors};
pub use repository::{Branch, Comparison, FileChange, Repository, RepositoryAction};
pub use side_chat::{SideChatDraft, SideChatTarget};

pub struct MessageTarget {
    pub project_id: String,
    pub thread_id: Option<String>,
    pub draft_id: Option<String>,
}

pub struct OutgoingMessage {
    pub id: Uuid,
    pub text: String,
    pub options: TurnOptions,
}

impl OutgoingMessage {
    pub fn new(text: String, options: TurnOptions) -> Self {
        Self {
            id: Uuid::new_v4(),
            text,
            options,
        }
    }
}

#[derive(Clone)]
pub struct Session(pub(super) Arc<Orchestration>);

impl fmt::Debug for Session {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Session").finish_non_exhaustive()
    }
}

impl Session {
    pub async fn upload_feedback(&self, thread: &str, reason: Option<&str>) -> io::Result<String> {
        self.0.upload_feedback(thread, reason).await
    }

    pub async fn composer_inventory(
        &self,
        instance: &str,
        cwd: &Path,
    ) -> io::Result<ice::provider::inventory::Inventory> {
        self.0.composer_inventory(instance, cwd, false).await
    }

    pub async fn send_follow_up(
        &self,
        thread_id: String,
        model: ModelSelection,
        text: String,
        options: TurnOptions,
        files: Vec<PathBuf>,
        mode: ice::provider::DispatchMode,
    ) -> io::Result<String> {
        self.send_follow_up_with_context(thread_id, model, text, options, files, mode, false)
            .await
    }

    pub async fn send_follow_up_with_context(
        &self,
        thread_id: String,
        model: ModelSelection,
        text: String,
        options: TurnOptions,
        files: Vec<PathBuf>,
        mode: ice::provider::DispatchMode,
        fresh_context: bool,
    ) -> io::Result<String> {
        self.dispatch_message(
            thread_id,
            model,
            OutgoingMessage::new(text, options),
            files,
            mode,
            fresh_context,
        )
        .await
    }

    pub async fn dispatch_message(
        &self,
        thread_id: String,
        model: ModelSelection,
        message: OutgoingMessage,
        files: Vec<PathBuf>,
        mode: ice::provider::DispatchMode,
        fresh_context: bool,
    ) -> io::Result<String> {
        let root = self.0.attachment_root();
        let staged = tokio::task::spawn_blocking(move || {
            attachments::StagedAttachments::stage(&root, files)
        })
        .await??;
        let prompt = Prompt {
            id: message.id.to_string(),
            model: Some(model),
            text: message.text,
            options: message.options,
            attachments: staged.files.clone(),
            output_schema: None,
        };
        self.0
            .deliver(
                &thread_id,
                prompt,
                crate::orchestration::DeliveryMode::Dispatch(mode),
                fresh_context,
                |_| Ok(()),
            )
            .await?;
        staged.keep();
        Ok(thread_id)
    }
    pub fn set_review_guides_enabled(&self, enabled: bool) -> io::Result<()> {
        self.0.set_review_guides_enabled(enabled)
    }

    pub fn answer_secret(
        &self,
        thread: &str,
        request: Uuid,
        answer: SecretAnswer,
    ) -> io::Result<()> {
        self.0.answer_secret(thread, request, answer)
    }

    pub async fn resolve_link_request(
        &self,
        thread: &str,
        request_id: &str,
        decision: LinkDecision,
    ) -> io::Result<()> {
        crate::mcp::peer::resolve_link_request(&self.0, thread, request_id, decision).await
    }

    pub async fn resolve_thread_handoff(
        &self,
        thread: &str,
        decision: HandoffDecision,
    ) -> io::Result<()> {
        crate::mcp::peer::resolve_thread_handoff(&self.0, thread, decision).await
    }

    /// Open the service in the calling Tokio runtime. A data directory has one owner.
    pub fn open(userdata: &Path) -> io::Result<Self> {
        Self::open_with_config(userdata, ConfigFile::user()?)
    }

    pub fn open_with_config(userdata: &Path, config: ConfigFile) -> io::Result<Self> {
        fs::create_dir_all(userdata)?;
        let orchestration = Orchestration::open_with_config(userdata, config)?;
        orchestration.probe();
        Ok(Self(orchestration))
    }

    pub fn data_directory(&self) -> &Path {
        self.0.userdata()
    }

    pub fn configuration_error(&self) -> Option<&str> {
        self.0.configuration_error.as_deref()
    }

    pub fn set_environment_preferences(
        &self,
        edit: impl FnOnce(&mut Preferences),
    ) -> io::Result<()> {
        self.0.update_environment(|_, settings| {
            edit(&mut settings.preferences);
            Ok(())
        })
    }

    pub fn set_theme_preferences(
        &self,
        edit: impl FnOnce(&mut ThemePreferences) -> io::Result<()>,
    ) -> io::Result<()> {
        self.0.update_themes(|_, themes| edit(themes))
    }

    pub fn set_scheduled_task_enabled(&self, id: Uuid, enabled: bool) -> io::Result<()> {
        self.0.enable_scheduled_task(id, enabled)
    }

    pub fn save_scheduled_task(
        &self,
        id: Option<Uuid>,
        settings: ScheduledTaskSettings,
    ) -> io::Result<()> {
        self.0.save_scheduled_task(id, settings)
    }

    pub fn delete_scheduled_task(&self, id: Uuid) -> io::Result<()> {
        self.0.delete_scheduled_task(id)
    }

    pub fn run_scheduled_task(&self, id: Uuid) -> io::Result<()> {
        let task = self.0.run_scheduled(id, |_| Ok(()))?;
        if let Some(error) = task.last_run_error {
            return Err(io::Error::other(error));
        }
        Ok(())
    }

    pub fn snapshot(&self) -> io::Result<Workspace> {
        self.0.read(Clone::clone)
    }

    pub fn environment(&self) -> &EnvironmentIdentity {
        self.0.environment()
    }

    pub fn usage(&self, refresh: bool) -> io::Result<crate::usage::Snapshot> {
        let (include_other, used) = self.0.read(|workspace| {
            let include_other = workspace
                .environment_preferences
                .include_other_provider_usage;
            let mut used = std::collections::BTreeSet::new();
            if !include_other {
                for thread in workspace.threads.values() {
                    if thread.native_id.is_some() {
                        used.insert(thread.model.instance_id.clone());
                    }
                    for run in &thread.runs {
                        if run.provider_thread_id.is_some() || run.provider_turn_id.is_some() {
                            used.insert(run.model.instance_id.clone());
                        }
                    }
                }
            }
            (include_other, used)
        })?;
        self.0.usage.snapshot(
            self.data_directory(),
            &self.0.config,
            self.environment(),
            &used,
            include_other,
            refresh,
        )
    }

    pub fn cached_usage_prices(&self) -> Arc<crate::usage::PriceTable> {
        self.0.usage.cached_prices(self.data_directory())
    }

    pub fn usage_price_metadata(&self) -> (Option<std::time::SystemTime>, bool) {
        self.0.usage.price_metadata(self.data_directory())
    }

    pub async fn refresh_usage_prices(&self) -> io::Result<Arc<crate::usage::PriceTable>> {
        self.0.usage.refresh_prices(self.data_directory()).await
    }

    pub fn workspace_changes(&self) -> watch::Receiver<u64> {
        self.0.subscribe()
    }

    pub fn providers(&self) -> watch::Receiver<ProviderCatalogs> {
        self.0.catalog.subscribe()
    }

    pub async fn previous_subagents(&self, thread_id: &str) -> io::Result<Vec<Subagent>> {
        self.0.previous_subagents(thread_id).await
    }

    pub async fn subagent_thread(&self, thread: &str, path: &[String]) -> io::Result<Thread> {
        self.0.subagent_thread(thread, path).await
    }

    pub async fn fork_thread(&self, thread_id: &str, run_id: Uuid) -> io::Result<String> {
        let (target, _) = self
            .0
            .fork_thread(thread_id, Some(run_id), None, false, |_| Ok(()))
            .await?;
        Ok(target)
    }

    pub async fn install_claude_runtime(&self, id: &str) -> io::Result<()> {
        self.0.install_claude_runtime(id).await
    }

    pub async fn refresh_providers(&self) {
        self.0.reload_catalog().await;
    }

    pub async fn configure_provider(
        &self,
        id: String,
        driver: ProviderDriver,
        name: String,
        command: String,
        enabled: bool,
        create: bool,
    ) -> io::Result<()> {
        self.configure_instance(
            id,
            crate::provider::registry::InstanceEdit {
                driver,
                display_name: name,
                command,
                enabled,
                create,
                custom_models: None,
                instance_settings: None,
            },
        )
        .await
    }

    pub async fn antigravity_action(
        &self,
        id: &str,
        action: ice::provider::antigravity::Action,
    ) -> io::Result<Option<ice::provider::antigravity::SignIn>> {
        self.0.antigravity_action(id, action, None).await
    }

    pub async fn configure_instance(&self, id: String, edit: InstanceEdit) -> io::Result<()> {
        self.0.configure_provider(&id, edit).await
    }

    pub async fn remove_instance(&self, id: &str) -> io::Result<()> {
        self.0.remove_provider(id).await
    }

    pub async fn set_provider_enabled(&self, id: String, enabled: bool) -> io::Result<()> {
        self.0.set_provider_enabled(&id, enabled).await
    }

    pub async fn set_custom_model(&self, provider: &str, slug: &str, add: bool) -> io::Result<()> {
        let slug = slug.trim();
        if slug.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Enter a model ID",
            ));
        }
        crate::provider::registry::edit_custom_models(&self.0.config, provider, |models| {
            if add {
                if !models.iter().any(|model| model.slug() == slug) {
                    models.push(ice::provider::CustomModel::Slug(slug.into()));
                }
            } else {
                models.retain(|model| model.slug() != slug);
            }
            Ok(())
        })?;
        self.0.publish_provider_settings(provider).await
    }

    pub async fn name_custom_model(
        &self,
        provider: &str,
        slug: &str,
        name: &str,
    ) -> io::Result<()> {
        crate::provider::registry::edit_custom_models(&self.0.config, provider, |models| {
            let model = models
                .iter_mut()
                .find(|m| m.slug() == slug)
                .ok_or_else(|| io::Error::other("Custom model was removed"))?;
            model.set_display_name(name);
            Ok(())
        })?;
        self.0.publish_provider_settings(provider).await
    }

    pub async fn update_custom_model(
        &self,
        provider: &str,
        slug: &str,
        name: &str,
        capabilities: Option<serde_json::Value>,
    ) -> io::Result<()> {
        crate::provider::registry::edit_custom_models(&self.0.config, provider, |models| {
            let model = models
                .iter_mut()
                .find(|m| m.slug() == slug)
                .ok_or_else(|| io::Error::other("Custom model was removed"))?;
            model.update(name, capabilities);
            Ok(())
        })?;
        self.0.publish_provider_settings(provider).await
    }

    pub fn set_model_preferences(
        &self,
        patch: ice::provider::ModelPreferencesPatch,
    ) -> io::Result<()> {
        self.0.update_environment(|_, settings| {
            patch.apply(&mut settings.preferences);
            Ok(())
        })
    }

    pub async fn set_project_provider(
        &self,
        projects: &[String],
        id: &str,
        enabled: Option<bool>,
    ) -> io::Result<()> {
        self.0.set_project_provider(projects, id, enabled).await
    }

    pub fn open_project(&self, path: &Path, cwd: &Path) -> io::Result<Project> {
        self.open_or_create_project(path, cwd, false)
    }

    pub fn open_or_create_project(
        &self,
        path: &Path,
        cwd: &Path,
        create: bool,
    ) -> io::Result<Project> {
        let root = workspace::open_directory(path, cwd, create)?;
        let matches_root = |project: &&Project| project.root == root;
        if let Some(project) = self
            .0
            .read(|state| state.projects.values().find(matches_root).cloned())?
        {
            return Ok(project);
        }
        let title = root
            .file_name()
            .unwrap_or(root.as_os_str())
            .to_string_lossy()
            .into_owned();
        let discovered = project_folders::discover(&root);
        let (project, _) = self.0.edit(|state| {
            if let Some(project) = state.projects.values().find(matches_root) {
                return Ok(project.clone());
            }
            let id = Uuid::new_v4().to_string();
            state.add_project(id.clone(), root.clone(), title, None)?;
            let project = state.projects.get_mut(&id).expect("registered project");
            project.discovered_folders = discovered;
            Ok(project.clone())
        })?;
        Ok(project)
    }

    #[cfg(windows)]
    pub fn set_project_mcp_environment(
        &self,
        project: &str,
        environment: ice::provider::mcp_environment::McpEnvironment,
    ) -> io::Result<()> {
        self.0.set_project_mcp_environment(project, environment)
    }

    pub fn rename_project(&self, id: &str, title: &str) -> io::Result<()> {
        let title = title.trim();
        if title.is_empty() || title.encode_utf16().count() > 512 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Project name must be nonempty and at most 512 characters",
            ));
        }
        self.0.edit(|workspace| {
            let project = workspace
                .projects
                .get_mut(id)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Project does not exist"))?;
            project.title = title.to_owned();
            project.updated_at = timestamp();
            Ok(())
        })?;
        Ok(())
    }

    pub fn set_default_thread_model(
        &self,
        project_id: Option<&str>,
        model: Option<ThreadModel>,
    ) -> io::Result<()> {
        if let Some(model) = &model {
            self.0.validate_model(&model.selection, project_id)?;
            if model.options != TurnOptions::default() {
                self.0.validate_options(&model.selection, &model.options)?;
            }
        }
        if let Some(id) = project_id {
            self.0.edit(|workspace| {
                let project = workspace.projects.get_mut(id).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::NotFound, "Project does not exist")
                })?;
                let (selection, options) = model
                    .map(|model| (Some(model.selection), Some(model.options)))
                    .unwrap_or_default();
                project.default_model = selection;
                project.default_model_options = options;
                Ok(())
            })?;
            Ok(())
        } else {
            self.set_environment_preferences(|preferences| preferences.default_thread_model = model)
        }
    }

    pub fn set_default_thread_workspace(
        &self,
        project_id: Option<&str>,
        mode: Option<ThreadEnvironmentMode>,
    ) -> io::Result<()> {
        if let Some(id) = project_id {
            self.0.edit(|workspace| {
                let project = workspace.projects.get_mut(id).ok_or_else(|| {
                    io::Error::new(io::ErrorKind::NotFound, "Project does not exist")
                })?;
                project.default_thread_env_mode = mode;
                Ok(())
            })?;
            Ok(())
        } else {
            self.set_environment_preferences(|preferences| {
                preferences.default_thread_env_mode = mode
            })
        }
    }
    pub fn send(
        &self,
        project_id: String,
        thread_id: Option<String>,
        model: String,
        text: String,
    ) -> io::Result<String> {
        let model = ModelSelection {
            instance_id: CODEX_INSTANCE.into(),
            model,
        };
        self.send_with_options(project_id, thread_id, model, text, TurnOptions::default())
    }

    pub fn send_with_options(
        &self,
        project_id: String,
        thread_id: Option<String>,
        model: ModelSelection,
        text: String,
        options: TurnOptions,
    ) -> io::Result<String> {
        self.send_with_title_model(project_id, thread_id, model, text, options, None)
    }

    pub fn send_with_title_model(
        &self,
        project_id: String,
        thread_id: Option<String>,
        model: ModelSelection,
        text: String,
        options: TurnOptions,
        title_model: Option<String>,
    ) -> io::Result<String> {
        self.send_to(
            MessageTarget {
                project_id,
                thread_id,
                draft_id: None,
            },
            model,
            text,
            options,
            title_model,
        )
    }

    pub fn send_to(
        &self,
        target: MessageTarget,
        model: ModelSelection,
        text: String,
        options: TurnOptions,
        title_model: Option<String>,
    ) -> io::Result<String> {
        self.send_with_attachments(target, model, text, options, title_model, Vec::new())
    }

    pub fn send_with_attachments(
        &self,
        target: MessageTarget,
        model: ModelSelection,
        text: String,
        options: TurnOptions,
        title_model: Option<String>,
        files: Vec<PathBuf>,
    ) -> io::Result<String> {
        self.send_message(
            target,
            model,
            OutgoingMessage::new(text, options),
            title_model,
            files,
        )
    }

    pub fn send_message(
        &self,
        target: MessageTarget,
        model: ModelSelection,
        message: OutgoingMessage,
        title_model: Option<String>,
        files: Vec<PathBuf>,
    ) -> io::Result<String> {
        let staged = attachments::StagedAttachments::stage(&self.0.attachment_root(), files)?;
        let mut prompt = Prompt {
            id: message.id.to_string(),
            text: message.text,
            attachments: staged.files.clone(),
            model: None,
            options: message.options,
            output_schema: None,
        };
        if let Some(thread_id) = target.thread_id {
            prompt.model = Some(model);
            self.0.send(&thread_id, prompt)?;
            staged.keep();
            return Ok(thread_id);
        }
        let title = if prompt.text.trim().is_empty() {
            prompt
                .attachments
                .first()
                .map_or_else(|| "New thread".into(), |file| initial_title(&file.name))
        } else {
            initial_title(&prompt.text)
        };
        let id = target
            .draft_id
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let (root, worktree, preferences) = self.0.read(|workspace| {
            let project = workspace
                .projects
                .get(&target.project_id)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Project does not exist"))?;
            let preferences = &workspace.environment_preferences;
            let mode = project
                .default_thread_env_mode
                .or(preferences.default_thread_env_mode);
            Ok::<_, io::Error>((
                project.root.clone(),
                mode == Some(ThreadEnvironmentMode::Worktree)
                    && !workspace.threads.contains_key(&id),
                preferences.clone(),
            ))
        })??;
        let branch = repository::current_branch(&root);
        let checkout = if worktree {
            self.0.validate_model(&model, Some(&target.project_id))?;
            self.0.validate_options(&model, &prompt.options)?;
            Some(worktrees::prepare(
                &root,
                self.data_directory(),
                worktrees::Strategy::Worktree {
                    base_ref: branch.clone().unwrap_or_else(|| "HEAD".to_owned()),
                    branch: None,
                    start_from_origin: None,
                    repositories: None,
                },
                &preferences,
            )?)
        } else {
            None
        };
        let worktree_path = checkout.as_ref().and_then(|checkout| checkout.path.clone());
        let branch = checkout
            .as_ref()
            .and_then(|checkout| checkout.branch.clone())
            .or(branch);
        let (thread, _) = self.0.open_thread_with(
            NewThread {
                id: id.clone(),
                project_id: target.project_id,
                title,
                model,
                branch,
            },
            Some(prompt),
            |workspace, created| {
                if created {
                    workspace.thread_mut(&id)?.metadata.worktree_path = worktree_path;
                }
                Ok(())
            },
        )?;
        if let Some(checkout) = checkout
            && thread.metadata.worktree_path == checkout.path
        {
            checkout.keep();
        }
        staged.keep();
        self.0.start_initial_title(&thread.id, title_model);
        Ok(thread.id)
    }

    pub fn project_branch(&self, project_id: &str) -> io::Result<Option<String>> {
        Ok(repository::current_branch(&self.project_root(project_id)?))
    }

    fn project_root(&self, project_id: &str) -> io::Result<PathBuf> {
        self.0
            .read(|state| {
                state
                    .projects
                    .get(project_id)
                    .map(|project| project.root.clone())
            })?
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Project does not exist"))
    }

    pub fn mutate_thread(&self, thread_id: &str, mutation: ThreadMutation) -> io::Result<()> {
        let close = matches!(
            mutation,
            ThreadMutation::Archive(true) | ThreadMutation::Delete
        );
        let settle = matches!(mutation, ThreadMutation::Settle);
        let delete = matches!(mutation, ThreadMutation::Delete);
        let (files, _) = self.0.edit(|workspace| {
            let mut files = if delete {
                workspace
                    .threads
                    .get(thread_id)
                    .into_iter()
                    .flat_map(|thread| &thread.runs)
                    .flat_map(|run| run.attachments.iter().map(|file| file.id))
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            workspace.mutate_thread(thread_id, mutation, OffsetDateTime::now_utc())?;
            if !files.is_empty() {
                files.retain(|id| {
                    !workspace
                        .threads
                        .values()
                        .flat_map(|thread| &thread.runs)
                        .flat_map(|run| &run.attachments)
                        .any(|file| file.id == *id)
                });
            }
            Ok(files)
        })?;
        let root = self.0.attachment_root();
        for file in files {
            if let Err(error) = fs::remove_dir_all(root.join(file.to_string()))
                && error.kind() != io::ErrorKind::NotFound
            {
                eprintln!("ice code: could not remove attachment {file}: {error}");
            }
        }
        let cleanup = if close {
            self.0.terminals.close(thread_id, None, true)
        } else if settle {
            self.0.terminals.settle(thread_id)
        } else {
            Ok(())
        };
        if let Err(error) = cleanup {
            eprintln!("ice code: could not close terminal for {thread_id}: {error}");
        }
        Ok(())
    }

    pub async fn delete_thread(&self, thread_id: &str) -> io::Result<()> {
        let mut changes = self.workspace_changes();
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            if !self.0.stop_thread_for_deletion(thread_id)? {
                let session = self.clone();
                let id = thread_id.to_owned();
                let result = tokio::task::spawn_blocking(move || {
                    session.mutate_thread(&id, ThreadMutation::Delete)
                })
                .await
                .map_err(io::Error::other)?;
                if result
                    .as_ref()
                    .is_err_and(|error| error.kind() == io::ErrorKind::WouldBlock)
                {
                    continue;
                }
                return result;
            }
            tokio::time::timeout_at(deadline, changes.changed())
                .await
                .map_err(|_| {
                    io::Error::new(io::ErrorKind::TimedOut, "The running turn did not stop")
                })?
                .map_err(io::Error::other)?;
        }
    }

    pub async fn regenerate_thread_title(
        &self,
        thread_id: &str,
        title_model: Option<String>,
    ) -> io::Result<()> {
        self.0.regenerate_thread_title(thread_id, title_model).await
    }

    pub fn interrupt(&self, thread_id: &str, run: Uuid) -> io::Result<()> {
        self.0.interrupt(thread_id, run).map(|_| ())
    }

    pub fn respond_to_approval(
        &self,
        thread_id: &str,
        run: Uuid,
        approval: Uuid,
        approved: bool,
    ) -> io::Result<()> {
        self.0
            .respond_to_approval(thread_id, run, approval, approved)
    }

    pub async fn answer_questions(
        &self,
        thread: &str,
        request: Uuid,
        answers: serde_json::Map<String, serde_json::Value>,
    ) -> io::Result<()> {
        self.0
            .answer_questions(thread, request, answers, |_| Ok(()))
            .await
            .map(|_| ())
    }

    pub fn dismiss_question(&self, thread: &str, request: Uuid) -> io::Result<()> {
        self.0
            .dismiss_question(thread, request, |_| Ok(()))
            .map(|_| ())
    }

    pub async fn shutdown(&self) {
        self.0.shutdown().await;
    }
}

const MAX_INITIAL_TITLE_CHARS: usize = 72;

struct TitleBuilder {
    buf: String,
    chars: usize,
    pending_space: bool,
    truncated: bool,
}

impl TitleBuilder {
    fn new() -> Self {
        Self {
            buf: String::with_capacity(MAX_INITIAL_TITLE_CHARS),
            chars: 0,
            pending_space: false,
            truncated: false,
        }
    }

    fn is_full(&self) -> bool {
        self.truncated
    }

    fn push_char(&mut self, ch: char) {
        if self.truncated {
            return;
        }
        if ch.is_whitespace() {
            if self.chars > 0 {
                self.pending_space = true;
            }
            return;
        }
        if self.pending_space {
            if self.chars >= MAX_INITIAL_TITLE_CHARS {
                self.truncated = true;
                return;
            }
            self.buf.push(' ');
            self.chars += 1;
            self.pending_space = false;
        }
        if self.chars >= MAX_INITIAL_TITLE_CHARS {
            self.truncated = true;
            return;
        }
        self.buf.push(ch);
        self.chars += 1;
    }

    fn push_str(&mut self, text: &str) {
        for ch in text.chars() {
            if self.truncated {
                break;
            }
            self.push_char(ch);
        }
    }

    fn push_unescaped_label(&mut self, raw: &str) {
        let bytes = raw.as_bytes();
        let mut i = 0;
        while i < bytes.len() && !self.truncated {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                let next = bytes[i + 1] as char;
                if matches!(next, '\\' | '[' | ']' | '*' | '_' | '(' | ')') {
                    self.push_char(next);
                    i += 2;
                    continue;
                }
            }
            let Some(ch) = raw[i..].chars().next() else {
                break;
            };
            self.push_char(ch);
            i += ch.len_utf8();
        }
    }

    fn finish(mut self) -> String {
        if self.chars == 0 {
            return "New thread".into();
        }
        if self.truncated {
            self.buf.pop();
            self.buf.push('…');
        }
        self.buf
    }
}

fn initial_title(prompt: &str) -> String {
    let bytes = prompt.as_bytes();
    let mut out = TitleBuilder::new();
    let mut i = 0;
    let mut no_more_close_paren = false;

    while i < bytes.len() && !out.is_full() {
        if bytes[i] == b'[' && !no_more_close_paren {
            let mut j = i + 1;
            let mut closed_bracket = false;
            while j < bytes.len() {
                if bytes[j] == b'\\' && j + 1 < bytes.len() {
                    let next = bytes[j + 1] as char;
                    if matches!(next, '\\' | '[' | ']' | '*' | '_' | '(' | ')') {
                        j += 2;
                        continue;
                    }
                }
                if bytes[j] == b']' {
                    closed_bracket = true;
                    break;
                }
                j += 1;
            }
            if !closed_bracket {
                out.push_str(&prompt[i..]);
                break;
            }
            let after_bracket = j + 1;
            if after_bracket >= bytes.len() || bytes[after_bracket] != b'(' {
                out.push_str(&prompt[i..=j]);
                i = after_bracket;
                continue;
            }
            if j == i + 1 {
                out.push_str(&prompt[i..=j]);
                i = after_bracket;
                continue;
            }
            let mut k = after_bracket + 1;
            let mut depth = 1usize;
            let mut saw_close_paren = false;
            while k < bytes.len() && depth > 0 {
                match bytes[k] {
                    b'\\' if k + 1 < bytes.len() && bytes[k + 1].is_ascii() => k += 2,
                    b'(' => {
                        depth += 1;
                        k += 1;
                    }
                    b')' => {
                        saw_close_paren = true;
                        depth -= 1;
                        k += 1;
                    }
                    _ => k += 1,
                }
            }
            if depth == 0 {
                out.push_unescaped_label(&prompt[i + 1..j]);
                i = k;
                continue;
            }
            if !saw_close_paren {
                no_more_close_paren = true;
            }
            out.push_str(&prompt[i..=after_bracket]);
            i = after_bracket + 1;
            continue;
        }
        let Some(ch) = prompt[i..].chars().next() else {
            break;
        };
        out.push_char(ch);
        i += ch.len_utf8();
    }
    out.finish()
}

#[cfg(test)]
mod title_tests {
    use super::*;

    #[test]
    fn initial_title_strips_escaped_markdown_links() {
        let title =
            initial_title("检查 [serial\\_pair\\_probe.py](tools/serial_pair_probe.py) 的输出");
        assert_eq!(title, "检查 serial_pair_probe.py 的输出");
    }

    #[test]
    fn initial_title_handles_many_unclosed_brackets_and_parens_linearly() {
        let unclosed_brackets = "[".repeat(100_000);
        let title = initial_title(&unclosed_brackets);
        assert_eq!(title.chars().count(), MAX_INITIAL_TITLE_CHARS);
        assert!(title.ends_with('…'));

        let unclosed_parens = "[a](".repeat(25_000);
        let title = initial_title(&unclosed_parens);
        assert_eq!(title.chars().count(), MAX_INITIAL_TITLE_CHARS);
        assert!(title.ends_with('…'));
    }
}
