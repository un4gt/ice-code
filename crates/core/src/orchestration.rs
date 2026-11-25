//! Project and conversation state shared by local clients.

use std::{collections::BTreeMap, io, path::PathBuf};

use serde::{Deserialize, Serialize};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

mod side_chat;
mod subagents;
mod threads;

pub use side_chat::SideChat;
pub use subagents::{Subagent, SubagentStatus, record_subagents};
pub use threads::{ThreadMetadata, ThreadMutation, ThreadSection};

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ModelSelection {
    pub instance_id: String,
    pub model: String,
}

#[derive(Clone, Debug)]
pub struct ProviderModel {
    pub slug: String,
    pub name: String,
    pub is_default: bool,
    pub reasoning_efforts: Vec<String>,
    pub default_reasoning_effort: Option<String>,
    pub supports_fast: bool,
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

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct TurnOptions {
    pub reasoning_effort: Option<String>,
    pub speed: Option<ModelSpeed>,
    pub permissions: Option<PermissionMode>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApprovalKind {
    Command,
    FileChange,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovalPrompt {
    pub kind: ApprovalKind,
    pub detail: Option<String>,
    pub directory: Option<String>,
    pub reason: Option<String>,
    pub can_approve: bool,
}

#[derive(Clone, Debug)]
pub struct PendingApproval {
    pub id: Uuid,
    pub prompt: ApprovalPrompt,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Project {
    pub id: String,
    pub root: PathBuf,
    pub title: String,
    pub default_model: Option<ModelSelection>,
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

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Run {
    pub id: Uuid,
    pub model: ModelSelection,
    #[serde(default)]
    pub options: TurnOptions,
    #[serde(skip)]
    pub approvals: Vec<PendingApproval>,
    pub message_id: String,
    pub prompt: String,
    pub replies: Vec<AssistantMessage>,
    pub status: RunStatus,
    pub error: Option<String>,
    pub requested_at: String,
    pub started_at: Option<String>,
    pub completed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_usage: Option<TokenUsage>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    pub output_tokens: u64,
}

impl TokenUsage {
    pub fn add(&mut self, usage: Self) {
        self.input_tokens = self.input_tokens.saturating_add(usage.input_tokens);
        self.cached_input_tokens = self
            .cached_input_tokens
            .saturating_add(usage.cached_input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(usage.output_tokens);
    }

    pub fn total(self) -> u64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct AssistantMessage {
    pub id: Uuid,
    pub native_item_id: String,
    pub text: String,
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
    pub threads: BTreeMap<String, Thread>,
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
        if let Some(thread) = self.threads.get(&id) {
            return if thread.project_id == project_id && !thread.is_side_chat() {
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
            Thread {
                id,
                project_id,
                title,
                model,
                native_id: None,
                subagents: Vec::new(),
                runs: Vec::new(),
                created_at: now.clone(),
                updated_at: now,
                metadata: ThreadMetadata::default(),
                branch: None,
                title_revision: 0,
                side_chat: None,
            },
        );
        Ok(())
    }

    pub fn thread_mut(&mut self, id: &str) -> io::Result<&mut Thread> {
        self.threads
            .get_mut(id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "Thread does not exist"))
    }

    /// Recover a persisted conversation when no provider process survives a server restart.
    pub fn recover_runs(&mut self) {
        for thread in self.threads.values_mut() {
            if let Some(run) = thread.runs.last_mut().filter(|run| run.status.is_active()) {
                run.finish(
                    RunStatus::Interrupted,
                    Some("Server restarted during this run".into()),
                );
                thread.updated_at = timestamp();
            }
        }
    }
}

impl Thread {
    pub fn select_model(&mut self, model: ModelSelection) -> io::Result<()> {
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
        require_text(&message_id, "Message ID")?;
        if let Some(run) = self.runs.iter().find(|run| run.message_id == message_id) {
            return if run.prompt == prompt {
                Ok(None)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "Message ID is already in use",
                ))
            };
        }
        if prompt.trim().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Enter a text message",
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
        let id = Uuid::new_v4();
        let now = timestamp();
        self.runs.push(Run {
            id,
            model: self.model.clone(),
            options,
            approvals: Vec::new(),
            message_id,
            prompt,
            replies: Vec::new(),
            status: RunStatus::Starting,
            error: None,
            requested_at: now.clone(),
            started_at: None,
            completed_at: None,
            token_usage: None,
        });
        self.updated_at = now;
        Ok(Some(id))
    }
}

impl Run {
    pub fn start(&mut self) {
        self.status = RunStatus::Running;
        self.started_at = Some(timestamp());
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
                self.replies.push(AssistantMessage {
                    id: Uuid::new_v4(),
                    native_item_id: item_id,
                    text: String::new(),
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

    pub fn finish(&mut self, status: RunStatus, error: Option<String>) {
        self.status = status;
        self.error = error;
        self.completed_at = Some(timestamp());
        self.approvals.clear();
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
