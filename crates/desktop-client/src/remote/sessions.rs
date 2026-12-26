use super::{Client, Duration, Method, Options, Remote, header};
use ice::client::{
    AgentScan, ImportedSession, MigrationPreview, MigrationProbe, MigrationTarget, SessionMigration,
};
use serde_json::json;
use std::io;
use uuid::Uuid;

impl Remote {
    pub async fn release_native(
        &self,
        thread: &str,
        expected: Uuid,
    ) -> io::Result<ice::client::NativeHandoff> {
        let result = self
            .request(
                "agentSessions.releaseNative",
                json!({"threadId":thread, "expectedLastRunId":expected}),
            )
            .await?;
        Ok(serde_json::from_value(result)?)
    }

    pub async fn reclaim_native(&self, thread: &str, handoff: Uuid) -> io::Result<usize> {
        let result = self
            .request(
                "agentSessions.reclaimNative",
                json!({"threadId":thread, "handoffId":handoff}),
            )
            .await?;
        Ok(serde_json::from_value(result["addedTurns"].clone())?)
    }

    pub async fn scan_agent_sessions(&self, project_id: &str) -> io::Result<AgentScan> {
        let result = self
            .request("agentSessions.scan", json!({"projectId":project_id}))
            .await?;
        Ok(serde_json::from_value(result)?)
    }

    pub async fn import_agent_session(
        &self,
        project_id: &str,
        candidate_id: &str,
    ) -> io::Result<ImportedSession> {
        let result = self
            .request(
                "agentSessions.import",
                json!({"projectId":project_id, "candidateId":candidate_id}),
            )
            .await?;
        Ok(serde_json::from_value(result)?)
    }

    pub async fn migration_ready(&self, probe: MigrationProbe) -> io::Result<bool> {
        let result = self
            .request("agentSessions.migrationReady", json!({"probe":probe}))
            .await?;
        result["ready"].as_bool().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "Missing migration readiness status.",
            )
        })
    }

    pub async fn preflight_migration(
        &self,
        project_id: &str,
        probe: MigrationProbe,
    ) -> io::Result<MigrationPreview> {
        let result = self
            .request(
                "agentSessions.preflightMigration",
                json!({"projectId":project_id,"probe":probe}),
            )
            .await?;
        Ok(serde_json::from_value(result)?)
    }

    pub async fn prepare_migration(
        &self,
        thread_id: &str,
        expected_last_run_id: Uuid,
    ) -> io::Result<SessionMigration> {
        let result = self
            .request(
                "agentSessions.prepareMigration",
                json!({"threadId":thread_id, "expectedLastRunId":expected_last_run_id, "includeMetadata":true}),
            )
            .await?;
        Ok(serde_json::from_value(result)?)
    }

    pub async fn accept_migration(
        &self,
        project_id: &str,
        migration: SessionMigration,
    ) -> io::Result<ImportedSession> {
        self.receive_migration(project_id, migration, None).await
    }

    pub async fn accept_checked_migration(
        &self,
        project_id: &str,
        migration: SessionMigration,
        expected_target: MigrationTarget,
    ) -> io::Result<ImportedSession> {
        self.receive_migration(project_id, migration, Some(expected_target))
            .await
    }

    async fn receive_migration(
        &self,
        project_id: &str,
        mut migration: SessionMigration,
        expected_target: Option<MigrationTarget>,
    ) -> io::Result<ImportedSession> {
        self.ensure_online()?;
        let body = if let Some(target) = expected_target {
            json!({"projectId":project_id,"migration":migration,"expectedTarget":target})
        } else {
            // Legacy targets reject both metadata and the expected target.
            migration.metadata = Default::default();
            json!({"projectId":project_id,"migration":migration})
        };
        let url = self
            .origin
            .join("/api/orchestration/session-migrations")
            .map_err(io::Error::other)?;
        let response = Client::new(Options {
            use_env_proxy: true,
            follow_redirects: false,
            timeout: Some(Duration::from_secs(60)),
            ..Default::default()
        })?
        .request(Method::POST, url)
        .header(header::COOKIE, self.cookie.as_ref())
        .header("x-t3-orchestration-protocol", "2")
        .json(&body)
        .send()
        .await?;
        let status = response.status();
        let bytes = self.download_bytes(response, 8192).await?;
        if !status.is_success() {
            let error = serde_json::from_slice::<serde_json::Value>(&bytes)
                .ok()
                .and_then(|body| body["error"].as_str().map(str::to_owned))
                .unwrap_or_else(|| format!("Could not transfer the conversation (HTTP {status})."));
            let kind = match status.as_u16() {
                401 | 403 => io::ErrorKind::PermissionDenied,
                408 | 504 => io::ErrorKind::TimedOut,
                429 => io::ErrorKind::WouldBlock,
                400..=499 => io::ErrorKind::InvalidInput,
                _ => io::ErrorKind::Other,
            };
            return Err(io::Error::new(kind, error));
        }
        Ok(serde_json::from_slice(&bytes)?)
    }
}
