use std::io;

use ice::orchestration::{
    ModelSelection, RunStatus, Subagent, Thread, Workspace, record_subagents,
};
use serde_json::Value;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

use super::{CODEX_INSTANCE, Orchestration};
use crate::provider::codex::{activity, subagents};

impl Orchestration {
    pub(crate) async fn subagent_thread(
        &self,
        thread_id: &str,
        path: &[String],
    ) -> io::Result<Thread> {
        if path.is_empty() || path.len() > 16 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid subagent path",
            ));
        }
        let antigravity = self.read(|w| {
            let thread = w.threads.get(thread_id).filter(|t| !t.is_side_chat())?;
            let catalog = self.catalog.borrow();
            let provider = catalog.get(&thread.model.instance_id)?;
            (provider.driver == crate::local::ProviderDriver::Antigravity).then_some((
                thread.native_id.clone()?,
                thread.model.clone(),
                provider.runtime.environment_auth,
            ))
        })?;
        if let Some((native, model, environment_auth)) = antigravity {
            use crate::provider::antigravity::profile;
            let profile =
                profile::active_root(self.userdata(), &model.instance_id, environment_auth)
                    .join(profile::app_data_name(environment_auth));
            let path = path.to_owned();
            return tokio::task::spawn_blocking(move || {
                crate::provider::antigravity::children::history(&profile, &native, &path, &model)
            })
            .await
            .map_err(io::Error::other)?;
        }
        let (mut parent, model, mut agents, project_id) = self
            .read(|workspace| {
                let thread = workspace.threads.get(thread_id).filter(|thread| {
                    !thread.is_side_chat() && thread.model.instance_id == CODEX_INSTANCE
                })?;
                Some((
                    thread.native_id.clone()?,
                    thread.model.clone(),
                    thread.subagents.clone(),
                    thread.project_id.clone(),
                ))
            })?
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "Thread has no Codex history")
            })?;
        let root = parent.clone();
        let is_subagent = |agent: &Subagent| {
            agent.id != root && agent.id != thread_id && agent.path.as_deref() != Some("/root")
        };
        agents.retain(is_subagent);
        let root_history = agents.clone();
        let mut provider = self.codex_for_project(&project_id).await?;
        let result = async {
            let mut selected = None;
            for id in path {
                let is_child = |agent: &&Subagent| {
                    agent.id == *id && agent.parent.as_deref().is_none_or(|id| id == parent)
                };
                if !agents.iter().any(|agent| is_child(&agent)) {
                    let mut observed = provider.read_subagents(&parent).await?;
                    observed.retain(is_subagent);
                    record_subagents(&mut agents, observed, true);
                }
                let agent = agents.iter().find(is_child).cloned().ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::NotFound,
                        "Subagent is missing from this conversation",
                    )
                })?;
                let history = provider.read_thread(id).await?;
                agents = subagents::history(id, &history);
                agents.retain(is_subagent);
                record_subagents(
                    &mut agents,
                    root_history
                        .iter()
                        .filter(|agent| agent.parent.as_deref() == Some(id.as_str()))
                        .cloned()
                        .collect(),
                    true,
                );
                parent.clone_from(id);
                selected = Some(project(&agent, &model, history, agents.clone())?);
            }
            selected.ok_or_else(|| io::Error::other("Subagent conversation is empty"))
        }
        .await;
        let _ = provider.shutdown().await;
        result
    }
}

fn project(
    agent: &Subagent,
    model: &ModelSelection,
    history: Value,
    children: Vec<Subagent>,
) -> io::Result<Thread> {
    // Project provider history into the same transcript model without creating a mutable Ice thread.
    let mut workspace = Workspace::default();
    workspace.add_project("agent".into(), Default::default(), "Subagent".into(), None)?;
    let title = history["name"]
        .as_str()
        .filter(|name| !name.trim().is_empty())
        .or(agent.title.as_deref())
        .unwrap_or("Subagent");
    let mut model = model.clone();
    if let Some(name) = &agent.model {
        model.model.clone_from(name);
    }
    workspace.open_thread(agent.id.clone(), "agent".into(), title.to_owned(), model)?;
    let mut thread = workspace
        .threads
        .remove(&agent.id)
        .map(std::sync::Arc::unwrap_or_clone)
        .ok_or_else(|| io::Error::other("Could not read subagent"))?;
    thread.native_id = Some(agent.id.clone());
    thread.subagents = children;
    if let Some(turns) = history["turns"].as_array() {
        for turn in turns {
            let Some(id) = turn["id"].as_str() else {
                continue;
            };
            let Some(items) = turn["items"].as_array() else {
                continue;
            };
            let prompt = items
                .iter()
                .filter(|item| item["type"] == "userMessage")
                .filter_map(|item| item["content"].as_array())
                .flatten()
                .filter_map(|part| match part["type"].as_str()? {
                    "text" => part["text"].as_str(),
                    "localImage" | "image" => Some("[Image attachment]"),
                    "localAudio" | "audio" => Some("[Audio attachment]"),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            let prompt = if prompt.trim().is_empty() {
                "Subagent task".into()
            } else {
                prompt
            };
            thread.begin(id.to_owned(), prompt, None)?;
            let Some(run) = thread.runs.last_mut() else {
                continue;
            };
            let started = stamp(&turn["startedAt"]);
            run.requested_at = started.clone().unwrap_or_default();
            run.started_at = started;
            for item in items {
                if item["type"] == "agentMessage" {
                    if let (Some(id), Some(text)) = (item["id"].as_str(), item["text"].as_str()) {
                        run.update_reply(id.to_owned(), text, true);
                        if let Some(reply) = run.replies.last_mut() {
                            reply.created_at.clone_from(&run.requested_at);
                        }
                    }
                } else if let Some(item) = activity::item(item, false) {
                    run.record_activity(item);
                }
            }
            let status = match turn["status"].as_str() {
                Some("failed") => RunStatus::Failed,
                Some("interrupted") => RunStatus::Interrupted,
                _ => RunStatus::Completed,
            };
            run.finish(status, turn["error"]["message"].as_str().map(str::to_owned));
            run.completed_at = stamp(&turn["completedAt"]);
            // Native history can include the currently executing turn.
            if turn["status"] == "inProgress" {
                run.status = RunStatus::Running;
                break;
            }
        }
    }
    Ok(thread)
}

fn stamp(value: &Value) -> Option<String> {
    OffsetDateTime::from_unix_timestamp(value.as_i64()?)
        .ok()?
        .format(&Rfc3339)
        .ok()
}
