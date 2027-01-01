//! Shared input types for desktop and server operations.
use crate::{
    environment::EnvironmentIdentity,
    orchestration::{Attachment, ModelSelection, Project, Subagent, TurnOptions},
};
use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
};

use uuid::Uuid;

mod sessions;
pub use sessions::{
    AgentCandidate, AgentScan, ImportedSession, MigrationMetadata, MigrationPreview,
    MigrationProbe, MigrationTarget, SessionMessage, SessionMigration,
};

pub const MAX_ATTACHMENTS: usize = 8;
pub const MAX_RPC_MESSAGE_BYTES: usize = 256 * 1024;
pub const MAX_ATTACHMENT_BYTES: u64 = 16 * 1024 * 1024;

pub fn valid_attachment_name(name: &str) -> bool {
    !name.contains(['/', '\\', ':'])
        && matches!(
            Path::new(name).components().next(),
            Some(std::path::Component::Normal(_))
        )
}

/// A reply fork includes its run. Editing a prompt starts immediately before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum ForkPoint {
    #[default]
    LatestStable,
    Run {
        run_id: Uuid,
    },
    BeforeRun {
        run_id: Uuid,
    },
}

impl From<Uuid> for ForkPoint {
    fn from(run_id: Uuid) -> Self {
        Self::Run { run_id }
    }
}

/// Both IDs are captured before confirmation. A new head invalidates the request.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RollbackTarget {
    pub before_run_id: Uuid,
    pub expected_last_run_id: Uuid,
}

/// A new provider-owned session in the source environment, independent of the Ice thread.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexCopy {
    pub native_id: String,
    pub cwd: PathBuf,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeHandoff {
    pub native_id: String,
    pub cwd: PathBuf,
    pub handoff_id: Uuid,
}

pub struct MessageTarget {
    pub project_id: String,
    pub thread_id: Option<String>,
    pub draft_id: Option<String>,
    pub workspace_strategy: Option<WorkspaceStrategy>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(
    tag = "type",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum WorkspaceStrategy {
    Root {
        #[serde(skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
    },
    ExistingWorktree {
        worktree_path: PathBuf,
        #[serde(skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
    },
    Worktree {
        base_ref: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        start_from_origin: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        repositories: Option<Vec<serde_json::Value>>,
    },
}

impl WorkspaceStrategy {
    pub fn worktree(base_ref: String, branch: Option<String>) -> Self {
        Self::Worktree {
            base_ref,
            branch,
            start_from_origin: None,
            repositories: None,
        }
    }
}

pub struct OutgoingMessage {
    pub id: Uuid,
    pub text: String,
    pub options: TurnOptions,
}

/// Retained attachments already belong to the queued run. Only new files
/// need to be staged locally or uploaded to the remote environment.
pub enum QueueUpdate {
    Edit {
        text: String,
        retained: Vec<Attachment>,
        files: Vec<PathBuf>,
    },
    Cancel,
}

impl OutgoingMessage {
    pub fn new(text: String, options: TurnOptions) -> Self {
        Self {
            id: Uuid::new_v4(),
            text,
            options,
        }
    }
}

/// User decision on an agent's pending `ice_environment_link` confirmation card.
#[derive(Clone, Debug)]
pub enum LinkDecision {
    Link {
        address: String,
        credential: String,
        access: Option<String>,
    },
    Decline,
}

/// User decision on an agent's pending `ice_thread_handoff` confirmation card.
#[derive(Clone, Debug)]
pub enum HandoffDecision {
    Accept {
        environment_id: Option<String>,
        project_id: Option<String>,
    },
    Decline,
}

pub enum SecretAnswer {
    Decline,
    Save(BTreeMap<String, String>),
}

#[async_trait::async_trait]
pub trait ChatService: Send + Sync {
    fn to_owned_service(&self) -> Box<dyn ChatService>;

    async fn composer_inventory(
        &self,
        instance: &str,
        cwd: &Path,
    ) -> io::Result<crate::provider::inventory::Inventory>;

    async fn dispatch_message(
        &self,
        thread_id: String,
        model: ModelSelection,
        message: OutgoingMessage,
        files: Vec<PathBuf>,
        mode: crate::provider::DispatchMode,
        fresh_context: bool,
    ) -> io::Result<String>;

    fn send_message(
        &self,
        target: MessageTarget,
        model: ModelSelection,
        message: OutgoingMessage,
        title_model: Option<String>,
        files: Vec<PathBuf>,
    ) -> io::Result<String>;

    async fn send_queued_now(
        &self,
        thread_id: &str,
        queued: Uuid,
        target: Option<Uuid>,
    ) -> io::Result<()>;

    async fn resume_queue(&self, thread_id: &str, expected_first: Uuid) -> io::Result<()>;

    fn update_queued(&self, thread_id: &str, queued: Uuid, update: QueueUpdate) -> io::Result<()>;

    fn interrupt(&self, thread_id: &str, run: Uuid) -> io::Result<()>;

    fn respond_to_approval(
        &self,
        thread_id: &str,
        run: Uuid,
        approval: Uuid,
        approved: bool,
    ) -> io::Result<()>;

    fn answer_secret(&self, thread: &str, request: Uuid, answer: SecretAnswer) -> io::Result<()>;

    async fn resolve_link_request(
        &self,
        thread: &str,
        request_id: &str,
        decision: LinkDecision,
    ) -> io::Result<()>;

    async fn resolve_thread_handoff(
        &self,
        thread: &str,
        decision: HandoffDecision,
    ) -> io::Result<()>;

    fn dismiss_question(&self, thread: &str, request: Uuid) -> io::Result<()>;

    async fn answer_questions(
        &self,
        thread: &str,
        request: Uuid,
        answers: serde_json::Map<String, serde_json::Value>,
    ) -> io::Result<()>;

    async fn upload_feedback(&self, thread: &str, reason: Option<&str>) -> io::Result<String>;
}

#[async_trait::async_trait]
pub trait ProjectService: Send + Sync {
    fn to_owned_service(&self) -> Box<dyn ProjectService>;

    async fn generate_commit_subject(&self, thread_id: &str, stage_all: bool)
    -> io::Result<String>;

    fn create_git_project(
        &self,
        parent: &Path,
        cwd: &Path,
        name: &str,
        remote: Option<&str>,
    ) -> io::Result<Project>;

    async fn previous_subagents(&self, thread_id: &str) -> io::Result<Vec<Subagent>>;

    fn data_directory(&self) -> &Path;

    fn environment(&self) -> &EnvironmentIdentity;

    fn project_root(&self, project_id: &str) -> io::Result<PathBuf>;
}
