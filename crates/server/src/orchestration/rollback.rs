//! Only an exact suffix of the active native conversation is reversible.
//! The separate fork path can use portable history. Rollback never can.
use super::{CODEX_INSTANCE, Orchestration, ProviderDriver, codex_export::native_turn_ids};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ice::{
    client::RollbackTarget,
    orchestration::{NativeRollback, SubagentStatus, Thread, Workspace, timestamp},
};
use ring::digest::{Context, SHA256};
use std::{io, sync::Arc};

mod recovery;

// Keep metadata bounded even for long conversations. Length framing preserves
// ID boundaries. Only ordered identifiers are hashed, never prompts or replies.
fn fingerprint(turns: &[String]) -> String {
    let mut hash = Context::new(&SHA256);
    for turn in turns {
        hash.update(&(turn.len() as u64).to_be_bytes());
        hash.update(turn.as_bytes());
    }
    URL_SAFE_NO_PAD.encode(hash.finish())
}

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
        let result = self.execute_rollback(id, target, &plan).await;
        let store = self.finish_native_operation(id)?;
        if store.pending_rollbacks.contains(id) {
            tracing::warn!(thread_id = id, kind = ?result.as_ref().err().map(io::Error::kind), "Codex revert awaiting history verification");
            return Err(io::Error::other(
                "Could not verify or save this revert. Only this conversation is read-only. Check Codex and disk access, then restart this environment's server to verify its history.",
            ));
        }
        result
    }

    async fn execute_rollback(
        &self,
        id: &str,
        target: RollbackTarget,
        plan: &Plan,
    ) -> io::Result<u64> {
        let mut provider = self.codex_for_project(&plan.project).await?;
        let reply = async {
            let prepared = provider.prepare_revert(&plan.native, &plan.turns).await?;
            self.record_rollback(id, target, plan, prepared.original(), prepared.retained())?;
            prepared.apply().await
        }
        .await;
        // A timed-out connection may still have a request in flight. Stop the
        // writer before looking at the durable result from a fresh connection.
        let closed = provider.shutdown().await;
        if !self.lock()?.pending_rollbacks.contains(id) {
            // Preparation or the intent transaction failed before thread/revert.
            reply?;
            return Err(io::Error::other("No pending Codex revert was found."));
        }
        closed?;
        if let Err(error) = &reply {
            tracing::warn!(thread_id = id, kind = ?error.kind(), "verifying uncertain Codex revert");
        }
        match self.verify_rollback(id, false).await? {
            recovery::Outcome::Reverted(sequence) => Ok(sequence),
            recovery::Outcome::Unchanged => {
                reply?;
                Err(io::Error::other(
                    "Codex kept the original history. No messages were removed.",
                ))
            }
        }
    }

    fn record_rollback(
        &self,
        id: &str,
        target: RollbackTarget,
        plan: &Plan,
        original: &[String],
        retained: &[String],
    ) -> io::Result<()> {
        let mut store = self.lock()?;
        if store.shutting_down || !store.native_operations.contains(id) {
            return Err(io::Error::other(
                "The revert was cancelled before changing Codex history.",
            ));
        }
        let mut draft = store.workspace.clone();
        let thread = draft.thread_mut(id)?;
        if !original.ends_with(&native_turn_ids(thread, &plan.native)) {
            return Err(io::Error::other(
                "Earlier Codex turns no longer match this conversation. No messages were removed.",
            ));
        }
        thread.metadata.native_rollback = Some(Box::new(NativeRollback {
            target,
            native_id: plan.native.clone(),
            original: fingerprint(original),
            retained: fingerprint(retained),
        }));
        // All original runs and attachments remain in the committed workspace.
        self.commit_reserved(&mut store, draft, Some(id))?;
        store.pending_rollbacks.insert(id.to_owned());
        tracing::info!(thread_id = id, "recorded Codex revert intent");
        Ok(())
    }
}

#[cfg(test)]
mod tests;
