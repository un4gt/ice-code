//! Recovery only reads Codex history. It never retries a destructive RPC.
use super::{NativeRollback, Orchestration, Workspace, fingerprint, io, plan, timestamp};
use crate::orchestration::transfer;
use futures_util::{StreamExt, stream};
use ice::orchestration::ContextTransfer;
use std::{collections::HashSet, sync::Arc};
use uuid::Uuid;

pub(super) enum Outcome {
    Unchanged,
    Reverted(u64),
}

impl Orchestration {
    pub(in crate::orchestration) fn recover_rollbacks(self: &Arc<Self>, pending: HashSet<String>) {
        if pending.is_empty() {
            return;
        }
        let service = Arc::downgrade(self);
        self.runtime.spawn(async move {
            stream::iter(pending).for_each_concurrent(2, |id| {
                let service = service.upgrade();
                async move {
                    let Some(service) = service else { return };
                    if let Err(error) = service.verify_rollback(&id, true).await {
                        tracing::warn!(thread_id = id, kind = ?error.kind(), "Codex revert unresolved, conversation remains read-only");
                    }
                }
            }).await;
        });
    }

    pub(super) async fn verify_rollback(&self, id: &str, startup: bool) -> io::Result<Outcome> {
        let (project, intent) = {
            let store = self.lock()?;
            let thread = store.workspace.threads.summary(id).ok_or_else(changed)?;
            let intent = thread
                .metadata
                .native_rollback
                .as_deref()
                .ok_or_else(changed)?;
            if (startup && store.shutting_down)
                || !self.rollback_provider_enabled(&thread.project_id)
            {
                return Err(io::Error::other(
                    "Codex is unavailable for revert verification.",
                ));
            }
            (thread.project_id.clone(), intent.clone())
        };
        let mut provider = self.codex_for_project(&project).await?;
        let result = provider.rollback_history(&intent.native_id).await;
        let _ = provider.shutdown().await;
        self.reconcile_rollback(id, &intent, result?, startup)
    }

    pub(super) fn reconcile_rollback(
        &self,
        id: &str,
        intent: &NativeRollback,
        mut history: Vec<String>,
        startup: bool,
    ) -> io::Result<Outcome> {
        let mut store = self.lock()?;
        let mut draft = store.workspace.clone();
        let thread = draft.thread_mut(id)?;
        if thread.metadata.native_rollback.as_deref() != Some(intent)
            || thread.native_id.as_ref() != Some(&intent.native_id)
        {
            return Err(changed());
        }
        // Clear the marker only on this private draft. Revalidate both Ice run
        // boundaries and the native suffix against the durable pre-image.
        thread.metadata.native_rollback = None;
        let plan = plan(&draft, id, intent.target)?;
        let actual = fingerprint(&history);
        let reverted = if actual == intent.original && history.ends_with(&plan.turns) {
            false
        } else if actual == intent.retained {
            history.extend(plan.turns);
            if fingerprint(&history) != intent.original {
                return Err(changed());
            }
            if startup {
                preserve_interrupted_edit(&mut draft, id)?;
            }
            let thread = draft.thread_mut(id)?;
            thread.runs.truncate(plan.keep);
            thread.updated_at = timestamp();
            true
        } else {
            return Err(changed());
        };

        // A failed SQLite transaction leaves both the old runs and the intent
        // visible. Never release the reservation before publication succeeds.
        let sequence = self.commit_reserved(&mut store, draft, Some(id))?;
        store.pending_rollbacks.remove(id);
        tracing::info!(
            thread_id = id,
            startup,
            reverted,
            "verified Codex revert history"
        );
        Ok(if reverted {
            Outcome::Reverted(sequence)
        } else {
            Outcome::Unchanged
        })
    }
}

fn changed() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "The conversation does not match the pending revert.",
    )
}

// After restart there is no live composer to receive the prompt and files.
// Keep the original Ice transcript as an independent portable conversation in
// the same transaction. Never silently rebind the original Codex session.
fn preserve_interrupted_edit(workspace: &mut Workspace, id: &str) -> io::Result<()> {
    let source = workspace
        .threads
        .try_get(id)?
        .cloned()
        .ok_or_else(changed)?;
    let copy = Uuid::new_v4().to_string();
    workspace.open_thread(
        copy.clone(),
        source.project_id.clone(),
        format!("{} · Before revert", source.title),
        source.model.clone(),
    )?;
    let saved = workspace.thread_mut(&copy)?;
    saved.branch.clone_from(&source.branch);
    saved
        .metadata
        .worktree_path
        .clone_from(&source.metadata.worktree_path);
    saved.metadata.model_options = Some(transfer::thread_options(&source));
    saved.metadata.inherited_runs = source.runs.len();
    saved.metadata.parent_thread = Some(id.to_owned());
    saved.runs.clone_from(&source.runs);
    workspace.context_transfers.push(ContextTransfer {
        id: Uuid::new_v4(),
        source_thread: id.to_owned(),
        target_thread: copy,
        status: "resolved_portable".into(),
        context: Some(transfer::portable_context(&source, &source.runs)),
    });
    Ok(())
}
