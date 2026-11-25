//! Typed in-process access to the same application service used by Actix.

use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

use t3coder_core::{
    environment::EnvironmentIdentity,
    orchestration::{ModelSelection, Project, Subagent, ThreadMutation, TurnOptions, Workspace},
    workspace,
};
use time::OffsetDateTime;
use tokio::sync::watch;
use uuid::Uuid;

use crate::orchestration::{CODEX_INSTANCE, NewThread, Orchestration, Prompt};

pub use crate::orchestration::ProviderCatalog;

mod editors;
mod repository;
mod terminal;

pub use crate::terminal::Attachment as TerminalAttachment;
pub use editors::{Editor, installed_editors};
pub use repository::{Branch, Comparison, FileChange, Repository, RepositoryAction};

pub struct MessageTarget {
    pub project_id: String,
    pub thread_id: Option<String>,
    pub draft_id: Option<String>,
}

#[derive(Clone)]
pub struct Session(Arc<Orchestration>);

impl fmt::Debug for Session {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Session").finish_non_exhaustive()
    }
}

impl Session {
    /// Open the service in the calling Tokio runtime. A data directory has one owner.
    pub fn open(userdata: &Path) -> io::Result<Self> {
        fs::create_dir_all(userdata)?;
        let orchestration = Orchestration::open(userdata)?;
        orchestration.probe();
        Ok(Self(orchestration))
    }

    pub fn snapshot(&self) -> io::Result<Workspace> {
        self.0.read(Clone::clone)
    }

    pub fn environment(&self) -> &EnvironmentIdentity {
        self.0.environment()
    }

    pub fn workspace_changes(&self) -> watch::Receiver<u64> {
        self.0.subscribe()
    }

    pub fn providers(&self) -> watch::Receiver<ProviderCatalog> {
        self.0.catalog.subscribe()
    }

    pub async fn previous_subagents(&self, thread_id: &str) -> io::Result<Vec<Subagent>> {
        self.0.previous_subagents(thread_id).await
    }

    pub async fn refresh_providers(&self) {
        self.0.refresh_catalog().await;
    }

    pub fn open_project(&self, path: &Path, cwd: &Path) -> io::Result<Project> {
        let root = workspace::open_directory(path, cwd, false)?;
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
        let (project, _) = self.0.edit(|state| {
            if let Some(project) = state.projects.values().find(matches_root) {
                return Ok(project.clone());
            }
            state.add_project(Uuid::new_v4().to_string(), root.clone(), title, None)
        })?;
        Ok(project)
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
        let mut prompt = Prompt {
            id: Uuid::new_v4().to_string(),
            text,
            model: None,
            options,
        };
        if let Some(thread_id) = target.thread_id {
            prompt.model = Some(model);
            self.0.send(&thread_id, prompt)?;
            return Ok(thread_id);
        }
        let title = initial_title(&prompt.text);
        let branch = self.project_branch(&target.project_id)?;
        let id = target
            .draft_id
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let (thread, _) = self.0.open_thread(
            NewThread {
                id,
                project_id: target.project_id,
                title,
                model,
                branch,
            },
            Some(prompt),
        )?;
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
        self.0.edit(|workspace| {
            workspace.mutate_thread(thread_id, mutation, OffsetDateTime::now_utc())
        })?;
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
            let active_run = self.0.read(|workspace| {
                workspace.threads.get(thread_id).map(|thread| {
                    thread
                        .runs
                        .last()
                        .filter(|run| run.status.is_active())
                        .map(|run| run.id)
                })
            })?;
            match active_run {
                Some(Some(run)) => self.interrupt(thread_id, run)?,
                Some(None) => {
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
                None => {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        "Thread does not exist",
                    ));
                }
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

    pub async fn shutdown(&self) {
        self.0.shutdown().await;
    }
}

fn initial_title(prompt: &str) -> String {
    let normalized = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.is_empty() {
        return "New thread".into();
    }
    let mut chars = normalized.chars();
    let mut title: String = chars.by_ref().take(72).collect();
    if chars.next().is_some() {
        title.pop();
        title.push('…');
    }
    title
}
