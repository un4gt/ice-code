//! Project and conversation state shared by local clients.

use std::{collections::BTreeMap, io, path::PathBuf, sync::Arc};

use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

mod conversation;
pub mod export;
mod scheduled;
mod search;
pub use search::{MessageMatch, message_matches};
mod side_chat;
mod subagents;
mod thread_index;
pub use thread_index::{HistoryReader, RunUsage, ThreadIndex, UsageReader};
mod threads;

pub use conversation::{
    Activity, ActivityKind, ActivityStatus, Attachment, AttachmentKind, LinkRequest,
    LinkRequestStatus, MessagePhase, ProviderRetry, RetryReason, RunItem, SecretDelivery,
    SecretField, SecretRequest, SecretStatus,
};
pub use scheduled::{Schedule, ScheduledRunStatus, ScheduledTask, ScheduledTaskSettings};
pub use side_chat::SideChat;
pub use subagents::{Subagent, SubagentStatus, record_subagents};
pub use threads::{
    LastTitleRegeneration, NativeImport, NativeRollback, ThreadHandoffState, ThreadImportSource,
    ThreadMetadata, ThreadMutation, ThreadSection, TitleOutcome, TitleRegeneration,
};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModelSelection {
    #[serde(alias = "provider")]
    pub instance_id: String,
    pub model: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProviderModel {
    pub slug: String,
    pub name: String,
    pub is_default: bool,
    pub reasoning_efforts: Vec<String>,
    pub default_reasoning_effort: Option<String>,
    pub supports_fast: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fast_service_tier: Option<FastServiceTier>,
}

/// The provider's wire ID for the Fast choice. Boolean fast-mode providers
/// advertise supports_fast without a service tier.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FastServiceTier {
    pub id: String,
    pub is_default: bool,
    /// Some providers used this selectable model slug before exposing speed separately.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_slug: Option<String>,
}

impl ProviderModel {
    pub fn matches_slug(&self, slug: &str) -> bool {
        self.slug == slug
            || self
                .fast_service_tier
                .as_ref()
                .and_then(|tier| tier.model_slug.as_deref())
                == Some(slug)
    }
}

