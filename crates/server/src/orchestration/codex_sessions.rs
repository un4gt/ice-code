use std::{io, sync::Arc, time::Duration};

use ice::provider::mcp_environment::McpEnvironment;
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
    pub(super) async fn close(self) {
        let _ = self.take().shutdown().await;
    }

    fn take(self) -> Codex {
        self.timer.abort();
        self.codex
    }
}

impl Orchestration {
    pub(super) fn project_environment(
        &self,
        project: &str,
    ) -> io::Result<Option<Arc<McpEnvironment>>> {
        Ok(self.lock()?.project_mcp_env.get(project).cloned())
    }

    pub(super) async fn codex_for_project(&self, project: &str) -> io::Result<Codex> {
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
        let grant = if job.side_chat.is_none() {
            Some(self.grant_mcp(job)?)
        } else {
            None
        };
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
        let mut connection = Some(codex);
        if matches!(outcome, Ok(TurnStatus::Completed | TurnStatus::Interrupted))
            && job.side_chat.is_none()
        {
            self.park_provider(job, &mut connection, environment, revision);
        }
        if let Some(codex) = connection {
            let _ = codex.shutdown().await;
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
            let expired = idle.deadline <= Instant::now()
                || idle.environment.as_deref() != environment
                || idle.discovery_revision != crate::provider::discovery::revision();
            let mut codex = idle.take();
            if !expired
                && job.native_id.is_some()
                && let Some(grant) = grant
                && let Ok(Ok(native_id)) = timeout(REATTACH_TIMEOUT, async {
                    codex.detach_thread().await?;
                    codex.enable_ice_tools(
                        grant.url(),
                        grant.authorization(),
                        crate::mcp::instructions(),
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
                super::side_chat::reader(),
            )
            .await?
        } else {
            self.connect_project_codex(&self.codex_executable(), environment)
                .await?
        };
        if let Some(grant) = grant {
            codex.enable_ice_tools(
                grant.url(),
                grant.authorization(),
                crate::mcp::instructions(),
            );
            codex.set_project_servers(crate::mcp::configuration::codex_servers(&servers));
        }
        match codex.open_thread(request()).await {
            Ok(id) => Ok((codex, id)),
            Err(error) => {
                let _ = codex.shutdown().await;
                Err(error)
            }
        }
    }

    fn park_provider(
        self: &Arc<Self>,
        job: &Job,
        connection: &mut Option<Codex>,
        environment: Option<Arc<McpEnvironment>>,
        discovery_revision: u64,
    ) {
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
                discovery_revision,
                environment,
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
