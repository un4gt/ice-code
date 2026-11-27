use std::{io, sync::Arc, time::Duration};

use tokio::{
    sync::{mpsc, watch},
    task::AbortHandle,
    time::{Instant, sleep_until, timeout},
};
use uuid::Uuid;

use super::{Job, Orchestration, RunControl};
use crate::{
    mcp::Grant,
    provider::{Codex, Provider, ThreadRequest, TurnStatus},
};

const IDLE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const REATTACH_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) struct Idle {
    run_id: Uuid,
    codex: Codex,
    deadline: Instant,
    timer: AbortHandle,
}

impl Idle {
    pub(super) async fn close(self) {
        let _ = self.take().shutdown().await;
    }

    fn take(self) -> Codex {
        self.timer.abort();
        self.codex
    }
}

impl Orchestration {
    pub(super) async fn run_codex(
        self: &Arc<Self>,
        job: &Job,
        stop: &mut watch::Receiver<bool>,
        commands: &mut mpsc::UnboundedReceiver<RunControl>,
    ) -> io::Result<TurnStatus> {
        if *stop.borrow() {
            return Ok(TurnStatus::Interrupted);
        }
        let grant = if job.side_chat.is_none() {
            Some(self.grant_mcp(job)?)
        } else {
            None
        };
        let (mut codex, native_id) = tokio::select! {
            biased;
            _ = stop.changed() => return Ok(TurnStatus::Interrupted),
            result = self.open_for_job(job, grant.as_ref()) => result?,
        };
        let outcome = self.run(&mut codex, &native_id, job, stop, commands).await;
        drop(grant);
        let mut connection = Some(codex);
        if matches!(outcome, Ok(TurnStatus::Completed | TurnStatus::Interrupted))
            && job.side_chat.is_none()
        {
            self.park_provider(job, &mut connection);
        }
        if let Some(codex) = connection {
            let _ = codex.shutdown().await;
        }
        outcome
    }

    async fn open_for_job(&self, job: &Job, grant: Option<&Grant>) -> io::Result<(Codex, String)> {
        let request = || match &job.native_id {
            Some(thread_id) => ThreadRequest::Resume { thread_id },
            None => ThreadRequest::New {
                cwd: &job.directory,
                model: Some(&job.model),
            },
        };
        let idle = self.lock()?.idle_codex.remove(&job.thread_id);
        if let Some(idle) = idle {
            let expired = idle.deadline <= Instant::now();
            let mut codex = idle.take();
            if !expired
                && job.native_id.is_some()
                && let Some(grant) = grant
                && let Ok(Ok(native_id)) = timeout(REATTACH_TIMEOUT, async {
                    codex.detach_thread().await?;
                    codex.enable_ice_tools(grant.url(), grant.authorization());
                    let id = codex.open_thread(request()).await?;
                    if !grant.wait_for_initialize().await {
                        return Err(io::Error::other(
                            "Codex did not initialize the new MCP grant",
                        ));
                    }
                    Ok::<_, io::Error>(id)
                })
                .await
            {
                return Ok((codex, native_id));
            }
            // The next turn has not been submitted, so a fresh connection can safely resume it.
            let _ = codex.shutdown().await;
        }
        let mut codex = if let Some(context) = &job.side_chat {
            Codex::connect_side_chat(
                &self.codex_executable(),
                self.userdata(),
                &job.directory,
                context.clone(),
            )
            .await?
        } else {
            Codex::connect(self.codex_executable()).await?
        };
        if let Some(grant) = grant {
            codex.enable_ice_tools(grant.url(), grant.authorization());
        }
        match codex.open_thread(request()).await {
            Ok(id) => Ok((codex, id)),
            Err(error) => {
                let _ = codex.shutdown().await;
                Err(error)
            }
        }
    }

    fn park_provider(self: &Arc<Self>, job: &Job, connection: &mut Option<Codex>) {
        let Ok(mut store) = self.lock() else {
            return;
        };
        if store.shutting_down
            || store
                .workspace
                .threads
                .get(&job.thread_id)
                .is_none_or(|thread| thread.metadata.archived_at.is_some())
        {
            return;
        }
        let Some(codex) = connection.take() else {
            return;
        };
        let deadline = Instant::now() + IDLE_TIMEOUT;
        let service = Arc::downgrade(self);
        let id = job.thread_id.clone();
        let run_id = job.id;
        let timer = self
            .runtime
            .spawn(async move {
                sleep_until(deadline).await;
                let idle = service.upgrade().and_then(|service| {
                    let mut store = service.lock().ok()?;
                    if store
                        .idle_codex
                        .get(&id)
                        .is_some_and(|idle| idle.run_id == run_id)
                    {
                        store.idle_codex.remove(&id)
                    } else {
                        None
                    }
                });
                if let Some(idle) = idle {
                    let _ = idle.codex.shutdown().await;
                }
            })
            .abort_handle();
        if let Some(previous) = store.idle_codex.insert(
            job.thread_id.clone(),
            Idle {
                run_id,
                codex,
                deadline,
                timer,
            },
        ) {
            self.runtime.spawn(previous.close());
        }
    }
}
