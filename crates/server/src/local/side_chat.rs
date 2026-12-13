use std::io;

use uuid::Uuid;

use super::Session;
use crate::orchestration::Prompt;

pub use crate::orchestration::SideChatDraft;

#[derive(Clone, Debug)]
pub enum SideChatTarget {
    Draft(SideChatDraft),
    Existing(String),
}

impl Session {
    pub async fn side_chat_availability(&self) -> io::Result<()> {
        self.0.side_chat_availability().await
    }

    pub fn fork_side_chat(&self, parent: &str) -> io::Result<String> {
        let target = Uuid::new_v4().to_string();
        self.0.fork_side_chat(parent, &target)?;
        Ok(target)
    }

    pub fn delete_unused_side_chat(&self, thread_id: &str) -> io::Result<bool> {
        self.0.delete_unused_side_chat(thread_id)
    }

    pub fn prepare_side_chat(&self, parent_id: &str) -> io::Result<SideChatDraft> {
        self.0.prepare_side_chat(parent_id)
    }

    pub async fn send_side_chat(
        &self,
        parent_id: &str,
        target: SideChatTarget,
        message_id: String,
        text: String,
    ) -> io::Result<String> {
        let session = self.clone();
        let parent_id = parent_id.to_owned();
        tokio::task::spawn_blocking(move || {
            let (id, draft) = match &target {
                SideChatTarget::Draft(draft) => (None, Some(draft)),
                SideChatTarget::Existing(id) => (Some(id.as_str()), None),
            };
            session.0.send_side_chat(
                &parent_id,
                id,
                draft,
                Prompt {
                    output_schema: None,
                    id: message_id,
                    text,
                    attachments: Vec::new(),
                    model: None,
                    options: Default::default(),
                },
            )
        })
        .await
        .map_err(io::Error::other)?
    }

    pub fn stop_side_chat(&self, parent_id: &str, thread_id: &str, run_id: Uuid) -> io::Result<()> {
        self.0.stop_side_chat(parent_id, thread_id, run_id)
    }
}
