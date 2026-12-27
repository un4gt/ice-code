use ice::orchestration::{Subagent, SubagentStatus, record_subagents};
use serde_json::Value;

use ice_provider::ProviderEvent;

pub(super) fn event(params: &Value) -> Option<ProviderEvent> {
    let parent = params["threadId"].as_str()?;
    let (discover, agents) = item(parent, &params["item"])?;
    (!agents.is_empty()).then(|| ProviderEvent::Subagents {
        parent: parent.to_owned(),
        parent_turn_id: params["turnId"].as_str().map(str::to_owned),
        agents,
        discover,
    })
}

pub fn history(parent: &str, thread: &Value) -> Vec<Subagent> {
    let mut agents = Vec::new();
    if let Some(turns) = thread["turns"].as_array() {
        for turn in turns {
            if let Some(items) = turn["items"].as_array() {
                for entry in items {
                    if let Some((discover, found)) = item(parent, entry) {
                        record_subagents(&mut agents, found, discover);
                    }
                }
            }
        }
    }
    agents
}

fn item(parent: &str, entry: &Value) -> Option<(bool, Vec<Subagent>)> {
    match entry["type"].as_str()? {
        "subAgentActivity" => {
            if entry["agentPath"].as_str() == Some("/root") {
                return None;
            }
            let id = entry["agentThreadId"]
                .as_str()
                .filter(|id| !id.is_empty() && *id != parent)?;
            let status = match entry["kind"].as_str()? {
                "started" => SubagentStatus::Running,
                "interacted" => SubagentStatus::Unknown,
                "completed" => SubagentStatus::Completed,
                "interrupted" => SubagentStatus::Interrupted,
                _ => return None,
            };
            let title = label(&entry["agentPath"]);
            Some((
                true,
                vec![Subagent {
                    id: id.to_owned(),
                    path: title.clone(),
                    title,
                    parent: Some(parent.to_owned()),
                    model: None,
                    status,
                }],
            ))
        }
        "collabAgentToolCall" if entry["senderThreadId"].as_str() == Some(parent) => {
            if entry["tool"] == "spawnAgent" {
                let receivers = entry["receiverThreadIds"].as_array()?;
                let title = label(&entry["prompt"]);
                let model = label(&entry["model"]);
                let agents = receivers
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|id| !id.is_empty() && *id != parent)
                    .map(|id| Subagent {
                        id: id.to_owned(),
                        title: title.clone(),
                        path: None,
                        parent: Some(parent.to_owned()),
                        model: model.clone(),
                        status: status(&entry["agentsStates"][id]["status"]),
                    })
                    .collect();
                Some((true, agents))
            } else {
                let states = entry["agentsStates"].as_object()?;
                let agents = states
                    .iter()
                    .filter(|(id, _)| !id.is_empty() && *id != parent)
                    .map(|(id, state)| Subagent {
                        id: id.clone(),
                        title: None,
                        path: None,
                        parent: None,
                        model: None,
                        status: status(&state["status"]),
                    })
                    .collect();
                Some((false, agents))
            }
        }
        _ => None,
    }
}

fn label(value: &Value) -> Option<String> {
    let line = value
        .as_str()?
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    Some(line.chars().take(160).collect())
}

fn status(value: &Value) -> SubagentStatus {
    match value.as_str() {
        Some("pendingInit") => SubagentStatus::Pending,
        Some("running") => SubagentStatus::Running,
        Some("completed") => SubagentStatus::Completed,
        Some("interrupted") => SubagentStatus::Interrupted,
        Some("errored" | "notFound") => SubagentStatus::Failed,
        Some("shutdown") => SubagentStatus::Closed,
        _ => SubagentStatus::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn native_updates_belong_to_the_current_parent_turn_or_a_known_child() {
        let turn = ice_provider::Turn {
            thread_id: "root".into(),
            turn_id: "current".into(),
        };
        let mut agents = Vec::new();
        let mut observe = |parent, turn_id, child, kind| {
            event(&json!({
                "threadId": parent, "turnId": turn_id,
                "item": {"type": "subAgentActivity", "agentThreadId": child, "kind": kind}
            }))
            .is_some_and(|event| event.apply_subagents(&turn, "ice-thread", &mut agents))
        };
        assert!(observe("root", "current", "review", "started"));
        assert!(!observe("root", "old", "review", "completed"));
        assert!(!observe("other", "current", "review", "completed"));
        assert!(!observe("review", "child-turn", "root", "started"));
        assert!(observe("review", "child-turn", "nested", "started"));
        assert_eq!(agents[0].status, SubagentStatus::Running);
        assert_eq!(agents[1].parent.as_deref(), Some("review"));
    }

    #[test]
    fn recovers_native_agents_from_both_protocols_and_merges_their_lifecycle() {
        let thread = json!({"turns": [{"items": [
            {"type":"collabAgentToolCall", "tool":"spawnAgent", "senderThreadId":"root", "receiverThreadIds":["legacy"], "prompt":"Review the patch", "model":"codex"},
            {"type":"collabAgentToolCall", "tool":"wait", "senderThreadId":"root", "agentsStates":{"legacy":{"status":"completed"}, "unknown":{"status":"notFound"}}},
            {"type":"subAgentActivity", "kind":"started", "agentThreadId":"modern", "agentPath":"/root/verify"},
            {"type":"subAgentActivity", "kind":"completed", "agentThreadId":"modern"},
            {"type":"subAgentActivity", "kind":"interacted", "agentThreadId":"modern"},
            {"type":"subAgentActivity", "kind":"interacted", "agentThreadId":"main-session", "agentPath":"/root"},
            {"type":"collabAgentToolCall", "tool":"spawnAgent", "senderThreadId":"unrelated", "receiverThreadIds":["other"]}
        ]}]} );
        let agents = history("root", &thread);
        assert_eq!(agents.len(), 2);
        assert_eq!(agents[0].title.as_deref(), Some("Review the patch"));
        assert_eq!(agents[1].title.as_deref(), Some("/root/verify"));
        assert!(
            agents
                .iter()
                .all(|agent| agent.status == SubagentStatus::Completed)
        );
    }
}
