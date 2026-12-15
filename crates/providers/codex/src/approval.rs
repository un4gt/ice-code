use std::{collections::HashMap, io};

use ice::orchestration::{ApprovalKind, ApprovalPrompt};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::connection::{Notification, ServerRequest};
use ice_provider::{ProviderEvent, RequestId, Turn};

pub(super) fn kind(method: &str) -> Option<ApprovalKind> {
    match method {
        "item/commandExecution/requestApproval" => Some(ApprovalKind::Command),
        "item/fileChange/requestApproval" => Some(ApprovalKind::FileChange),
        "mcpServer/elicitation/request" => Some(ApprovalKind::McpElicitation),
        _ => None,
    }
}

#[derive(Default)]
pub(super) struct Approvals {
    pending: HashMap<RequestId, Decisions>,
    file_changes: HashMap<String, String>,
}

struct Decisions {
    can_approve: bool,
    mcp_acceptance: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApprovalParams {
    thread_id: String,
    turn_id: String,
    item_id: String,
    command: Option<String>,
    cwd: Option<String>,
    grant_root: Option<String>,
    reason: Option<String>,
    available_decisions: Option<Vec<serde_json::Value>>,
}

impl Approvals {
    pub(super) fn request(&mut self, request: ServerRequest) -> io::Result<ProviderEvent> {
        let kind = kind(&request.method).expect("connection filters approval methods");
        let params: ApprovalParams = serde_json::from_value(request.params)?;
        let can_approve = params
            .available_decisions
            .as_ref()
            .is_none_or(|choices| choices.iter().any(|choice| choice == "accept"));
        let detail = match kind {
            ApprovalKind::Command => params.command,
            ApprovalKind::FileChange => self.file_changes.remove(&params.item_id),
            ApprovalKind::McpElicitation => unreachable!("MCP requests have their own envelope"),
        };
        self.pending.insert(
            request.id.clone(),
            Decisions {
                can_approve,
                mcp_acceptance: None,
            },
        );
        Ok(ProviderEvent::ApprovalRequested {
            turn: Turn {
                thread_id: params.thread_id,
                turn_id: params.turn_id,
            },
            id: request.id,
            prompt: ApprovalPrompt {
                kind,
                detail,
                directory: params.cwd.or(params.grant_root),
                reason: params.reason,
                can_approve,
            },
        })
    }

    pub(super) fn mcp_request(
        &mut self,
        request: &ServerRequest,
        turn: &Turn,
        acceptance: Value,
    ) -> ProviderEvent {
        self.pending.insert(
            request.id.clone(),
            Decisions {
                can_approve: true,
                mcp_acceptance: Some(acceptance),
            },
        );
        ProviderEvent::ApprovalRequested {
            turn: turn.clone(),
            id: request.id.clone(),
            prompt: ApprovalPrompt {
                kind: ApprovalKind::McpElicitation,
                detail: request.params["serverName"].as_str().map(str::to_owned),
                directory: None,
                reason: request.params["message"].as_str().map(str::to_owned),
                can_approve: true,
            },
        }
    }

    pub(super) fn observe(
        &mut self,
        notification: &Notification,
    ) -> io::Result<Option<ProviderEvent>> {
        if notification.method == "serverRequest/resolved" {
            let request_id: RequestId =
                serde_json::from_value(notification.params["requestId"].clone())?;
            self.pending.remove(&request_id);
            return Ok(Some(ProviderEvent::ApprovalResolved(request_id)));
        }
        let item = &notification.params["item"];
        if item["type"] == "fileChange"
            && let Some(id) = item["id"].as_str()
        {
            match notification.method.as_str() {
                "item/started" => {
                    let paths: Vec<_> = item["changes"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|change| change["path"].as_str())
                        .collect();
                    if !paths.is_empty() {
                        self.file_changes.insert(id.to_owned(), paths.join("\n"));
                    }
                }
                "item/completed" => {
                    self.file_changes.remove(id);
                }
                _ => {}
            }
        }
        Ok(None)
    }

    pub(super) fn decision(&mut self, id: &RequestId, approved: bool) -> io::Result<Value> {
        let pending = self.pending.get(id).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "This Codex approval has already resolved",
            )
        })?;
        let decision = match approved {
            true if pending.can_approve => "accept",
            // Codex may omit "decline" from availableDecisions. "cancel" aborts
            // the entire turn, which is reserved for an explicit stop request.
            false => "decline",
            true => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Codex did not offer one-time approval",
                ));
            }
        };
        let pending = self.pending.remove(id).expect("approval was pending");
        Ok(match pending.mcp_acceptance {
            Some(acceptance) if approved => acceptance,
            Some(_) => json!({ "action": decision }),
            None => json!({ "decision": decision }),
        })
    }
}

pub(super) fn mcp_acceptance(params: &Value) -> Option<Value> {
    if params["mode"] != "form" {
        return None;
    }
    let schema = params["requestedSchema"].as_object()?;
    let mut content = Map::new();
    if let Some(fields) = schema.get("properties").and_then(Value::as_object) {
        for (name, field) in fields {
            let choices = field["oneOf"]
                .as_array()
                .map(|choices| {
                    choices
                        .iter()
                        .map(|choice| &choice["const"])
                        .collect::<Vec<_>>()
                })
                .or_else(|| {
                    field["enum"]
                        .as_array()
                        .map(|choices| choices.iter().collect())
                })
                .unwrap_or_default();
            let once = choices.into_iter().find(|choice| {
                choice.as_str().is_some_and(|value| {
                    let value = value.trim().to_ascii_lowercase().replace(['_', '-'], " ");
                    matches!(
                        value.as_str(),
                        "once"
                            | "once only"
                            | "accept"
                            | "approve"
                            | "allow"
                            | "accept once"
                            | "approve once"
                            | "allow once"
                            | "accept this time"
                            | "approve this time"
                            | "allow this time"
                    )
                })
            });
            let persistent = |text: &str| {
                let text = text.to_ascii_lowercase();
                ["persist", "session", "always", "permanent", "forever"]
                    .iter()
                    .any(|word| text.contains(word))
            };
            if let Some(once) = once {
                content.insert(name.clone(), once.clone());
            } else if field["type"] == "boolean"
                && [
                    Some(name.as_str()),
                    field["title"].as_str(),
                    field["description"].as_str(),
                ]
                .into_iter()
                .flatten()
                .any(persistent)
            {
                content.insert(name.clone(), Value::Bool(false));
            } else if !field["default"].is_null() {
                content.insert(name.clone(), field["default"].clone());
            }
        }
    }
    if schema
        .get("required")
        .and_then(Value::as_array)
        .is_some_and(|required| {
            required
                .iter()
                .any(|key| key.as_str().is_none_or(|key| !content.contains_key(key)))
        })
    {
        return None;
    }
    Some(json!({ "action": "accept", "content": content }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decline_rejects_only_the_command_even_when_codex_lists_cancel() -> io::Result<()> {
        let mut approvals = Approvals::default();
        let id = RequestId::Number(32);
        approvals.request(ServerRequest {
            id: id.clone(),
            method: "item/commandExecution/requestApproval".into(),
            params: json!({
                "threadId": "thread",
                "turnId": "turn",
                "itemId": "command",
                "availableDecisions": ["accept", "cancel"]
            }),
        })?;
        assert_eq!(
            approvals.decision(&id, false)?,
            json!({"decision": "decline"})
        );
        Ok(())
    }
}
