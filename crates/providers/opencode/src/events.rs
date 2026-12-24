use std::collections::{HashMap, HashSet, VecDeque};

use ice::orchestration::{Activity, ActivityKind, ActivityStatus, TokenUsage};
use serde_json::Value;

use ice_provider::{DETAIL_BYTES, ProviderEvent, Turn, TurnStatus};

use super::stream::Event;

#[derive(Default)]
pub(super) struct Projection {
    finished_text: HashSet<String>,
    activities: HashMap<String, Activity>,
    compactions: u64,
    active_compaction: Option<String>,
    snapshot_tools: HashSet<String>,
    usage_steps: HashSet<String>,
    usage: TokenUsage,
    window: Option<u64>,
}

impl Projection {
    pub(super) fn new(window: Option<u64>) -> Self {
        Self {
            window,
            ..Self::default()
        }
    }

    pub(super) fn compaction_started(&mut self, turn: &Turn, out: &mut VecDeque<ProviderEvent>) {
        if self.active_compaction.is_some() {
            return;
        }
        self.compactions += 1;
        let id = format!("{}/compaction/{}", turn.turn_id, self.compactions);
        self.active_compaction = Some(id.clone());
        self.activity(
            turn,
            Activity {
                read_paths: Vec::new(),
                id,
                kind: ActivityKind::Compaction,
                status: ActivityStatus::Running,
                title: "Context compaction".into(),
                detail: None,
            },
            out,
        );
    }

    pub(super) fn compaction_finished(
        &mut self,
        turn: &Turn,
        stable_id: Option<String>,
        status: ActivityStatus,
        summary: Option<&str>,
        out: &mut VecDeque<ProviderEvent>,
    ) {
        let id = self
            .active_compaction
            .take()
            .or(stable_id)
            .unwrap_or_else(|| {
                self.compactions += 1;
                format!("{}/compaction/{}", turn.turn_id, self.compactions)
            });
        self.activity(
            turn,
            Activity {
                read_paths: Vec::new(),
                id,
                kind: ActivityKind::Compaction,
                status,
                title: "Context compaction".into(),
                detail: summary
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(detail),
            },
            out,
        );
    }

    pub(super) fn finish_compaction(
        &mut self,
        turn: &Turn,
        status: &TurnStatus,
        out: &mut VecDeque<ProviderEvent>,
    ) {
        if self.active_compaction.is_none() {
            return;
        }
        let status = match status {
            TurnStatus::Completed => ActivityStatus::Completed,
            TurnStatus::Interrupted => ActivityStatus::Interrupted,
            TurnStatus::ProviderFailed(_)
            | TurnStatus::Failed { .. }
            | TurnStatus::UsageLimit { .. }
            | TurnStatus::InvalidHistory { .. } => ActivityStatus::Failed,
        };
        self.compaction_finished(turn, None, status, None, out);
    }

