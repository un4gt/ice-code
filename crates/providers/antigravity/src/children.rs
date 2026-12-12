use super::{outcome, safe_path};
use ice::orchestration::{
    Activity, ActivityKind, ActivityStatus, ModelSelection, RunStatus, Subagent, SubagentStatus,
    Thread, Workspace,
};
use serde_json::Value;
use std::{
    fs,
    io::{self, Read, Seek},
    path::Path,
};

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

// The CLI stores invoke_subagent results in length-delimited fields in the native trajectory.
fn varint(data: &mut &[u8]) -> Option<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let (&byte, rest) = data.split_first()?;
        *data = rest;
        if shift == 63 && byte > 1 {
            return None;
        }
        value |= u64::from(byte & 127) << shift;
        if byte < 128 {
            return Some(value);
        }
    }
    None
}
fn fields(mut data: &[u8], number: u64) -> Option<Vec<&[u8]>> {
    let mut result = Vec::new();
    while !data.is_empty() {
        let key = varint(&mut data)?;
        let length = match key & 7 {
            0 => {
                varint(&mut data)?;
                continue;
            }
            1 => 8,
            5 => 4,
            2 => usize::try_from(varint(&mut data)?).ok()?,
            _ => return None,
        };
        let (field, rest) = data.split_at_checked(length)?;
        if key >> 3 == number && key & 7 == 2 {
            if result.len() >= 200 {
                return None;
            }
            result.push(field);
        }
        data = rest;
    }
    Some(result)
}
fn string(data: &[u8], number: u64) -> Option<&str> {
    std::str::from_utf8(fields(data, number)?.first()?).ok()
}

fn system_directory(profile: &Path, id: &str) -> io::Result<std::path::PathBuf> {
    let mut path = profile.to_owned();
    safe_path(&path)?;
    for segment in ["brain", id, ".system_generated"] {
        path.push(segment);
        safe_path(&path)?;
    }
    Ok(path)
}

fn json_records(directory: &Path, limit: usize) -> io::Result<Vec<(String, Value)>> {
    safe_path(directory)?;
    let entries = match fs::read_dir(directory) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        result => result?,
    };
    let mut records = Vec::new();
    let mut budget = 4 * 1024 * 1024;
    for entry in entries {
        let path = entry?.path();
        if path.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if stem == "read" {
            continue;
        }
        safe_path(&path)?;
        let meta = fs::metadata(&path)?;
        if records.len() >= limit
            || !meta.is_file()
            || meta.len() > 256 * 1024
            || meta.len() > budget
        {
            return Err(io::Error::other(
                "Antigravity child metadata exceeds the read limit",
            ));
        }
        budget -= meta.len();
        records.push((
            stem.to_owned(),
            serde_json::from_reader(fs::File::open(path)?.take(meta.len() + 1))?,
        ));
    }
    Ok(records)
}

pub fn list(profile: &Path, parent: &str) -> io::Result<Vec<Subagent>> {
    if !valid_id(parent) {
        return Ok(Vec::new());
    }
    let dir = system_directory(profile, parent)?;
    let mut agents = swarm_members(&dir, parent)?;
    let children = json_records(&dir.join("subagents"), 64)?;
    if !children.is_empty() {
        let inbox = json_records(&dir.join("messages"), 256);
        for (id, record) in children {
            if !valid_id(&id)
                || id == parent
                || agents.iter().any(|agent| agent.id == id)
                || record["conversationId"].as_str().is_some_and(|s| s != id)
            {
                continue;
            }
            let status = if record["state"] == "SUBAGENT_STATE_KILLED" {
                SubagentStatus::Interrupted
            } else if let Ok(messages) = &inbox {
                if messages.iter().any(|(_, m)| {
                    m["sender"] == id
                        || (m["sender"] == "system" && m["sourceMetadata"]["conversationId"] == id)
                }) {
                    SubagentStatus::Completed
                } else {
                    SubagentStatus::Running
                }
            } else {
                SubagentStatus::Unknown
            };
            agents.push(Subagent {
                id,
                parent: Some(parent.into()),
                title: record["subagentDescriptor"]["role"]
                    .as_str()
                    .map(|s| s.chars().take(256).collect()),
                path: None,
                model: None,
                status,
            });
        }
    }
    let Some(db) = outcome::database_path(profile, parent).and_then(|p| outcome::open(&p)) else {
        return Ok(agents);
    };
    let mut stmt = match db.prepare("SELECT CASE WHEN length(step_payload)<=1048576 THEN step_payload END FROM steps WHERE step_type=127 AND step_format=0 ORDER BY idx DESC LIMIT 200") {
        Ok(statement) => statement,
        Err(_) if !agents.is_empty() => return Ok(agents),
        Err(e) => return Err(io::Error::other(e)),
    };
    let payloads = stmt
        .query_map([], |r| r.get::<_, Option<Vec<u8>>>(0))
        .map_err(io::Error::other)?;
    let mut budget = 8 * 1024 * 1024usize;
    for payload in payloads {
        let Some(bytes) = payload.map_err(io::Error::other)? else {
            continue;
        };
        let Some(left) = budget.checked_sub(bytes.len()) else {
            break;
        };
        budget = left;
        let Some(invoke) = fields(&bytes, 143).and_then(|v| v.first().copied()) else {
            continue;
        };
        let roles = fields(invoke, 9).unwrap_or_default();
        for (i, child) in fields(invoke, 10)
            .unwrap_or_default()
            .into_iter()
            .take(16)
            .enumerate()
        {
            let Some(id) = string(child, 1).filter(|id| valid_id(id) && *id != parent) else {
                continue;
            };
            if agents.iter().any(|a: &Subagent| a.id == id) {
                continue;
            }
            let title = roles
                .get(i)
                .and_then(|s| string(s, 2))
                .map(|s| s.chars().take(256).collect());
            agents.push(Subagent {
                id: id.into(),
                title,
                path: None,
                parent: Some(parent.into()),
                model: None,
                status: SubagentStatus::Unknown,
            });
        }
    }
    Ok(agents)
}

