//! Only an exact suffix of the active native conversation is reversible.
//! The separate fork path can use portable history. Rollback never can.
use super::{CODEX_INSTANCE, Orchestration, ProviderDriver};
use ice::{
    client::RollbackTarget,
    orchestration::{SubagentStatus, Thread, Workspace, timestamp},
};
use std::{io, sync::Arc};

pub(crate) fn first_candidate(thread: &Thread) -> usize {
    let reversible = thread
        .local_runs()
        .iter()
        .rev()
        .take_while(|run| reversible_run(thread, run));
    thread.runs.len() - reversible.count()
}

pub(super) fn reversible_run(thread: &Thread, run: &ice::orchestration::Run) -> bool {
    let Some(native) = thread.native_id.as_deref().filter(|id| !id.is_empty()) else {
        return false;
    };
    if !thread.can_edit_history()
        || !thread.queued.is_empty()
        || thread.model.instance_id != CODEX_INSTANCE
        || thread.subagents.iter().any(|agent| {
            matches!(
                agent.status,
                SubagentStatus::Pending | SubagentStatus::Running
            )
        })
    {
        return false;
    }
    run.has_editable_prompt()
        && run.model.instance_id == CODEX_INSTANCE
        && run.provider_thread_id.as_deref() == Some(native)
        && run
            .provider_turn_id
            .as_deref()
            .is_some_and(|turn| !turn.is_empty())
        && run.restart_of.is_none()
}

struct Plan {
    project: String,
    native: String,
    turns: Vec<String>,
    keep: usize,
}

fn plan(workspace: &Workspace, id: &str, target: RollbackTarget) -> io::Result<Plan> {
    let changed = || {
        io::Error::other(
            "This conversation changed or cannot be reverted. Select the message again or edit in a new conversation.",
        )
    };
    let thread = workspace.threads.get(id).ok_or_else(changed)?;
    if thread.runs.last().map(|run| run.id) != Some(target.expected_last_run_id) {
        return Err(changed());
    }
    let keep = thread
        .runs
        .iter()
        .position(|run| run.id == target.before_run_id)
        .filter(|index| *index >= first_candidate(thread))
        .ok_or_else(changed)?;
    let native = thread.native_id.clone().ok_or_else(changed)?;
    let turns = thread.runs[keep..]
        .iter()
        .map(|run| run.provider_turn_id.clone().ok_or_else(changed))
        .collect::<io::Result<Vec<_>>>()?;
    Ok(Plan {
        project: thread.project_id.clone(),
        native,
        turns,
        keep,
    })
}

impl Orchestration {
    fn rollback_provider_enabled(&self, project: &str) -> bool {
        self.catalog
            .borrow()
            .get(CODEX_INSTANCE)
            .is_some_and(|catalog| {
                catalog.driver == ProviderDriver::Codex && catalog.enabled_for(Some(project))
            })
    }

    pub(crate) async fn can_rollback(&self, id: &str, target: RollbackTarget) -> io::Result<bool> {
        let Ok(plan) = self.read(|workspace| plan(workspace, id, target))? else {
            return Ok(false);
        };
        if !self.rollback_provider_enabled(&plan.project) {
            return Ok(false);
        }
        let mut provider = self.codex_for_project(&plan.project).await?;
        let result = provider.can_revert(&plan.native).await;
        let _ = provider.shutdown().await;
        result
    }

    pub(crate) async fn rollback(
        self: &Arc<Self>,
        id: &str,
        target: RollbackTarget,
    ) -> io::Result<u64> {
        // A disconnected RPC must not cancel the local commit after Codex has reverted.
        let service = Arc::clone(self);
        let id = id.to_owned();
        self.runtime
            .spawn(async move { service.rollback_inner(&id, target).await })
            .await
            .map_err(io::Error::other)?
    }

