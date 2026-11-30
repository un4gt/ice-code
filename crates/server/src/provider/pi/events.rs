use std::collections::{BTreeMap, VecDeque};

use serde_json::Value;
use t3coder_core::orchestration::{Activity, ActivityKind, ActivityStatus, TokenUsage};

use super::super::{ProviderEvent, Turn, TurnStatus, codex::activity::DETAIL_BYTES};

#[derive(Default)]
pub(super) struct Transcript {
    assistant: u64,
    message_ended: bool,
    activities: BTreeMap<String, Activity>,
    notices: u64,
    usage: TokenUsage,
    status: Option<TurnStatus>,
}

impl Transcript {
    pub(super) fn observe(
        &mut self,
        turn: &Turn,
        frame: &Value,
        pending: &mut VecDeque<ProviderEvent>,
    ) {
        match frame["type"].as_str() {
            Some("agent_start") => self.status = None,
            Some("message_start") if frame["message"]["role"] == "assistant" => {
                self.assistant += 1;
                self.message_ended = false;
            }
            Some("message_update") => self.delta(turn, &frame["assistantMessageEvent"], pending),
            Some("message_end") if frame["message"]["role"] == "assistant" => {
                self.message_end(turn, &frame["message"], pending);
            }
            Some("agent_end") => {
                if let Some(message) = frame["messages"].as_array().and_then(|messages| {
                    messages
                        .iter()
                        .rev()
                        .find(|message| message["role"] == "assistant")
                }) {
                    self.stop_reason(message);
                }
            }
            Some("tool_execution_start" | "tool_execution_update" | "tool_execution_end") => {
                self.tool(turn, frame, pending);
            }
            Some("auto_retry_end") if frame["success"] == false => {
                self.status = Some(failure("Pi model retries were exhausted"));
            }
            Some("extension_error") | Some("extension_ui_request")
                if frame["type"] == "extension_error"
                    || frame["method"] == "notify" && frame["notifyType"] == "error" =>
            {
                self.notice(turn, "Pi extension reported an error", pending);
            }
            _ => {}
        }
    }

    pub(super) fn outcome(&mut self) -> TurnStatus {
        self.status.take().unwrap_or(TurnStatus::Completed)
    }

    pub(super) fn finish(
        mut self,
        turn: &Turn,
        status: &TurnStatus,
        pending: &mut VecDeque<ProviderEvent>,
    ) {
        for (_, mut item) in std::mem::take(&mut self.activities) {
            if item.status != ActivityStatus::Running {
                continue;
            }
            item.status = if matches!(status, TurnStatus::Interrupted) {
                ActivityStatus::Interrupted
            } else {
                ActivityStatus::Failed
            };
            pending.push_back(ProviderEvent::Activity {
                turn: turn.clone(),
                item,
            });
        }
    }

    pub(super) fn notice(
        &mut self,
        turn: &Turn,
        title: &str,
        pending: &mut VecDeque<ProviderEvent>,
    ) {
        self.notices += 1;
        pending.push_back(ProviderEvent::Activity {
            turn: turn.clone(),
            item: Activity {
                read_paths: Vec::new(),
                id: format!("{}-notice-{}", turn.turn_id, self.notices),
                kind: ActivityKind::Tool,
                status: ActivityStatus::Failed,
                title: title.to_owned(),
                detail: None,
            },
        });
    }

    fn delta(&mut self, turn: &Turn, event: &Value, pending: &mut VecDeque<ProviderEvent>) {
        if self.message_ended {
            return;
        }
        let Some(index) = event["contentIndex"].as_u64() else {
            return;
        };
        let id = self.content_id(turn, index);
        match event["type"].as_str() {
            Some("text_delta") => {
                if let Some(delta) = event["delta"].as_str().filter(|delta| !delta.is_empty()) {
                    pending.push_back(ProviderEvent::TextDelta {
                        turn: turn.clone(),
                        item_id: id,
                        delta: delta.to_owned(),
                    });
                }
            }
            Some("thinking_start" | "thinking_delta") => {
                let item = self.activities.entry(id.clone()).or_insert_with(|| {
                    let item = reasoning(id.clone());
                    pending.push_back(ProviderEvent::Activity {
                        turn: turn.clone(),
                        item: item.clone(),
                    });
                    item
                });
                if let Some(delta) = event["delta"].as_str() {
                    let detail = item.detail.get_or_insert_with(String::new);
                    let available = DETAIL_BYTES.saturating_sub(detail.len());
                    let delta = &delta[..delta.floor_char_boundary(delta.len().min(available))];
                    if !delta.is_empty() {
                        detail.push_str(delta);
                        pending.push_back(ProviderEvent::ActivityDelta {
                            turn: turn.clone(),
                            item_id: id,
                            delta: delta.to_owned(),
                        });
                    }
                }
            }
            _ => {}
        }
    }

