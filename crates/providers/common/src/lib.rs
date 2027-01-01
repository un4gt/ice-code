//! Conversation operations and runtime helpers shared by provider adapters.

use std::{
    io,
    path::{Path, PathBuf},
};

use futures_util::future::BoxFuture;
use ice::orchestration::{
    Activity, ApprovalPrompt, MessagePhase, Subagent, TokenUsage, TurnOptions, record_subagents,
};
use serde::{Deserialize, Serialize};

pub mod command;
mod context;
pub use context::ContextState;
pub mod discovery;
pub mod handoff;
#[cfg(windows)]
pub mod process_tree;

/// Maximum retained byte length for streamed or recorded activity details.
pub const DETAIL_BYTES: usize = 24 * 1024;

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum BackgroundCommand {
    StopWorkflow { id: String },
    Wait { ids: Vec<String>, waiting: bool },
}

pub type BackgroundReply = tokio::sync::oneshot::Sender<io::Result<serde_json::Value>>;

/// A connected provider. The caller selects and connects the adapter before
/// calling these methods, so provider-specific configuration stays local.
pub trait Provider: Send {
    /// Latest confirmed window for this native session. Never performs I/O.
    fn context_usage(&self, thread_id: &str) -> Option<&ice::orchestration::ContextUsage>;

    /// True while closing this session would stop a known background command.
    fn has_running_background_commands(&self) -> bool {
        false
    }

    fn background(&mut self, _turn: &Turn, _command: BackgroundCommand, reply: BackgroundReply) {
        let _ = reply.send(Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "This provider does not manage native background tasks",
        )));
    }

    fn open_thread<'a>(
        &'a mut self,
        request: ThreadRequest<'a>,
    ) -> BoxFuture<'a, io::Result<String>>;

    fn start_turn<'a>(&'a mut self, request: TurnRequest<'a>) -> BoxFuture<'a, io::Result<Turn>>;

    fn steer_turn<'a>(
        &'a mut self,
        turn: &'a Turn,
        message_id: &'a str,
        text: &'a str,
        files: &'a [FileInput],
    ) -> BoxFuture<'a, io::Result<()>>;

    fn interrupt_turn<'a>(&'a mut self, turn: &'a Turn) -> BoxFuture<'a, io::Result<()>>;

    fn respond_to_approval<'a>(
        &'a mut self,
        id: &'a RequestId,
        approved: bool,
    ) -> BoxFuture<'a, io::Result<()>>;

    fn answer_questions<'a>(
        &'a mut self,
        id: &'a RequestId,
        answers: serde_json::Value,
    ) -> BoxFuture<'a, io::Result<()>>;

    /// Read the next event in arrival order. A caller can cancel the wait
    /// before interrupting an active turn.
    fn next_event(&mut self) -> BoxFuture<'_, io::Result<ProviderEvent>>;
}

#[derive(Debug)]
pub struct TurnRequest<'a> {
    pub thread_id: &'a str,
    pub text: &'a str,
    pub files: &'a [FileInput],
    pub model: Option<&'a str>,
    pub workspace: Option<&'a Path>,
    pub options: &'a TurnOptions,
    pub output_instructions: Option<&'a str>,
    pub context: &'a [(uuid::Uuid, String)],
}

#[derive(Debug)]
pub struct FileInput {
    pub path: PathBuf,
    pub image: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, Hash)]
#[serde(untagged)]
pub enum RequestId {
    Number(i64),
    String(String),
}

