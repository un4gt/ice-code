use crate::local::Session;
use ice::client::{
    AgentScan, ImportedSession, MigrationPreview, MigrationProbe, MigrationTarget, SessionMigration,
};
use ice_session::SessionService;
use std::io;
use uuid::Uuid;

#[async_trait::async_trait]
impl SessionService for Session {
    async fn scan_agent_sessions(&self, project_id: &str) -> io::Result<AgentScan> {
        self.scan_agent_sessions(project_id).await
    }

    async fn import_agent_session(
        &self,
        project_id: &str,
        candidate_id: &str,
    ) -> io::Result<ImportedSession> {
        self.import_agent_session(project_id, candidate_id).await
    }

    async fn preflight_migration(
        &self,
        project_id: &str,
        probe: MigrationProbe,
    ) -> io::Result<MigrationPreview> {
        self.preflight_migration(project_id, probe).await
    }

    async fn migration_ready(&self, probe: MigrationProbe) -> io::Result<bool> {
        self.migration_ready(probe).await
    }

    async fn prepare_migration(
        &self,
        thread_id: &str,
        expected_last_run_id: Uuid,
    ) -> io::Result<SessionMigration> {
        self.prepare_migration(thread_id, expected_last_run_id)
            .await
    }

    async fn accept_checked_migration(
        &self,
        project_id: &str,
        migration: SessionMigration,
        expected_target: MigrationTarget,
    ) -> io::Result<ImportedSession> {
        self.accept_checked_migration(project_id, migration, expected_target)
            .await
    }
}
