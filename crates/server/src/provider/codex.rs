//! Adapter for the Codex app-server stdio protocol.

use std::{
    ffi::OsStr,
    io,
    path::{self, Path},
};

use futures_util::future::BoxFuture;
use serde::Deserialize;
use serde_json::{Value, json};
use t3coder_core::orchestration::{
    ModelSpeed, PermissionMode, ProviderModel, SideChat, Subagent, TokenUsage,
};

use super::{Provider, ProviderEvent, RequestId, ThreadRequest, Turn, TurnRequest, TurnStatus};

mod approval;
mod connection;
mod side_chat;
mod subagents;

use connection::{Connection, Event, Notification};

/// A connected Codex app-server child process.
pub struct Codex {
    connection: Connection,
    approvals: approval::Approvals,
    side_chat: Option<side_chat::SideChatSession>,
}

impl Codex {
    /// Launch a Codex executable and complete the stdio handshake.
    /// Pass `codex` to use the executable on PATH, or provide its path explicitly.
    pub async fn connect(executable: impl AsRef<OsStr>) -> io::Result<Self> {
        let connection = Connection::connect(executable.as_ref()).await?;
        Ok(Self {
            connection,
            approvals: approval::Approvals::default(),
            side_chat: None,
        })
    }

    pub(crate) async fn check_side_chat(program: &OsStr, data: &Path) -> io::Result<()> {
        side_chat::check(program, data).await
    }

    pub(crate) async fn connect_side_chat(
        program: &OsStr,
        data: &Path,
        workspace: &Path,
        context: SideChat,
    ) -> io::Result<Self> {
        let connection = side_chat::connect(program, data, workspace).await?;
        Ok(Self {
            connection,
            approvals: approval::Approvals::default(),
            side_chat: Some(side_chat::SideChatSession::new(workspace, context)),
        })
    }

    /// Close the transport and wait for the child process to exit.
    pub async fn shutdown(self) -> io::Result<()> {
        self.connection.shutdown().await
    }

    pub(crate) async fn catalog(&mut self) -> io::Result<Catalog> {
        let account: AccountResponse = self.connection.request("account/read", json!({})).await?;
        let available = !account.requires_openai_auth || account.account.is_some();
        let mut models = Vec::new();
        if available {
            let mut cursors = std::collections::HashSet::new();
            let mut cursor = None;
            loop {
                let response: ModelListResponse = self
                    .connection
                    .request("model/list", json!({ "cursor": cursor }))
                    .await?;
                models.extend(
                    response
                        .data
                        .into_iter()
                        .filter(|model| !model.hidden)
                        .map(ProviderModel::from),
                );
                let Some(next) = response.next_cursor else {
                    break;
                };
                if !cursors.insert(next.clone()) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Codex model listing repeated a cursor",
                    ));
                }
                cursor = Some(next);
            }
        }
        Ok(Catalog { available, models })
    }

    pub(crate) async fn read_subagents(&mut self, native_id: &str) -> io::Result<Vec<Subagent>> {
        let reply: Value = self
            .connection
            .request(
                "thread/read",
                json!({
                    "threadId": native_id, "includeTurns": true,
                }),
            )
            .await?;
        Ok(subagents::history(native_id, &reply["thread"]))
    }
}

