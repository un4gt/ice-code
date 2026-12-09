use std::collections::{BTreeMap, HashSet, VecDeque};

use ice::orchestration::{
    Activity, ActivityKind, ActivityStatus, Subagent, SubagentStatus, TokenUsage,
};
use serde_json::Value;

use ice_provider::{DETAIL_BYTES, ProviderEvent, Turn, TurnStatus};

#[derive(Default)]
pub(super) struct Projection {
    message_id: Option<String>,
    request_started: i64,
    request_ttl: Option<i64>,
    request_input: u64,
    request_output: u64,
    text: BTreeMap<(String, u64), TextBlock>,
    tools: BTreeMap<String, Activity>,
    active_subagents: BTreeMap<String, Subagent>,
    compactions: u64,
    active_compaction: Option<String>,
    settled_compaction: Option<String>,
    seen: HashSet<String>,
    saw_result: bool,
}

#[derive(Default)]
struct TextBlock {
    text: String,
    completed: bool,
}

impl Projection {
    pub(super) fn message(
        &mut self,
        turn: &Turn,
        message: Value,
        events: &mut VecDeque<ProviderEvent>,
    ) {
        let is_task_system = message["type"] == "system"
            && matches!(
                message["subtype"].as_str(),
                Some("task_started" | "task_notification")
            );
        if (!is_task_system && !message["parent_tool_use_id"].is_null())
            || message["uuid"]
                .as_str()
                .is_some_and(|id| !self.seen.insert(id.to_owned()))
        {
            return;
        }

        match message["type"].as_str() {
            Some("system") => match message["subtype"].as_str() {
                Some("status") => {
                    if message["status"] == "compacting" {
                        if self.active_compaction.is_none() {
                            self.compactions += 1;
                            let id = format!("{}:compaction:{}", turn.turn_id, self.compactions);
                            self.active_compaction = Some(id.clone());
                            self.settled_compaction = None;
                            events.push_back(ProviderEvent::Activity {
                                turn: turn.clone(),
                                item: Activity {
                                    read_paths: Vec::new(),
                                    id,
                                    kind: ActivityKind::Compaction,
                                    status: ActivityStatus::Running,
                                    title: "Context compaction".into(),
                                    detail: None,
                                },
                            });
                        }
                    } else if message["status"].is_null()
                        && let Some(id) = self.active_compaction.take()
                    {
                        self.settled_compaction = Some(id.clone());
                        events.push_back(ProviderEvent::Activity {
                            turn: turn.clone(),
                            item: Activity {
                                read_paths: Vec::new(),
                                id,
                                kind: ActivityKind::Compaction,
                                status: ActivityStatus::Completed,
                                title: "Context compaction".into(),
                                detail: None,
                            },
                        });
                    }
                }
                Some("compact_boundary") => {
                    let id = self
                        .active_compaction
                        .take()
                        .or_else(|| self.settled_compaction.take())
                        .unwrap_or_else(|| {
                            self.compactions += 1;
                            format!("{}:compaction:{}", turn.turn_id, self.compactions)
                        });
                    events.push_back(ProviderEvent::Activity {
                        turn: turn.clone(),
                        item: Activity {
                            read_paths: Vec::new(),
                            id,
                            kind: ActivityKind::Compaction,
                            status: ActivityStatus::Completed,
                            title: "Context compaction".into(),
                            detail: None,
                        },
                    });
                }
                _ => {
                    let Some(id) = message["task_id"].as_str() else {
                        return;
                    };
                    let started = message["subtype"] == "task_started";
                    if started
                        && !matches!(
                            message["task_type"].as_str(),
                            Some("local_workflow" | "local_agent")
                        )
                    {
                        return;
                    }
                    let status = if started {
                        SubagentStatus::Running
                    } else if message["subtype"] == "task_notification" {
                        match message["status"].as_str() {
                            Some("completed") => SubagentStatus::Completed,
                            Some("failed") => SubagentStatus::Failed,
                            Some("stopped") => SubagentStatus::Interrupted,
                            _ => return,
                        }
                    } else {
                        return;
                    };
                    let agent = Subagent {
                        id: id.into(),
                        title: message["description"].as_str().map(str::to_owned),
                        path: None,
                        model: None,
                        parent: message["parent_task_id"].as_str().map(str::to_owned),
                        status,
                    };
                    if started {
                        self.active_subagents.insert(id.into(), agent.clone());
                    } else {
                        self.active_subagents.remove(id);
                    }
                    events.push_back(ProviderEvent::Subagents {
                        parent: turn.thread_id.clone(),
                        discover: started,
                        agents: vec![agent],
                    });
                }
            },
            Some("stream_event") => self.stream(turn, &message["event"], events),
            Some("assistant") => {
                self.settled_compaction = None;
                self.assistant(turn, &message, events);
            }
            Some("user") => {
                self.settled_compaction = None;
                self.tool_results(turn, &message["message"]["content"], events);
            }
            Some("result") if !self.saw_result => {
                self.saw_result = true;
                if self.text.is_empty()
                    && message["subtype"] == "success"
                    && message["is_error"] != true
                    && let Some(text) = message["result"].as_str().filter(|text| !text.is_empty())
                {
                    events.push_back(ProviderEvent::TextCompleted {
                        turn: turn.clone(),
                        item_id: format!("{}:result", turn.turn_id),
                        text: text.to_owned(),
                    });
                }
                if let Some(usage) = usage(&message["usage"]) {
                    events.push_back(ProviderEvent::Usage {
                        turn: turn.clone(),
                        total: usage,
                        last: usage,
                    });
                }
            }
            _ => {}
        }
    }