impl FastServiceTier {
    pub fn from_catalog<'a>(
        ids: impl Iterator<Item = &'a str>,
        default: Option<&str>,
    ) -> Option<Self> {
        let id = ids
            .filter(|id| matches!(*id, "fast" | "priority"))
            .max_by_key(|id| (Some(*id) == default, *id == "priority"))?;
        Some(Self {
            id: id.to_owned(),
            is_default: Some(id) == default,
            model_slug: None,
        })
    }

    pub fn id_for(&self, speed: ModelSpeed) -> &str {
        match speed {
            ModelSpeed::Fast => &self.id,
            ModelSpeed::Standard => "default",
        }
    }

    pub fn default_speed(&self) -> ModelSpeed {
        if self.is_default {
            ModelSpeed::Fast
        } else {
            ModelSpeed::Standard
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ModelSpeed {
    Standard,
    Fast,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum PermissionMode {
    #[serde(rename = "approval-required")]
    Supervised,
    AutoAcceptEdits,
    Auto,
    FullAccess,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InteractionMode {
    #[default]
    Default,
    Plan,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct TurnOptions {
    pub reasoning_effort: Option<String>,
    pub speed: Option<ModelSpeed>,
    pub permissions: Option<PermissionMode>,
    pub interaction_mode: InteractionMode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ApprovalKind {
    Command,
    FileChange,
    McpElicitation,
}

impl ApprovalKind {
    pub fn request_kind(self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::FileChange => "file-change",
            Self::McpElicitation => "mcp-elicitation",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalPrompt {
    pub kind: ApprovalKind,
    pub detail: Option<String>,
    pub directory: Option<String>,
    pub reason: Option<String>,
    pub can_approve: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct PendingApproval {
    pub id: Uuid,
    pub created_at: String,
    pub prompt: ApprovalPrompt,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingQuestion {
    pub id: Uuid,
    pub created_at: String,
    pub questions: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub message_response: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Project {
    pub id: String,
    pub root: PathBuf,
    pub title: String,
    pub default_model: Option<ModelSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_model_options: Option<TurnOptions>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scripts: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tracked_folders: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tracked_folder_names: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub discovered_folders: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_thread_env_mode: Option<crate::environment::ThreadEnvironmentMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_icon: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub favicon_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_pull: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Thread {
    pub id: String,
    pub project_id: String,
    pub title: String,
    pub model: ModelSelection,
    /// Native continuation for this thread's provider instance.
    pub native_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subagents: Vec<Subagent>,
    pub runs: Vec<Run>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queued: Vec<QueuedRun>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub cancelled_queue: BTreeMap<Uuid, String>,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub metadata: ThreadMetadata,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub title_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_chat: Option<SideChat>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Run {
    pub id: Uuid,
    pub model: ModelSelection,
    #[serde(default)]
    pub options: TurnOptions,
    #[serde(skip)]
    pub approvals: Vec<PendingApproval>,
    #[serde(skip)]
    pub questions: Vec<PendingQuestion>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secret_requests: Vec<SecretRequest>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub link_requests: Vec<LinkRequest>,
    pub message_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_thread_id: Option<String>,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    pub replies: Vec<AssistantMessage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub activities: Vec<Activity>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steering: Vec<SteeredMessage>,
    /// Live diagnostic only. An old wait must not survive a server restart.
    #[serde(skip)]
    pub provider_wait: Option<ProviderWait>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<RunItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<Arc<str>>,
    /// Position in the server's local history, before filtering visible messages.
    #[serde(skip)]
    pub remote_diff_turn_count: Option<usize>,
    pub status: RunStatus,
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_failure: Option<crate::provider::failure::ProviderFailure>,
    /// Server-side restrictions such as scheduled tasks are not projected to clients.
    #[serde(skip)]
    pub remote_retry_blocked: bool,
    #[serde(skip)]
    pub remote_edit_blocked: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub usage_limit_reached: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stop_requested: bool,
    pub requested_at: String,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_usage: Option<TokenUsage>,
    /// Most recent context report, independent of accumulated request usage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_usage: Option<ContextUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_cache_expires_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<RunOutput>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivery: Option<MessageDelivery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restart_of: Option<Uuid>,
    /// A normal follow-up waiting for this turn's automatic compaction to finish.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steer_when_ready_run_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scheduled_task: Option<Uuid>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fresh_context: bool,
}

pub fn compact_command(prompt: &str) -> bool {
    prompt
        .split_whitespace()
        .next()
        .is_some_and(|word| word.eq_ignore_ascii_case("/compact"))
}

impl Run {
    pub const DELEGATED_TASK_COMPLETION_PREFIX: &str = "ice-task-completion:";

    pub fn is_compacting(&self) -> bool {
        self.activities.iter().any(|activity| {
            activity.kind == ActivityKind::Compaction && activity.status == ActivityStatus::Running
        })
    }

    pub fn is_compact_command(&self) -> bool {
        self.attachments.is_empty() && compact_command(&self.prompt)
    }

    pub fn completed_compaction(&self) -> bool {
        (self.is_compact_command() && self.status == RunStatus::Completed)
            || self.activities.iter().any(|item| {
                item.kind == ActivityKind::Compaction && item.status == ActivityStatus::Completed
            })
    }

    pub fn delegated_task_completion_id(&self) -> Option<&str> {
        self.message_id
            .strip_prefix(Self::DELEGATED_TASK_COMPLETION_PREFIX)
            .filter(|id| Uuid::parse_str(id).is_ok())
    }

    pub fn has_editable_prompt(&self) -> bool {
        !self.remote_edit_blocked
            && !self.status.is_active()
            && !self.is_system_delivery()
            && self.scheduled_task.is_none()
            && !self.is_compact_command()
            && (!self.prompt.trim().is_empty() || !self.attachments.is_empty())
    }

    pub fn is_system_delivery(&self) -> bool {
        self.delegated_task_completion_id().is_some()
    }

    /// Steer reuses a native turn, so it cannot change the model or live permissions.
    pub fn steer_compatible(
        &self,
        model: &ModelSelection,
        options: &TurnOptions,
        driver: crate::provider::ProviderDriver,
    ) -> bool {
        !self.stop_requested
            && !self.is_compact_command()
            && &self.model == model
            && driver.supports_steer()
            && !driver.permission_change_requires_new_turn(&self.options, options)
    }

    /// A user could still send a real follow-up during an old automatic turn.
    pub fn chat_message_id(&self) -> Option<&str> {
        if self.is_system_delivery() {
            self.steering.first().map(|message| message.id.as_str())
        } else {
            Some(&self.message_id)
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QueueHold {
    UserStopped,
    ServerRestarted,
    ProviderFailed,
    ProviderUnavailable,
    InvalidRequest,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct QueuedRun {
    pub run: Run,
    pub fresh_context: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hold: Option<QueueHold>,
}

impl QueuedRun {
    pub fn new(run: Run, fresh_context: bool) -> Self {
        Self {
            run,
            fresh_context,
            hold: None,
        }
    }

    pub fn can_steer(&self, active: &Run, driver: crate::provider::ProviderDriver) -> bool {
        !self.fresh_context
            && self.run.output_schema.is_none()
            && !self.run.is_system_delivery()
            && self.run.scheduled_task.is_none()
            && self.run.restart_of.is_none()
            && !self.run.is_compact_command()
            && active.status == RunStatus::Running
            && active.provider_turn_id.is_some()
            && active.steer_compatible(&self.run.model, &self.run.options, driver)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct RunOutput {
    pub value: serde_json::Value,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct SteeredMessage {
    pub id: String,
    pub text: String,
    pub attachments: Vec<Attachment>,
    pub created_at: String,
    /// Older histories did not distinguish submission from a native input event.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<SteerReceipt>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SteerReceipt {
    Submitted,
    /// The provider recorded the exact input in the active conversation.
    /// This does not prove the model has answered it.
    Included,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ProviderWait {
    pub stage: WaitStage,
    pub idle_seconds: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WaitStage {
    Starting,
    Response,
    Tool,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MessageDelivery {
    Started,
    Queued,
    Steered,
    Restarted,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ContextUsage {
    pub used_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_processed_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_compact_threshold: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<ContextCost>,
    /// ACP commands belong to the provider session, not to the global model catalog.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub compact_advertised: bool,
}

impl ContextUsage {
    /// Partial live samples can omit limits. Only inherit them within the
    /// same model, native session and compaction boundary.
    pub fn retain_window(&mut self, previous: Option<&Self>) {
        self.max_tokens = self.max_tokens.filter(|limit| *limit > 0);
        if let Some(previous) = previous {
            self.max_tokens = self
                .max_tokens
                .or(previous.max_tokens.filter(|limit| *limit > 0));
            if self.max_tokens == previous.max_tokens {
                self.auto_compact_threshold = self
                    .auto_compact_threshold
                    .or(previous.auto_compact_threshold);
            }
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ContextCost {
    pub amount: serde_json::Number,
    pub currency: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsage {
    /// Total input including cache reads and writes.
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    #[serde(default)]
    pub cache_creation_tokens: u64,
    /// Total output including reasoning.
    pub output_tokens: u64,
    #[serde(default)]
    pub reasoning_tokens: u64,
}

impl TokenUsage {
    pub fn add(&mut self, usage: Self) {
        self.input_tokens = self.input_tokens.saturating_add(usage.input_tokens);
        self.cached_input_tokens = self
            .cached_input_tokens
            .saturating_add(usage.cached_input_tokens);
        self.cache_creation_tokens = self
            .cache_creation_tokens
            .saturating_add(usage.cache_creation_tokens);
        self.output_tokens = self.output_tokens.saturating_add(usage.output_tokens);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(usage.reasoning_tokens);
    }

    pub fn total(self) -> u64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }

    /// Only the input and output totals establish a reset. Optional cache
    /// and reasoning details may be omitted on a later sample.
    pub fn delta_since(self, previous: Self) -> Option<Self> {
        Some(Self {
            input_tokens: self.input_tokens.checked_sub(previous.input_tokens)?,
            cached_input_tokens: self
                .cached_input_tokens
                .saturating_sub(previous.cached_input_tokens),
            cache_creation_tokens: self
                .cache_creation_tokens
                .saturating_sub(previous.cache_creation_tokens),
            output_tokens: self.output_tokens.checked_sub(previous.output_tokens)?,
            reasoning_tokens: self
                .reasoning_tokens
                .saturating_sub(previous.reasoning_tokens),
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct AssistantMessage {
    pub id: Uuid,
    pub native_item_id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<MessagePhase>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum RunStatus {
    Starting,
    Running,
    Completed,
    Interrupted,
    Failed,
}

impl RunStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Running)
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Workspace {
    pub sequence: u64,
    pub projects: BTreeMap<String, Project>,
    pub threads: ThreadIndex,
    #[serde(default)]
    pub environment_preferences: crate::environment::Preferences,
    #[serde(default)]
    pub themes: crate::environment::ThemePreferences,
    #[serde(default)]
    pub settings_revision: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub delegated_tasks: BTreeMap<Uuid, DelegatedTask>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_transfers: Vec<ContextTransfer>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub scheduled_tasks: BTreeMap<Uuid, ScheduledTask>,
    #[serde(default)]
    pub review_guides_enabled: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub pull_request_guides: BTreeMap<String, ReviewGuideRecord>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct ReviewGuideRecord {
    pub guide: Option<serde_json::Value>,
    pub run: Option<serde_json::Value>,
    pub generation: Option<Uuid>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ContextTransfer {
    pub id: Uuid,
    pub source_thread: String,
    pub target_thread: String,
    pub status: String,
    pub context: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct DelegatedTask {
    pub id: Uuid,
    pub parent_thread: String,
    pub child_thread: String,
    pub parent_run: Uuid,
    pub wake_parent: bool,
    #[serde(default)]
    pub cancelled: bool,
    #[serde(default)]
    pub acknowledged: bool,
    #[serde(default)]
    pub delivered: bool,
}

impl Workspace {
    pub fn add_project(
        &mut self,
        id: String,
        root: PathBuf,
        title: String,
        default_model: Option<ModelSelection>,
    ) -> io::Result<Project> {
        require_text(&id, "Project ID")?;
        require_text(&title, "Project title")?;
        if let Some(project) = self.projects.get(&id) {
            return if project.root == root {
                Ok(project.clone())
            } else {
                Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "Project ID is already in use",
                ))
            };
        }
        if self.projects.values().any(|project| project.root == root) {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "This folder is already registered as a project",
            ));
        }
        let now = timestamp();
        let project = Project {
            id,
            root,
            title,
            default_model,
            default_model_options: None,
            scripts: Vec::new(),
            tracked_folders: Vec::new(),
            tracked_folder_names: BTreeMap::new(),
            discovered_folders: BTreeMap::new(),
            default_thread_env_mode: None,
            project_icon: None,
            favicon_path: None,
            pinned_at: None,
            auto_pull: None,
            archived_at: None,
            created_at: now.clone(),
            updated_at: now,
        };
        self.projects.insert(project.id.clone(), project.clone());
        Ok(project)
    }

    pub fn open_thread(
        &mut self,
        id: String,
        project_id: String,
        title: String,
        model: ModelSelection,
    ) -> io::Result<()> {
        require_text(&id, "Thread ID")?;
        require_text(&title, "Thread title")?;
        if !self.projects.contains_key(&project_id) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Project does not exist",
            ));
        }
        if let Some(thread) = self.threads.summary(&id) {
            return if thread.project_id == project_id {
                Ok(())
            } else {
                Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "Thread ID is already in use",
                ))
            };
        }
        let now = timestamp();
        self.threads.insert(
            id.clone(),
            Arc::new(Thread {
                id,
                project_id,
                title,
                model,
                native_id: None,
                subagents: Vec::new(),
                runs: Vec::new(),
                queued: Vec::new(),
                cancelled_queue: BTreeMap::new(),
                created_at: now.clone(),
                updated_at: now,
                metadata: ThreadMetadata::default(),
                branch: None,
                title_revision: 0,
                side_chat: None,
            }),
        );
        Ok(())
    }

    pub fn thread_mut(&mut self, id: &str) -> io::Result<&mut Thread> {
        self.threads
            .try_get_mut(id)?
            .map(Arc::make_mut)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Thread does not exist"))
    }

    /// Recover a persisted conversation when no provider process survives a server restart.
    pub fn recover_runs(&mut self) {
        for thread in self.threads.resident_mut() {
            // A queued legacy completion must never start a new parent turn on restart.
            if thread
                .queued
                .iter()
                .any(|queued| queued.run.is_system_delivery())
            {
                Arc::make_mut(thread)
                    .queued
                    .retain(|queued| !queued.run.is_system_delivery());
            }
            let needs_recovery = thread.metadata.title_regeneration.is_some()
                || thread.runs.last().is_some_and(|run| run.status.is_active())
                || thread.subagents.iter().any(|agent| {
                    matches!(
                        agent.status,
                        SubagentStatus::Running | SubagentStatus::Pending
                    )
                });
            if !needs_recovery {
                continue;
            }
            let thread = Arc::make_mut(thread);
            thread.metadata.title_regeneration = None;
            let mut changed = false;
            if let Some(run) = thread.runs.last_mut().filter(|run| run.status.is_active()) {
                run.finish(
                    RunStatus::Interrupted,
                    Some("Server restarted during this run".into()),
                );
                changed = true;
            }
            for agent in &mut thread.subagents {
                if matches!(
                    agent.status,
                    SubagentStatus::Running | SubagentStatus::Pending
                ) {
                    agent.status = SubagentStatus::Interrupted;
                    changed = true;
                }
            }
            if changed {
                thread.updated_at = timestamp();
            }
        }
    }
}

impl Thread {
    pub fn supports_manual_compaction(
        &self,
        driver: crate::provider::ProviderDriver,
        usage: Option<&ContextUsage>,
    ) -> bool {
        use crate::provider::ProviderDriver;
        if self.is_side_chat() || self.metadata.archived_at.is_some() {
            return false;
        }
        match driver {
            ProviderDriver::Codex
            | ProviderDriver::Claude
            | ProviderDriver::Pi
            | ProviderDriver::OpenCode => true,
            ProviderDriver::Acp | ProviderDriver::Antigravity => {
                usage.is_some_and(|u| u.compact_advertised)
            }
        }
    }

    pub fn context_usage(&self) -> Option<ContextUsage> {
        for run in self.local_runs().iter().rev() {
            match self.context_sample(run) {
                std::ops::ControlFlow::Break(sample) => return sample.cloned(),
                std::ops::ControlFlow::Continue(()) => {}
            }
        }
        None
    }

    /// Stop at a sample or session boundary, otherwise inherit the previous sample.
    pub fn context_sample<'a>(
        &self,
        run: &'a Run,
    ) -> std::ops::ControlFlow<Option<&'a ContextUsage>> {
        use std::ops::ControlFlow::{Break, Continue};
        if self.native_id.is_none()
            || run.model != self.model
            || run.provider_thread_id.is_some() && run.provider_thread_id != self.native_id
        {
            return Break(None);
        }
        if run.context_usage.is_some() || run.fresh_context || run.completed_compaction() {
            return Break(run.context_usage.as_ref());
        }
        Continue(())
    }

    pub fn can_edit_history(&self) -> bool {
        self.metadata.native_handoff_id.is_none() && self.idle_for_history()
    }

    pub fn rollback_pending(&self) -> bool {
        self.metadata.native_rollback.is_some() || self.metadata.remote_rollback_pending
    }

    fn idle_for_history(&self) -> bool {
        !self.rollback_pending()
            && !self.is_side_chat()
            && !self.is_subagent()
            && self.metadata.archived_at.is_none()
            && !self.runs.last().is_some_and(|run| run.status.is_active())
    }

    pub fn ensure_native_writable(&self) -> io::Result<()> {
        if self.rollback_pending() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "ICE Code must verify the pending Codex revert before writing to this conversation. Restore access to Codex and restart the server to retry.",
            ));
        }
        if self.metadata.native_handoff_id.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "This conversation is open in the native client. Close it there and sync back to ICE Code before sending.",
            ));
        }
        Ok(())
    }

    pub fn local_runs(&self) -> &[Run] {
        &self.runs[self.metadata.inherited_runs.min(self.runs.len())..]
    }

    /// Only restore a complete local follow-up into a draft. An absent receipt
    /// on an older message gives us no reliable information about delivery.
    pub fn recoverable_follow_up(&self, run_id: Uuid, message_id: &str) -> Option<&SteeredMessage> {
        if !self.can_edit_history() {
            return None;
        }
        let run = self
            .local_runs()
            .iter()
            .rev()
            .find(|run| run.id == run_id)?;
        if run.is_system_delivery() || run.status.is_active() || run.remote_edit_blocked {
            return None;
        }
        run.steering.iter().find(|input| {
            input.id == message_id
                && input.receipt == Some(SteerReceipt::Submitted)
                && (!input.text.is_empty() || !input.attachments.is_empty())
        })
    }

    /// Only a user's latest, unsubmitted message can be retried in place.
    pub fn retryable_unsent(&self) -> Option<&Run> {
        let run = self.local_runs().last()?;
        (run.status == RunStatus::Failed
            && run.provider_failure?.retryable_before_prompt()
            && !run.remote_retry_blocked
            && !self.is_subagent()
            && !self.is_side_chat()
            && run.provider_turn_id.is_none()
            && run.started_at.is_none()
            && run.items.is_empty()
            && run.replies.is_empty()
            && run.activities.is_empty()
            && run.steering.is_empty()
            && run.scheduled_task.is_none()
            && run.restart_of.is_none()
            && !run.is_system_delivery()
            && !run.stop_requested
            && run.model == self.model
            && self.queued.is_empty()
            && !self.metadata.queue_held
            && self.metadata.archived_at.is_none())
        .then_some(run)
    }

    pub fn select_model(&mut self, model: ModelSelection) -> io::Result<()> {
        self.ensure_native_writable()?;
        if model.instance_id != self.model.instance_id && self.native_id.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Start a new thread to change provider instances",
            ));
        }
        self.model = model;
        self.updated_at = timestamp();
        Ok(())
    }

    /// Reserve a single active run. Retrying the same client message does not start another run.
    pub fn begin(
        &mut self,
        message_id: String,
        prompt: String,
        model: Option<ModelSelection>,
    ) -> io::Result<Option<Uuid>> {
        self.begin_with_options(message_id, prompt, model, TurnOptions::default())
    }

    pub fn begin_with_options(
        &mut self,
        message_id: String,
        prompt: String,
        model: Option<ModelSelection>,
        options: TurnOptions,
    ) -> io::Result<Option<Uuid>> {
        self.begin_with_attachments(message_id, prompt, Vec::new(), model, options)
    }

    pub fn begin_with_attachments(
        &mut self,
        message_id: String,
        prompt: String,
        attachments: Vec<Attachment>,
        model: Option<ModelSelection>,
        options: TurnOptions,
    ) -> io::Result<Option<Uuid>> {
        self.ensure_native_writable()?;
        require_text(&message_id, "Message ID")?;
        if let Some(run) = self.runs.iter().find(|run| run.message_id == message_id) {
            return if run.prompt == prompt && run.attachments == attachments {
                Ok(None)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "Message ID is already in use",
                ))
            };
        }
        if prompt.trim().is_empty() && attachments.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Enter a message or add an attachment",
            ));
        }
        if self.runs.last().is_some_and(|run| run.status.is_active()) {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                "This thread already has an active run",
            ));
        }
        if let Some(model) = model {
            self.select_model(model)?;
        }
        let run = Run::new(self.model.clone(), options, message_id, prompt, attachments);
        let id = run.id;
        self.updated_at.clone_from(&run.requested_at);
        self.runs.push(run);
        Ok(Some(id))
    }
}

pub enum TimelineEntry<'a> {
    Prompt,
    Reply(&'a AssistantMessage),
    Activity(&'a Activity),
    Steer(&'a SteeredMessage),
    Subagent(Uuid),
}

pub struct ChatMessage<'a> {
    pub id: String,
    pub role: &'static str,
    pub text: &'a str,
    pub created_at: &'a str,
}

impl Run {
    /// Text and navigation targets must agree with the rendered timeline.
    pub fn chat_messages(&self) -> impl DoubleEndedIterator<Item = ChatMessage<'_>> {
        self.chat_timeline()
            .into_iter()
            .filter_map(|item| match item {
                TimelineEntry::Prompt => Some(ChatMessage {
                    id: self.message_id.clone(),
                    role: "user",
                    text: &self.prompt,
                    created_at: &self.requested_at,
                }),
                TimelineEntry::Steer(message) => Some(ChatMessage {
                    id: message.id.clone(),
                    role: "user",
                    text: &message.text,
                    created_at: &message.created_at,
                }),
                TimelineEntry::Reply(reply) => Some(ChatMessage {
                    id: reply.id.to_string(),
                    role: "assistant",
                    text: &reply.text,
                    created_at: &reply.created_at,
                }),
                TimelineEntry::Activity(_) | TimelineEntry::Subagent(_) => None,
            })
    }

    /// Keep legacy wake records in storage, but expose only the conversation
    /// starting with the first actual user input and its subsequent work.
    pub fn chat_timeline(&self) -> Vec<TimelineEntry<'_>> {
        if !self.is_system_delivery() {
            return self.timeline();
        }
        if self.steering.is_empty() {
            return Vec::new();
        }
        let mut items = self.timeline();
        if let Some(first) = items
            .iter()
            .position(|entry| matches!(entry, TimelineEntry::Steer(_)))
        {
            items.drain(..first);
            items
        } else {
            self.steering.iter().map(TimelineEntry::Steer).collect()
        }
    }

    pub fn timeline(&self) -> Vec<TimelineEntry<'_>> {
        let mut items = vec![TimelineEntry::Prompt];
        if self.items.is_empty() {
            items.extend(self.activities.iter().map(TimelineEntry::Activity));
            items.extend(self.replies.iter().map(TimelineEntry::Reply));
        } else {
            use std::collections::HashMap;
            let replies: HashMap<_, _> = self.replies.iter().map(|r| (r.id, r)).collect();
            let activities: HashMap<_, _> =
                self.activities.iter().map(|a| (a.id.as_str(), a)).collect();
            let steers: HashMap<_, _> = self.steering.iter().map(|m| (m.id.as_str(), m)).collect();
            items.extend(self.items.iter().filter_map(|item| {
                match item {
                    RunItem::Reply(id) => replies.get(id).copied().map(TimelineEntry::Reply),
                    RunItem::Activity(id) => activities
                        .get(id.as_str())
                        .copied()
                        .map(TimelineEntry::Activity),
                    RunItem::Steer(id) => {
                        steers.get(id.as_str()).copied().map(TimelineEntry::Steer)
                    }
                    RunItem::Subagent(task_id) => Some(TimelineEntry::Subagent(*task_id)),
                }
            }));
        }
        items
    }

    pub fn new(
        model: ModelSelection,
        options: TurnOptions,
        message_id: String,
        prompt: String,
        attachments: Vec<Attachment>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            model,
            options,
            approvals: Vec::new(),
            questions: Vec::new(),
            secret_requests: Vec::new(),
            link_requests: Vec::new(),
            message_id,
            provider_turn_id: None,
            provider_thread_id: None,
            prompt,
            attachments,
            replies: Vec::new(),
            activities: Vec::new(),
            steering: Vec::new(),
            provider_wait: None,
            items: Vec::new(),
            diff: None,
            remote_diff_turn_count: None,
            status: RunStatus::Starting,
            usage_limit_reached: false,
            stop_requested: false,
            error: None,
            provider_failure: None,
            remote_retry_blocked: false,
            remote_edit_blocked: false,
            requested_at: timestamp(),
            started_at: None,
            completed_at: None,
            token_usage: None,
            context_usage: None,
            claude_cache_expires_at: None,
            output_schema: None,
            output: None,
            delivery: None,
            restart_of: None,
            steer_when_ready_run_id: None,
            scheduled_task: None,
            fresh_context: false,
        }
    }

    pub fn record_steering(&mut self, message: SteeredMessage) {
        self.items.push(RunItem::Steer(message.id.clone()));
        self.steering.push(message);
    }

    pub fn start(&mut self) {
        self.status = RunStatus::Running;
        self.started_at = Some(timestamp());
    }

    pub fn record_subagent(&mut self, task_id: Uuid) {
        if !self
            .items
            .iter()
            .any(|item| matches!(item, RunItem::Subagent(existing) if *existing == task_id))
        {
            self.items.push(RunItem::Subagent(task_id));
        }
    }

    pub fn update_reply(&mut self, item_id: String, text: &str, replace: bool) {
        let now = timestamp();
        let message = match self
            .replies
            .iter_mut()
            .find(|message| message.native_item_id == item_id)
        {
            Some(message) => message,
            None => {
                let id = Uuid::new_v4();
                self.items.push(RunItem::Reply(id));
                self.replies.push(AssistantMessage {
                    id,
                    native_item_id: item_id,
                    text: String::new(),
                    phase: None,
                    created_at: now.clone(),
                    updated_at: now.clone(),
                });
                self.replies.last_mut().expect("reply was appended")
            }
        };
        if replace {
            message.text.clear();
        }
        message.text.push_str(text);
        message.updated_at = now;
    }

    pub fn set_reply_phase(&mut self, item_id: &str, phase: MessagePhase) {
        if let Some(message) = self
            .replies
            .iter_mut()
            .find(|message| message.native_item_id == item_id)
        {
            message.phase = Some(phase);
        }
    }

    pub fn remove_reply(&mut self, native_item_id: &str) {
        let mut removed = Vec::new();
        self.replies.retain(|reply| {
            let keep = reply.native_item_id != native_item_id;
            if !keep {
                removed.push(reply.id);
            }
            keep
        });
        if !removed.is_empty() {
            self.items
                .retain(|item| !matches!(item, RunItem::Reply(id) if removed.contains(id)));
        }
    }

    pub fn record_activity(&mut self, mut activity: Activity) {
        if let Some(existing) = self
            .activities
            .iter_mut()
            .find(|item| item.id == activity.id)
        {
            if activity.detail.is_none() {
                activity.detail = existing.detail.take();
            }
            if activity.read_paths.is_empty() {
                activity.read_paths = std::mem::take(&mut existing.read_paths);
            }
            *existing = activity;
        } else {
            self.items.push(RunItem::Activity(activity.id.clone()));
            self.activities.push(activity);
        }
    }

    pub fn finish(&mut self, status: RunStatus, error: Option<String>) {
        self.finish_with_background_tools(status, error, false)
    }

    pub fn finish_with_background_tools(
        &mut self,
        status: RunStatus,
        error: Option<String>,
        background: bool,
    ) {
        for activity in &mut self.activities {
            if background && status == RunStatus::Completed && activity.id.starts_with("acp:tool:")
            {
                continue;
            }
            if activity.status == ActivityStatus::Running {
                activity.status = match status {
                    RunStatus::Completed => ActivityStatus::Completed,
                    RunStatus::Failed => ActivityStatus::Failed,
                    _ => ActivityStatus::Interrupted,
                };
            }
        }
        self.status = status;
        self.provider_wait = None;
        self.error = error;
        self.provider_failure = None;
        self.completed_at = Some(timestamp());
        self.approvals.clear();
        if status == RunStatus::Completed {
            self.questions.retain(|question| question.message_response);
        } else {
            self.questions.clear();
        }
        for request in &mut self.secret_requests {
            if request.status == SecretStatus::Pending {
                request.status = SecretStatus::Cancelled;
            }
        }
        if status != RunStatus::Completed {
            for request in &mut self.link_requests {
                if request.status == LinkRequestStatus::Pending {
                    request.status = LinkRequestStatus::Cancelled;
                }
            }
        }
    }
}

pub fn timestamp() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .expect("current UTC time fits RFC 3339")
}

fn require_text(value: &str, label: &str) -> io::Result<()> {
    if value.trim().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{label} is required"),
        ));
    }
    Ok(())
}
