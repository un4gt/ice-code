//! Translate local workspace state to the pinned React client's V2 contract.

use serde_json::{Value, json};
use t3coder_core::orchestration::{Project, SecretDelivery, SecretStatus, Thread, Workspace};

use crate::{
    local::{ProviderCatalog, ProviderCatalogs},
    orchestration::RUNTIME_MODE,
};

pub(super) fn providers(catalogs: &ProviderCatalogs) -> Value {
    Value::Array(catalogs.values().map(provider).collect())
}

fn provider(catalog: &ProviderCatalog) -> Value {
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
    let mut provider = json!({
        "instanceId": catalog.instance_id,
        "driver": catalog.driver.driver_kind(),
        "displayName": catalog.display_name,
        "enabled": catalog.enabled,
        "installed": catalog.installed,
        "version": null,
        "status": if !catalog.enabled { "disabled" } else if catalog.available {
            "ready"
        } else if catalog.error.is_some() { "error" } else { "warning" },
        "auth": { "status": if catalog.available { "authenticated" } else { "unknown" } },
        "availability": if catalog.available { "available" } else { "unavailable" },
        "checkedAt": catalog.checked_at,
        "models": models,
        "slashCommands": [],
        "skills": [],
        "supportedRuntimeModes": catalog.driver.permissions(),
        "showInteractionModeToggle": false,
        "supportsTextGeneration": false,
    });
    if let Some(error) = &catalog.error {
        provider["message"] = json!(error);
        provider["unavailableReason"] = json!(error);
    }
    provider
}

pub(super) fn project(project: &Project) -> Value {
    crate::mcp::projects::projection(project)
}

fn thread_header(thread: &Thread) -> Value {
    let options = thread
        .metadata
        .model_options
        .as_ref()
        .or_else(|| thread.local_runs().last().map(|run| &run.options));
    let runtime = options
        .and_then(|options| options.permissions)
        .map_or_else(|| json!(RUNTIME_MODE), |mode| json!(mode));
    let interaction = options
        .map(|options| options.interaction_mode)
        .unwrap_or_default();
    let parent = thread.metadata.parent_thread.as_deref();
    json!({
        "createdBy": if thread.metadata.created_by_agent { "agent" } else { "user" },
        "creationSource": if thread.metadata.created_by_agent { "mcp" } else { "web" },
        "id": thread.id, "projectId": thread.project_id, "title": thread.title,
        "providerInstanceId": thread.model.instance_id, "modelSelection": thread.model,
        "runtimeMode": runtime, "interactionMode": interaction,
        "branch": thread.branch, "worktreePath": thread.metadata.worktree_path,
        "lineage": { "parentThreadId": parent, "relationshipToParent": parent.map(|_| if thread.metadata.delegated_task.is_some() {"subagent"} else {"fork"}),
            "rootThreadId": parent.unwrap_or(&thread.id) },
        "activeProviderThreadId": null, "forkedFrom": null, "createdAt": thread.created_at,
        "updatedAt": thread.updated_at, "archivedAt": thread.metadata.archived_at, "settledOverride": null,
        "titleRegeneration":thread.metadata.title_regeneration,
        "settledAt": thread.metadata.settled_at, "lastVisitedAt": null, "deletedAt": null,
    })
}

fn thread_shell(thread: &Thread) -> Value {
    let mut shell = thread_header(thread);
    let run = thread.local_runs().last();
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
        .map(|run| run.replies.len() + run.secret_requests.len() + 1)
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
    let (threads, archived): (Vec<_>, Vec<_>) = workspace
        .threads
        .values()
        .filter(|thread| !thread.is_side_chat())
        .partition(|thread| thread.metadata.archived_at.is_none());
    json!({
        "schemaVersion": 1, "snapshotSequence": workspace.sequence,
        "projects": projects, "threads": threads.into_iter().map(thread_shell).collect::<Vec<_>>(),
        "archivedThreads": archived.into_iter().map(thread_shell).collect::<Vec<_>>(),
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
        for request in &run.secret_requests {
            let ordinal = turns.len();
            let mut item = json!({
                "id":request.id,"threadId":thread.id,"runId":run.id,"nodeId":null,
                "providerThreadId":null,"providerTurnId":null,"nativeItemRef":null,
                "parentItemId":null,"ordinal":ordinal,"title":null,
                "type":"secret_request","label":request.label,"reason":request.reason,
                "secretStatus":request.status,
                "status":if request.status == SecretStatus::Pending { "running" } else { "completed" },
                "startedAt":request.created_at,"completedAt":run.completed_at,
                "updatedAt":thread.updated_at,
            });
            if let Some(url) = &request.url {
                item["url"] = json!(url);
            }
            if let Some(placeholder) = &request.placeholder {
                item["placeholder"] = json!(placeholder);
            }
            if let Some(fields) = &request.fields {
                item["fields"] = json!(fields);
            }
            if request.delivery == SecretDelivery::File {
                item["delivery"] = json!("file");
            }
            visible.push(json!({
                "position":ordinal,"visibility":"local","sourceThreadId":thread.id,
                "sourceItemId":request.id,"item":item,
            }));
            turns.push(item);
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
