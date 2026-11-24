//! Adapter for the Codex app-server stdio protocol.

use std::{ffi::OsStr, io, path};

use futures_util::future::BoxFuture;
use serde::Deserialize;
use serde_json::{Value, json};
use t3coder_core::orchestration::{ProviderModel, TokenUsage};

use super::{Provider, ProviderEvent, ThreadRequest, Turn, TurnRequest, TurnStatus};

mod connection;

use connection::{Connection, Notification};

/// A connected Codex app-server child process.
pub struct Codex {
    connection: Connection,
}

impl Codex {
    /// Launch a Codex executable and complete the stdio handshake.
    /// Pass `codex` to use the executable on PATH, or provide its path explicitly.
    pub async fn connect(executable: impl AsRef<OsStr>) -> io::Result<Self> {
        let connection = Connection::connect(executable.as_ref()).await?;
        Ok(Self { connection })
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
                models.extend(response.data.into_iter().filter(|model| !model.hidden).map(
                    |model| ProviderModel {
                        slug: model.model,
                        name: model.display_name,
                        is_default: model.is_default,
                    },
                ));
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
}

impl Provider for Codex {
    fn open_thread<'a>(
        &'a mut self,
        request: ThreadRequest<'a>,
    ) -> BoxFuture<'a, io::Result<String>> {
        Box::pin(async move {
            let (method, params) = match request {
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
            let reply: ThreadResponse = self.connection.request(method, params).await?;
            Ok(reply.thread.id)
        })
    }

    fn start_turn<'a>(&'a mut self, request: TurnRequest<'a>) -> BoxFuture<'a, io::Result<Turn>> {
        Box::pin(async move {
            let mut params = json!({
                "threadId": request.thread_id,
                "input": [{ "type": "text", "text": request.text }],
            });
            if let Some(model) = request.model {
                params["model"] = json!(model);
            }
            if let Some(workspace) = request.workspace {
                params["cwd"] = json!(workspace);
                params["approvalPolicy"] = json!("never");
                params["sandboxPolicy"] =
                    json!({ "type": "workspaceWrite", "writableRoots": [workspace] });
            }
            let reply: TurnResponse = self.connection.request("turn/start", params).await?;
            Ok(Turn {
                thread_id: request.thread_id.to_owned(),
                turn_id: reply.turn.id,
            })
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

    fn next_event(&mut self) -> BoxFuture<'_, io::Result<ProviderEvent>> {
        Box::pin(async move {
            loop {
                let notification = self.connection.next_notification().await?;
                if let Some(event) = provider_event(notification)? {
                    return Ok(event);
                }
            }
        })
    }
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
