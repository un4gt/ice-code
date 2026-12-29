use std::collections::{HashMap, HashSet};

use ice::orchestration::{Activity, ActivityKind, ActivityStatus, ApprovalKind, ApprovalPrompt};
use serde_json::Value;

use ice_provider::{DETAIL_BYTES, ProviderEvent, Turn, TurnStatus};

#[derive(Default)]
pub(super) struct Updates {
    rich_tool_fields: bool,
    last_chunk: Option<(Chunk, String)>,
    sequence: u64,
    thoughts: HashSet<String>,
    compactions: u64,
    active_compaction: Option<String>,
    pub(super) saw_compaction: bool,
    pub(super) tools: HashMap<String, Tool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Chunk {
    Text,
    Thought,
}

impl Updates {
    pub(super) fn new(rich_tool_fields: bool) -> Self {
        Self {
            rich_tool_fields,
            ..Self::default()
        }
    }

    pub(super) fn event(&mut self, turn: &Turn, update: &Value) -> Option<ProviderEvent> {
        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => self.chunk(turn, update, Chunk::Text),
            Some("agent_thought_chunk") => self.chunk(turn, update, Chunk::Thought),
            Some("tool_call" | "tool_call_update") => {
                self.last_chunk = None;
                self.tool(turn, update)
            }
            Some("plan") => {
                self.last_chunk = None;
                plan(turn, update)
            }
            Some("compaction_update") => {
                self.last_chunk = None;
                self.compaction_update(turn, update)
            }
            Some("compaction_summary_chunk") => {
                self.last_chunk = None;
                self.compaction_summary_chunk(turn, update)
            }
            Some("user_message_chunk") => {
                self.last_chunk = None;
                None
            }
            _ => None,
        }
    }

    pub(super) fn start_compaction(&mut self, turn: &Turn) -> ProviderEvent {
        self.saw_compaction = true;
        let id = self.active_compaction.clone().unwrap_or_else(|| {
            self.compactions += 1;
            let id = format!("acp:compaction:{}:{}", turn.turn_id, self.compactions);
            self.active_compaction = Some(id.clone());
            id
        });
        ProviderEvent::Activity {
            turn: turn.clone(),
            item: Activity {
                read_paths: Vec::new(),
                id,
                kind: ActivityKind::Compaction,
                status: ActivityStatus::Running,
                title: "Context compaction".into(),
                detail: None,
            },
        }
    }

    pub(super) fn finish_compaction(
        &mut self,
        turn: &Turn,
        status: &TurnStatus,
    ) -> Option<ProviderEvent> {
        let id = self.active_compaction.take()?;
        let final_status = match status {
            TurnStatus::Completed => ActivityStatus::Completed,
            TurnStatus::Interrupted => ActivityStatus::Interrupted,
            TurnStatus::ProviderFailed(_)
            | TurnStatus::Failed { .. }
            | TurnStatus::UsageLimit { .. }
            | TurnStatus::InvalidHistory { .. } => ActivityStatus::Failed,
        };
        Some(ProviderEvent::Activity {
            turn: turn.clone(),
            item: Activity {
                read_paths: Vec::new(),
                id,
                kind: ActivityKind::Compaction,
                status: final_status,
                title: "Context compaction".into(),
                detail: None,
            },
        })
    }

    pub(super) fn record_completed_compaction(
        &mut self,
        turn: &Turn,
        detail: Option<String>,
    ) -> ProviderEvent {
        self.saw_compaction = true;
        self.compactions += 1;
        ProviderEvent::Activity {
            turn: turn.clone(),
            item: Activity {
                read_paths: Vec::new(),
                id: format!("acp:compaction:{}:{}", turn.turn_id, self.compactions),
                kind: ActivityKind::Compaction,
                status: ActivityStatus::Completed,
                title: "Context compaction".into(),
                detail: detail.and_then(bounded),
            },
        }
    }

