use std::{collections::HashMap, io};

use serde::Deserialize;
use t3coder_core::orchestration::{ApprovalKind, ApprovalPrompt};

use super::connection::{Notification, ServerRequest};
use crate::provider::{ProviderEvent, RequestId, Turn};

pub(super) fn kind(method: &str) -> Option<ApprovalKind> {
    match method {
        "item/commandExecution/requestApproval" => Some(ApprovalKind::Command),
        "item/fileChange/requestApproval" => Some(ApprovalKind::FileChange),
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
    reject: &'static str,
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
        let supports = |decision: &str| {
            params
                .available_decisions
                .as_ref()
                .is_none_or(|choices| choices.iter().any(|choice| choice == decision))
        };
        let can_approve = supports("accept");
        let reject = if supports("decline") {
            "decline"
        } else {
            "cancel"
        };
        let detail = match kind {
            ApprovalKind::Command => params.command,
            ApprovalKind::FileChange => self.file_changes.remove(&params.item_id),
        };
        self.pending.insert(
            request.id.clone(),
            Decisions {
                can_approve,
                reject,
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

    pub(super) fn decision(&mut self, id: &RequestId, approved: bool) -> io::Result<&'static str> {
        let pending = self.pending.get(id).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "This Codex approval has already resolved",
            )
        })?;
        let decision = match approved {
            true if pending.can_approve => "accept",
            false => pending.reject,
            true => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "Codex did not offer one-time approval",
                ));
            }
        };
        self.pending.remove(id);
        Ok(decision)
    }
}