    fn stream(&mut self, turn: &Turn, event: &Value, events: &mut VecDeque<ProviderEvent>) {
        let text = match event["type"].as_str() {
            Some("message_start") => {
                self.message_id = event["message"]["id"].as_str().map(str::to_owned);
                self.request_started = time::OffsetDateTime::now_utc().unix_timestamp();
                self.request_ttl = None;
                self.request_input = 0;
                self.request_output = 0;
                self.cache_usage(turn, &event["message"]["usage"], events);
                return;
            }
            Some("message_delta") => {
                self.cache_usage(turn, &event["usage"], events);
                return;
            }
            Some("content_block_start") if event["content_block"]["type"] == "text" => {
                &event["content_block"]["text"]
            }
            Some("content_block_delta") if event["delta"]["type"] == "text_delta" => {
                &event["delta"]["text"]
            }
            _ => return,
        };
        let (Some(message), Some(index), Some(text)) = (
            self.message_id.as_deref(),
            event["index"].as_u64(),
            text.as_str().filter(|text| !text.is_empty()),
        ) else {
            return;
        };
        let block = self.text.entry((message.to_owned(), index)).or_default();
        if !block.completed {
            block.text.push_str(text);
            events.push_back(ProviderEvent::TextDelta {
                turn: turn.clone(),
                item_id: item_id(turn, message, index),
                delta: text.to_owned(),
            });
        }
    }

    fn cache_usage(&mut self, turn: &Turn, report: &Value, events: &mut VecDeque<ProviderEvent>) {
        let last_message = report["iterations"]
            .as_array()
            .and_then(|items| items.iter().rev().find(|i| i["type"] == "message"));
        if let Some(sample) = usage(last_message.unwrap_or(report)) {
            // Stream deltas can omit input, and assistant snapshots sometimes repeat it as zero.
            self.request_input = self.request_input.max(sample.input_tokens);
            self.request_output = self.request_output.max(sample.output_tokens);
        }
        let cache = &report["cache_creation"];
        if cache["ephemeral_1h_input_tokens"].as_u64().unwrap_or(0) > 0 {
            self.request_ttl = Some(3600);
        } else if self.request_ttl.is_none()
            && cache["ephemeral_5m_input_tokens"].as_u64().unwrap_or(0) > 0
        {
            self.request_ttl = Some(300);
        }
        events.push_back(ProviderEvent::ClaudeCache {
            turn: turn.clone(),
            used_tokens: self.request_input.saturating_add(self.request_output),
            expires_at: self.request_ttl.map(|s| self.request_started + s),
        });
    }

    fn assistant(&mut self, turn: &Turn, frame: &Value, events: &mut VecDeque<ProviderEvent>) {
        let message = &frame["message"];
        if self.message_id.is_some() && self.message_id.as_deref() == message["id"].as_str() {
            self.cache_usage(turn, &message["usage"], events);
        } else {
            // A snapshot without message_start gives us no reliable cache start time.
            events.push_back(ProviderEvent::ClaudeCache {
                turn: turn.clone(),
                used_tokens: 0,
                expires_at: None,
            });
        }
        let Some(content) = message["content"].as_array() else {
            return;
        };
        let id = message["id"].as_str().or_else(|| frame["uuid"].as_str());
        for (index, block) in content.iter().enumerate() {
            match block["type"].as_str() {
                Some("text") => {
                    if let (Some(id), Some(text)) = (id, block["text"].as_str()) {
                        self.complete_text(
                            turn,
                            id,
                            index as u64,
                            text,
                            content.len() == 1,
                            events,
                        );
                    }
                }
                Some("tool_use") => {
                    let (Some(id), Some(tool)) = (block["id"].as_str(), block["name"].as_str())
                    else {
                        continue;
                    };
                    if self.tools.contains_key(id) {
                        continue;
                    }
                    let item = Activity {
                        read_paths: block["input"]["file_path"]
                            .as_str()
                            .filter(|_| tool == "Read")
                            .map(str::to_owned)
                            .into_iter()
                            .collect(),
                        id: format!("{}:{id}", turn.turn_id),
                        kind: tool_kind(tool),
                        status: ActivityStatus::Running,
                        title: if matches!(tool, "Bash" | "PowerShell") {
                            block["input"]["command"]
                                .as_str()
                                .unwrap_or(tool)
                                .chars()
                                .take(512)
                                .collect()
                        } else {
                            tool.to_owned()
                        },
                        detail: Some(tool_detail(tool, &block["input"])),
                    };
                    self.tools.insert(id.to_owned(), item.clone());
                    events.push_back(ProviderEvent::Activity {
                        turn: turn.clone(),
                        item,
                    });
                }
                _ => {}
            }
        }
    }