fn swarm_members(directory: &Path, parent: &str) -> io::Result<Vec<Subagent>> {
    let swarm = directory.join("swarm");
    safe_path(&swarm)?;
    let roster = swarm.join("members.json");
    safe_path(&roster)?;
    let file = match fs::File::open(roster) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > 1024 * 1024 {
        return Err(io::Error::other("Invalid Antigravity swarm roster"));
    }
    let roster: Value = serde_json::from_reader(file.take(1024 * 1024 + 1))?;
    let mut agents = Vec::new();
    if let Some(members) = roster["members"].as_object() {
        for (name, member) in members {
            let Some(id) = member["conversation_id"].as_str().filter(|id| valid_id(id)) else {
                continue;
            };
            if id == parent
                || member["role"] == "coordinator"
                || agents.iter().any(|a: &Subagent| a.id == id)
            {
                continue;
            }
            let state = [member["phase"].as_str(), member["desired_state"].as_str()];
            let status = if member["killed"] == true || state.contains(&Some("KILLED")) {
                SubagentStatus::Interrupted
            } else if state.contains(&Some("STOPPED"))
                || matches!(member["wake_mode"].as_str(), Some("mentions" | "anything"))
            {
                SubagentStatus::Completed
            } else {
                SubagentStatus::Running
            };
            agents.push(Subagent {
                id: id.into(),
                parent: Some(parent.into()),
                title: Some(format!("@{}", name.chars().take(255).collect::<String>())),
                path: None,
                model: None,
                status,
            });
            if agents.len() == 64 {
                break;
            }
        }
    }
    Ok(agents)
}

