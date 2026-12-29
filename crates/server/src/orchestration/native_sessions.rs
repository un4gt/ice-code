use std::{io, path::PathBuf, sync::Arc, time::Duration};

use tokio::{
    sync::{mpsc, watch},
    task::AbortHandle,
    time::{Instant, sleep_until},
};
use uuid::Uuid;

use super::{Job, Orchestration, RunControl, Store};
use crate::provider::{
    Provider, ProviderEvent, ThreadRequest, TurnStatus,
    native::Connected,
    registry::{self, ProviderDriver, ProviderInstanceConfig},
};

#[cfg(test)]
mod tests;

const IDLE_ACP_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const MAX_IDLE_ACP: usize = 4;

struct IdleTimer {
    since: Instant,
    task: AbortHandle,
}

impl Drop for IdleTimer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(super) struct LiveAcp {
    servers: std::collections::BTreeMap<String, serde_json::Value>,
    mcp_grant: Option<crate::mcp::Grant>,
    connection: IdleConnection,
    pub(super) instance: String,
    native_id: String,
    directory: PathBuf,
    configuration: ProviderInstanceConfig,
    run_id: Uuid,
    // A parked connection with running daemons is still in use.
    idle: Option<IdleTimer>,
}

struct IdleConnection {
    take: tokio::sync::oneshot::Sender<()>,
    worker: tokio::task::JoinHandle<io::Result<Connected>>,
}

impl IdleConnection {
    async fn take(self) -> io::Result<Connected> {
        let _ = self.take.send(());
        self.worker.await.map_err(io::Error::other)?
    }
}
impl LiveAcp {
    pub(super) async fn close(self) {
        if let Ok(mut connection) = self.connection.take().await {
            let _ = connection.close().await;
        }
    }
}

