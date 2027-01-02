use std::{io, sync::Arc, time::Duration};

use ice::provider::{ProviderDriver, mcp_environment::McpEnvironment};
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
    discovery_revision: u64,
    environment: Option<Arc<McpEnvironment>>,
    run_id: Uuid,
    codex: Codex,
    deadline: Instant,
    timer: AbortHandle,
}

impl Idle {
    pub(super) async fn close(self, thread_id: String, reason: &'static str) {
        let owner = self.run_id;
        close_codex(self.take(), &thread_id, owner, reason).await;
    }

    pub(super) fn take(self) -> Codex {
        self.timer.abort();
        self.codex
    }
}

// Timer and eviction tasks do not inherit the span of the turn that parked the process.
#[tracing::instrument(name = "provider_close", skip_all, fields(driver = "codex", %thread_id, %run_id, %reason))]
async fn close_codex(codex: Codex, thread_id: &str, run_id: Uuid, reason: &'static str) {
    tracing::info!("closing provider session");
    if let Err(error) = codex.shutdown().await {
        tracing::warn!(kind = ?error.kind(), os_error = error.raw_os_error(), "provider shutdown failed");
    }
}

impl Orchestration {
    pub(super) fn project_environment(
        &self,
        project: &str,
    ) -> io::Result<Option<Arc<McpEnvironment>>> {
        Ok(self.lock()?.project_mcp_env.get(project).cloned())
    }

    pub(crate) async fn codex_for_project(&self, project: &str) -> io::Result<Codex> {
        let environment = self.project_environment(project)?;
        self.connect_project_codex(&self.codex_executable(), environment.as_deref())
            .await
    }

    #[cfg(windows)]
    pub(crate) fn set_project_mcp_environment(
        &self,
        project: &str,
        environment: McpEnvironment,
    ) -> io::Result<()> {
        let mut store = self.lock()?;
        if environment.0.is_empty() {
            store.project_mcp_env.remove(project);
        } else {
            store
                .project_mcp_env
                .insert(project.to_owned(), Arc::new(environment));
        }
        Ok(())
    }

    pub(super) async fn connect_project_codex(
        &self,
        executable: &std::ffi::OsStr,
        environment: Option<&McpEnvironment>,
    ) -> io::Result<Codex> {
        let command = crate::provider::codex::command::resolve_with_environment(
            executable,
            &mut Default::default(),
            environment.unwrap_or(&McpEnvironment::default()),
        )
        .await?;
        Codex::connect_command(command).await
    }

    pub(super) async fn run_codex(
        self: &Arc<Self>,
        job: &Job,
        stop: &mut watch::Receiver<bool>,
        commands: &mut mpsc::UnboundedReceiver<RunControl>,
    ) -> io::Result<TurnStatus> {
        if *stop.borrow() {
            return Ok(TurnStatus::Interrupted);
        }
        let grant = Some(self.grant_mcp(job)?);
        let environment = self.project_environment(&job.project_id)?;
        let revision = crate::provider::discovery::revision();
        let (mut codex, native_id) = tokio::select! {
            biased;
            _ = stop.changed() => return Ok(TurnStatus::Interrupted),
            result = self.open_for_job(job, grant.as_ref(), environment.as_deref()) => result?,
        };
        codex.fast_service_tier = self
            .catalog
            .borrow()
            .get(&job.instance_id)
            .and_then(|catalog| catalog.models.iter().find(|m| m.slug == job.model))
            .and_then(|model| model.fast_service_tier.clone());
        let outcome = self.run(&mut codex, &native_id, job, stop, commands).await;
        drop(grant);
        let closing = match &outcome {
            Ok(TurnStatus::Completed | TurnStatus::Interrupted) => {
                self.park_provider(job, codex, environment, revision)
            }
            Ok(_) => Some((codex, "run_failed")),
            Err(_) => Some((codex, "run_error")),
        };
        if let Some((codex, reason)) = closing {
            close_codex(codex, &job.thread_id, job.id, reason).await;
        }
        outcome
    }

