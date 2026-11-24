//! Typed in-process access to the same application service used by Actix.

use std::{fmt, fs, io, path::Path, sync::Arc};

use t3coder_core::{
    orchestration::{ModelSelection, Project, Workspace},
    workspace,
};
use tokio::sync::watch;
use uuid::Uuid;

use crate::orchestration::{CODEX_INSTANCE, NewThread, Orchestration, Prompt};

pub use crate::orchestration::ProviderCatalog;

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

    pub fn workspace_changes(&self) -> watch::Receiver<u64> {
        self.0.subscribe()
    }

    pub fn providers(&self) -> watch::Receiver<ProviderCatalog> {
        self.0.catalog.subscribe()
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
        let title: String = text
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(72)
            .collect();
        let mut prompt = Prompt {
            id: Uuid::new_v4().to_string(),
            text,
            model: None,
        };
        if let Some(thread_id) = thread_id {
            prompt.model = Some(model);
            self.0.send(&thread_id, prompt)?;
            return Ok(thread_id);
        }
        let id = Uuid::new_v4().to_string();
        let (thread, _) = self.0.open_thread(
            NewThread {
                id,
                project_id,
                title,
                model,
            },
            Some(prompt),
        )?;
        Ok(thread.id)
    }

    pub fn interrupt(&self, thread_id: &str, run: Uuid) -> io::Result<()> {
        self.0.interrupt(thread_id, run).map(|_| ())
    }

    pub async fn shutdown(&self) {
        self.0.shutdown().await;
    }
}