    fn complete_text(
        &mut self,
        turn: &Turn,
        id: &str,
        index: u64,
        text: &str,
        single_block: bool,
        events: &mut VecDeque<ProviderEvent>,
    ) {
        if text.is_empty() {
            return;
        }
        // Claude sometimes sends one complete block at a time without its stream index.
        let key = if single_block {
            self.text
                .iter()
                .find(|((message, _), part)| {
                    message == id && !part.completed && text.starts_with(&part.text)
                })
                .or_else(|| {
                    self.text
                        .iter()
                        .find(|((message, _), part)| message == id && part.text == text)
                })
                .map(|(key, _)| key.clone())
                .unwrap_or_else(|| {
                    let mut key = (id.to_owned(), index);
                    while self.text.contains_key(&key) {
                        key.1 += 1;
                    }
                    key
                })
        } else {
            (id.to_owned(), index)
        };
        let block = self.text.entry(key.clone()).or_default();
        if !block.completed {
            block.completed = true;
            block.text = text.to_owned();
            events.push_back(ProviderEvent::TextCompleted {
                turn: turn.clone(),
                item_id: item_id(turn, &key.0, key.1),
                text: block.text.clone(),
            });
        }
    }

    fn tool_results(&mut self, turn: &Turn, content: &Value, events: &mut VecDeque<ProviderEvent>) {
        for block in content.as_array().into_iter().flatten() {
            if block["type"] != "tool_result" {
                continue;
            }
            let Some(id) = block["tool_use_id"].as_str() else {
                continue;
            };
            let Some(item) = self.tools.get_mut(id) else {
                continue;
            };
            if item.status != ActivityStatus::Running {
                continue;
            }
            item.status = if block["is_error"] == true {
                ActivityStatus::Failed
            } else {
                ActivityStatus::Completed
            };
            if let Some(detail) = block["content"].as_str() {
                item.detail = Some(limited(detail));
            }
            events.push_back(ProviderEvent::Activity {
                turn: turn.clone(),
                item: item.clone(),
            });
        }
    }

    pub(super) fn finish(
        self,
        turn: &Turn,
        status: &TurnStatus,
        events: &mut VecDeque<ProviderEvent>,
    ) {
        for ((message, index), block) in self.text {
            if !block.completed {
                events.push_back(ProviderEvent::TextCompleted {
                    turn: turn.clone(),
                    item_id: item_id(turn, &message, index),
                    text: block.text,
                });
            }
        }
        for mut item in self.tools.into_values() {
            if item.status == ActivityStatus::Running {
                item.status = match status {
                    TurnStatus::Completed => ActivityStatus::Completed,
                    TurnStatus::Interrupted => ActivityStatus::Interrupted,
                    TurnStatus::Failed { .. }
                    | TurnStatus::UsageLimit { .. }
                    | TurnStatus::InvalidHistory { .. } => ActivityStatus::Failed,
                };
                events.push_back(ProviderEvent::Activity {
                    turn: turn.clone(),
                    item,
                });
            }
        }
        if !self.active_subagents.is_empty() {
            let final_status = match status {
                TurnStatus::Completed => SubagentStatus::Completed,
                TurnStatus::Interrupted => SubagentStatus::Interrupted,
                TurnStatus::Failed { .. }
                | TurnStatus::UsageLimit { .. }
                | TurnStatus::InvalidHistory { .. } => SubagentStatus::Failed,
            };
            let agents: Vec<_> = self
                .active_subagents
                .into_values()
                .map(|mut agent| {
                    agent.status = final_status;
                    agent
                })
                .collect();
            events.push_back(ProviderEvent::Subagents {
                parent: turn.thread_id.clone(),
                discover: false,
                agents,
            });
        }
        if let Some(id) = self.active_compaction {
            let final_status = match status {
                TurnStatus::Completed => ActivityStatus::Completed,
                TurnStatus::Interrupted => ActivityStatus::Interrupted,
                TurnStatus::Failed { .. }
                | TurnStatus::UsageLimit { .. }
                | TurnStatus::InvalidHistory { .. } => ActivityStatus::Failed,
            };
            events.push_back(ProviderEvent::Activity {
                turn: turn.clone(),
                item: Activity {
                    read_paths: Vec::new(),
                    id,
                    kind: ActivityKind::Compaction,
                    status: final_status,
                    title: "Context compaction".into(),
                    detail: None,
                },
            });
        }
    }
}

