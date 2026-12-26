use std::cmp::Reverse;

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
    /// Capture the parent thread's conversation context (latest stable turn plus
    /// any currently running turn) when a side chat is started or prepared.
    pub fn capture(parent: &Thread) -> Self {
        let source_run_id = parent
            .runs
            .iter()
            .rev()
            .find(|run| run.status == RunStatus::Completed)
            .map(|run| run.id);
        let recent = parent
            .runs
            .iter()
            .rev()
            .filter(|run| run.status == RunStatus::Completed || run.status.is_active())
            .flat_map(|run| {
                let user_label = if run.status.is_active() {
                    "User (in progress): "
                } else {
                    "User: "
                };
                run.replies
                    .iter()
                    .rev()
                    .map(|reply| ("Assistant: ", reply.text.as_str()))
                    .chain(std::iter::once((user_label, run.prompt.as_str())))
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

    /// Returns whether this side chat has any conversation turns or queued prompts.
    pub fn has_side_chat_usage(&self) -> bool {
        !self.runs.is_empty() || !self.queued.is_empty()
    }
}

impl Workspace {
    pub fn side_chat(&self, parent_id: &str) -> Option<&Thread> {
        self.threads
            .summaries()
            .filter(|thread| {
                thread.is_side_chat_of(parent_id) && thread.metadata.archived_at.is_none()
            })
            .max_by_key(|t| (&t.created_at, &t.id))
            .map(std::sync::Arc::as_ref)
    }

    /// Returns all live (non-archived) side chats belonging to `parent_id`, newest first.
    pub fn side_chats(&self, parent_id: &str) -> Vec<&Thread> {
        let mut chats: Vec<&Thread> = self
            .threads
            .summaries()
            .filter(|thread| {
                thread.is_side_chat_of(parent_id) && thread.metadata.archived_at.is_none()
            })
            .map(std::sync::Arc::as_ref)
            .collect();
        chats.sort_by_key(|thread| Reverse((&thread.created_at, &thread.id)));
        chats
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::orchestration::{ModelSelection, ThreadMutation};

    #[test]
    fn side_chat_usage_capture_and_cascade_archive_restore()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut ws = Workspace::default();
        ws.add_project(
            "p".into(),
            std::path::PathBuf::new(),
            "Project".into(),
            None,
        )?;
        let model = ModelSelection {
            instance_id: "claude".into(),
            model: "claude-sonnet-4-6".into(),
        };
        ws.open_thread("parent".into(), "p".into(), "Main".into(), model.clone())?;
        let parent = ws.thread_mut("parent")?;
        parent.begin("m1".into(), "First prompt".into(), None)?;
        if let Some(run) = parent.runs.last_mut() {
            run.update_reply("r1".into(), "First answer", true);
            run.finish(RunStatus::Completed, None);
        }
        parent.begin("m2".into(), "Currently running prompt".into(), None)?;
        let captured = SideChat::capture(ws.threads.get("parent").ok_or("parent")?);
        assert!(captured.history.contains("User: First prompt"));
        assert!(captured.history.contains("Assistant: First answer"));
        assert!(
            captured
                .history
                .contains("User (in progress): Currently running prompt")
        );

        // Finish active run on parent so parent can be archived.
        if let Some(run) = ws.thread_mut("parent")?.runs.last_mut() {
            run.finish(RunStatus::Completed, None);
        }

        for (id, created_at) in [
            ("s1", "2026-01-01T00:00:01Z"),
            ("s2", "2026-01-01T00:00:02Z"),
            ("s3", "2026-01-01T00:00:03Z"),
        ] {
            ws.open_thread(id.into(), "p".into(), id.into(), model.clone())?;
            let child = ws.thread_mut(id)?;
            child.created_at = created_at.into();
            child.side_chat = Some(captured.clone());
        }
        ws.thread_mut("s1")?
            .begin("sm1".into(), "Side question".into(), None)?;
        if let Some(run) = ws.thread_mut("s1")?.runs.last_mut() {
            run.finish(RunStatus::Completed, None);
        }
        // Manually archive s3 earlier than parent.
        ws.thread_mut("s3")?.metadata.archived_at = Some("2025-12-31T23:00:00Z".into());

        assert!(ws.threads.get("s1").ok_or("s1")?.has_side_chat_usage());
        assert!(!ws.threads.get("s2").ok_or("s2")?.has_side_chat_usage());
        let listed: Vec<&str> = ws
            .side_chats("parent")
            .into_iter()
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(listed, vec!["s2", "s1"]);

        // Cascade archive: archives s1 and s2, leaves s3's earlier timestamp intact.
        let now = time::OffsetDateTime::now_utc();
        ws.mutate_thread("parent", ThreadMutation::Archive(true), now)?;
        let parent_archived_at = ws
            .threads
            .get("parent")
            .ok_or("parent")?
            .metadata
            .archived_at
            .clone()
            .ok_or("missing parent archived_at")?;
        assert_eq!(
            ws.threads
                .get("s1")
                .ok_or("s1")?
                .metadata
                .archived_at
                .as_deref(),
            Some(parent_archived_at.as_str())
        );
        assert_eq!(
            ws.threads
                .get("s2")
                .ok_or("s2")?
                .metadata
                .archived_at
                .as_deref(),
            Some(parent_archived_at.as_str())
        );
        assert_eq!(
            ws.threads
                .get("s3")
                .ok_or("s3")?
                .metadata
                .archived_at
                .as_deref(),
            Some("2025-12-31T23:00:00Z")
        );
        assert!(ws.side_chats("parent").is_empty());

        // Cascade restore: restores s1 and s2, preserves manually-archived s3.
        ws.mutate_thread("parent", ThreadMutation::Archive(false), now)?;
        assert!(
            ws.threads
                .get("s1")
                .ok_or("s1")?
                .metadata
                .archived_at
                .is_none()
        );
        assert!(
            ws.threads
                .get("s2")
                .ok_or("s2")?
                .metadata
                .archived_at
                .is_none()
        );
        assert_eq!(
            ws.threads
                .get("s3")
                .ok_or("s3")?
                .metadata
                .archived_at
                .as_deref(),
            Some("2025-12-31T23:00:00Z")
        );
        Ok(())
    }
}