    fn compaction_update(&mut self, turn: &Turn, update: &Value) -> Option<ProviderEvent> {
        self.saw_compaction = true;
        let status = match update["status"].as_str() {
            Some("completed" | "done") => ActivityStatus::Completed,
            Some("failed" | "error") => ActivityStatus::Failed,
            Some("cancelled" | "canceled" | "interrupted") => ActivityStatus::Interrupted,
            Some("in_progress" | "running" | "started") | None => ActivityStatus::Running,
            Some(_) => ActivityStatus::Running,
        };
        let remote_id = update["compactionId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(|id| format!("acp:compaction:{id}"));
        let id = if status == ActivityStatus::Running {
            match (&self.active_compaction, remote_id) {
                (Some(existing), _) => existing.clone(),
                (None, Some(id)) => {
                    self.active_compaction = Some(id.clone());
                    id
                }
                (None, None) => {
                    self.compactions += 1;
                    let id = format!("acp:compaction:{}:{}", turn.turn_id, self.compactions);
                    self.active_compaction = Some(id.clone());
                    id
                }
            }
        } else {
            self.active_compaction
                .take()
                .or(remote_id)
                .unwrap_or_else(|| {
                    self.compactions += 1;
                    format!("acp:compaction:{}:{}", turn.turn_id, self.compactions)
                })
        };
        let detail = field(update, &["summary", "text", "error", "message"]);
        Some(ProviderEvent::Activity {
            turn: turn.clone(),
            item: Activity {
                read_paths: Vec::new(),
                id,
                kind: ActivityKind::Compaction,
                status,
                title: "Context compaction".into(),
                detail,
            },
        })
    }

    fn compaction_summary_chunk(&mut self, turn: &Turn, update: &Value) -> Option<ProviderEvent> {
        let delta = update["content"]["text"]
            .as_str()
            .or_else(|| update["delta"].as_str())
            .or_else(|| update["text"].as_str())
            .filter(|text| !text.is_empty())?;
        self.saw_compaction = true;
        if let Some(id) = self.active_compaction.clone() {
            return Some(ProviderEvent::ActivityDelta {
                turn: turn.clone(),
                item_id: id,
                delta: delta.to_owned(),
            });
        }
        let id = update["compactionId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(|id| format!("acp:compaction:{id}"))
            .unwrap_or_else(|| {
                self.compactions += 1;
                format!("acp:compaction:{}:{}", turn.turn_id, self.compactions)
            });
        self.active_compaction = Some(id.clone());
        Some(ProviderEvent::Activity {
            turn: turn.clone(),
            item: Activity {
                read_paths: Vec::new(),
                id,
                kind: ActivityKind::Compaction,
                status: ActivityStatus::Running,
                title: "Context compaction".into(),
                detail: bounded(delta.to_owned()),
            },
        })
    }

    fn chunk(&mut self, turn: &Turn, update: &Value, kind: Chunk) -> Option<ProviderEvent> {
        if update["content"]["type"].as_str() != Some("text") {
            return None;
        }
        let delta = update["content"]["text"].as_str()?.to_owned();
        let prefix = match kind {
            Chunk::Text => "text",
            Chunk::Thought => "thought",
        };
        let item_id = if let Some(id) = update["messageId"].as_str() {
            format!("acp:{prefix}:message:{id}")
        } else if let Some((previous, id)) = &self.last_chunk
            && *previous == kind
        {
            id.clone()
        } else {
            self.sequence += 1;
            format!("acp:{prefix}:segment:{}", self.sequence)
        };
        self.last_chunk = Some((kind, item_id.clone()));
        Some(match kind {
            Chunk::Text => ProviderEvent::TextDelta {
                turn: turn.clone(),
                item_id,
                delta,
            },
            Chunk::Thought if self.thoughts.insert(item_id.clone()) => ProviderEvent::Activity {
                turn: turn.clone(),
                item: Activity {
                    read_paths: Vec::new(),
                    id: item_id,
                    kind: ActivityKind::Reasoning,
                    status: ActivityStatus::Running,
                    title: "Thinking".into(),
                    detail: bounded(delta),
                },
            },
            Chunk::Thought => ProviderEvent::ActivityDelta {
                turn: turn.clone(),
                item_id,
                delta,
            },
        })
    }

    fn tool(&mut self, turn: &Turn, update: &Value) -> Option<ProviderEvent> {
        let id = update["toolCallId"].as_str()?;
        let tool = self.tools.entry(id.to_owned()).or_insert_with(|| Tool {
            item: Activity {
                read_paths: Vec::new(),
                id: format!("acp:tool:{id}"),
                kind: ActivityKind::Tool,
                status: ActivityStatus::Running,
                title: "Agent tool".into(),
                detail: None,
            },
            content: None,
            locations: None,
            daemon: false,
            rich_tool_fields: self.rich_tool_fields,
            command: None,
            directory: None,
            output: None,
            exit_code: None,
        });
        tool.update(update);
        Some(ProviderEvent::Activity {
            turn: turn.clone(),
            item: tool.item.clone(),
        })
    }
}

pub(super) struct Tool {
    pub(super) item: Activity,
    content: Option<String>,
    locations: Option<String>,
    daemon: bool,
    rich_tool_fields: bool,
    command: Option<String>,
    directory: Option<String>,
    output: Option<String>,
    exit_code: Option<i64>,
}

impl Tool {
    fn running_command(&self) -> bool {
        self.item.kind == ActivityKind::Command && self.item.status == ActivityStatus::Running
    }

    pub(super) fn running_daemon(&self) -> bool {
        self.daemon && self.running_command()
    }

    pub(super) fn pending_command(&self) -> bool {
        !self.daemon && self.running_command()
    }

    pub(super) fn pending_schedule(&self) -> bool {
        self.item.status == ActivityStatus::Running
            && matches!(
                self.item.title.as_str(),
                "Run schedule" | "Running schedule"
            )
    }
    pub(super) fn update(&mut self, update: &Value) {
        if let Some(daemon) = update["rawInput"]["IsDaemon"].as_bool() {
            self.daemon = daemon;
        }
        if let Some(kind) = update["kind"].as_str() {
            self.item.kind = match kind {
                "execute" => ActivityKind::Command,
                "edit" | "delete" | "move" => ActivityKind::Edit,
                "search" => ActivityKind::Search,
                "think" => ActivityKind::Reasoning,
                _ => ActivityKind::Tool,
            };
        }
        if let Some(status) = update["status"].as_str() {
            self.item.status = match status {
                "completed" => ActivityStatus::Completed,
                "failed" => ActivityStatus::Failed,
                "cancelled" | "canceled" | "interrupted" => ActivityStatus::Interrupted,
                _ => ActivityStatus::Running,
            };
        }
        if let Some(title) = update["title"].as_str() {
            self.item.title =
                title[..title.floor_char_boundary(DETAIL_BYTES.min(title.len()))].into();
        }
        if let Some(content) = update["content"].as_array() {
            self.content = tool_content(content);
        }
        if let Some(locations) = update["locations"].as_array() {
            if update["kind"] == "read" || self.item.is_read() {
                self.item.read_paths = locations
                    .iter()
                    .filter_map(|l| l["path"].as_str().map(str::to_owned))
                    .collect();
            }
            self.locations = tool_locations(locations);
        }
        if self.rich_tool_fields {
            if let Some(command) = native_command(update) {
                self.command = Some(command);
                if self.item.kind == ActivityKind::Tool {
                    self.item.kind = ActivityKind::Command;
                }
            }
            if let Some(directory) = native_directory(update) {
                self.directory = Some(directory);
            }
            if self.locations.is_none() {
                self.locations = field(&update["rawInput"], &["TargetFile"]);
            }
            let output = &update["rawOutput"];
            if let Some(text) = field(output, &["combinedOutput", "combined_output", "error"]) {
                self.output = Some(text);
            }
            if let Some(code) = output["exitCode"]
                .as_i64()
                .or_else(|| output["exit_code"].as_i64())
            {
                self.exit_code = Some(code);
            }
        }
        self.item.detail = combine([
            self.command.clone(),
            self.directory.clone(),
            self.locations.clone(),
            self.exit_code.map(|code| format!("Exit code: {code}")),
            self.content.clone(),
            self.output
                .clone()
                .filter(|value| Some(value) != self.content.as_ref()),
        ]);
    }
}

fn plan(turn: &Turn, update: &Value) -> Option<ProviderEvent> {
    let entries = update["entries"].as_array()?;
    let complete = entries
        .iter()
        .all(|entry| entry["status"].as_str() == Some("completed"));
    let detail = entries
        .iter()
        .filter_map(|entry| {
            let content = entry["content"].as_str()?;
            let status = entry["status"].as_str().unwrap_or("pending");
            Some(format!("[{status}] {content}"))
        })
        .collect::<Vec<_>>()
        .join("\n");
    Some(ProviderEvent::Activity {
        turn: turn.clone(),
        item: Activity {
            read_paths: Vec::new(),
            id: "acp:plan".into(),
            kind: ActivityKind::Plan,
            status: if complete {
                ActivityStatus::Completed
            } else {
                ActivityStatus::Running
            },
            title: "Plan".into(),
            detail: bounded(detail),
        },
    })
}

fn field(value: &Value, names: &[&str]) -> Option<String> {
    let text = names
        .iter()
        .find_map(|name| value[name].as_str().filter(|s| !s.trim().is_empty()))?;
    Some(text[..text.floor_char_boundary(DETAIL_BYTES.min(text.len()))].to_owned())
}

fn native_command(tool: &Value) -> Option<String> {
    field(
        &tool["rawInput"],
        &["CommandLine", "command_line", "commandLine", "command"],
    )
    .or_else(|| field(&tool["rawOutput"], &["commandLine", "command_line"]))
}

fn native_directory(tool: &Value) -> Option<String> {
    field(
        &tool["rawInput"],
        &[
            "Cwd",
            "WorkingDirectory",
            "working_dir",
            "workingDir",
            "cwd",
        ],
    )
    .or_else(|| field(&tool["rawOutput"], &["workingDir", "working_dir"]))
}

pub(super) fn approval_prompt(
    tool: &Value,
    can_approve: bool,
    rich_tool_fields: bool,
) -> ApprovalPrompt {
    let kind = match tool["kind"].as_str() {
        Some("edit" | "delete" | "move") => ApprovalKind::FileChange,
        _ => ApprovalKind::Command,
    };
    let title = tool["title"].as_str().unwrap_or("Agent tool").to_owned();
    // Command strings and paths help the user identify what is being approved.
    // Arbitrary raw input fields may contain secrets.
    let command = if rich_tool_fields {
        native_command(tool)
    } else {
        field(&tool["rawInput"], &["command"])
    };
    let locations = tool["locations"]
        .as_array()
        .and_then(|locations| tool_locations(locations))
        .or_else(|| {
            rich_tool_fields
                .then(|| field(&tool["rawInput"], &["TargetFile"]))
                .flatten()
        });
    let content = if rich_tool_fields && kind == ApprovalKind::FileChange {
        tool["content"]
            .as_array()
            .and_then(|blocks| tool_content(blocks))
    } else {
        None
    };
    ApprovalPrompt {
        kind,
        detail: combine([Some(title), command, locations, content]),
        directory: rich_tool_fields.then(|| native_directory(tool)).flatten(),
        reason: Some("ACP agent requested permission for this tool".into()),
        can_approve,
    }
}

fn tool_locations(locations: &[Value]) -> Option<String> {
    let lines = locations
        .iter()
        .filter_map(|location| {
            let path = location["path"].as_str()?;
            Some(match location["line"].as_u64() {
                Some(line) => format!("{path}:{line}"),
                None => path.into(),
            })
        })
        .collect::<Vec<_>>();
    bounded(lines.join("\n"))
}

fn tool_content(content: &[Value]) -> Option<String> {
    let blocks = content
        .iter()
        .filter_map(|block| match block["type"].as_str() {
            Some("content") => block["content"]["text"].as_str().map(str::to_owned),
            Some("diff") => {
                let path = block["path"].as_str()?;
                let old = block["oldText"].as_str().unwrap_or_default();
                let new = block["newText"].as_str().unwrap_or_default();
                Some(format!("{path}\nBefore:\n{old}\nAfter:\n{new}"))
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    bounded(blocks.join("\n"))
}

fn combine<const N: usize>(parts: [Option<String>; N]) -> Option<String> {
    bounded(parts.into_iter().flatten().collect::<Vec<_>>().join("\n"))
}

fn bounded(mut text: String) -> Option<String> {
    text.truncate(text.floor_char_boundary(DETAIL_BYTES.min(text.len())));
    (!text.is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compaction_updates_and_summary_chunks_share_one_activity() {
        let turn = Turn {
            thread_id: "s-1".into(),
            turn_id: "t-1".into(),
        };
        let mut updates = Updates::new(true);

        let started = updates.start_compaction(&turn);
        let ProviderEvent::Activity { item: first, .. } = started else {
            panic!("expected Activity");
        };
        assert_eq!(first.kind, ActivityKind::Compaction);
        assert_eq!(first.status, ActivityStatus::Running);

        let chunk = updates.event(
            &turn,
            &json!({"sessionUpdate":"compaction_summary_chunk","content":{"type":"text","text":"Retained plan"}}),
        );
        assert!(matches!(
            chunk,
            Some(ProviderEvent::ActivityDelta { item_id, delta, .. })
                if item_id == first.id && delta == "Retained plan"
        ));

        let completed = updates.event(
            &turn,
            &json!({"sessionUpdate":"compaction_update","compactionId":"remote-1","status":"completed"}),
        );
        assert!(matches!(
            completed,
            Some(ProviderEvent::Activity { item, .. })
                if item.id == first.id
                    && item.kind == ActivityKind::Compaction
                    && item.status == ActivityStatus::Completed
        ));
        assert!(
            updates
                .finish_compaction(&turn, &TurnStatus::Completed)
                .is_none()
        );
    }
}
