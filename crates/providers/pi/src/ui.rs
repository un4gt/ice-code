use std::{
    collections::{BTreeMap, HashSet},
    io,
    time::Duration,
};

use serde_json::{Value, json};
use tokio::time::Instant;

use ice::orchestration::{ApprovalKind, ApprovalPrompt};
use ice_provider::{ProviderEvent, RequestId, Turn};

const QUESTION_ID: &str = "answer";
const HOST_TIMEOUT: Duration = Duration::from_secs(300);

#[derive(Default)]
pub(super) struct Dialogs {
    pending: BTreeMap<String, Dialog>,
    seen: HashSet<String>,
}

struct Dialog {
    method: Method,
    expires: Instant,
}

enum Method {
    Select(Vec<String>),
    Confirm,
    Text,
}

pub(super) enum Response<'a> {
    Approval(bool),
    Answers(&'a Value),
}

impl Dialogs {
    pub(super) fn request(
        &mut self,
        turn: &Turn,
        frame: &Value,
        tool: Option<&str>,
    ) -> Option<ProviderEvent> {
        let id = frame["id"].as_str()?;
        if !self.seen.insert(id.to_owned()) {
            return None;
        }
        let dialog = match frame["method"].as_str()? {
            "select" => Method::Select(
                frame["options"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
            ),
            "confirm" => Method::Confirm,
            "input" | "editor" => Method::Text,
            _ => return None,
        };
        let duration = frame["timeout"]
            .as_u64()
            .filter(|timeout| *timeout > 0)
            .map(Duration::from_millis)
            .unwrap_or(HOST_TIMEOUT)
            .min(HOST_TIMEOUT);
        let dialog = self.pending.entry(id.to_owned()).or_insert(Dialog {
            method: dialog,
            expires: Instant::now() + duration,
        });
        let title = frame["title"].as_str().unwrap_or("Pi extension");
        let choices = match &dialog.method {
            Method::Select(options) => options
                .iter()
                .map(|label| json!({"label":label,"description":""}))
                .collect(),
            Method::Confirm => {
                let kind = match tool {
                    Some("edit" | "write") => ApprovalKind::FileChange,
                    Some(name) if name.starts_with("mcp__") => ApprovalKind::McpElicitation,
                    _ => ApprovalKind::Command,
                };
                return Some(ProviderEvent::ApprovalRequested {
                    turn: turn.clone(),
                    id: scoped_id(turn, id),
                    prompt: ApprovalPrompt {
                        kind,
                        detail: Some(tool.unwrap_or(title).to_owned()),
                        directory: None,
                        reason: frame["message"].as_str().map(str::to_owned),
                        can_approve: true,
                    },
                });
            }
            Method::Text => Vec::new(),
        };
        let question = json!({
            "id": QUESTION_ID,
            "header": title,
            "question": frame["message"].as_str().unwrap_or(title),
            "options": choices,
            "allowCustomAnswer": matches!(dialog.method, Method::Text),
            "placeholder": frame["placeholder"],
            "prefill": frame["prefill"],
            "multiline": frame["method"] == "editor",
        });
        Some(ProviderEvent::Questions {
            turn: turn.clone(),
            id: scoped_id(turn, id),
            questions: vec![question],
        })
    }

    pub(super) fn response(&self, id: &str, response: Response<'_>) -> io::Result<Value> {
        let dialog = self.pending.get(id).ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "Pi question is no longer pending")
        })?;
        if Instant::now() >= dialog.expires {
            return Ok(cancel(id));
        }
        let answers = match (&dialog.method, response) {
            (Method::Confirm, Response::Approval(approved)) => return Ok(confirm(id, approved)),
            (Method::Text | Method::Select(_), Response::Answers(answers)) => answers,
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Wrong response type for Pi dialog",
                ));
            }
        };
        let answer = answers[QUESTION_ID]["answers"]
            .get(0)
            .and_then(Value::as_str);
        let Some(answer) = answer else {
            return Ok(cancel(id));
        };
        match &dialog.method {
            Method::Text => Ok(json!({"type":"extension_ui_response", "id":id, "value":answer})),
            Method::Select(choices) if choices.iter().any(|choice| choice == answer) => {
                Ok(json!({"type":"extension_ui_response", "id":id, "value":answer}))
            }
            _ => Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid answer to a Pi extension question",
            )),
        }
    }

    pub(super) fn remove(&mut self, id: &str) {
        self.pending.remove(id);
    }

    pub(super) fn next_expiry(&self) -> Option<Instant> {
        self.pending.values().map(|dialog| dialog.expires).min()
    }

    pub(super) fn expired(&self, now: Instant) -> Vec<String> {
        self.pending
            .iter()
            .filter(|(_, dialog)| dialog.expires <= now)
            .map(|(id, _)| id.clone())
            .collect()
    }

    pub(super) fn drain(&mut self) -> impl Iterator<Item = String> {
        std::mem::take(&mut self.pending).into_keys()
    }
}

pub(super) fn is_dialog(frame: &Value) -> bool {
    frame["type"] == "extension_ui_request"
        && matches!(
            frame["method"].as_str(),
            Some("select" | "confirm" | "input" | "editor")
        )
}

pub(super) fn confirm(id: &str, approved: bool) -> Value {
    json!({"type":"extension_ui_response", "id":id, "confirmed":approved})
}

pub(super) fn cancel(id: &str) -> Value {
    json!({"type":"extension_ui_response", "id":id, "cancelled":true})
}

pub(super) fn scoped_id(turn: &Turn, id: &str) -> RequestId {
    RequestId::String(format!("{}:{id}", turn.turn_id))
}
