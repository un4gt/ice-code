//! Translate local workspace state to the pinned React client's V2 contract.

use serde_json::{Value, json};
use t3coder_core::orchestration::{Project, Thread, Workspace};

use crate::orchestration::{CODEX_INSTANCE, ProviderCatalog, RUNTIME_MODE};

pub(super) fn providers(catalog: &ProviderCatalog) -> Value {
    let models: Vec<_> = catalog
        .models
        .iter()
        .map(|model| {
            json!({
                "slug": model.slug, "name": model.name, "isDefault": model.is_default,
                "isCustom": false, "capabilities": null,
            })
        })
        .collect();
    let mut codex = json!({
        "instanceId": CODEX_INSTANCE,
        "driver": "codex",
        "displayName": "Codex",
        "enabled": true,
        "installed": catalog.installed,
        "version": null,
        "status": if catalog.available { "ready" } else if catalog.error.is_some() { "error" } else { "warning" },
        "auth": { "status": if catalog.available { "authenticated" } else { "unknown" } },
        "availability": if catalog.available { "available" } else { "unavailable" },
        "checkedAt": catalog.checked_at,
        "models": models,
        "slashCommands": [],
        "skills": [],
        "supportedRuntimeModes": [RUNTIME_MODE],
        "showInteractionModeToggle": false,
        "supportsTextGeneration": false,
    });
    if let Some(error) = &catalog.error {
        codex["message"] = json!(error);
        codex["unavailableReason"] = json!(error);
    }
    json!([codex])
}

pub(super) fn project(project: &Project) -> Value {
    json!({
        "id": project.id, "title": project.title, "workspaceRoot": project.root,
        "defaultModelSelection": project.default_model,
        "scripts": [], "createdAt": project.created_at, "updatedAt": project.updated_at, "deletedAt": null,
    })
}

fn thread_header(thread: &Thread) -> Value {
    json!({
        "createdBy": "user", "creationSource": "web",
        "id": thread.id, "projectId": thread.project_id, "title": thread.title,
        "providerInstanceId": thread.model.instance_id, "modelSelection": thread.model,
        "runtimeMode": RUNTIME_MODE, "interactionMode": "default",
        "branch": null, "worktreePath": null,
        "lineage": { "parentThreadId": null, "relationshipToParent": null, "rootThreadId": thread.id },
        "activeProviderThreadId": null, "forkedFrom": null, "createdAt": thread.created_at,
        "updatedAt": thread.updated_at, "archivedAt": null, "settledOverride": null,
        "settledAt": null, "lastVisitedAt": null, "deletedAt": null,
    })
}

fn thread_shell(thread: &Thread) -> Value {
    let mut shell = thread_header(thread);
    let run = thread.runs.last();
    let active = run.filter(|run| run.status.is_active());
    let status = run.map_or_else(|| json!("idle"), |run| json!(run.status));
    let latest = run.map(|run| {
        if let Some(reply) = run.replies.last() {
            json!({"id": reply.id, "role": "assistant", "text": reply.text, "updatedAt": reply.updated_at})
        } else {
            json!({"id": run.message_id, "role": "user", "text": run.prompt, "updatedAt": run.requested_at})
        }
    });
    let items = thread
        .runs
        .iter()
        .map(|run| run.replies.len() + 1)
        .sum::<usize>();
    shell.as_object_mut().expect("thread header object").extend(
        json!({
            "latestRunId": run.map(|run| run.id),
            "latestRunRequestedAt": run.map(|run| &run.requested_at),
            "latestRunStartedAt": run.and_then(|run| run.started_at.as_ref()),
            "latestRunCompletedAt": run.and_then(|run| run.completed_at.as_ref()),
            "activeRunId": active.map(|run| run.id),
            "status": status, "activityRunStatus": active.map(|run| run.status),
            "lastError": run.and_then(|run| run.error.as_ref()),
            "pendingRuntimeRequest": null, "hasActionableProposedPlan": false,
            "latestVisibleMessage": latest, "latestUserMessageAt": run.map(|run| &run.requested_at),
            "itemCount": items, "visibleItemCount": items,
        })
        .as_object()
        .expect("shell fields")
        .clone(),
    );
    shell
}