pub(crate) struct Catalog {
    pub available: bool,
    pub models: Vec<ProviderModel>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountResponse {
    account: Option<Value>,
    requires_openai_auth: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelListResponse {
    data: Vec<CodexModel>,
    next_cursor: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodexModel {
    model: String,
    display_name: String,
    is_default: bool,
    hidden: bool,
    default_reasoning_effort: Option<String>,
    #[serde(default)]
    supported_reasoning_efforts: Vec<CodexReasoningEffort>,
    #[serde(default)]
    service_tiers: Vec<CodexServiceTier>,
    #[serde(default)]
    additional_speed_tiers: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CodexReasoningEffort {
    reasoning_effort: String,
}

#[derive(Deserialize)]
struct CodexServiceTier {
    id: String,
}

impl From<CodexModel> for ProviderModel {
    fn from(model: CodexModel) -> Self {
        let supports_fast = if model.service_tiers.is_empty() {
            model
                .additional_speed_tiers
                .iter()
                .any(|tier| tier == "fast")
        } else {
            model.service_tiers.iter().any(|tier| tier.id == "fast")
        };
        Self {
            slug: model.model,
            name: model.display_name,
            is_default: model.is_default,
            reasoning_efforts: model
                .supported_reasoning_efforts
                .into_iter()
                .map(|option| option.reasoning_effort)
                .collect(),
            default_reasoning_effort: model.default_reasoning_effort,
            supports_fast,
        }
    }
}

impl Provider for Codex {
    fn open_thread<'a>(
        &'a mut self,
        request: ThreadRequest<'a>,
    ) -> BoxFuture<'a, io::Result<String>> {
        Box::pin(async move {
            let (method, mut params) = match request {
                ThreadRequest::New { cwd, model } => {
                    let cwd = path::absolute(cwd)?;
                    let cwd = cwd.to_str().ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidInput, "Codex requires a UTF-8 cwd")
                    })?;
                    ("thread/start", json!({ "cwd": cwd, "model": model }))
                }
                ThreadRequest::Resume { thread_id } => (
                    "thread/resume",
                    json!({ "threadId": thread_id, "excludeTurns": true }),
                ),
            };
            if self.side_chat.is_some() {
                let expected_id = params["threadId"].as_str().map(str::to_owned);
                side_chat::thread_params(method, &mut params);
                let reply: Value = self.connection.request(method, params).await?;
                let id = side_chat::verify_thread(&reply)?;
                if expected_id.is_some_and(|expected| expected != id) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Codex resumed a different side chat thread",
                    ));
                }
                return Ok(id);
            }
            let reply: ThreadResponse = self.connection.request(method, params).await?;
            Ok(reply.thread.id)
        })
    }

    fn start_turn<'a>(&'a mut self, request: TurnRequest<'a>) -> BoxFuture<'a, io::Result<Turn>> {
        Box::pin(async move {
            let mut params = turn_params(&request);
            if let Some(side_chat) = &self.side_chat {
                side_chat.turn_params(&mut params);
            }
            let reply: TurnResponse = self.connection.request("turn/start", params).await?;
            let turn = Turn {
                thread_id: request.thread_id.to_owned(),
                turn_id: reply.turn.id,
            };
            if let Some(side_chat) = &mut self.side_chat {
                side_chat.turn = Some(turn.clone());
            }
            Ok(turn)
        })
    }

    fn interrupt_turn<'a>(&'a mut self, turn: &'a Turn) -> BoxFuture<'a, io::Result<()>> {
        Box::pin(async move {
            let _: Value = self
                .connection
                .request(
                    "turn/interrupt",
                    json!({ "threadId": turn.thread_id, "turnId": turn.turn_id }),
                )
                .await?;
            Ok(())
        })
    }

    fn respond_to_approval<'a>(
        &'a mut self,
        id: &'a RequestId,
        approved: bool,
    ) -> BoxFuture<'a, io::Result<()>> {
        Box::pin(async move {
            if approved && self.side_chat.is_some() {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Side chat cannot approve actions",
                ));
            }
            let decision = self.approvals.decision(id, approved)?;
            self.connection
                .respond(id, json!({ "decision": decision }))
                .await
        })
    }

    fn next_event(&mut self) -> BoxFuture<'_, io::Result<ProviderEvent>> {
        Box::pin(async move {
            loop {
                match self.connection.next_event().await? {
                    Event::Request(request) if request.method == "item/tool/call" => {
                        let side_chat = self
                            .side_chat
                            .as_ref()
                            .expect("only side chat accepts tools");
                        let result = side_chat.tool_result(request.params).await;
                        self.connection.respond(&request.id, result).await?;
                    }
                    Event::Request(request) => return self.approvals.request(request),
                    Event::Notification(notification) => {
                        if let Some(event) = self.approvals.observe(&notification)? {
                            return Ok(event);
                        }
                        if let Some(event) = provider_event(notification)? {
                            return Ok(event);
                        }
                    }
                }
            }
        })
    }
}

fn turn_params(request: &TurnRequest<'_>) -> Value {
    let mut params = json!({
        "threadId": request.thread_id,
        "input": [{ "type": "text", "text": request.text }],
    });
    if let Some(model) = request.model {
        params["model"] = json!(model);
    }
    if let Some(workspace) = request.workspace {
        params["cwd"] = json!(workspace);
    }
    if let Some(effort) = &request.options.reasoning_effort {
        params["effort"] = json!(effort);
    }
    if let Some(speed) = request.options.speed {
        let tier = match speed {
            ModelSpeed::Standard => "default",
            ModelSpeed::Fast => "fast",
        };
        params["serviceTier"] = json!(tier);
    }

    let workspace_write = || {
        let mut policy = json!({ "type": "workspaceWrite" });
        if let Some(workspace) = request.workspace {
            policy["writableRoots"] = json!([workspace]);
        }
        policy
    };
    let (policy, reviewer, sandbox) = match request.options.permissions {
        Some(PermissionMode::Supervised) => ("untrusted", "user", json!({ "type": "readOnly" })),
        Some(PermissionMode::AutoAcceptEdits) => ("on-request", "user", workspace_write()),
        Some(PermissionMode::Auto) => ("on-request", "auto_review", workspace_write()),
        Some(PermissionMode::FullAccess) => {
            ("never", "user", json!({ "type": "dangerFullAccess" }))
        }
        None if request.workspace.is_some() => {
            params["approvalPolicy"] = json!("never");
            params["sandboxPolicy"] = workspace_write();
            return params;
        }
        None => return params,
    };
    params["approvalPolicy"] = json!(policy);
    params["approvalsReviewer"] = json!(reviewer);
    params["sandboxPolicy"] = sandbox;
    params
}