#[derive(Debug)]
pub enum ThreadRequest<'a> {
    New {
        cwd: &'a Path,
        model: Option<&'a str>,
    },
    Resume {
        thread_id: &'a str,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    pub thread_id: String,
    pub turn_id: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ProviderEvent {
    /// A retry owned by the provider, never an instruction to resend the turn.
    /// Some providers stop reporting counts while waiting for the network.
    Retry {
        turn: Turn,
        attempt: Option<u32>,
        max_attempts: Option<u32>,
        reason: ice::orchestration::RetryReason,
    },
    /// An input entered native history. Never synthesize this from an RPC
    /// acknowledgement, unrelated output or successful turn completion.
    InputIncluded {
        turn: Turn,
        message_id: String,
    },
    TextDelta {
        turn: Turn,
        item_id: String,
        delta: String,
    },
    TextCompleted {
        turn: Turn,
        item_id: String,
        text: String,
    },
    TextPhase {
        turn: Turn,
        item_id: String,
        phase: MessagePhase,
    },
    Activity {
        turn: Turn,
        item: Activity,
    },
    ActivityDelta {
        turn: Turn,
        item_id: String,
        delta: String,
    },
    Diff {
        turn: Turn,
        patch: String,
    },
    ClaudeCache {
        turn: Turn,
        used_tokens: u64,
        expires_at: Option<i64>,
    },
    ContextUsage {
        turn: Turn,
        usage: ice::orchestration::ContextUsage,
    },
    SessionContextUsage {
        thread_id: String,
        model: Option<String>,
        usage: ice::orchestration::ContextUsage,
    },
    Usage {
        turn: Turn,
        total: TokenUsage,
        last: TokenUsage,
    },
    /// Lifecycle observations only. The adapter keeps its native stream open
    /// for any outstanding parent reply and emits TurnFinished after it settles.
    Subagents {
        parent: String,
        parent_turn_id: Option<String>,
        agents: Vec<Subagent>,
        discover: bool,
    },
    ApprovalRequested {
        turn: Turn,
        id: RequestId,
        prompt: ApprovalPrompt,
    },
    ApprovalResolved(RequestId),
    Questions {
        turn: Turn,
        id: RequestId,
        questions: Vec<serde_json::Value>,
    },
    AsyncQuestions {
        turn: Turn,
        item_id: String,
        questions: Vec<serde_json::Value>,
    },
    ModelChanged {
        turn: Turn,
        model: Option<String>,
        reasoning_effort: Option<Option<String>>,
    },
    TurnFinished {
        turn: Turn,
        status: TurnStatus,
    },
}

impl ProviderEvent {
    /// Keep native agent updates local to their owner. A nested agent has
    /// its own turn IDs, so match its already-discovered parent instead.
    pub fn apply_subagents(self, turn: &Turn, thread_id: &str, known: &mut Vec<Subagent>) -> bool {
        let Self::Subagents {
            parent,
            parent_turn_id,
            mut agents,
            discover,
        } = self
        else {
            return false;
        };
        if parent == turn.thread_id {
            if parent_turn_id.is_some_and(|id| id != turn.turn_id) {
                return false;
            }
        } else if !known.iter().any(|agent| agent.id == parent) {
            return false;
        }
        agents.retain(|agent| {
            !agent.id.is_empty()
                && agent.id != parent
                && agent.id != turn.thread_id
                && agent.id != thread_id
        });
        record_subagents(known, agents, discover)
    }

    pub fn timeline_turn(&self) -> Option<&Turn> {
        match self {
            Self::TextDelta { turn, .. }
            | Self::TextCompleted { turn, .. }
            | Self::TextPhase { turn, .. }
            | Self::Activity { turn, .. }
            | Self::ActivityDelta { turn, .. } => Some(turn),
            _ => None,
        }
    }

    pub fn apply_timeline(self, run: &mut ice::orchestration::Run) -> bool {
        match self {
            Self::TextDelta { item_id, delta, .. } => run.update_reply(item_id, &delta, false),
            Self::TextCompleted { item_id, text, .. } => run.update_reply(item_id, &text, true),
            Self::TextPhase { item_id, phase, .. } => run.set_reply_phase(&item_id, phase),
            Self::Activity { item, .. } => {
                if run.activities.iter().any(|old| old == &item) {
                    return false;
                }
                run.record_activity(item);
            }
            Self::ActivityDelta { item_id, delta, .. } => {
                let Some(activity) = run.activities.iter_mut().find(|item| item.id == item_id)
                else {
                    return false;
                };
                let detail = activity.detail.get_or_insert_with(String::new);
                let remaining = DETAIL_BYTES.saturating_sub(detail.len());
                let end = delta.floor_char_boundary(remaining.min(delta.len()));
                if end == 0 {
                    return false;
                }
                detail.push_str(&delta[..end]);
            }
            _ => return false,
        }
        true
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum TurnStatus {
    Completed,
    Interrupted,
    ProviderFailed(ice::provider::failure::ProviderFailure),
    Failed { message: Option<String> },
    UsageLimit { message: String },
    InvalidHistory { message: String },
}