pub fn history(
    profile: &Path,
    root: &str,
    path: &[String],
    model: &ModelSelection,
) -> io::Result<Thread> {
    let mut parent = root;
    let mut selected = None;
    for id in path {
        selected = list(profile, parent)?.into_iter().find(|a| a.id == *id);
        if selected.is_none() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Subagent does not belong to this Antigravity session",
            ));
        }
        parent = id;
    }
    let agent = selected.ok_or_else(|| io::Error::other("No subagent selected"))?;
    let mut workspace = Workspace::default();
    workspace.add_project("agent".into(), Default::default(), "Subagent".into(), None)?;
    workspace.open_thread(
        agent.id.clone(),
        "agent".into(),
        agent.title.unwrap_or_else(|| "Antigravity subagent".into()),
        model.clone(),
    )?;
    let mut thread = workspace
        .threads
        .remove(&agent.id)
        .map(std::sync::Arc::unwrap_or_clone)
        .ok_or_else(|| io::Error::other("Could not open the subagent transcript"))?;
    thread.native_id = Some(agent.id.clone());
    let mut file = profile.to_owned();
    for component in [
        "brain",
        &agent.id,
        ".system_generated",
        "logs",
        "transcript.jsonl",
    ] {
        file.push(component);
        safe_path(&file)?;
    }
    let mut log = fs::File::open(file)?;
    let length = log.metadata()?.len();
    let offset = length.saturating_sub(256 * 1024);
    log.seek(io::SeekFrom::Start(offset))?;
    let mut bytes = Vec::new();
    log.take(256 * 1024).read_to_end(&mut bytes)?;
    let content = String::from_utf8_lossy(&bytes);
    let mut steps: Vec<Value> = content
        .lines()
        .skip(usize::from(offset != 0))
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    steps.sort_by_key(|step| step["step_index"].as_i64());
    steps.dedup_by_key(|step| step["step_index"].as_i64());
    for (position, step) in steps.iter().enumerate() {
        let Some(kind) = step["type"].as_str().filter(|s| {
            matches!(
                *s,
                "PLANNER_RESPONSE" | "USER_INPUT" | "ERROR_MESSAGE" | "CHECKPOINT"
            )
        }) else {
            continue;
        };
        let Some(index) = step["step_index"].as_i64() else {
            continue;
        };
        let text = step["content"].as_str().unwrap_or_default();
        if kind == "CHECKPOINT" {
            if let Some(run) = thread.runs.last_mut() {
                let detail = step["content"]
                    .as_str()
                    .or_else(|| step["summary"].as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| s.chars().take(8000).collect());
                run.record_activity(Activity {
                    id: format!("{index}:compaction"),
                    title: "Context compaction".into(),
                    kind: ActivityKind::Compaction,
                    status: ActivityStatus::Completed,
                    read_paths: vec![],
                    detail,
                });
            }
            continue;
        }
        if kind == "USER_INPUT" || thread.runs.is_empty() {
            if let Some(run) = thread.runs.last_mut().filter(|r| r.status.is_active()) {
                run.finish(RunStatus::Completed, None);
            }
            let prompt = if kind == "USER_INPUT" && !text.trim().is_empty() {
                text
            } else {
                "Subagent task"
            };
            thread.begin(format!("step-{index}"), prompt.into(), None)?;
        }
        let Some(run) = thread.runs.last_mut() else {
            continue;
        };
        if kind == "PLANNER_RESPONSE" {
            if !text.is_empty() {
                run.update_reply(format!("{index}:reply"), text, true);
            }
            if let Some(thinking) = step["thinking"].as_str() {
                run.record_activity(Activity {
                    id: format!("{index}:thinking"),
                    title: "Thinking".into(),
                    kind: ActivityKind::Reasoning,
                    status: ActivityStatus::Completed,
                    read_paths: vec![],
                    detail: Some(thinking.into()),
                });
            }
            let mut results = steps[position + 1..]
                .iter()
                .filter(|s| s["type"] != "CHECKPOINT")
                .take_while(|s| {
                    !matches!(
                        s["type"].as_str(),
                        Some(
                            "USER_INPUT" | "SYSTEM_MESSAGE" | "PLANNER_RESPONSE" | "ERROR_MESSAGE"
                        )
                    )
                });
            for (n, call) in step["tool_calls"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let result = results.next();
                if let Some(name) = call["name"].as_str() {
                    let status = match result.and_then(|s| s["status"].as_str()) {
                        Some("FAILED" | "ERROR" | "CANCELLED" | "CANCELED") => {
                            ActivityStatus::Failed
                        }
                        Some("IN_PROGRESS" | "RUNNING" | "PENDING") | None => {
                            ActivityStatus::Running
                        }
                        Some(_) => ActivityStatus::Completed,
                    };
                    run.record_activity(Activity {
                        id: format!("{index}:tool:{n}"),
                        title: name.into(),
                        kind: match name {
                            "run_command" | "bash" | "shell" => ActivityKind::Command,
                            "replace_file_content"
                            | "write_to_file"
                            | "multi_replace_file_content" => ActivityKind::Edit,
                            "grep_search" | "find_by_name" | "search_web" => ActivityKind::Search,
                            _ => ActivityKind::Tool,
                        },
                        status,
                        detail: result
                            .and_then(|s| s["error"].as_str().or_else(|| s["content"].as_str()))
                            .map(|s| s.chars().take(8000).collect()),
                        read_paths: vec![],
                    });
                }
            }
        } else if kind == "ERROR_MESSAGE" {
            run.finish(
                RunStatus::Failed,
                Some(step["error"].as_str().unwrap_or(text).to_owned()),
            );
        }
    }
    if let Some(run) = thread.runs.last_mut()
        && run.status.is_active()
    {
        let complete = content
            .lines()
            .rev()
            .filter_map(|s| serde_json::from_str::<Value>(s).ok())
            .find(|s| s["type"] == "PLANNER_RESPONSE")
            .is_some_and(|s| {
                s["status"] == "DONE" && s["tool_calls"].as_array().is_none_or(Vec::is_empty)
            });
        if complete {
            run.finish(RunStatus::Completed, None);
        } else {
            run.status = RunStatus::Running;
        }
    }
    thread.subagents = list(profile, parent)?;
    Ok(thread)
}
