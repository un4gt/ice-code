use std::collections::{HashMap, HashSet};

use serde_json::Value;
use t3coder_core::orchestration::{
    Activity, ActivityKind, ActivityStatus, ApprovalKind, ApprovalPrompt,
};

use crate::provider::{ProviderEvent, Turn, codex::activity::DETAIL_BYTES};

#[derive(Default)]
pub(super) struct Updates {
    last_chunk: Option<(Chunk, String)>,
    sequence: u64,
    thoughts: HashSet<String>,
    tools: HashMap<String, Tool>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Chunk {
    Text,
    Thought,
}

impl Updates {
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
            Some("user_message_chunk") => {
                self.last_chunk = None;
                None
            }
            _ => None,
        }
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
        });
        tool.update(update);
        Some(ProviderEvent::Activity {
            turn: turn.clone(),
            item: tool.item.clone(),
        })
    }
}

struct Tool {
    item: Activity,
    content: Option<String>,
    locations: Option<String>,
}

impl Tool {
    fn update(&mut self, update: &Value) {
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
        self.item.detail = combine([self.locations.clone(), self.content.clone()]);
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

pub(super) fn approval_prompt(tool: &Value, can_approve: bool) -> ApprovalPrompt {
    let kind = match tool["kind"].as_str() {
        Some("edit" | "delete" | "move") => ApprovalKind::FileChange,
        _ => ApprovalKind::Command,
    };
    let title = tool["title"].as_str().unwrap_or("Agent tool").to_owned();
    // Command strings and paths help the user identify what is being approved.
    // Arbitrary raw input fields may contain secrets.
    let command = tool["rawInput"]["command"].as_str().map(str::to_owned);
    let locations = tool["locations"]
        .as_array()
        .and_then(|locations| tool_locations(locations));
    ApprovalPrompt {
        kind,
        detail: combine([Some(title), command, locations]),
        directory: None,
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
