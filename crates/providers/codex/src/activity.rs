use ice::orchestration::{Activity, ActivityKind, ActivityStatus};
use serde_json::Value;

use ice_provider::{DETAIL_BYTES, ProviderEvent, Turn};

pub(super) fn event(method: &str, params: &Value) -> Option<ProviderEvent> {
    let turn = Turn {
        thread_id: params["threadId"].as_str()?.to_owned(),
        turn_id: params["turnId"].as_str()?.to_owned(),
    };
    match method {
        "item/started" | "item/completed" => {
            let item = item(&params["item"], method == "item/started")?;
            Some(ProviderEvent::Activity { turn, item })
        }
        "item/reasoning/summaryPartAdded" if params["summaryIndex"].as_u64()? > 0 => {
            Some(ProviderEvent::ActivityDelta {
                turn,
                item_id: params["itemId"].as_str()?.to_owned(),
                delta: "\n\n".into(),
            })
        }
        "item/commandExecution/outputDelta"
        | "item/plan/delta"
        | "item/reasoning/summaryTextDelta" => Some(ProviderEvent::ActivityDelta {
            turn,
            item_id: params["itemId"].as_str()?.to_owned(),
            delta: limit(params["delta"].as_str()?, DETAIL_BYTES),
        }),
        "turn/diff/updated" => {
            let patch = params["diff"].as_str()?;
            (patch.len() <= 4 * 1024 * 1024).then(|| ProviderEvent::Diff {
                turn,
                patch: patch.to_owned(),
            })
        }
        _ => None,
    }
}

pub fn item(entry: &Value, started: bool) -> Option<Activity> {
    let kind = entry["type"].as_str()?;
    let (kind, title, detail) = match kind {
        "reasoning" => (
            ActivityKind::Reasoning,
            "Reasoning".into(),
            entry["summary"]
                .as_array()
                .map(|summary| join(summary.iter().filter_map(Value::as_str), "\n\n")),
        ),
        "plan" => (ActivityKind::Plan, "Plan".into(), info(entry, "text")),
        "commandExecution" => (
            ActivityKind::Command,
            entry["command"]
                .as_str()
                .unwrap_or("Run command")
                .to_owned(),
            info(entry, "aggregatedOutput"),
        ),
        "fileChange" => (
            ActivityKind::Edit,
            "Edit files".into(),
            entry["changes"].as_array().map(|changes| {
                join(
                    changes.iter().filter_map(|change| change["path"].as_str()),
                    "\n",
                )
            }),
        ),
        "mcpToolCall" => {
            let server = entry["server"].as_str().unwrap_or("MCP");
            let tool = entry["tool"].as_str()?;
            let private = matches!(server, "ice-code" | "ice-code-direct")
                && matches!(tool, "request_secret" | "schedule_task");
            let detail = if private {
                None
            } else {
                info(&entry["error"], "message")
                    .or_else(|| info(&entry["result"], "text"))
                    .or_else(|| arguments(entry))
            };
            (ActivityKind::Tool, format!("{server}/{tool}"), detail)
        }
        "dynamicToolCall" => (
            ActivityKind::Tool,
            entry["tool"].as_str()?.to_owned(),
            arguments(entry),
        ),
        "webSearch" => (
            ActivityKind::Search,
            "Search the web".into(),
            info(entry, "query"),
        ),
        "imageView" => (ActivityKind::Tool, "View image".into(), info(entry, "path")),
        "imageGeneration" => (
            ActivityKind::Tool,
            "Generate image".into(),
            info(entry, "savedPath"),
        ),
        "collabAgentToolCall" => (
            ActivityKind::Agent,
            agent_action(entry["tool"].as_str()?).to_owned(),
            info(entry, "prompt"),
        ),
        "subAgentActivity" => (
            ActivityKind::Agent,
            match entry["kind"].as_str()? {
                "started" => "Started subagent",
                "completed" => "Subagent completed",
                "interrupted" => "Subagent interrupted",
                _ => "Subagent interaction",
            }
            .into(),
            info(entry, "agentPath"),
        ),
        "contextCompaction" => (
            ActivityKind::Compaction,
            "Context compaction".into(),
            info(entry, "summary").or_else(|| info(entry, "text")),
        ),
        _ => return None,
    };
    let status = match entry["status"].as_str() {
        Some("failed" | "declined" | "error") => ActivityStatus::Failed,
        Some("interrupted") => ActivityStatus::Interrupted,
        Some("inProgress" | "running") if started => ActivityStatus::Running,
        _ if started => ActivityStatus::Running,
        _ => ActivityStatus::Completed,
    };
    Some(Activity {
        read_paths: entry["commandActions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|action| action["type"] == "read")
            .filter_map(|action| action["path"].as_str().or_else(|| action["name"].as_str()))
            .map(str::to_owned)
            .collect(),
        id: entry["id"].as_str()?.to_owned(),
        kind,
        title: limit(&title, 512),
        detail: detail.filter(|value| !value.trim().is_empty()),
        status,
    })
}

fn agent_action(name: &str) -> &str {
    match name {
        "spawnAgent" => "Start subagent",
        "sendInput" => "Send to subagent",
        "wait" => "Wait for subagents",
        "closeAgent" => "Close subagent",
        "resumeAgent" => "Resume subagent",
        _ => "Subagent",
    }
}

fn info(entry: &Value, name: &str) -> Option<String> {
    entry[name].as_str().map(|value| limit(value, DETAIL_BYTES))
}

fn arguments(entry: &Value) -> Option<String> {
    let arguments = entry.get("arguments").filter(|value| !value.is_null())?;
    Some(limit(
        &serde_json::to_string_pretty(arguments).ok()?,
        DETAIL_BYTES,
    ))
}

fn join<'a>(lines: impl Iterator<Item = &'a str>, separator: &str) -> String {
    let mut joined = String::new();
    for line in lines {
        if !joined.is_empty() {
            joined.push_str(separator);
        }
        joined.push_str(&limit(line, DETAIL_BYTES.saturating_sub(joined.len())));
        if joined.len() >= DETAIL_BYTES - 4 {
            break;
        }
    }
    joined
}

fn limit(text: &str, bytes: usize) -> String {
    text[..text.floor_char_boundary(bytes.min(text.len()))].to_owned()
}
