//! Conversation operations shared by provider adapters.

use std::{
    io,
    path::{Path, PathBuf},
};

use futures_util::future::BoxFuture;
use serde::{Deserialize, Serialize};
use t3coder_core::orchestration::{Activity, ApprovalPrompt, Subagent, TokenUsage, TurnOptions};

pub(crate) mod acp;
pub(crate) mod antigravity;
pub(crate) mod claude;
pub(crate) mod codex;
pub(crate) mod discovery;
pub(crate) mod native;
pub(crate) mod opencode;
pub(crate) mod pi;
pub(crate) mod registry;

pub use codex::Codex;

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
#[non_exhaustive]
pub enum ProviderEvent {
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
    Usage {
        turn: Turn,
        total: TokenUsage,
        last: TokenUsage,
    },
    Subagents {
        parent: String,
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
    TurnFinished {
        turn: Turn,
        status: TurnStatus,
    },
}

impl ProviderEvent {
    pub(crate) fn timeline_turn(&self) -> Option<&Turn> {
        match self {
            Self::TextDelta { turn, .. }
            | Self::TextCompleted { turn, .. }
            | Self::Activity { turn, .. }
            | Self::ActivityDelta { turn, .. } => Some(turn),
            _ => None,
        }
    }

    pub(crate) fn apply_timeline(self, run: &mut t3coder_core::orchestration::Run) -> bool {
        match self {
            Self::TextDelta { item_id, delta, .. } => run.update_reply(item_id, &delta, false),
            Self::TextCompleted { item_id, text, .. } => run.update_reply(item_id, &text, true),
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
                let remaining = codex::activity::DETAIL_BYTES.saturating_sub(detail.len());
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
#[non_exhaustive]
pub enum TurnStatus {
    Completed,
    Interrupted,
    Failed { message: Option<String> },
    UsageLimit { message: String },
    InvalidHistory { message: String },
}