fn provider_event(notification: Notification) -> io::Result<Option<ProviderEvent>> {
    let event = match notification.method.as_str() {
        "item/agentMessage/delta" => {
            let delta: AgentTextDelta = serde_json::from_value(notification.params)?;
            ProviderEvent::TextDelta {
                turn: Turn {
                    thread_id: delta.thread_id,
                    turn_id: delta.turn_id,
                },
                item_id: delta.item_id,
                delta: delta.delta,
            }
        }
        "item/completed" if notification.params["item"]["type"] == "agentMessage" => {
            let message: AgentMessageCompleted = serde_json::from_value(notification.params)?;
            ProviderEvent::TextCompleted {
                turn: Turn {
                    thread_id: message.thread_id,
                    turn_id: message.turn_id,
                },
                item_id: message.item.id,
                text: message.item.text,
            }
        }
        "item/started" | "item/completed" => {
            return Ok(subagents::event(&notification.params));
        }
        "thread/tokenUsage/updated" => {
            let update: UsageUpdate = serde_json::from_value(notification.params)?;
            ProviderEvent::Usage {
                turn: Turn {
                    thread_id: update.thread_id,
                    turn_id: update.turn_id,
                },
                total: update.token_usage.total,
                last: update.token_usage.last,
            }
        }
        "turn/completed" => {
            let finished: TurnCompleted = serde_json::from_value(notification.params)?;
            let status = match finished.turn.status.as_str() {
                "completed" => TurnStatus::Completed,
                "interrupted" => TurnStatus::Interrupted,
                "failed" => TurnStatus::Failed {
                    message: finished.turn.error.map(|error| error.message),
                },
                unknown => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("Unrecognized completed Codex turn status: {unknown}"),
                    ));
                }
            };
            ProviderEvent::TurnFinished {
                turn: Turn {
                    thread_id: finished.thread_id,
                    turn_id: finished.turn.id,
                },
                status,
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(event))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageUpdate {
    thread_id: String,
    turn_id: String,
    token_usage: UsageBreakdown,
}

#[derive(Deserialize)]
struct UsageBreakdown {
    total: TokenUsage,
    last: TokenUsage,
}

#[derive(Deserialize)]
struct ThreadResponse {
    thread: Identified,
}

#[derive(Deserialize)]
struct TurnResponse {
    turn: Identified,
}

#[derive(Deserialize)]
struct Identified {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentTextDelta {
    thread_id: String,
    turn_id: String,
    item_id: String,
    delta: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentMessageCompleted {
    thread_id: String,
    turn_id: String,
    item: AgentMessage,
}

#[derive(Deserialize)]
struct AgentMessage {
    id: String,
    text: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnCompleted {
    thread_id: String,
    turn: CompletedTurn,
}

#[derive(Deserialize)]
struct CompletedTurn {
    id: String,
    status: String,
    error: Option<TurnError>,
}

#[derive(Deserialize)]
struct TurnError {
    message: String,
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use t3coder_core::orchestration::TurnOptions;

    use super::*;

    #[test]
    fn explicit_permissions_replace_the_previous_turn_policy() {
        let cwd = Path::new("workspace");
        for (permissions, approval, reviewer, sandbox) in [
            (None, "never", Value::Null, "workspaceWrite"),
            (
                Some(PermissionMode::Supervised),
                "untrusted",
                json!("user"),
                "readOnly",
            ),
            (
                Some(PermissionMode::AutoAcceptEdits),
                "on-request",
                json!("user"),
                "workspaceWrite",
            ),
            (
                Some(PermissionMode::Auto),
                "on-request",
                json!("auto_review"),
                "workspaceWrite",
            ),
            (
                Some(PermissionMode::FullAccess),
                "never",
                json!("user"),
                "dangerFullAccess",
            ),
        ] {
            let options = TurnOptions {
                permissions,
                ..Default::default()
            };
            let params = turn_params(&TurnRequest {
                thread_id: "resumed-thread",
                text: "hello",
                model: None,
                workspace: Some(cwd),
                options: &options,
            });
            assert_eq!(params["approvalPolicy"], approval);
            assert_eq!(params["approvalsReviewer"], reviewer);
            assert_eq!(params["sandboxPolicy"]["type"], sandbox);
            if sandbox == "workspaceWrite" {
                assert_eq!(params["sandboxPolicy"]["writableRoots"], json!([cwd]));
            }
        }
    }
}
