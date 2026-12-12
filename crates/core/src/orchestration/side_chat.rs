use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::{RunStatus, Thread, Workspace};

const MAX_CONTEXT_BYTES: usize = 8 * 1024;
const MAX_MESSAGE_BYTES: usize = 2 * 1024;
const TRUNCATED: &str = "[Conversation excerpt truncated]\n";

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SideChat {
    pub parent_id: String,
    pub source_run_id: Option<Uuid>,
    pub history: String,
}

impl SideChat {
    /// Capture the latest completed parent conversation at the time the panel opens.
    pub fn capture(parent: &Thread) -> Self {
        let completed = parent
            .runs
            .iter()
            .rev()
            .filter(|run| run.status == RunStatus::Completed);
        let source_run_id = completed.clone().next().map(|run| run.id);
        let recent = completed.flat_map(|run| {
            run.replies
                .iter()
                .rev()
                .map(|reply| ("Assistant: ", reply.text.as_str()))
                .chain(std::iter::once(("User: ", run.prompt.as_str())))
        });
        let mut messages = Vec::new();
        let mut remaining = MAX_CONTEXT_BYTES - TRUNCATED.len();
        let mut truncated = false;
        for (role, message) in recent {
            if message.trim().is_empty() {
                continue;
            }
            let Some(budget) = remaining.checked_sub(role.len() + 2) else {
                truncated = true;
                break;
            };
            let limit = budget.min(MAX_MESSAGE_BYTES);
            let excerpt = if message.len() > limit {
                let start = message.ceil_char_boundary(message.len() - limit);
                truncated = true;
                &message[start..]
            } else {
                message
            };
            if excerpt.is_empty() {
                break;
            }
            remaining = budget - excerpt.len();
            messages.push((role, excerpt));
        }
        let mut history = String::new();
        if truncated {
            history.push_str(TRUNCATED);
        }
        for (role, message) in messages.into_iter().rev() {
            history.push_str(role);
            history.push_str(message);
            history.push_str("\n\n");
        }
        Self {
            parent_id: parent.id.clone(),
            source_run_id,
            history,
        }
    }
}

impl Thread {
    pub fn is_side_chat(&self) -> bool {
        self.side_chat.is_some()
    }

    pub fn is_side_chat_of(&self, parent_id: &str) -> bool {
        self.side_chat
            .as_ref()
            .is_some_and(|chat| chat.parent_id == parent_id)
    }
}

impl Workspace {
    pub fn side_chat(&self, parent_id: &str) -> Option<&Thread> {
        self.threads
            .values()
            .filter(|thread| thread.is_side_chat_of(parent_id))
            .max_by_key(|t| (&t.created_at, &t.id))
            .map(std::sync::Arc::as_ref)
    }
}
