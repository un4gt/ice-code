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

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SecretField {
    pub name: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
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