    pub(super) fn event(&mut self, turn: &Turn, event: Event, out: &mut VecDeque<ProviderEvent>) {
        let data = &event.data;
        match event.kind.as_str() {
            "session.compaction.started" => {
                self.compaction_started(turn, out);
                return;
            }
            "session.compacted" | "session.compaction.ended" => {
                self.compaction_finished(
                    turn,
                    None,
                    ActivityStatus::Completed,
                    data["summary"].as_str(),
                    out,
                );
                return;
            }
            _ => {}
        }
        let Some(message) = data["assistantMessageID"].as_str() else {
            return;
        };
        match event.kind.as_str() {
            "session.text.delta" | "session.text.ended" => {
                let Some(ordinal) = data["ordinal"].as_u64() else {
                    return;
                };
                let item_id = format!("{message}/text/{ordinal}");
                if let Some(text) = data["text"].as_str() {
                    out.push_back(self.text(turn, item_id, text));
                } else if let Some(delta) = data["delta"].as_str()
                    && !self.finished_text.contains(&item_id)
                {
                    out.push_back(ProviderEvent::TextDelta {
                        turn: turn.clone(),
                        item_id,
                        delta: delta.into(),
                    });
                }
            }
            "session.reasoning.started" | "session.reasoning.delta" | "session.reasoning.ended" => {
                let Some(ordinal) = data["ordinal"].as_u64() else {
                    return;
                };
                let id = format!("{message}/reasoning/{ordinal}");
                if let Some(text) = data["text"].as_str() {
                    self.activity(
                        turn,
                        reasoning(id, Some(text), ActivityStatus::Completed),
                        out,
                    );
                } else {
                    if !self.activities.contains_key(&id) {
                        self.activity(
                            turn,
                            reasoning(id.clone(), None, ActivityStatus::Running),
                            out,
                        );
                    }
                    if let Some(delta) = data["delta"].as_str() {
                        self.delta(turn, id, delta, out);
                    }
                }
            }
            "session.step.ended" | "session.step.failed" => self.usage(
                turn,
                message,
                &data["tokens"],
                event.kind == "session.step.ended",
                out,
            ),
            kind if kind.starts_with("session.tool.") => {
                if let Some(id) = data["id"].as_str() {
                    self.tool_event(turn, format!("{message}/tool/{id}"), kind, data, out);
                }
            }
            _ => {}
        }
    }

    /// History includes durable replacements for text and reasoning; the
    /// live deltas that preceded those replacements must not be replayed.
    pub(super) fn history(
        &mut self,
        turn: &Turn,
        message: &Value,
        out: &mut VecDeque<ProviderEvent>,
    ) {
        let Some(id) = message["id"].as_str() else {
            return;
        };
        let mut compacted = false;
        let mut texts = 0;
        let mut thoughts = 0;
        for part in message["content"].as_array().into_iter().flatten() {
            match part["type"].as_str() {
                Some("text") => {
                    if let Some(text) = part["text"].as_str().filter(|text| !text.is_empty()) {
                        out.push_back(self.text(turn, format!("{id}/text/{texts}"), text));
                    }
                    texts += 1;
                }
                Some("reasoning") => {
                    let complete = !part["time"]["completed"].is_null()
                        || !message["time"]["completed"].is_null();
                    let text = part["text"].as_str().filter(|text| !text.is_empty());
                    if complete || text.is_some() {
                        let status = if complete {
                            ActivityStatus::Completed
                        } else {
                            ActivityStatus::Running
                        };
                        self.activity(
                            turn,
                            reasoning(format!("{id}/reasoning/{thoughts}"), text, status),
                            out,
                        );
                    }
                    thoughts += 1;
                }
                Some("tool") => self.tool_history(turn, id, part, out),
                Some("compaction") => {
                    compacted = true;
                    self.compaction_finished(
                        turn,
                        Some(format!("{id}/compaction")),
                        ActivityStatus::Completed,
                        part["summary"].as_str().or_else(|| part["text"].as_str()),
                        out,
                    );
                }
                _ => {}
            }
        }
        self.usage(
            turn,
            id,
            &message["tokens"],
            !compacted && message["error"].is_null(),
            out,
        );
    }

    fn text(&mut self, turn: &Turn, item_id: String, text: &str) -> ProviderEvent {
        self.finished_text.insert(item_id.clone());
        ProviderEvent::TextCompleted {
            turn: turn.clone(),
            item_id,
            text: text.into(),
        }
    }

