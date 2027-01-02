use std::collections::{BTreeMap, HashSet, VecDeque};

use ice::orchestration::{
    Activity, ActivityKind, ActivityStatus, Run, Subagent, SubagentStatus, TokenUsage,
};
use serde_json::Value;

use ice_provider::{DETAIL_BYTES, ProviderEvent, Turn, TurnStatus};

#[derive(Default)]
pub struct Projection {
    message_id: Option<String>,
    request_started: i64,
    request_ttl: Option<i64>,
    request_input: u64,
    request_output: u64,
    request_model: Option<String>,
    last_input: Option<u64>,
    text: BTreeMap<(String, u64), TextBlock>,
    tools: BTreeMap<String, Activity>,
    active_subagents: BTreeMap<String, Subagent>,
    compactions: u64,
    active_compaction: Option<String>,
    settled_compaction: Option<String>,
    seen: HashSet<String>,
    results: usize,
    text_blocks_at_result: usize,
    total_usage: TokenUsage,
}

#[derive(Default)]
struct TextBlock {
    text: String,
    completed: bool,
}

impl Projection {
    /// Replay visible blocks from an already validated Claude transcript.
    /// Child usage, cache updates and instructions must not reach the parent.
    pub fn replay_message(&mut self, run: &mut Run, record: &Value, at: &str) {
        let turn = Turn {
            thread_id: run.provider_thread_id.clone().unwrap_or_default(),
            turn_id: run.message_id.clone(),
        };
        let mut events = VecDeque::new();
        match record["type"].as_str() {
            Some("assistant") => self.assistant(&turn, record, &mut events),
            Some("user") => self.tool_results(&turn, &record["message"]["content"], &mut events),
            _ => return,
        }
        for event in events {
            match event {
                ProviderEvent::Activity { item, .. } => run.record_activity(item),
                ProviderEvent::TextCompleted { item_id, text, .. } => {
                    run.update_reply(item_id, &text, true);
                    if let Some(reply) = run.replies.last_mut() {
                        reply.created_at = at.to_owned();
                        reply.updated_at = at.to_owned();
                    }
                }
                _ => {}
            }
        }
    }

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
        if message["isReplay"] == true
            || (!is_task_system && !message["parent_tool_use_id"].is_null())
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
                        self.last_input = None;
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
                    self.last_input = None;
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
                        parent_turn_id: Some(turn.turn_id.clone()),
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
            Some("result") => {
                // A native background wake is another Claude response in this
                // Ice turn. Only fall back to result text for an unstreamed segment.
                self.results += 1;
                if self.text.len() == self.text_blocks_at_result
                    && message["subtype"] == "success"
                    && message["is_error"] != true
                    && let Some(text) = message["result"].as_str().filter(|text| !text.is_empty())
                {
                    let item_id = if self.results == 1 {
                        format!("{}:result", turn.turn_id)
                    } else {
                        format!("{}:result:{}", turn.turn_id, self.results)
                    };
                    events.push_back(ProviderEvent::TextCompleted {
                        turn: turn.clone(),
                        item_id,
                        text: text.to_owned(),
                    });
                }
                self.text_blocks_at_result = self.text.len();
                let summary = &message["iceContextUsage"];
                if let Some(used_tokens) = summary["totalTokens"].as_u64().or(self.last_input) {
                    let max_tokens = summary["maxTokens"]
                        .as_u64()
                        .filter(|limit| *limit > 0)
                        .or_else(|| self.model_window(&message["modelUsage"]));
                    events.push_back(ProviderEvent::ContextUsage {
                        turn: turn.clone(),
                        usage: ice::orchestration::ContextUsage {
                            used_tokens,
                            max_tokens,
                            auto_compact_threshold: summary["autoCompactThreshold"]
                                .as_u64()
                                .filter(|limit| *limit > 0),
                            ..Default::default()
                        },
                    });
                }
                if let Some(usage) = usage(&message["usage"]) {
                    self.total_usage.add(usage);
                    events.push_back(ProviderEvent::Usage {
                        turn: turn.clone(),
                        total: self.total_usage,
                        last: usage,
                    });
                }
            }
            _ => {}
        }
    }

    fn model_window(&self, models: &Value) -> Option<u64> {
        let models = models.as_object()?;
        let main = match &self.request_model {
            Some(model) => models.get(model)?,
            None if models.len() == 1 => models.values().next()?,
            None => return None,
        };
        main["contextWindow"].as_u64().filter(|limit| *limit > 0)
    }

    fn stream(&mut self, turn: &Turn, event: &Value, events: &mut VecDeque<ProviderEvent>) {
        let text = match event["type"].as_str() {
            Some("message_start") => {
                self.message_id = event["message"]["id"].as_str().map(str::to_owned);
                self.request_model = event["message"]["model"].as_str().map(str::to_owned);
                self.last_input = None;
                self.request_started = chrono::Utc::now().timestamp();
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
        let latest = last_message.unwrap_or(report);
        if let Some(sample) = usage(latest) {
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
        if self.request_input > 0 && self.last_input != Some(self.request_input) {
            self.publish_input(turn, self.request_input, events);
        }
    }

    fn publish_input(&mut self, turn: &Turn, tokens: u64, events: &mut VecDeque<ProviderEvent>) {
        self.last_input = Some(tokens);
        events.push_back(ProviderEvent::ContextUsage {
            turn: turn.clone(),
            usage: ice::orchestration::ContextUsage {
                used_tokens: tokens,
                ..Default::default()
            },
        });
    }

    fn assistant(&mut self, turn: &Turn, frame: &Value, events: &mut VecDeque<ProviderEvent>) {
        let message = &frame["message"];
        if let Some(model) = message["model"].as_str() {
            self.request_model = Some(model.to_owned());
        }
        if self.message_id.is_some() && self.message_id.as_deref() == message["id"].as_str() {
            self.cache_usage(turn, &message["usage"], events);
        } else {
            // A snapshot without message_start gives us no reliable cache start time.
            events.push_back(ProviderEvent::ClaudeCache {
                turn: turn.clone(),
                used_tokens: 0,
                expires_at: None,
            });
            if let Some(sample) = usage(&message["usage"]).filter(|sample| sample.input_tokens > 0)
            {
                self.publish_input(turn, sample.input_tokens, events);
            }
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
                    TurnStatus::ProviderFailed(_)
                    | TurnStatus::Failed { .. }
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
                TurnStatus::Interrupted => SubagentStatus::Interrupted,
                // Closing the query gives no evidence of a child's outcome.
                _ => SubagentStatus::Closed,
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
                parent_turn_id: Some(turn.turn_id.clone()),
                discover: false,
                agents,
            });
        }
        if let Some(id) = self.active_compaction {
            let final_status = match status {
                TurnStatus::Completed => ActivityStatus::Completed,
                TurnStatus::Interrupted => ActivityStatus::Interrupted,
                TurnStatus::ProviderFailed(_)
                | TurnStatus::Failed { .. }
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
        cache_creation_tokens: tokens("cache_creation_input_tokens"),
        output_tokens: tokens("output_tokens"),
        reasoning_tokens: 0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn context_prefers_summary_and_never_sums_child_models_or_billing_totals() {
        let turn = Turn {
            thread_id: "main".into(),
            turn_id: "turn".into(),
        };
        for summary in [
            Value::Null,
            json!({"totalTokens":2450, "maxTokens":200000, "autoCompactThreshold":167000}),
        ] {
            let mut projection = Projection::default();
            let mut events = VecDeque::new();
            projection.message(
                &turn,
                json!({
                    "type":"assistant","message":{"model":"primary", "usage":{
                        "input_tokens":1000, "cache_read_input_tokens":1100,
                        "cache_creation_input_tokens":150, "output_tokens":540
                    }}
                }),
                &mut events,
            );
            projection.message(&turn, json!({
                "type":"assistant","parent_tool_use_id":"child","message":{"model":"child","usage":{"input_tokens":90000}}
            }), &mut events);
            projection.message(&turn, json!({
                "type":"result","usage":{"input_tokens":99000},
                "modelUsage":{"primary":{"contextWindow":128000},"child":{"contextWindow":1000000}},
                "iceContextUsage":summary
            }), &mut events);
            let usage = events
                .iter()
                .rev()
                .find_map(|event| match event {
                    ProviderEvent::ContextUsage { usage, .. } => Some(usage),
                    _ => None,
                })
                .expect("window");
            let expected = if summary.is_null() {
                (2250, Some(128000), None)
            } else {
                (2450, Some(200000), Some(167000))
            };
            assert_eq!(
                (
                    usage.used_tokens,
                    usage.max_tokens,
                    usage.auto_compact_threshold
                ),
                expected
            );
        }
    }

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
    fn wake_results_keep_only_new_text_and_accumulate_per_response_usage() {
        let turn = Turn {
            thread_id: "main".into(),
            turn_id: "turn".into(),
        };
        let mut projection = Projection::default();
        let mut events = VecDeque::new();
        for frame in [
            json!({"type":"assistant","message":{"id":"first","content":[{"type":"text","text":"waiting"}]}}),
            json!({"type":"result","uuid":"a","subtype":"success","result":"waiting","usage":{"input_tokens":12}}),
            json!({"type":"result","uuid":"b","subtype":"success","result":"reviewed","usage":{"input_tokens":7}}),
            json!({"type":"result","uuid":"b","subtype":"success","result":"reviewed","usage":{"input_tokens":7}}),
        ] {
            projection.message(&turn, frame, &mut events);
        }
        let mut texts = Vec::new();
        let mut totals = Vec::new();
        for event in events {
            match event {
                ProviderEvent::TextCompleted { text, .. } => texts.push(text),
                ProviderEvent::Usage { total, last, .. } => {
                    totals.push((total.input_tokens, last.input_tokens));
                }
                _ => {}
            }
        }
        assert_eq!(texts, ["waiting", "reviewed"]);
        assert_eq!(totals, [(12, 12), (19, 7)]);
    }

    #[test]
    fn finishing_the_parent_does_not_claim_an_unreported_agent_succeeded() {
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
        assert_eq!(agents[0].status, SubagentStatus::Closed);
    }
}