    fn message_end(&mut self, turn: &Turn, message: &Value, pending: &mut VecDeque<ProviderEvent>) {
        if self.message_ended {
            return;
        }
        self.message_ended = true;
        self.stop_reason(message);
        if let Some(blocks) = message["content"].as_array() {
            for (index, block) in blocks.iter().enumerate() {
                let id = self.content_id(turn, index as u64);
                match block["type"].as_str() {
                    Some("text") => {
                        if let Some(text) = block["text"].as_str() {
                            pending.push_back(ProviderEvent::TextCompleted {
                                turn: turn.clone(),
                                item_id: id,
                                text: text.to_owned(),
                            });
                        }
                    }
                    Some("thinking") => {
                        self.activities.remove(&id);
                        let mut item = reasoning(id);
                        item.status = ActivityStatus::Completed;
                        item.detail = block["thinking"].as_str().map(limit);
                        pending.push_back(ProviderEvent::Activity {
                            turn: turn.clone(),
                            item,
                        });
                    }
                    _ => {}
                }
            }
        }
        let usage = &message["usage"];
        let cached = usage["cacheRead"].as_u64().unwrap_or_default();
        let last = TokenUsage {
            input_tokens: usage["input"]
                .as_u64()
                .unwrap_or_default()
                .saturating_add(cached)
                .saturating_add(usage["cacheWrite"].as_u64().unwrap_or_default()),
            cached_input_tokens: cached,
            output_tokens: usage["output"].as_u64().unwrap_or_default(),
        };
        if last != TokenUsage::default() {
            self.usage.add(last);
            pending.push_back(ProviderEvent::Usage {
                turn: turn.clone(),
                total: self.usage,
                last,
            });
        }
    }

    fn content_id(&self, turn: &Turn, index: u64) -> String {
        format!("{}-assistant-{}-{index}", turn.turn_id, self.assistant)
    }

    fn stop_reason(&mut self, message: &Value) {
        self.status = match message["stopReason"].as_str() {
            Some("aborted") => Some(TurnStatus::Interrupted),
            Some("error") => Some(failure("Pi reported a model error")),
            Some("length") => Some(failure("Pi reached the model output limit")),
            _ => None,
        };
    }

    fn tool(&mut self, turn: &Turn, frame: &Value, pending: &mut VecDeque<ProviderEvent>) {
        let Some(call) = frame["toolCallId"].as_str() else {
            return;
        };
        let name = frame["toolName"].as_str().unwrap_or("Pi tool");
        let id = format!("{}-tool-{call}", turn.turn_id);
        let item = self
            .activities
            .entry(id.clone())
            .or_insert_with(|| Activity {
                read_paths: Vec::new(),
                id,
                kind: match name {
                    "bash" => ActivityKind::Command,
                    "edit" | "write" => ActivityKind::Edit,
                    "grep" | "find" | "ls" => ActivityKind::Search,
                    _ => ActivityKind::Tool,
                },
                title: limit(name),
                status: ActivityStatus::Running,
                detail: None,
            });
        if item.status != ActivityStatus::Running {
            return;
        }
        match frame["type"].as_str() {
            Some("tool_execution_start") => {
                if name == "bash"
                    && let Some(command) = frame["args"]["command"].as_str()
                {
                    item.title = command.chars().take(512).collect();
                }
                if name == "read"
                    && let Some(path) = frame["args"]["path"].as_str()
                {
                    item.read_paths = vec![path.to_owned()];
                }
                item.detail = frame["args"]["path"]
                    .as_str()
                    .or_else(|| frame["args"]["command"].as_str())
                    .map(limit);
            }
            Some("tool_execution_update") => {
                item.detail = tool_result(&frame["partialResult"]);
            }
            Some("tool_execution_end") => {
                item.status = if frame["isError"] == true {
                    ActivityStatus::Failed
                } else {
                    ActivityStatus::Completed
                };
                if let Some(detail) = tool_result(&frame["result"]) {
                    item.detail = Some(detail);
                }
            }
            _ => return,
        }
        pending.push_back(ProviderEvent::Activity {
            turn: turn.clone(),
            item: item.clone(),
        });
    }
}

pub(super) fn failure(message: &str) -> TurnStatus {
    TurnStatus::Failed {
        message: Some(message.to_owned()),
    }
}

fn reasoning(id: String) -> Activity {
    Activity {
        read_paths: Vec::new(),
        id,
        kind: ActivityKind::Reasoning,
        status: ActivityStatus::Running,
        title: "Reasoning".into(),
        detail: None,
    }
}

fn limit(text: &str) -> String {
    text[..text.floor_char_boundary(text.len().min(DETAIL_BYTES))].to_owned()
}

fn tool_result(result: &Value) -> Option<String> {
    if let Some(diff) = result["details"]["diff"]
        .as_str()
        .or_else(|| result["details"]["patch"].as_str())
    {
        return Some(limit(diff));
    }
    let mut detail = String::new();
    for block in result["content"].as_array()?.iter() {
        let text = match block["type"].as_str() {
            Some("text") => block["text"].as_str().unwrap_or_default(),
            Some("image") => "[Image]",
            _ => continue,
        };
        if !detail.is_empty() && detail.len() < DETAIL_BYTES {
            detail.push('\n');
        }
        let remaining = DETAIL_BYTES.saturating_sub(detail.len());
        detail.push_str(&text[..text.floor_char_boundary(text.len().min(remaining))]);
        if detail.len() >= DETAIL_BYTES {
            break;
        }
    }
    (!detail.is_empty()).then_some(detail)
}