    async fn rollback_inner(&self, id: &str, target: RollbackTarget) -> io::Result<u64> {
        let (plan, idle) = {
            let mut store = self.lock()?;
            let plan = plan(&store.workspace, id, target)?;
            if !self.rollback_provider_enabled(&plan.project) {
                return Err(io::Error::other("Codex is disabled for this project."));
            }
            if store.shutting_down
                || store.active.contains_key(&target.expected_last_run_id)
                || !store.native_operations.insert(id.to_owned())
            {
                return Err(io::Error::other(
                    "The conversation is busy. Wait for it to finish.",
                ));
            }
            (plan, store.idle_codex.remove(id))
        };
        if let Some(idle) = idle {
            idle.close(id.to_owned(), "rollback").await;
        }
        let result = async {
            let mut provider = self.codex_for_project(&plan.project).await?;
            let outcome = provider.revert(&plan.native, &plan.turns).await;
            let _ = provider.shutdown().await;
            outcome
        }
        .await;
        let mut store = self.lock()?;
        store.native_operations.remove(id);
        if store.shutting_down {
            self.changes.send_modify(|_| {});
        }
        result?;
        let mut workspace = store.workspace.clone();
        let thread = workspace.thread_mut(id)?;
        thread.runs.truncate(plan.keep);
        thread.updated_at = timestamp();
        // Do not touch the checkout, native thread ID, sibling forks or attachment files.
        self.commit(&mut store, workspace).map_err(|error| {
            io::Error::other(format!("Codex reverted the conversation but ICE Code could not save its updated history. Do not send another message until it is synchronized. {error}"))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ice::orchestration::{ModelSelection, QueuedRun, RunStatus};

    #[tokio::test]
    async fn rollback_requires_the_confirmed_native_suffix_and_reserves_only_its_thread()
    -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let service = Orchestration::open(temp.path())?;
        let (target, _) = service.edit(|workspace| {
            workspace.add_project("p".into(), temp.path().into(), "Test".into(), None)?;
            let model = ModelSelection {
                instance_id: CODEX_INSTANCE.into(),
                model: "test".into(),
            };
            for id in ["t", "other"] {
                workspace.open_thread(id.into(), "p".into(), id.into(), model.clone())?;
            }
            let thread = workspace.thread_mut("t")?;
            thread.native_id = Some("native".into());
            for id in ["one", "two"] {
                thread.begin(id.into(), id.into(), None)?;
                let run = thread
                    .runs
                    .last_mut()
                    .ok_or_else(|| io::Error::other("missing run"))?;
                run.provider_thread_id = thread.native_id.clone();
                run.provider_turn_id = Some(id.into());
                run.finish(RunStatus::Completed, None);
            }
            Ok(RollbackTarget {
                before_run_id: thread.runs[0].id,
                expected_last_run_id: thread.runs[1].id,
            })
        })?;
        let mut workspace = service.read(Clone::clone)?;
        assert_eq!(plan(&workspace, "t", target)?.turns, ["one", "two"]);
        let thread = workspace.thread_mut("t")?;
        thread.metadata.inherited_runs = 1;
        assert!(plan(&workspace, "t", target).is_err());
        let thread = workspace.thread_mut("t")?;
        thread.metadata.inherited_runs = 0;
        thread.queued.push(QueuedRun {
            run: thread.runs[1].clone(),
            fresh_context: false,
        });
        assert!(plan(&workspace, "t", target).is_err());
        let thread = workspace.thread_mut("t")?;
        thread.queued.clear();
        thread.runs[1].provider_thread_id = Some("different".into());
        assert!(plan(&workspace, "t", target).is_err());

        service.lock()?.native_operations.insert("t".into());
        let append =
            |ws: &mut Workspace| ws.thread_mut("t")?.begin("new".into(), "new".into(), None);
        assert!(service.edit(append).is_err());
        service.edit(|ws| {
            ws.thread_mut("other")?.title = "still editable".into();
            Ok(())
        })?;
        service.lock()?.native_operations.remove("t");
        service.edit(append)?;
        assert!(service.rollback("t", target).await.is_err());
        assert_eq!(service.read(|ws| ws.threads["t"].runs.len())?, 3);
        service.shutdown().await;
        Ok(())
    }
}
