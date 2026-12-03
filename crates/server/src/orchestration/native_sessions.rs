use std::{io, path::PathBuf, sync::Arc};

use tokio::sync::{mpsc, watch};

use super::{Job, Orchestration, RunControl};
use crate::provider::{
    ThreadRequest, TurnStatus,
    native::Connected,
    registry::{self, ProviderDriver, ProviderInstanceConfig},
};

#[cfg(test)]
mod tests;

pub(super) struct LiveAcp {
    connection: Connected,
    native_id: String,
    directory: PathBuf,
    configuration: ProviderInstanceConfig,
}

impl LiveAcp {
    pub(super) async fn close(mut self) {
        let _ = self.connection.close().await;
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
                io::Error::new(io::ErrorKind::NotFound, "Provider instance unavailable")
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
        let live = self.lock()?.idle_acp.remove(&job.thread_id);
        let (mut connection, native_id) = tokio::select! {
            biased;
            _ = stop.changed() => return Ok(TurnStatus::Interrupted),
            result = self.open_native(job, &configuration, live) => result?,
        };
        let outcome = self
            .run(connection.provider(), &native_id, job, stop, commands)
            .await;
        if configuration.driver == ProviderDriver::Acp
            && matches!(outcome, Ok(TurnStatus::Completed | TurnStatus::Interrupted))
        {
            let mut store = self.lock()?;
            if !store.shutting_down
                && store
                    .workspace
                    .threads
                    .get(&job.thread_id)
                    .is_some_and(|thread| thread.metadata.archived_at.is_none())
            {
                store.idle_acp.insert(
                    job.thread_id.clone(),
                    LiveAcp {
                        connection,
                        native_id,
                        directory: job.directory.clone(),
                        configuration,
                    },
                );
                return outcome;
            }
        }
        if let Err(error) = connection.close().await {
            eprintln!(
                "Could not close provider instance {}: {error}",
                job.instance_id
            );
        }
        outcome
    }

    async fn open_native(
        &self,
        job: &Job,
        configuration: &ProviderInstanceConfig,
        live: Option<LiveAcp>,
    ) -> io::Result<(Connected, String)> {
        if let Some(live) = live {
            if job.native_id.as_deref() == Some(&live.native_id)
                && job.directory == live.directory
                && configuration.driver == live.configuration.driver
                && configuration.options == live.configuration.options
            {
                return Ok((live.connection, live.native_id));
            }
            live.close().await;
        }
        let mut connection = self
            .native_providers
            .connect(
                configuration,
                &job.directory,
                self.userdata(),
                &job.instance_id,
            )
            .await?;
        let request = match &job.native_id {
            Some(thread_id) => ThreadRequest::Resume { thread_id },
            None => ThreadRequest::New {
                cwd: &job.directory,
                model: Some(&job.model),
            },
        };
        match connection.provider().open_thread(request).await {
            Ok(id) => Ok((connection, id)),
            Err(error) => {
                let _ = connection.close().await;
                Err(error)
            }
        }
    }
}