pub(super) fn shell(workspace: &Workspace) -> Value {
    let projects: Vec<_> = workspace.projects.values().map(project).collect();
    let threads: Vec<_> = workspace
        .threads
        .values()
        .filter(|thread| !thread.is_side_chat())
        .map(thread_shell)
        .collect();
    json!({
        "schemaVersion": 1, "snapshotSequence": workspace.sequence,
        "projects": projects, "threads": threads, "archivedThreads": [],
    })
}

pub(super) fn thread_projection(thread: &Thread) -> Value {
    let mut runs = Vec::new();
    let mut turns = Vec::new();
    let mut visible = Vec::new();
    let mut messages = Vec::new();
    for (index, run) in thread.runs.iter().enumerate() {
        runs.push(json!({
            "id": run.id, "threadId": thread.id, "ordinal": index + 1,
            "providerInstanceId": run.model.instance_id, "modelSelection": run.model,
            "providerThreadId": null, "userMessageId": run.message_id,
            "rootNodeId": null, "activeAttemptId": null, "status": run.status,
            "requestedAt": run.requested_at, "startedAt": run.started_at,
            "completedAt": run.completed_at, "checkpointId": null, "contextHandoffId": null,
        }));
        let input = MessageView {
            id: run.message_id.clone(),
            text: &run.prompt,
            created_at: &run.requested_at,
            updated_at: &run.requested_at,
            role: "user",
            streaming: false,
        };
        let replies = run.replies.iter().map(|reply| MessageView {
            id: reply.id.to_string(),
            text: &reply.text,
            created_at: &reply.created_at,
            updated_at: &reply.updated_at,
            role: "assistant",
            streaming: run.status.is_active(),
        });
        for message in std::iter::once(input).chain(replies) {
            let id = &message.id;
            let is_user = message.role == "user";
            let actor = if is_user { "user" } else { "agent" };
            let source = if is_user { "web" } else { "provider" };
            let item_id = format!("message:{id}");
            let ordinal = turns.len();
            messages.push(json!({
                "id": id, "threadId": thread.id, "runId": run.id, "nodeId": null,
                "role": message.role, "text": message.text, "attachments": [],
                "createdBy": actor, "creationSource": source, "streaming": message.streaming,
                "createdAt": message.created_at, "updatedAt": message.updated_at,
            }));
            let mut item = json!({
                "id": item_id, "threadId": thread.id, "runId": run.id, "nodeId": null,
                "providerThreadId": null, "providerTurnId": null, "nativeItemRef": null,
                "parentItemId": null, "ordinal": ordinal,
                "status": if message.streaming { "running" } else { "completed" },
                "title": null, "type": if is_user { "user_message" } else { "assistant_message" },
                "messageId": id, "text": message.text, "attachments": [],
                "startedAt": message.created_at,
                "completedAt": (!message.streaming).then_some(message.updated_at),
                "updatedAt": message.updated_at,
            });
            if is_user {
                item["inputIntent"] = json!("turn_start");
                item["createdBy"] = json!(actor);
                item["creationSource"] = json!(source);
            } else {
                item["streaming"] = json!(message.streaming);
            }
            turns.push(item.clone());
            visible.push(json!({
                "position": ordinal, "visibility": "local", "sourceThreadId": thread.id,
                "sourceItemId": item_id, "item": item,
            }));
        }
    }
    json!({
        "thread": thread_header(thread),
        "runs": runs, "messages": messages, "turnItems": turns, "visibleTurnItems": visible,
        "attempts": [], "nodes": [], "subagents": [], "providerSessions": [],
        "providerThreads": [], "providerTurns": [], "runtimeRequests": [], "plans": [],
        "checkpointScopes": [], "checkpoints": [], "contextHandoffs": [], "contextTransfers": [],
        "updatedAt": thread.updated_at,
    })
}

struct MessageView<'a> {
    id: String,
    text: &'a str,
    created_at: &'a str,
    updated_at: &'a str,
    role: &'static str,
    streaming: bool,
}