    fn tool_event(
        &mut self,
        turn: &Turn,
        id: String,
        kind: &str,
        data: &Value,
        out: &mut VecDeque<ProviderEvent>,
    ) {
        let (status, detail) = match kind {
            "session.tool.input.started" => (ActivityStatus::Running, None),
            "session.tool.input.delta" => {
                if !self.snapshot_tools.contains(&id)
                    && let Some(delta) = data["delta"].as_str()
                {
                    self.delta(turn, id, delta, out);
                }
                return;
            }
            "session.tool.input.ended" => {
                (ActivityStatus::Running, data["text"].as_str().map(detail))
            }
            "session.tool.called" => (ActivityStatus::Running, tool_input(&data["input"])),
            "session.tool.progress" => (
                ActivityStatus::Running,
                data["metadata"]["output"].as_str().map(detail),
            ),
            "session.tool.success" => (ActivityStatus::Completed, tool_output(&data["content"])),
            "session.tool.failed" => (ActivityStatus::Failed, tool_failure(data)),
            _ => return,
        };
        let previous = self.activities.get(&id);
        let item = tool(
            id.clone(),
            data["name"].as_str(),
            &data["input"],
            previous,
            status,
            detail,
        );
        self.activity(turn, item, out);
    }

    fn tool_history(
        &mut self,
        turn: &Turn,
        message: &str,
        part: &Value,
        out: &mut VecDeque<ProviderEvent>,
    ) {
        let Some(call_id) = part["id"].as_str() else {
            return;
        };
        let id = format!("{message}/tool/{call_id}");
        let state = &part["state"];
        let (status, detail) = match state["status"].as_str() {
            Some("streaming") => (
                ActivityStatus::Running,
                state["input"]
                    .as_str()
                    .filter(|text| !text.is_empty())
                    .map(detail),
            ),
            Some("running") => (
                ActivityStatus::Running,
                state["metadata"]["output"]
                    .as_str()
                    .map(detail)
                    .or_else(|| tool_input(&state["input"])),
            ),
            Some("completed") => (ActivityStatus::Completed, tool_output(&state["content"])),
            Some("error") => (ActivityStatus::Failed, tool_failure(state)),
            _ => return,
        };
        if detail.is_some() {
            self.snapshot_tools.insert(id.clone());
        }
        let item = tool(
            id.clone(),
            part["name"].as_str(),
            &state["input"],
            self.activities.get(&id),
            status,
            detail,
        );
        self.activity(turn, item, out);
    }

    fn activity(&mut self, turn: &Turn, mut item: Activity, out: &mut VecDeque<ProviderEvent>) {
        if let Some(previous) = self.activities.get(&item.id) {
            if previous.status != ActivityStatus::Running && item.status == ActivityStatus::Running
            {
                return;
            }
            if item.read_paths.is_empty() {
                item.read_paths.clone_from(&previous.read_paths);
            }
            if item.detail.is_none() {
                item.detail.clone_from(&previous.detail);
            }
            if *previous == item {
                return;
            }
        }
        self.activities.insert(item.id.clone(), item.clone());
        out.push_back(ProviderEvent::Activity {
            turn: turn.clone(),
            item,
        });
    }

    fn delta(
        &mut self,
        turn: &Turn,
        item_id: String,
        delta: &str,
        out: &mut VecDeque<ProviderEvent>,
    ) {
        let Some(item) = self.activities.get_mut(&item_id) else {
            return;
        };
        if item.status != ActivityStatus::Running {
            return;
        }
        let detail = item.detail.get_or_insert_with(String::new);
        let end =
            delta.floor_char_boundary(DETAIL_BYTES.saturating_sub(detail.len()).min(delta.len()));
        if end != 0 {
            let delta = &delta[..end];
            detail.push_str(delta);
            out.push_back(ProviderEvent::ActivityDelta {
                turn: turn.clone(),
                item_id,
                delta: delta.into(),
            });
        }
    }

