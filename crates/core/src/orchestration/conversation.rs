use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentKind {
    Image,
    File,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Attachment {
    pub id: Uuid,
    pub name: String,
    pub kind: AttachmentKind,
    pub bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ActivityKind {
    Reasoning,
    Plan,
    Command,
    Edit,
    Tool,
    Search,
    Agent,
    Compaction,
    ProviderRetry(ProviderRetry),
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct ProviderRetry {
    pub attempt: u32,
    pub max_attempts: Option<u32>,
    pub reason: RetryReason,
}

impl std::fmt::Display for ProviderRetry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.attempt)?;
        if let Some(max) = self.max_attempts {
            write!(f, "/{max}")?;
        }
        Ok(())
    }
}

/// Only classified diagnostics travel with a retry. Native details can contain
/// request URLs, authorization headers or an entire upstream response body.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RetryReason {
    StreamClosed,
    StreamTimeout,
    StreamDisconnected,
    Network,
    Http(u16),
    Other,
}

impl RetryReason {
    pub fn description(self) -> String {
        match self {
            Self::StreamClosed => "Stream closed before the response completed.".into(),
            Self::StreamTimeout => "Timed out waiting for the next stream event.".into(),
            Self::StreamDisconnected => "Stream disconnected before completion.".into(),
            Self::Network => "Waiting for a network connection.".into(),
            Self::Http(status) => format!("Provider returned HTTP {status}."),
            Self::Other => "The provider reported a temporary error.".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ActivityStatus {
    Running,
    Completed,
    Failed,
    Interrupted,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Activity {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_paths: Vec<String>,
    pub id: String,
    pub kind: ActivityKind,
    pub status: ActivityStatus,
    pub title: String,
    pub detail: Option<String>,
}

impl Activity {
    pub fn integration(&self) -> Option<(&str, &str)> {
        if self.kind != ActivityKind::Tool {
            return None;
        }
        self.title
            .strip_prefix("mcp__")
            .and_then(|name| name.split_once("__"))
            .or_else(|| {
                self.title.split_once('/').filter(|(server, tool)| {
                    !server.is_empty()
                        && !server.contains(char::is_whitespace)
                        && !tool.contains('/')
                })
            })
    }

    pub fn is_read(&self) -> bool {
        !self.read_paths.is_empty()
            || matches!(
                self.title.to_ascii_lowercase().as_str(),
                "read" | "read_file" | "view image"
            )
            || (self.kind == ActivityKind::Command && {
                let command = self
                    .title
                    .split_once(" -Command ")
                    .map_or(self.title.as_str(), |(_, s)| s)
                    .trim_start_matches(['\'', '"']);
                command.split_whitespace().next().is_some_and(|cmd| {
                    matches!(
                        cmd.to_ascii_lowercase().as_str(),
                        "get-content" | "cat" | "head" | "tail"
                    )
                })
            })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RunItem {
    Reply(Uuid),
    Activity(String),
    Steer(String),
    Subagent(Uuid),
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MessagePhase {
    Commentary,
    FinalAnswer,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LinkRequestStatus {
    Pending,
    Linked,
    Declined,
    Cancelled,
    Failed,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct LinkRequest {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(default)]
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_access: Option<String>,
    pub status: LinkRequestStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_environment_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_access: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<String>,
    pub created_at: String,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum SecretDelivery {
    #[default]
    SecretRef,
    File,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SecretStatus {
    Pending,
    Saved,
    Declined,
    Cancelled,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct SecretField {
    pub name: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct SecretRequest {
    pub id: Uuid,
    pub label: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Vec<SecretField>>,
    pub delivery: SecretDelivery,
    pub status: SecretStatus,
    pub created_at: String,
}
impl super::Run {
    /// The first actionable request, in the same priority order used by the sidebar.
    pub fn pending_runtime_request(&self) -> Option<serde_json::Value> {
        use serde_json::json;
        if !self.status.is_active() {
            if self.status == super::RunStatus::Completed
                && let Some(request) = self.questions.iter().find(|q| q.message_response)
            {
                return Some(json!({
                    "id": request.id,
                    "kind": "user_input",
                    "createdAt": request.created_at,
                    "blocking": false,
                }));
            }
            return None;
        }
        if let Some(request) = self.approvals.first() {
            let kind = request.prompt.kind.request_kind();
            return Some(json!({"id":request.id,"kind":kind,"createdAt":request.created_at}));
        }
        if let Some(request) = self.questions.first() {
            let mut value =
                json!({"id":request.id,"kind":"user_input","createdAt":request.created_at});
            if request.message_response {
                value["blocking"] = json!(false);
            }
            return Some(value);
        }
        self.secret_requests
            .iter()
            .find(|r| r.status == SecretStatus::Pending)
            .map(
                |r| json!({"id":r.id,"kind":"user_input","createdAt":r.created_at,"userOnly":true}),
            )
    }

    pub fn usage_limit_failure(&self) -> bool {
        self.status == super::RunStatus::Failed
            && (self.usage_limit_reached
                || self.error.as_ref().is_some_and(|message| {
                    let error = message.to_ascii_lowercase();
                    [
                        "usage limit",
                        "usage_limit",
                        "usagelimit",
                        "insufficient_quota",
                        "quota exceeded",
                        "quota has been exceeded",
                    ]
                    .iter()
                    .any(|pattern| error.contains(pattern))
                }))
    }
}
