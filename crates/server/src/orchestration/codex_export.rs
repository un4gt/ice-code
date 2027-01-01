//! Copy a verified Codex conversation for use outside Ice. No Ice thread is created.
use super::{CODEX_INSTANCE, Orchestration};
use ice::orchestration::Thread;
use std::{io, path::PathBuf, sync::Arc};
use uuid::Uuid;

impl Orchestration {
    fn codex_export_source(
        &self,
        id: &str,
        expected_last_run_id: Uuid,
    ) -> io::Result<(Arc<Thread>, PathBuf)> {
        let store = self.lock()?;
        let thread = store
            .workspace
            .threads
            .get(id)
            .filter(|thread| !thread.is_side_chat() && !thread.is_subagent())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Conversation not found."))?;
        if thread.runs.last().map(|run| run.id) != Some(expected_last_run_id) {
            return Err(io::Error::other(
                "This conversation changed. Review the latest turn before exporting.",
            ));
        }
        if store.shutting_down
            || store.active.contains_key(&expected_last_run_id)
            || store.native_operations.contains(id)
        {
            return Err(io::Error::other(
                "The conversation is busy. Wait for it to finish before exporting.",
            ));
        }
        if !self
            .catalog
            .borrow()
            .get(&thread.model.instance_id)
            .is_some_and(|catalog| thread.can_export_codex_copy(catalog))
        {
            return Err(io::Error::other(
                "Choose an idle, unarchived Codex conversation with saved history, no active agents and no queued messages. Check that Codex is enabled for this project.",
            ));
        }
        let project = store
            .workspace
            .projects
            .get(&thread.project_id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Source project not found."))?;
        let cwd = thread
            .metadata
            .worktree_path
            .as_ref()
            .unwrap_or(&project.root);
        Ok((Arc::clone(thread), cwd.clone()))
    }

    pub(crate) async fn export_codex_copy(
        self: &Arc<Self>,
        id: &str,
        expected_last_run_id: Uuid,
    ) -> io::Result<(String, PathBuf)> {
        let (source, cwd) = self.codex_export_source(id, expected_last_run_id)?;
        let (native, turns) = native_history(&source)?;
        let last_turn = turns.last().ok_or_else(missing_history)?;
        // Never resume the source, borrow its parked connection, or attach Ice's MCP grant.
        let mut provider = self.codex_for_project(&source.project_id).await?;
        let result = async {
            provider.verify_export_history(native, &turns, &cwd).await?;
            let (current, directory) = self.codex_export_source(id, expected_last_run_id)?;
            if !Arc::ptr_eq(&source, &current) || directory != cwd {
                return Err(io::Error::other(
                    "The source conversation or its checkout changed. Try exporting again.",
                ));
            }
            let copy = provider
                .fork_thread(native, last_turn, &cwd, &source.model.model)
                .await?;
            if copy == native || Uuid::parse_str(&copy).is_err() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Codex did not confirm a new conversation ID.",
                ));
            }
            Ok(copy)
        }
        .await;
        // A live app-server owns the new conversation's writer until it exits.
        let closed = provider.shutdown().await;
        let copy = result?;
        closed?;
        Ok((copy, cwd))
    }
}

fn missing_history() -> io::Error {
    io::Error::other(
        "The latest turn has no verified Codex history. Check the original conversation and provider.",
    )
}

pub(super) fn native_history(thread: &Thread) -> io::Result<(&str, Vec<String>)> {
    let native = thread.native_id.as_deref().ok_or_else(missing_history)?;
    if Uuid::parse_str(native).is_err() {
        return Err(missing_history());
    }
    Ok((native, native_turn_ids(thread, native)))
}

pub(super) fn native_turn_ids(thread: &Thread, native: &str) -> Vec<String> {
    // A native fork keeps its parents' turn IDs. Those inherited turns must
    // also match Codex, but their original thread IDs can differ from ours.
    let mut turns = Vec::new();
    for (index, run) in thread.runs.iter().enumerate().rev() {
        if run.model.instance_id != CODEX_INSTANCE
            || (index >= thread.metadata.inherited_runs
                && run.provider_thread_id.as_deref() != Some(native))
        {
            break;
        }
        let Some(turn) = run
            .provider_turn_id
            .as_ref()
            .filter(|turn| !turn.is_empty())
        else {
            break;
        };
        turns.push(turn.clone());
        if run.fresh_context {
            break;
        }
    }
    turns.reverse();
    turns
}

#[cfg(test)]
mod tests {
    use super::*;
    use ice::orchestration::{ModelSelection, RunStatus, Workspace};

    #[test]
    fn inherited_turns_may_belong_to_a_parent_but_local_turns_must_match() -> io::Result<()> {
        let mut workspace = Workspace::default();
        workspace.add_project("p".into(), PathBuf::new(), "Project".into(), None)?;
        workspace.open_thread(
            "t".into(),
            "p".into(),
            "Fork".into(),
            ModelSelection {
                instance_id: CODEX_INSTANCE.into(),
                model: "test".into(),
            },
        )?;
        let thread = workspace.thread_mut("t")?;
        thread.native_id = Some(Uuid::new_v4().to_string());
        for turn in ["first", "last"] {
            thread.begin(turn.to_owned(), turn.to_owned(), None)?;
            let run = thread.runs.last_mut().ok_or_else(missing_history)?;
            run.provider_thread_id = thread.native_id.clone();
            run.provider_turn_id = Some(turn.to_owned());
            run.finish(RunStatus::Completed, None);
        }
        thread.runs[0].provider_thread_id = Some(Uuid::new_v4().to_string());
        assert_eq!(native_history(thread)?.1, ["last"]);
        thread.metadata.inherited_runs = 1;
        assert_eq!(native_history(thread)?.1, ["first", "last"]);
        thread.runs[1].fresh_context = true;
        assert_eq!(native_history(thread)?.1, ["last"]);
        thread.runs[1].provider_thread_id = Some(Uuid::new_v4().to_string());
        assert!(native_history(thread)?.1.is_empty());
        Ok(())
    }
}
