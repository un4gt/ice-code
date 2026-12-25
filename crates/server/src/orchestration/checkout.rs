use std::{io, sync::Arc};

use ice::{client::WorkspaceStrategy, environment::ThreadEnvironmentMode, orchestration::Thread};

use super::{NewThread, Orchestration, Prompt};
use crate::{local::repository, mcp::worktrees};

impl Orchestration {
    // Git runs outside the workspace lock. Publish the checkout and first prompt
    // together so a failed or racing launch can never run in the project root.
    pub(crate) fn launch_thread(
        self: &Arc<Self>,
        mut thread: NewThread,
        prompt: Option<Prompt>,
        strategy: Option<WorkspaceStrategy>,
    ) -> io::Result<(Thread, u64)> {
        let (root, mode, preferences, existing) = self.read(|workspace| {
            let project = workspace
                .projects
                .get(&thread.project_id)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Project does not exist"))?;
            let preferences = &workspace.environment_preferences;
            let mode = project
                .default_thread_env_mode
                .or(preferences.default_thread_env_mode);
            let existing = workspace
                .threads
                .get(&thread.id)
                .map(|existing| (existing.clone(), workspace.sequence));
            Ok::<_, io::Error>((project.root.clone(), mode, preferences.clone(), existing))
        })??;
        if let Some((existing, sequence)) = existing {
            if existing.project_id == thread.project_id
                && prompt.as_ref().is_some_and(|prompt| {
                    existing.runs.iter().any(|run| run.message_id == prompt.id)
                })
            {
                return Ok((existing.as_ref().clone(), sequence));
            }
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "Thread ID is already in use",
            ));
        }
        let strategy = match strategy {
            Some(WorkspaceStrategy::ExistingWorktree { .. }) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Select the project folder or create a new worktree.",
                ));
            }
            Some(strategy @ WorkspaceStrategy::Worktree { .. }) => strategy,
            None if mode == Some(ThreadEnvironmentMode::Worktree) => WorkspaceStrategy::worktree(
                repository::current_branch(&root).unwrap_or_else(|| "HEAD".into()),
                None,
            ),
            _ => WorkspaceStrategy::Root { branch: None },
        };
        if matches!(strategy, WorkspaceStrategy::Worktree { .. }) {
            self.validate_model(&thread.model, Some(&thread.project_id))?;
            if let Some(prompt) = &prompt {
                self.validate_options(&thread.model, &prompt.options)?;
            }
        }
        let checkout = worktrees::prepare(&root, self.userdata(), strategy, &preferences)?;
        thread.branch.clone_from(&checkout.branch);
        let id = thread.id.clone();
        let project_id = thread.project_id.clone();
        let result = self.open_thread_with(thread, prompt, |workspace, created| {
            if !created
                || workspace
                    .projects
                    .get(&project_id)
                    .is_none_or(|project| project.root != root)
            {
                return Err(io::Error::other(
                    "The project or thread changed while preparing the workspace. Try again.",
                ));
            }
            workspace
                .thread_mut(&id)?
                .metadata
                .worktree_path
                .clone_from(&checkout.path);
            Ok(())
        })?;
        checkout.keep();
        Ok(result)
    }
}