    fn usage(
        &mut self,
        turn: &Turn,
        assistant: &str,
        tokens: &Value,
        succeeded: bool,
        out: &mut VecDeque<ProviderEvent>,
    ) {
        if !tokens.is_object() || !self.usage_steps.insert(assistant.into()) {
            return;
        }
        let cache_read = count(&tokens["cache"]["read"]);
        let last = TokenUsage {
            input_tokens: count(&tokens["input"])
                .saturating_add(cache_read)
                .saturating_add(count(&tokens["cache"]["write"])),
            cached_input_tokens: cache_read,
            cache_creation_tokens: count(&tokens["cache"]["write"]),
            output_tokens: count(&tokens["output"]).saturating_add(count(&tokens["reasoning"])),
            reasoning_tokens: count(&tokens["reasoning"]),
        };
        self.usage.add(last);
        out.push_back(ProviderEvent::Usage {
            turn: turn.clone(),
            last,
            total: self.usage,
        });
        if succeeded && tokens["input"].is_u64() {
            // Reasoning is part of the native output budget. The accounting
            // event above keeps its own (cumulative) billing semantics.
            out.push_back(ProviderEvent::ContextUsage {
                turn: turn.clone(),
                usage: ice::orchestration::ContextUsage {
                    used_tokens: last.input_tokens.saturating_add(count(&tokens["output"])),
                    max_tokens: self.window,
                    ..Default::default()
                },
            });
        }
    }
}

pub(super) fn failure(error: &Value) -> TurnStatus {
    TurnStatus::Failed {
        message: error["message"].as_str().map(detail),
    }
}

fn reasoning(id: String, text: Option<&str>, status: ActivityStatus) -> Activity {
    Activity {
        read_paths: Vec::new(),
        id,
        kind: ActivityKind::Reasoning,
        title: "Reasoning".into(),
        detail: text.map(detail),
        status,
    }
}

fn tool(
    id: String,
    name: Option<&str>,
    input: &Value,
    previous: Option<&Activity>,
    status: ActivityStatus,
    detail: Option<String>,
) -> Activity {
    let (title, kind) = match name {
        Some(name) => {
            let kind = match name {
                "bash" => ActivityKind::Command,
                "edit" | "write" | "apply_patch" => ActivityKind::Edit,
                "grep" | "glob" | "websearch" => ActivityKind::Search,
                "subagent" => ActivityKind::Agent,
                _ => ActivityKind::Tool,
            };
            (
                name[..name.floor_char_boundary(512.min(name.len()))].to_owned(),
                kind,
            )
        }
        None => previous.map_or_else(
            || ("Tool".into(), ActivityKind::Tool),
            |item| (item.title.clone(), item.kind),
        ),
    };
    let title = if kind == ActivityKind::Command {
        input["command"]
            .as_str()
            .or_else(|| previous.map(|p| p.title.as_str()))
            .unwrap_or(&title)
            .chars()
            .take(512)
            .collect()
    } else {
        title
    };
    Activity {
        read_paths: if title.eq_ignore_ascii_case("read") {
            input["filePath"]
                .as_str()
                .map(str::to_owned)
                .into_iter()
                .collect()
        } else {
            Vec::new()
        },
        id,
        kind,
        status,
        title,
        detail,
    }
}

fn tool_input(input: &Value) -> Option<String> {
    if let Some(command) = input["command"].as_str() {
        return Some(detail(command));
    }
    input
        .as_object()
        .filter(|input| !input.is_empty())
        .map(|input| detail(&Value::Object(input.clone()).to_string()))
}

fn tool_output(content: &Value) -> Option<String> {
    let mut output = String::new();
    for text in content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|part| part["text"].as_str())
    {
        if !output.is_empty() {
            output.push('\n');
        }
        let end =
            text.floor_char_boundary(DETAIL_BYTES.saturating_sub(output.len()).min(text.len()));
        output.push_str(&text[..end]);
        if output.len() >= DETAIL_BYTES.saturating_sub(3) {
            break;
        }
    }
    (!output.is_empty()).then_some(output)
}

fn tool_failure(data: &Value) -> Option<String> {
    data["error"]["message"]
        .as_str()
        .map(detail)
        .or_else(|| tool_output(&data["content"]))
}

fn detail(text: &str) -> String {
    text[..text.floor_char_boundary(DETAIL_BYTES.min(text.len()))].to_owned()
}

fn count(value: &Value) -> u64 {
    value.as_u64().unwrap_or_default()
}
