//! Native session import and cross-environment transfer, independent of the UI and transport.
use ice::client::{
    AgentScan, ImportedSession, MigrationPreview, MigrationProbe, MigrationTarget, SessionMigration,
};
use std::io;
use uuid::Uuid;

mod delivery;
mod pending;
mod validation;

pub use delivery::{Attempt, DeliveryError, Intent, Progress};
pub use pending::PendingStore;
pub use validation::{MAX_HISTORY_BYTES, prepare, validate, validate_probe};

/// Each side of a transfer can independently be a local session or a remote connection.
#[async_trait::async_trait]
pub trait SessionService: Send + Sync {
    async fn scan_agent_sessions(&self, project_id: &str) -> io::Result<AgentScan>;
    async fn import_agent_session(
        &self,
        project_id: &str,
        candidate_id: &str,
    ) -> io::Result<ImportedSession>;
    async fn preflight_migration(
        &self,
        project_id: &str,
        probe: MigrationProbe,
    ) -> io::Result<MigrationPreview>;
    async fn migration_ready(&self, probe: MigrationProbe) -> io::Result<bool>;
    async fn prepare_migration(
        &self,
        thread_id: &str,
        expected_last_run_id: Uuid,
    ) -> io::Result<SessionMigration>;
    async fn accept_checked_migration(
        &self,
        project_id: &str,
        migration: SessionMigration,
        expected_target: MigrationTarget,
    ) -> io::Result<ImportedSession>;
}

/// A queued message can advance the source before the destination has been confirmed.
pub fn matches_head(thread: &ice::orchestration::Thread, last_run_id: Uuid) -> bool {
    thread.queued.is_empty() && thread.runs.last().is_some_and(|run| run.id == last_run_id)
}
