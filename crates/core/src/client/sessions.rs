use crate::{orchestration::ModelSelection, provider::ProviderDriver};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentScan {
    pub candidates: Vec<AgentCandidate>,
    pub warnings: Vec<String>,
    pub scanned_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentCandidate {
    /// Opaque selection within a project. Clients never supply a session file path.
    pub id: String,
    pub instance_id: String,
    pub title: String,
    pub updated_at: String,
    pub cwd: PathBuf,
    pub thread_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ImportedSession {
    pub thread_id: String,
    pub already_imported: bool,
    /// Native turns omitted from the display window, not from the provider's history.
    pub omitted: usize,
}

/// Enough to find an earlier delivery or check that the source has not advanced.
/// No saved messages are needed for either operation.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MigrationProbe {
    pub environment_id: Uuid,
    pub thread_id: String,
    pub last_run_id: Uuid,
    pub model: ModelSelection,
    pub driver: ProviderDriver,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MigrationTarget {
    pub environment_id: Uuid,
    pub project_id: String,
    pub project_root: PathBuf,
    pub model: ModelSelection,
    pub driver: ProviderDriver,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MigrationPreview {
    pub target: MigrationTarget,
    pub existing: Option<ImportedSession>,
}

/// Only sidebar organization follows the conversation. In particular, do not
/// serialize ThreadMetadata wholesale or carry permissions and local paths.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct MigrationMetadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pinned_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pin_order_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_order_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settled_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub activated_at: Option<String>,
}

impl MigrationMetadata {
    fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

/// A portable transcript deliberately has no native cursor, working directory, or permissions.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionMigration {
    pub environment_id: Uuid,
    pub thread_id: String,
    pub last_run_id: Uuid,
    pub title: String,
    pub model: ModelSelection,
    pub driver: ProviderDriver,
    #[serde(default, skip_serializing_if = "MigrationMetadata::is_empty")]
    pub metadata: MigrationMetadata,
    pub messages: Vec<SessionMessage>,
}

impl SessionMigration {
    pub fn probe(&self) -> MigrationProbe {
        MigrationProbe {
            environment_id: self.environment_id,
            thread_id: self.thread_id.clone(),
            last_run_id: self.last_run_id,
            model: self.model.clone(),
            driver: self.driver,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionMessage {
    pub role: String,
    pub text: String,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fresh_context: bool,
}
