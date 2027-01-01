//! Transfer one writer in the thread's own environment. Each operation runs
//! independently of its RPC client so a lost response cannot strand a reservation.
use super::{Orchestration, Store, codex_export::native_history};
use ice::{
    client::NativeHandoff,
    orchestration::{Thread, timestamp},
};
use ice_provider::handoff::{NativeHistory, NativeSessionHandoff};
use std::{io, sync::Arc};
use tracing::Instrument;
use uuid::Uuid;

struct Plan {
    thread: Arc<Thread>,
    target: NativeHandoff,
    turns: Vec<String>,
}

impl Plan {
    fn history(&self) -> NativeHistory<'_> {
        NativeHistory {
            native_id: &self.target.native_id,
            cwd: &self.target.cwd,
            turns: &self.turns,
        }
    }
}

enum Action {
    Release { expected_last_run_id: Uuid },
    Reclaim { handoff_id: Uuid },
}

fn changed() -> io::Error {
    io::Error::other(
        "This conversation or handoff changed. Refresh the original thread and try again.",
    )
}

impl Orchestration {
    fn handoff_plan(&self, store: &Store, id: &str, action: Action) -> io::Result<Plan> {
        let thread = store.workspace.threads.get(id).ok_or_else(changed)?;
        let last = thread.runs.last().ok_or_else(changed)?;
        let handoff_id = match action {
            Action::Release {
                expected_last_run_id,
            } if last.id == expected_last_run_id => thread
                .metadata
                .native_handoff_id
                .unwrap_or_else(Uuid::new_v4),
            Action::Reclaim { handoff_id }
                if thread.metadata.native_handoff_id == Some(handoff_id) =>
            {
                handoff_id
            }
            _ => return Err(changed()),
        };
        if store.shutting_down
            || store.native_operations.contains(id)
            || store.active.contains_key(&last.id)
        {
            return Err(io::Error::other(
                "This conversation is busy. Wait for the current operation to finish.",
            ));
        }
        if !self
            .catalog
            .borrow()
            .get(&thread.model.instance_id)
            .is_some_and(|catalog| thread.can_sync_native(catalog))
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Choose an idle, unarchived Codex conversation with saved history and no pending approvals, questions, queued messages or active agents. Check that Codex is enabled for this project.",
            ));
        }
        let project = store
            .workspace
            .projects
            .get(&thread.project_id)
            .filter(|p| p.archived_at.is_none())
            .ok_or_else(changed)?;
        let cwd = thread
            .metadata
            .worktree_path
            .as_ref()
            .unwrap_or(&project.root)
            .clone();
        let (native, turns) = native_history(thread)?;
        if turns.is_empty() || last.provider_turn_id.as_ref() != turns.last() {
            return Err(changed());
        }
        Ok(Plan {
            thread: Arc::clone(thread),
            target: NativeHandoff {
                native_id: native.to_owned(),
                cwd,
                handoff_id,
            },
            turns,
        })
    }

    pub(super) fn finish_native_operation(
        &self,
        id: &str,
    ) -> io::Result<std::sync::MutexGuard<'_, Store>> {
        let mut store = self.lock()?;
        store.native_operations.remove(id);
        if store.shutting_down {
            self.changes.send_modify(|_| {});
        }
        Ok(store)
    }

    pub(crate) async fn release_native(
        self: &Arc<Self>,
        id: String,
        expected_last_run_id: Uuid,
    ) -> io::Result<NativeHandoff> {
        let service = Arc::clone(self);
        self.runtime
            .spawn(async move {
                let (plan, idle) = {
                    let mut store = service.lock()?;
                    let plan = service.handoff_plan(
                        &store,
                        &id,
                        Action::Release {
                            expected_last_run_id,
                        },
                    )?;
                    if plan.thread.metadata.native_handoff_id.is_some() {
                        // Also lets a client recover the command after losing the first reply.
                        return Ok(plan.target);
                    }
                    store.native_operations.insert(id.clone());
                    (plan, store.idle_codex.remove(&id))
                };
                let result = async {
                    let provider = match idle {
                        Some(idle) => idle.take(),
                        None => service.codex_for_project(&plan.thread.project_id).await?,
                    };
                    provider
                        .release(plan.history())
                        .instrument(tracing::info_span!(
                            "provider_close", driver = "codex", thread_id = %id,
                            run_id = %expected_last_run_id, reason = "native_handoff"
                        ))
                        .await
                }
                .await;
                let mut store = service.finish_native_operation(&id)?;
                result?;
                let mut draft = store.workspace.clone();
                let thread = draft.thread_mut(&id)?;
                thread.metadata.native_handoff_id = Some(plan.target.handoff_id);
                thread.updated_at = timestamp();
                service.commit(&mut store, draft)?;
                Ok(plan.target)
            })
            .await
            .map_err(io::Error::other)?
    }

    pub(crate) async fn reclaim_native(
        self: &Arc<Self>,
        id: String,
        handoff_id: Uuid,
    ) -> io::Result<usize> {
        let service = Arc::clone(self);
        self.runtime
            .spawn(async move {
                let plan = {
                    let mut store = service.lock()?;
                    let plan = service.handoff_plan(&store, &id, Action::Reclaim { handoff_id })?;
                    store.native_operations.insert(id.clone());
                    plan
                };
                let mut provider = None;
                let result = async {
                    let environment = service.project_environment(&plan.thread.project_id)?;
                    let revision = crate::provider::discovery::revision();
                    let connection = service
                        .connect_project_codex(&service.codex_executable(), environment.as_deref())
                        .await?;
                    let turns = provider.insert(connection).reclaim(plan.history()).await?;
                    Ok::<_, io::Error>((turns, environment, revision))
                }
                .await;
                let saved = (|| {
                    let mut store = service.finish_native_operation(&id)?;
                    let (turns, environment, revision) = result?;
                    let mut draft = store.workspace.clone();
                    let thread = draft.thread_mut(&id)?;
                    let added = turns.len();
                    crate::agent_sessions::append_native_turns(thread, turns)?;
                    thread.metadata.native_handoff_id = None;
                    thread.updated_at = timestamp();
                    let latest = thread.runs.last().ok_or_else(changed)?.id;
                    service.commit(&mut store, draft)?;
                    // Keep ownership until the next turn or the normal idle timeout.
                    if !store.shutting_down
                        && let Some(connection) = provider.take()
                    {
                        service.keep_codex(
                            &mut store,
                            &id,
                            latest,
                            connection,
                            environment,
                            revision,
                        );
                    }
                    Ok(added)
                })();
                if let Some(connection) = provider {
                    let _ = connection.shutdown().await;
                }
                saved
            })
            .await
            .map_err(io::Error::other)?
    }
}
