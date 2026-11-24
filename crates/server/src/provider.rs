//! Conversation operations shared by provider adapters.

use std::{io, path::Path};

use futures_util::future::BoxFuture;
use t3coder_core::orchestration::TokenUsage;

mod codex;

pub use codex::Codex;

/// A connected provider. The caller selects and connects the adapter before
/// calling these methods, so provider-specific configuration stays local.
pub trait Provider: Send {
    fn open_thread<'a>(
        &'a mut self,
        request: ThreadRequest<'a>,
    ) -> BoxFuture<'a, io::Result<String>>;

    fn start_turn<'a>(&'a mut self, request: TurnRequest<'a>) -> BoxFuture<'a, io::Result<Turn>>;

    fn interrupt_turn<'a>(&'a mut self, turn: &'a Turn) -> BoxFuture<'a, io::Result<()>>;

    /// Read the next event in arrival order. A caller can cancel the wait
    /// before interrupting an active turn.
    fn next_event(&mut self) -> BoxFuture<'_, io::Result<ProviderEvent>>;
}

#[derive(Debug)]
pub struct TurnRequest<'a> {
    pub thread_id: &'a str,
    pub text: &'a str,
    pub model: Option<&'a str>,
    /// Apply the workspace-write policy when the caller supplies a project directory.
    pub workspace: Option<&'a Path>,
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
    Usage {
        turn: Turn,
        total: TokenUsage,
        last: TokenUsage,
    },
    TurnFinished {
        turn: Turn,
        status: TurnStatus,
    },
}

#[derive(Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TurnStatus {
    Completed,
    Interrupted,
    Failed { message: Option<String> },
}
