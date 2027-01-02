use std::{fs, io, path::Path};

use ice::orchestration::{RunStatus, SubagentStatus, Thread};
use ice_provider_claude::TranscriptProjection;
use uuid::Uuid;

use super::{
    ProviderInstanceConfig, Transcript, invalid, jsonl, project_name, projects, user_text,
};

fn transcript(
    config: &ProviderInstanceConfig,
    cwd: &Path,
    session: Uuid,
    agent: &str,
) -> io::Result<Transcript> {
    if agent.is_empty()
        || agent.len() > 128
        || !agent
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(invalid("Invalid Claude agent ID"));
    }
    let root = fs::canonicalize(projects(config)?)?;
    let name = project_name(cwd);
    let relative = Path::new(&session.to_string())
        .join("subagents")
        .join(format!("agent-{agent}.jsonl"));
    let preferred = root.join(&name);
    let path = preferred.join(&relative);
    if path.try_exists()? || preferred.join(format!("{session}.jsonl")).try_exists()? {
        return Transcript::open(path);
    }
    // Imported sessions and different shell spellings can encode the checkout differently.
    let parents = jsonl::files(&root, &[name], false, Some(&format!("{session}.jsonl")))?;
    let [parent] = parents.as_slice() else {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "Claude session not found or ambiguous",
        ));
    };
    Transcript::open(parent.with_file_name(relative))
}

pub(crate) fn subagent(
    config: &ProviderInstanceConfig,
    cwd: &Path,
    native: &str,
    mut thread: Thread,
    status: SubagentStatus,
) -> io::Result<Thread> {
    let session = Uuid::parse_str(native).map_err(|_| invalid("Invalid Claude session ID"))?;
    let live = matches!(status, SubagentStatus::Running | SubagentStatus::Pending);
    let file = match transcript(config, cwd, session, &thread.id) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound && live => {
            // Claude announces task_started before flushing the first message.
            thread.begin(thread.id.clone(), thread.title.clone(), None)?;
            thread.start_run()?;
            return Ok(thread);
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(io::Error::new(
                error.kind(),
                "Claude subagent transcript was not found in this session",
            ));
        }
        Err(error) => return Err(error),
    };
    let mut projection = TranscriptProjection::default();
    let mut last_at = file.updated_at.clone();
    file.read_records(live, |record| {
        if !matches!(record["type"].as_str(), Some("user" | "assistant"))
            || record["isMeta"] == true
            || record["isCompactSummary"] == true
            || record["isSidechain"] == false
            || record["message"]["model"] == "<synthetic>"
        {
            return Ok(());
        }
        if record["sessionId"].as_str() != Some(native)
            || record["agentId"].as_str() != Some(&thread.id)
        {
            return Err(invalid(
                "Claude subagent transcript does not match this session and agent",
            ));
        }
        let at = jsonl::timestamp(&record, &file.updated_at);
        let prompt = if record["type"] == "user" {
            user_text(jsonl::text(&record["message"]["content"]))
        } else {
            String::new()
        };
        if thread.runs.is_empty() || !prompt.trim().is_empty() {
            if let Some(previous) = thread.runs.last_mut() {
                previous.finish(RunStatus::Completed, None);
                previous.completed_at = Some(last_at.clone());
            }
            let prompt = if prompt.trim().is_empty() {
                thread.title.clone()
            } else {
                prompt
            };
            thread.begin(format!("{}:{}", thread.id, thread.runs.len()), prompt, None)?;
            thread.start_run()?;
            let run = thread
                .runs
                .last_mut()
                .ok_or_else(|| invalid("Missing Claude subagent turn"))?;
            run.provider_thread_id = Some(thread.id.clone());
            run.requested_at.clone_from(&at);
            run.started_at = Some(at.clone());
        }
        if let Some(run) = thread.runs.last_mut() {
            if let Some(model) = record["message"]["model"].as_str() {
                thread.model.model = model.to_owned();
                run.model.model = model.to_owned();
            }
            projection.replay_message(run, &record, &at);
        }
        last_at = at;
        Ok(())
    })?;
    if thread.runs.is_empty() {
        if !live {
            return Err(invalid("Claude has no visible messages for this subagent"));
        }
        thread.begin(thread.id.clone(), thread.title.clone(), None)?;
        thread.start_run()?;
    }
    if !live && let Some(run) = thread.runs.last_mut() {
        let outcome = match status {
            SubagentStatus::Failed => RunStatus::Failed,
            SubagentStatus::Interrupted | SubagentStatus::Closed => RunStatus::Interrupted,
            _ => RunStatus::Completed,
        };
        run.finish(outcome, None);
        run.completed_at = Some(last_at);
    }
    Ok(thread)
}
