use super::{ImportedSession, MigrationProbe, MigrationTarget, SessionService};
use std::{io, sync::Arc, time::Duration};

/// Only store the confirmed source and destination. Never persist a transcript or a connection.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    pub probe: MigrationProbe,
    pub target: MigrationTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attempt {
    /// Read only. The caller can still cancel after receiving `Progress::Ready`.
    CheckTurn,
    /// Recover an existing copy or create one after rechecking both endpoints.
    Deliver,
}

#[derive(Debug, Clone)]
pub enum DeliveryError {
    Changed,
    Transport(Arc<io::Error>),
}

#[derive(Debug, Clone)]
pub enum Progress {
    Waiting,
    Ready,
    Retry,
    Finished(Result<ImportedSession, DeliveryError>),
}

impl Intent {
    async fn deliver(
        &self,
        source: &dyn SessionService,
        destination: &dyn SessionService,
        attempt: Attempt,
    ) -> io::Result<Progress> {
        let probe = &self.probe;
        let project = &self.target.project_id;
        // While the same turn is active, avoid repeated checks of the target's filesystem.
        // A restart or ambiguous POST always checks for the existing copy first.
        if attempt == Attempt::Deliver {
            let preview = destination
                .preflight_migration(project, probe.clone())
                .await?;
            if let Some(existing) = preview.existing {
                return Ok(Progress::Finished(Ok(existing)));
            }
            if self.target != preview.target {
                return Ok(Progress::Finished(Err(DeliveryError::Changed)));
            }
        }
        let ready = source.migration_ready(probe.clone()).await?;
        if !ready {
            return Ok(Progress::Waiting);
        }
        // The user can cancel while this read-only check is in flight. Let the
        // UI recheck the job before beginning any operation with side effects.
        if attempt == Attempt::CheckTurn {
            return Ok(Progress::Ready);
        }
        let migration = source
            .prepare_migration(&probe.thread_id, probe.last_run_id)
            .await?;
        if migration.probe() != *probe {
            return Ok(Progress::Finished(Err(DeliveryError::Changed)));
        }
        let saved = destination
            .accept_checked_migration(project, migration, self.target.clone())
            .await?;
        Ok(Progress::Finished(Ok(saved)))
    }

    pub async fn attempt(
        &self,
        source: &dyn SessionService,
        destination: &dyn SessionService,
        attempt: Attempt,
    ) -> Progress {
        let result = tokio::time::timeout(
            Duration::from_secs(90),
            self.deliver(source, destination, attempt),
        )
        .await;
        match result {
            Ok(Ok(progress)) => progress,
            Ok(Err(error)) if !retryable(error.kind()) => {
                Progress::Finished(Err(DeliveryError::Transport(Arc::new(error))))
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
