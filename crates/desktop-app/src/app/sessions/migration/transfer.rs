use super::{Duration, Endpoint, Intent, MigrationPreview, MigrationProbe, Progress, i18n, io};

fn changed() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        i18n::workbench().session_changed,
    )
}

impl Endpoint {
    pub(super) async fn check(
        &self,
        project: &str,
        probe: MigrationProbe,
    ) -> io::Result<MigrationPreview> {
        match self {
            Self::Local(local) => local.preflight_migration(project, probe).await,
            Self::Remote(remote) => remote.preflight_migration(project, probe).await,
        }
    }
}

impl Intent {
    async fn deliver(
        &self,
        source: &Endpoint,
        destination: &Endpoint,
        waiting: bool,
    ) -> io::Result<Progress> {
        let probe = &self.probe;
        let project = &self.target.project_id;
        // While the same turn is active, avoid repeated checks of the target's filesystem.
        // A restart or ambiguous POST always checks for the existing copy first.
        if !waiting {
            let preview = destination.check(project, probe.clone()).await?;
            if let Some(existing) = preview.existing {
                return Ok(Progress::Finished(Ok(existing)));
            }
            if self.target != preview.target {
                return Err(changed());
            }
        }
        let ready = match source {
            Endpoint::Local(local) => local.migration_ready(probe.clone()).await?,
            Endpoint::Remote(remote) => remote.migration_ready(probe.clone()).await?,
        };
        if !ready {
            return Ok(Progress::Waiting);
        }
        // The user can cancel while this read-only check is in flight. Let the
        // UI recheck the job before beginning any operation with side effects.
        if waiting {
            return Ok(Progress::Ready);
        }
        let migration = match source {
            Endpoint::Local(local) => {
                local
                    .prepare_migration(&probe.thread_id, probe.last_run_id)
                    .await?
            }
            Endpoint::Remote(remote) => {
                remote
                    .prepare_migration(&probe.thread_id, probe.last_run_id)
                    .await?
            }
        };
        if migration.probe() != *probe {
            return Err(changed());
        }
        let saved = match destination {
            Endpoint::Local(local) => {
                local
                    .accept_checked_migration(project, migration, self.target.clone())
                    .await?
            }
            Endpoint::Remote(remote) => {
                remote
                    .accept_checked_migration(project, migration, self.target.clone())
                    .await?
            }
        };
        Ok(Progress::Finished(Ok(saved)))
    }

    pub(super) async fn attempt(
        &self,
        source: Endpoint,
        destination: Endpoint,
        waiting: bool,
    ) -> Progress {
        let result = tokio::time::timeout(
            Duration::from_secs(90),
            self.deliver(&source, &destination, waiting),
        )
        .await;
        match result {
            Ok(Ok(progress)) => progress,
            Ok(Err(error)) if !retryable(error.kind()) => {
                Progress::Finished(Err(error.to_string()))
            }
            Ok(Err(error)) => {
                tracing::warn!(kind=?error.kind(), "migration interrupted, checking delivery after reconnect");
                Progress::Retry
            }
            Err(_) => Progress::Retry,
        }
    }
}

fn retryable(kind: io::ErrorKind) -> bool {
    use io::ErrorKind::*;
    matches!(
        kind,
        NotConnected
            | TimedOut
            | BrokenPipe
            | ConnectionAborted
            | ConnectionReset
            | ConnectionRefused
            | Interrupted
            | UnexpectedEof
            | WouldBlock
            | HostUnreachable
            | NetworkDown
            | NetworkUnreachable
            | Other
    )
}