    async fn open_for_job(
        &self,
        job: &Job,
        grant: Option<&Grant>,
        environment: Option<&McpEnvironment>,
    ) -> io::Result<(Codex, String)> {
        let request = || match &job.native_id {
            Some(thread_id) => ThreadRequest::Resume { thread_id },
            None => ThreadRequest::New {
                cwd: &job.directory,
                model: Some(&job.model),
            },
        };
        let idle = self.lock()?.idle_codex.remove(&job.thread_id);
        let servers = crate::mcp::configuration::effective(self, &job.project_id)?;
        if let Some(idle) = idle {
            let owner = idle.run_id;
            let expired = if idle.deadline <= Instant::now() {
                Some("idle_timeout")
            } else if idle.environment.as_deref() != environment
                || idle.discovery_revision != crate::provider::discovery::revision()
            {
                Some("configuration_changed")
            } else if job.native_id.is_none() {
                Some("session_reset")
            } else {
                None
            };
            let mut codex = idle.take();
            if expired.is_none()
                && let Some(grant) = grant
                && let Ok(Ok(native_id)) = timeout(REATTACH_TIMEOUT, async {
                    codex.detach_thread().await?;
                    codex.enable_ice_tools(
                        grant.url(),
                        grant.authorization(),
                        crate::mcp::instructions(ProviderDriver::Codex),
                    );
                    codex.set_project_servers(crate::mcp::configuration::codex_servers(&servers));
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
                tracing::info!(previous_run_id = %owner, "reused Codex app-server");
                return Ok((codex, native_id));
            }
            // The next turn has not been submitted, so a fresh connection can safely resume it.
            close_codex(
                codex,
                &job.thread_id,
                owner,
                expired.unwrap_or("reattach_failed"),
            )
            .await;
        }
        let mut codex = self
            .connect_project_codex(&self.codex_executable(), environment)
            .await?;
        if let Some(grant) = grant {
            codex.enable_ice_tools(
                grant.url(),
                grant.authorization(),
                crate::mcp::instructions(ProviderDriver::Codex),
            );
            codex.set_project_servers(crate::mcp::configuration::codex_servers(&servers));
        }
        match codex.open_thread(request()).await {
            Ok(id) => Ok((codex, id)),
            Err(error) => {
                close_codex(codex, &job.thread_id, job.id, "open_failed").await;
                Err(error)
            }
        }
    }

    fn park_provider(
        self: &Arc<Self>,
        job: &Job,
        codex: Codex,
        environment: Option<Arc<McpEnvironment>>,
        discovery_revision: u64,
    ) -> Option<(Codex, &'static str)> {
        let Ok(mut store) = self.lock() else {
            return Some((codex, "store_unavailable"));
        };
        if store.shutting_down {
            return Some((codex, "server_shutdown"));
        }
        let Some(thread) = store.workspace.threads.get(&job.thread_id) else {
            return Some((codex, "thread_deleted"));
        };
        if thread.metadata.archived_at.is_some() {
            return Some((codex, "thread_archived"));
        }
        self.keep_codex(
            &mut store,
            &job.thread_id,
            job.id,
            codex,
            environment,
            discovery_revision,
        );
        None
    }

    pub(super) fn keep_codex(
        self: &Arc<Self>,
        store: &mut super::Store,
        thread_id: &str,
        run_id: Uuid,
        codex: Codex,
        environment: Option<Arc<McpEnvironment>>,
        discovery_revision: u64,
    ) {
        let deadline = Instant::now() + IDLE_TIMEOUT;
        tracing::info!(thread_id, %run_id, idle_timeout_secs = IDLE_TIMEOUT.as_secs(), "parked Codex session");
        let service = Arc::downgrade(self);
        let id = thread_id.to_owned();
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
                    // Do not abort the timer from within its own shutdown future.
                    close_codex(idle.codex, &id, run_id, "idle_timeout").await;
                }
            })
            .abort_handle();
        if let Some(previous) = store.idle_codex.insert(
            thread_id.to_owned(),
            Idle {
                discovery_revision,
                environment,
                run_id,
                codex,
                deadline,
                timer,
            },
        ) {
            self.runtime
                .spawn(previous.close(thread_id.to_owned(), "replaced"));
        }
    }
}

#[cfg(all(windows, test))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reactivating_a_project_replaces_only_its_in_memory_environment() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let service = Orchestration::open_with_config(
            dir.path(),
            ice::config::ConfigFile::new(dir.path().join("ice.toml")),
        )?;
        let first = McpEnvironment([("EXAMPLE_TOKEN".into(), "first".into())].into());
        let second = McpEnvironment([("EXAMPLE_TOKEN".into(), "second".into())].into());
        service.set_project_mcp_environment("a", first.clone())?;
        service.set_project_mcp_environment("b", second.clone())?;
        assert_eq!(service.project_environment("a")?.as_deref(), Some(&first));
        service.set_project_mcp_environment("a", McpEnvironment::default())?;
        assert!(service.project_environment("a")?.is_none());
        assert_eq!(service.project_environment("b")?.as_deref(), Some(&second));
        assert!(
            !service
                .read(serde_json::to_string)??
                .contains("EXAMPLE_TOKEN")
        );
        Ok(())
    }
}