impl Orchestration {
    pub(super) async fn run_native(
        self: &Arc<Self>,
        job: &Job,
        stop: &mut watch::Receiver<bool>,
        commands: &mut mpsc::UnboundedReceiver<RunControl>,
    ) -> io::Result<TurnStatus> {
        if *stop.borrow() {
            return Ok(TurnStatus::Interrupted);
        }
        let mut configuration = registry::instances(&self.config)?
            .remove(&job.instance_id)
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "The selected provider is missing from the current environment configuration. Refresh the provider list.")
            })?;
        if configuration.driver == ProviderDriver::Claude {
            let mut settings = configuration.resolved_instance_settings()?;
            settings.claude.idle_compaction = settings.claude.idle_compaction.resolve(
                self.lock()?
                    .workspace
                    .environment_preferences
                    .idle_compaction,
            );
            configuration.instance_settings = Some(settings);
        }
        let mut live = self.lock()?.idle_acp.remove(&job.thread_id);
        let mut servers = crate::mcp::configuration::effective(self, &job.project_id)?;
        let wants_mcp = matches!(
            configuration.driver,
            ProviderDriver::Claude
                | ProviderDriver::Pi
                | ProviderDriver::OpenCode
                | ProviderDriver::Acp
                | ProviderDriver::Antigravity
        );
        let is_acp = matches!(
            configuration.driver,
            ProviderDriver::Acp | ProviderDriver::Antigravity
        );
        let grant = if wants_mcp {
            let reused = if is_acp
                && let Some(parked) = live.as_mut()
                && job.native_id.as_deref() == Some(&parked.native_id)
                && job.directory == parked.directory
                && job.instance_id == parked.instance
                && configuration.same_launch(&parked.configuration)
            {
                if let Some(grant) = parked.mcp_grant.take() {
                    grant.update_caller(crate::mcp::Caller {
                        thread_id: job.thread_id.clone(),
                        run_id: job.id,
                        options: job.options.clone(),
                        client_id: None,
                        peer_scopes: None,
                        read_only: false,
                    })?;
                    Some(grant)
                } else {
                    None
                }
            } else {
                None
            };
            match reused {
                Some(grant) => Some(grant),
                None => Some(self.grant_mcp(job)?),
            }
        } else {
            None
        };
        if let Some(grant) = &grant {
            let mut headers = serde_json::json!({"Authorization": grant.authorization()});
            if is_acp {
                headers["ice-tool-exposure"] = serde_json::json!("deferred-proxy");
            }
            servers.insert(
                "ice-code".into(),
                serde_json::json!({"url": grant.url(), "headers": headers}),
            );
        }
        let (mut connection, native_id) = tokio::select! {
            biased;
            _ = stop.changed() => return Ok(TurnStatus::Interrupted),
            result = self.open_native(job, &configuration, live, &servers) => result?,
        };
        let outcome = if job.continuation {
            let Connected::Acp(acp) = &mut connection else {
                return Err(io::Error::other("Background session is unavailable"));
            };
            let turn = acp.continue_wake(job.options.permissions)?;
            self.edit(|workspace| {
                let thread = workspace.thread_mut(&job.thread_id)?;
                super::start_provider_turn(thread, acp.as_ref(), &turn)
            })?;
            self.observe_turn(acp.as_mut(), turn, job, stop, commands)
                .await
        } else {
            self.run(connection.provider(), &native_id, job, stop, commands)
                .await
        };
        if matches!(
            configuration.driver,
            ProviderDriver::Acp | ProviderDriver::Antigravity
        ) && matches!(outcome, Ok(TurnStatus::Completed | TurnStatus::Interrupted))
        {
            let mut store = self.lock()?;
            if !store.shutting_down
                && store
                    .workspace
                    .threads
                    .get(&job.thread_id)
                    .is_some_and(|thread| thread.metadata.archived_at.is_none())
            {
                let has_daemons = connection.provider().has_running_background_commands();
                let connection = self.listen_acp(
                    connection,
                    job,
                    configuration.driver == ProviderDriver::Antigravity,
                );
                if let Some(previous) = store.idle_acp.insert(
                    job.thread_id.clone(),
                    LiveAcp {
                        servers,
                        mcp_grant: grant,
                        connection,
                        instance: job.instance_id.clone(),
                        native_id,
                        directory: job.directory.clone(),
                        configuration,
                        run_id: job.id,
                        idle: None,
                    },
                ) {
                    self.runtime.spawn(previous.close());
                }
                self.update_acp_idle(&mut store, &job.thread_id, job.id, has_daemons);
                return outcome;
            }
        }
        if let Err(error) = connection.close().await {
            tracing::warn!(kind = ?error.kind(), "could not close provider instance");
        }
        outcome
    }

    fn update_acp_idle(
        self: &Arc<Self>,
        store: &mut Store,
        thread: &str,
        owner: Uuid,
        has_daemons: bool,
    ) {
        let Some(live) = store
            .idle_acp
            .get_mut(thread)
            .filter(|live| live.run_id == owner)
        else {
            return;
        };
        if has_daemons {
            live.idle = None;
            tracing::debug!(run_id = %owner, "keeping ACP session for background commands");
            return;
        }
        if live.idle.is_some() {
            return;
        }
        let since = Instant::now();
        let service = Arc::downgrade(self);
        let id = thread.to_owned();
        let task = self.runtime.spawn(async move {
            sleep_until(since + IDLE_ACP_TIMEOUT).await;
            let expired = service.upgrade().and_then(|service| {
                let mut store = service.lock().ok()?;
                let live = store.idle_acp.get(&id)?;
                if live.run_id != owner || live.idle.as_ref()?.since != since {
                    return None;
                }
                store.idle_acp.remove(&id)
            });
            if let Some(live) = expired {
                tracing::debug!(run_id = %owner, "closing idle ACP session after timeout");
                live.close().await;
            }
        });
        live.idle = Some(IdleTimer {
            since,
            task: task.abort_handle(),
        });

        // Only idle sessions count towards the cache limit. Each transition
        // into the cache can add at most one entry.
        let idle = store
            .idle_acp
            .iter()
            .filter_map(|(id, live)| live.idle.as_ref().map(|timer| (id, timer.since)));
        if idle.clone().count() <= MAX_IDLE_ACP {
            return;
        }
        let oldest = idle
            .filter(|(id, _)| id.as_str() != thread)
            .min_by_key(|(_, since)| *since)
            .map(|(id, _)| id.clone());
        if let Some(evicted) = oldest.and_then(|id| store.idle_acp.remove(&id)) {
            tracing::debug!(run_id = %evicted.run_id, "evicting idle ACP session at capacity");
            self.runtime.spawn(evicted.close());
        }
    }

    fn listen_acp(
        self: &Arc<Self>,
        mut connection: Connected,
        job: &Job,
        allow_wake: bool,
    ) -> IdleConnection {
        let service = Arc::downgrade(self);
        let thread = job.thread_id.clone();
        let instance = job.instance_id.clone();
        let previous = job.id;
        let mut changes = self.changes.subscribe();
        let (take, mut requested) = tokio::sync::oneshot::channel();
        let listen = async move {
            let Connected::Acp(acp) = &mut connection else {
                return Err(io::Error::other("Expected an ACP session"));
            };
            let mut has_daemons = acp.has_running_background_commands();
            'listen: loop {
                let event = tokio::select! {
                    biased;
                    _ = &mut requested => break,
                    event = acp.idle_event() => event?,
                };
                let Some(service) = service.upgrade() else {
                    break;
                };
                if matches!(event, Some(ProviderEvent::Activity { .. })) {
                    let running = acp.has_running_background_commands();
                    if running != has_daemons {
                        let mut store = service.lock()?;
                        service.update_acp_idle(&mut store, &thread, previous, running);
                        has_daemons = running;
                    }
                }
                if let Some(event) = event {
                    match event {
                        ProviderEvent::SessionContextUsage {
                            thread_id,
                            model,
                            usage,
                        } => {
                            service.idle_context(
                                &thread,
                                &instance,
                                previous,
                                &thread_id,
                                model.as_deref(),
                                usage,
                            )?;
                        }
                        event if event.timeline_turn().is_some() => {
                            service.background_event(&thread, &instance, event)?;
                        }
                        _ => {}
                    }
                    continue;
                }
                if !allow_wake {
                    acp.dismiss_wake()?;
                    continue;
                }
                // A wake can arrive before execute() publishes the previous run's result.
                while service.lock()?.active.contains_key(&previous) {
                    tokio::select! {
                        _ = &mut requested => {
                            acp.dismiss_wake()?;
                            break 'listen;
                        }
                        result = changes.changed() => { result.map_err(io::Error::other)?; }
                    }
                }
                if service.start_antigravity_wake(&thread, previous)? {
                    break;
                }
                acp.dismiss_wake()?;
            }
            Ok(connection)
        };
        let service = Arc::downgrade(self);
        let thread = job.thread_id.clone();
        let worker = self.runtime.spawn(async move {
            let result = listen.await;
            // A disconnected agent cannot report daemon completion.
            if result.is_err()
                && let Some(service) = service.upgrade()
            {
                let mut store = service.lock()?;
                if store
                    .idle_acp
                    .get(&thread)
                    .is_some_and(|live| live.run_id == previous)
                {
                    store.idle_acp.remove(&thread);
                }
            }
            result
        });
        IdleConnection { take, worker }
    }

    fn idle_context(
        &self,
        thread_id: &str,
        instance: &str,
        owner: Uuid,
        native: &str,
        model: Option<&str>,
        usage: ice::orchestration::ContextUsage,
    ) -> io::Result<()> {
        let mut store = self.lock()?;
        // A new run can take the connection while its listener is waiting
        // for the store lock. Never assign that last frame to the new owner.
        let Some(live) = store.idle_acp.get(thread_id) else {
            return Ok(());
        };
        if live.run_id != owner || live.instance != instance || live.native_id != native {
            return Ok(());
        }
        let Some(thread) = store.workspace.threads.get(thread_id) else {
            return Ok(());
        };
        if thread.model.instance_id != instance
            || thread.native_id.as_deref() != Some(native)
            || model.is_some_and(|m| thread.model.model != "default" && thread.model.model != m)
            || !thread.local_runs().last().is_some_and(|run| {
                run.id == owner
                    && run.model == thread.model
                    && run.provider_thread_id.as_deref() == Some(native)
            })
        {
            return Ok(());
        }
        let mut draft = store.workspace.clone();
        if super::record_context(draft.thread_mut(thread_id)?, usage) {
            self.commit(&mut store, draft)?;
        }
        Ok(())
    }

    fn start_antigravity_wake(
        self: &Arc<Self>,
        thread_id: &str,
        previous: uuid::Uuid,
    ) -> io::Result<bool> {
        let mut store = self.lock()?;
        let Some(live) = store.idle_acp.get(thread_id) else {
            return Ok(false);
        };
        let mut draft = store.workspace.clone();
        let thread = draft.thread_mut(thread_id)?;
        let Some(last) = thread.runs.last() else {
            return Ok(false);
        };
        if store.shutting_down
            || last.id != previous
            || last.status != super::RunStatus::Completed
            || thread.side_chat.is_some()
            || thread.metadata.archived_at.is_some()
            || thread.native_id.as_deref() != Some(&live.native_id)
            || thread.model != last.model
            || !self
                .catalog
                .borrow()
                .get(&live.instance)
                .is_some_and(|c| c.enabled_for(Some(&thread.project_id)))
        {
            return Ok(false);
        }
        let run = super::Run::new(
            last.model.clone(),
            last.options.clone(),
            uuid::Uuid::new_v4().to_string(),
            String::new(),
            Vec::new(),
        );
        let mut job = Job::new(&draft, &draft.threads[thread_id], &run);
        job.continuation = true;
        draft.thread_mut(thread_id)?.runs.push(run);
        self.commit(&mut store, draft)?;
        self.spawn_job(&mut store, job);
        Ok(true)
    }

    pub(super) fn background_event(
        &self,
        thread: &str,
        instance: &str,
        event: crate::provider::ProviderEvent,
    ) -> io::Result<()> {
        let mut store = self.lock()?;
        let Some(turn) = event.timeline_turn() else {
            return Ok(());
        };
        let has_matching_run = store
            .workspace
            .threads
            .get(thread)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Thread does not exist"))?
            .runs
            .iter()
            .rev()
            .any(|r| {
                r.model.instance_id == instance
                    && r.provider_thread_id.as_deref() == Some(&turn.thread_id)
                    && r.provider_turn_id.as_deref() == Some(&turn.turn_id)
            });
        if !has_matching_run {
            return Ok(());
        }
        let mut draft = store.workspace.clone();
        let run = draft.thread_mut(thread)?.runs.iter_mut().rev().find(|r| {
            r.model.instance_id == instance
                && r.provider_thread_id.as_deref() == Some(&turn.thread_id)
                && r.provider_turn_id.as_deref() == Some(&turn.turn_id)
        });
        if let Some(run) = run
            && event.apply_timeline(run)
        {
            draft.thread_mut(thread)?.updated_at = ice::orchestration::timestamp();
            self.commit(&mut store, draft)?;
        }
        Ok(())
    }

    async fn open_native(
        &self,
        job: &Job,
        configuration: &ProviderInstanceConfig,
        live: Option<LiveAcp>,
        servers: &std::collections::BTreeMap<String, serde_json::Value>,
    ) -> io::Result<(Connected, String)> {
        if let Some(live) = live {
            if job.native_id.as_deref() == Some(&live.native_id)
                && job.directory == live.directory
                && job.instance_id == live.instance
                && configuration.same_launch(&live.configuration)
                && servers == &live.servers
            {
                if let Ok(connection) = live.connection.take().await {
                    return Ok((connection, live.native_id));
                }
            } else {
                live.close().await;
            }
        }
        if job.continuation {
            return Err(io::Error::other(
                "The Antigravity process that requested this continuation is no longer available",
            ));
        }
        let mut connection = self
            .native_providers
            .connect(
                configuration,
                &job.directory,
                self.userdata(),
                &job.instance_id,
                servers,
            )
            .await?;
        let request = match &job.native_id {
            Some(thread_id) => ThreadRequest::Resume { thread_id },
            None => ThreadRequest::New {
                cwd: &job.directory,
                model: Some(&job.model),
            },
        };
        if let Connected::OpenCode(provider) = &mut connection
            && let Err(e) = provider.register_servers(servers).await
        {
            let _ = connection.close().await;
            return Err(e);
        }
        match connection.provider().open_thread(request).await {
            Ok(id) => Ok((connection, id)),
            Err(error) => {
                let _ = connection.close().await;
                Err(error)
            }
        }
    }
}