fn tool_kind(name: &str) -> ActivityKind {
    match name {
        "Bash" | "PowerShell" => ActivityKind::Command,
        "Edit" | "MultiEdit" | "Write" | "NotebookEdit" => ActivityKind::Edit,
        "ExitPlanMode" | "EnterPlanMode" => ActivityKind::Plan,
        "Agent" | "Task" => ActivityKind::Agent,
        "Grep" | "Glob" | "WebSearch" => ActivityKind::Search,
        _ => ActivityKind::Tool,
    }
}

fn tool_detail(tool: &str, input: &Value) -> String {
    let field = match tool {
        "Bash" | "PowerShell" => "command",
        "Read" | "Edit" | "MultiEdit" | "Write" => "file_path",
        "NotebookEdit" => "notebook_path",
        "Glob" | "Grep" => "pattern",
        "ExitPlanMode" | "EnterPlanMode" => "plan",
        _ => "description",
    };
    input[field]
        .as_str()
        .map_or_else(|| limited(&input.to_string()), limited)
}

fn limited(text: &str) -> String {
    text[..text.floor_char_boundary(DETAIL_BYTES.min(text.len()))].to_owned()
}

fn item_id(turn: &Turn, message: &str, index: u64) -> String {
    format!("{}:{message}:{index}", turn.turn_id)
}

fn usage(usage: &Value) -> Option<TokenUsage> {
    if !usage.is_object() {
        return None;
    }
    let tokens = |field| usage[field].as_u64().unwrap_or_default();
    let cached = tokens("cache_read_input_tokens");
    Some(TokenUsage {
        input_tokens: tokens("input_tokens")
            .saturating_add(cached)
            .saturating_add(tokens("cache_creation_input_tokens")),
        cached_input_tokens: cached,
        output_tokens: tokens("output_tokens"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compaction_status_and_boundary_share_one_activity() {
        let turn = Turn {
            thread_id: "thread-1".into(),
            turn_id: "turn-1".into(),
        };
        let mut projection = Projection::default();
        let mut events = VecDeque::new();

        projection.message(
            &turn,
            json!({"type": "system", "subtype": "status", "status": "compacting"}),
            &mut events,
        );
        projection.message(
            &turn,
            json!({"type": "system", "subtype": "status", "status": null}),
            &mut events,
        );
        projection.message(
            &turn,
            json!({"type": "system", "subtype": "compact_boundary", "uuid": "b-1"}),
            &mut events,
        );

        let activities: Vec<_> = events
            .into_iter()
            .filter_map(|event| match event {
                ProviderEvent::Activity { item, .. } => Some(item),
                _ => None,
            })
            .collect();
        assert_eq!(activities.len(), 3);
        assert_eq!(activities[0].kind, ActivityKind::Compaction);
        assert_eq!(activities[0].status, ActivityStatus::Running);
        assert_eq!(activities[1].id, activities[0].id);
        assert_eq!(activities[1].status, ActivityStatus::Completed);
        assert_eq!(activities[2].id, activities[0].id);
        assert_eq!(activities[2].status, ActivityStatus::Completed);
    }

    #[test]
    fn finish_converges_lingering_local_agent_subagents() {
        let mut projection = Projection::default();
        let mut events = VecDeque::new();
        let turn = Turn {
            thread_id: "thread-1".into(),
            turn_id: "turn-1".into(),
        };

        projection.message(
            &turn,
            json!({
                "type": "system",
                "subtype": "task_started",
                "task_id": "agent-1",
                "task_type": "local_agent",
                "description": "Codex Rescue Forwarder"
            }),
            &mut events,
        );
        events.clear();
        projection.finish(&turn, &TurnStatus::Completed, &mut events);

        let settled = events.into_iter().find_map(|event| match event {
            ProviderEvent::Subagents { agents, .. } => Some(agents),
            _ => None,
        });
        let Some(agents) = settled else {
            panic!("expected final subagent convergence event");
        };
        assert_eq!(agents.len(), 1);
        assert_eq!(agents[0].id, "agent-1");
        assert_eq!(agents[0].status, SubagentStatus::Completed);
    }
}
