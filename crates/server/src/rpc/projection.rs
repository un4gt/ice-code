//! Translate local workspace state to the pinned React client's V2 contract.

use ice::orchestration::{
    Activity, ActivityKind, ActivityStatus, Attachment, LinkRequestStatus, Project, RunStatus,
    SecretDelivery, SecretStatus, Thread, TimelineEntry, Workspace,
};
use serde_json::{Value, json};
use uuid::Uuid;

mod active;
use super::history;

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
            let custom = catalog.custom_models.iter().find(|custom| custom.slug() == model.slug);
            let mut capabilities = custom
                .and_then(|entry| entry.capabilities())
                .filter(|value| value.is_object())
                .cloned()
                .unwrap_or(Value::Null);
            // Preserve custom labels and other metadata, adding only options
            // inherited from discovery that have no custom descriptor.
            let mut descriptors = capabilities
                .get_mut("optionDescriptors")
                .and_then(Value::as_array_mut)
                .map(std::mem::take)
                .unwrap_or_default();
            if !model.reasoning_efforts.is_empty()
                && !descriptors.iter().any(ice::provider::is_reasoning_descriptor)
            {
                let options = model.reasoning_efforts.iter().map(|effort| json!({"id":effort, "label":effort})).collect::<Vec<_>>();
                let mut descriptor = json!({"id":"reasoningEffort","type":"select","label":"Reasoning","options":options});
                if let Some(effort) = &model.default_reasoning_effort { descriptor["currentValue"] = json!(effort); }
                descriptors.push(descriptor);
            }
            let add_speed = model.supports_fast && !descriptors.iter().any(|item| {
                (item["id"] == "serviceTier" && item["type"] == "select")
                    || (item["id"] == "fastMode" && item["type"] == "boolean")
            });
            if add_speed && catalog.driver == crate::local::ProviderDriver::Claude {
                descriptors.push(json!({"id":"fastMode","type":"boolean","label":"Fast Mode"}));
            } else if add_speed {
                let tier = model.fast_service_tier.as_ref();
                let fast_id = tier.map_or("fast", |tier| tier.id.as_str());
                let fast_default = tier.is_some_and(|tier| tier.is_default);
                descriptors.push(json!({"id":"serviceTier","label":"Service Tier","type":"select",
                    "currentValue": if fast_default {fast_id} else {"default"},
                    "options":[{"id":"default","label":"Standard","isDefault":!fast_default},{"id":fast_id,"label":"Fast","isDefault":fast_default}]}));
            }
            if !descriptors.is_empty() {
                capabilities["optionDescriptors"] = Value::Array(descriptors);
            }
            json!({
                "slug": model.slug, "name": model.name, "isDefault": model.is_default,
                "isCustom": custom.is_some(), "capabilities": capabilities,
            })
        })
        .collect();
    let mut provider = json!({
        "instanceId": catalog.instance_id,
        "driver": catalog.driver.driver_kind(),
        "displayName": catalog.display_name,
        "enabled": catalog.enabled_in_any_project(),
        "installed": catalog.installed,
        "version": catalog.runtime.version,
        "resolvedPath": catalog.runtime.resolved_path,
        "discoverySource": catalog.runtime.discovery_source,
        "status": if !catalog.enabled_in_any_project() { "disabled" } else if catalog.available {
            "ready"
        } else if catalog.error.is_some() { "error" } else { "warning" },
        "auth": { "status": catalog.runtime.auth },
        "availability": if catalog.available { "available" } else { "unavailable" },
        "checkedAt": catalog.checked_at,
        "models": models,
        "slashCommands": catalog.runtime.inventory.slash_commands,
        "skills": catalog.runtime.inventory.skills,
        "supportedRuntimeModes": catalog.driver.permissions(),
        "showInteractionModeToggle": false,
        "supportsTextGeneration": false,
    });
    if catalog.driver == crate::local::ProviderDriver::Antigravity {
        provider["auth"]["fromEnvironment"] = json!(catalog.runtime.environment_auth);
        provider["installBytes"] = json!(catalog.runtime.install_bytes);
        provider["managedRuntime"] = json!(catalog.runtime.managed_runtime);
        provider["runtimeMissing"] = json!(catalog.runtime.runtime_missing);
        provider["usageStatus"] = json!(catalog.runtime.usage_status);
    }
    if let Some(label) = &catalog.runtime.auth_label {
        provider["auth"]["label"] = json!(label);
    }
    if let Some(limits) = &catalog.runtime.usage_limits {
        provider["usageLimits"] = json!(limits);
        if let Some(commands) = provider["slashCommands"].as_array_mut() {
            commands.push(
                json!({"name":"usage-limits","description":"Show this provider’s usage limits"}),
            );
        }
    }
    if let Some(error) = &catalog.error {
        provider["message"] = json!(error);
        provider["unavailableReason"] = json!(error);
    }
    provider
}

pub(super) fn project(project: &Project) -> Value {
    crate::mcp::projects::projection(project)
}

fn is_provider_slug(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value.as_bytes()[0].is_ascii_alphabetic()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

fn provider_instance_slug(instance_id: &str) -> &str {
    if is_provider_slug(instance_id) {
        instance_id
    } else {
        "codex"
    }
}

fn driver_kind(instance_id: &str, catalogs: &ProviderCatalogs) -> String {
    if let Some(catalog) = catalogs.get(instance_id) {
        return catalog.driver.driver_kind().to_owned();
    }
    provider_instance_slug(instance_id).to_owned()
}

fn turn_item_status(status: Option<RunStatus>) -> &'static str {
    match status {
        None | Some(RunStatus::Starting) => "pending",
        Some(RunStatus::Running) => "running",
        Some(RunStatus::Completed) => "completed",
        Some(RunStatus::Interrupted) => "interrupted",
        Some(RunStatus::Failed) => "failed",
    }
}

fn valid_link_access(access: &str) -> bool {
    matches!(
        access,
        "read-only" | "approval-required" | "auto-accept-edits" | "auto" | "full-access"
    )
}

fn thread_header(thread: &Thread, catalogs: &ProviderCatalogs) -> Value {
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
    let model_options = thread.metadata.model_options.as_ref().or_else(|| {
        thread
            .local_runs()
            .last()
            .filter(|run| run.model == thread.model)
            .map(|run| &run.options)
    });
    let parent = thread
        .side_chat
        .as_ref()
        .map(|s| s.parent_id.as_str())
        .or(thread.metadata.parent_thread.as_deref());
    let forked_from = thread
        .metadata
        .parent_thread
        .as_ref()
        .filter(|_| !thread.is_side_chat() && thread.metadata.delegated_task.is_none())
        .and_then(|parent| {
            let last = thread.metadata.inherited_runs.checked_sub(1)?;
            let run = thread.runs.get(last)?;
            Some(json!({"type":"run","threadId":parent,"runId":run.id}))
        });
    let settled_override = if thread.metadata.settled_at.is_some() {
        Some("settled")
    } else if thread.metadata.activated_at.is_some() {
        Some("active")
    } else {
        None
    };
    let last_visited_at = if thread.metadata.unread {
        None
    } else {
        thread.metadata.last_visited_at.as_deref()
    };
    json!({
        "createdBy": if thread.metadata.created_by_agent { "agent" } else { "user" },
        "creationSource": if thread.metadata.created_by_agent { "mcp" } else { "web" },
        "id": thread.id, "projectId": thread.project_id, "title": thread.title,
        "providerInstanceId": provider_instance_slug(&thread.model.instance_id),
        "modelSelection": ice::provider::catalog_model_config(catalogs, &thread.model, &model_options.cloned().unwrap_or_default()),
        "runtimeMode": runtime, "interactionMode": interaction,
        "branch": thread.branch, "worktreePath": thread.metadata.worktree_path,
        "lineage": { "parentThreadId": parent, "relationshipToParent": parent.map(|_| if thread.metadata.delegated_task.is_some() {"subagent"} else {"fork"}),
            "rootThreadId": parent.unwrap_or(&thread.id), "sideChat":thread.is_side_chat() },
        "activeProviderThreadId": thread.native_id, "forkedFrom": forked_from, "createdAt": thread.created_at,
        "importedFrom": thread.metadata.imported_from,
        "nativeHandoffId": thread.metadata.native_handoff_id,
        "nativeRollbackPending": thread.rollback_pending(),
        "updatedAt": thread.updated_at, "archivedAt": thread.metadata.archived_at,
        "settledOverride": settled_override,
        "titleRegeneration":thread.metadata.title_regeneration,
        "lastTitleRegeneration":thread.metadata.last_title_regeneration,
        "settledAt": thread.metadata.settled_at,
        "unsettledAt": thread.metadata.activated_at,
        "snoozedUntil": thread.metadata.snoozed_until,
        "snoozedAt": thread.metadata.snoozed_at,
        "pinnedAt": thread.metadata.pinned_at,
        "pinOrderKey": thread.metadata.pin_order_key,
        "activeOrderKey": thread.metadata.active_order_key,
        "lastVisitedAt": last_visited_at, "deletedAt": null,
    })
}

fn preview(text: &str) -> &str {
    text.char_indices()
        .nth(160)
        .map_or(text, |(end, _)| &text[..end])
}

pub(super) fn thread_shell(thread: &Thread, catalogs: &ProviderCatalogs) -> Value {
    let mut shell = thread_header(thread, catalogs);
    let run = thread
        .local_runs()
        .iter()
        .rev()
        .find(|run| run.chat_message_id().is_some());
    let active = run.filter(|run| run.status.is_active());
    let status = run.map_or_else(|| json!("idle"), |run| json!(run.status));
    let latest = run.map(|run| {
        if run.is_system_delivery() && let Some(message) = run.chat_messages().next_back() {
            return json!({"id": message.id, "role": message.role, "text": preview(message.text), "updatedAt": message.created_at});
        }
        if let Some(reply) = run.replies.last() {
            json!({"id": reply.id, "role": "assistant", "text": preview(&reply.text), "updatedAt": reply.updated_at})
        } else {
            json!({"id": run.message_id, "role": "user", "text": preview(&run.prompt), "updatedAt": run.requested_at})
        }
    });
    let latest_steer = run.and_then(|r| r.steering.last());
    let latest = match latest_steer {
        Some(m)
            if latest
                .as_ref()
                .and_then(|v| v["updatedAt"].as_str())
                .is_none_or(|t| t <= m.created_at.as_str()) =>
        {
            Some(json!({"id":m.id,"role":"user","text":preview(&m.text),"updatedAt":m.created_at}))
        }
        _ => latest,
    };
    let items = thread.timeline_items();
    shell.as_object_mut().expect("thread header object").extend(
        json!({
            "latestRunId": run.map(|run| run.id),
            "latestRunRequestedAt": run.map(|run| &run.requested_at),
            "latestRunStartedAt": run.and_then(|run| run.started_at.as_ref()),
            "latestRunCompletedAt": run.and_then(|run| run.completed_at.as_ref()),
            "latestRunStopRequested": run.is_some_and(|r| r.stop_requested),
            "activeRunId": active.map(|run| run.id),
            "status": status, "activityRunStatus": active.map(|run| run.status),
            "lastError": run.and_then(|run| run.error.as_ref()),
            "pendingRuntimeRequest": run.and_then(|run| run.pending_runtime_request()),
            "lastErrorClass": run.filter(|run| run.usage_limit_failure()).map(|_| "usage_limit"),
            "hasActionableProposedPlan": false,
            "latestVisibleMessage": latest, "latestUserMessageAt": latest_steer.map(|m| &m.created_at).or_else(||run.map(|r|&r.requested_at)),
            "itemCount": items, "visibleItemCount": items,
        })
        .as_object()
        .expect("shell fields")
        .clone(),
    );
    if let Some(failure) = run.and_then(|run| run.provider_failure) {
        shell["iceLastProviderFailure"] = json!(failure);
    }
    shell
}

pub(super) fn directory_entry(
    workspace: &Workspace,
    thread: &Thread,
    catalogs: &ProviderCatalogs,
) -> Value {
    let mut shell = thread_shell(thread, catalogs);
    if let Some(count) = workspace.threads.known_timeline_items(thread) {
        shell["itemCount"] = json!(count);
        shell["visibleItemCount"] = json!(count);
    } else {
        shell["iceItemCountPartial"] = json!(true);
    }
    shell
}

pub(super) fn shell(workspace: &Workspace, catalogs: &ProviderCatalogs) -> Value {
    let projects: Vec<_> = workspace.projects.values().map(project).collect();
    let (threads, archived): (Vec<_>, Vec<_>) = workspace
        .threads
        .summaries()
        .filter(|t| !t.is_side_chat() || !t.id.starts_with("side-chat-"))
        .partition(|thread| thread.metadata.archived_at.is_none());
    json!({
        "schemaVersion": 1, "snapshotSequence": workspace.sequence,
        "projects": projects, "threads": threads.into_iter().map(|t| directory_entry(workspace,t,catalogs)).collect::<Vec<_>>(),
        "archivedThreads": archived.into_iter().map(|t| directory_entry(workspace,t,catalogs)).collect::<Vec<_>>(),
    })
}

// Web reads pending state from runtimeRequests and joins it to turnItems by requestId.
// The native client still uses the run's icePending* fields.
fn pending_requests(
    thread: &Thread,
    run: &ice::orchestration::Run,
    requests: &mut Vec<Value>,
    turns: &mut Vec<Value>,
    visible: &mut Vec<Value>,
) {
    let mut append = |id: Uuid, created: &str, kind: &str, message: bool, fields: Value| {
        let capability = if message {
            json!({"type":"message"})
        } else {
            json!({"type":"live","providerSessionId":active::session_id(run.id)})
        };
        requests.push(json!({
            "id":id, "nodeId":id, "providerTurnId":run.provider_turn_id,
            "nativeRequestRef":null, "kind":kind, "status":"pending",
            "responseCapability":capability, "createdAt":created, "resolvedAt":null,
        }));
        let mut item = json!({
            "id":id, "nodeId":id, "requestId":id, "threadId":thread.id, "runId":run.id,
            "providerThreadId":run.provider_thread_id, "providerTurnId":run.provider_turn_id,
            "nativeItemRef":null, "parentItemId":null, "ordinal":turns.len(),
            "status":"waiting", "title":null, "startedAt":created, "completedAt":null,
            "updatedAt":created,
        });
        if let (Value::Object(item), Value::Object(fields)) = (&mut item, fields) {
            item.extend(fields);
        }
        visible.push(json!({
            "position":visible.len(), "visibility":"local", "sourceThreadId":thread.id,
            "sourceItemId":id, "item":item,
        }));
        turns.push(item);
    };
    if run.status.is_active() {
        for approval in &run.approvals {
            let prompt = &approval.prompt;
            let kind = prompt.kind.request_kind();
            let mut options = Vec::new();
            if prompt.can_approve {
                options.push(json!({"decision":"accept","label":"Allow once"}));
            }
            options.push(json!({"decision":"decline","label":"Decline"}));
            let mut fields = json!({
                "type":"approval_request", "requestKind":kind, "options":options,
            });
            if let Some(detail) = &prompt.detail {
                fields["prompt"] = json!(detail);
            }
            match (&prompt.reason, &prompt.directory) {
                (Some(reason), Some(cwd)) => fields["reason"] = json!(format!("{reason}\n{cwd}")),
                (Some(text), None) | (None, Some(text)) => fields["reason"] = json!(text),
                (None, None) => {}
            }
            append(approval.id, &approval.created_at, kind, false, fields);
        }
    }
    for question in &run.questions {
        if !(run.status.is_active()
            || run.status == RunStatus::Completed && question.message_response)
        {
            continue;
        }
        let mut questions = question.questions.clone();
        for input in &mut questions {
            if let Some(options) = input.get_mut("options").and_then(Value::as_array_mut) {
                for option in options {
                    // The Web V2 schema requires a non-empty option description.
                    if option["label"].is_string()
                        && option["description"]
                            .as_str()
                            .is_none_or(|s| s.trim().is_empty())
                    {
                        option["description"] = option["label"].clone();
                    }
                }
            }
        }
        let mut fields = json!({"type":"user_input_request","questions":questions});
        if question.message_response {
            fields["responseMode"] = json!("message");
        }
        append(
            question.id,
            &question.created_at,
            "user_input",
            question.message_response,
            fields,
        );
    }
}

pub(super) fn thread_projection(
    thread: &Thread,
    workspace: Option<&Workspace>,
    catalogs: &ProviderCatalogs,
) -> Value {
    project_thread(thread, workspace, catalogs, None)
}

pub(super) fn project_thread(
    thread: &Thread,
    workspace: Option<&Workspace>,
    catalogs: &ProviderCatalogs,
    window: Option<&history::Window<'_>>,
) -> Value {
    let preview = window.is_some_and(|window| window.preview);
    let mut runs = Vec::new();
    let mut turns = Vec::new();
    let mut requests = Vec::new();
    let mut visible = Vec::new();
    let mut messages = Vec::new();
    let mut subagents = Vec::new();
    let mut seen_subagents = std::collections::HashSet::new();
    let rollback_start = window.map_or_else(
        || crate::orchestration::rollback::first_candidate(thread),
        |w| w.index.rollback_start,
    );
    let selected = window.map_or(thread.runs.as_slice(), |w| w.selected);
    let history = selected.iter().enumerate().filter_map(|(offset, run)| {
        let index = window.map_or(0, |w| w.raw_start) + offset;
        // Visible ordinals count inherited messages and omit hidden turns.
        // getTurnDiff instead indexes the unfiltered local slice.
        let count = index
            .checked_sub(thread.metadata.inherited_runs)
            .filter(|_| run.diff.is_some())
            .map(|n| n + 1);
        Some((
            run,
            run.chat_message_id()?,
            None,
            count,
            index >= rollback_start,
        ))
    });
    let queue = thread
        .queued
        .iter()
        .enumerate()
        .map(|(i, q)| (&q.run, q.run.message_id.as_str(), Some(i + 1), None, false));
    let retryable = thread.retryable_unsent().map(|run| run.id);
    for (index, (run, message_id, queue_position, turn_count, can_rollback)) in
        history.chain(queue).enumerate()
    {
        let index = window.map_or(0, |w| w.visible_start) + index;
        let slice = match window {
            Some(window) if queue_position.is_none() => {
                let Some(slice) = window.runs.get(&run.id) else {
                    continue;
                };
                Some(slice)
            }
            Some(window) if !window.latest => continue,
            _ => None,
        };
        let mut projected_run = json!({
            "id": run.id, "threadId": thread.id, "ordinal": index + 1,
            "providerInstanceId": run.model.instance_id,
            "modelSelection": ice::provider::catalog_model_config(catalogs,&run.model,&run.options),
            "runtimeMode":run.options.permissions, "interactionMode":run.options.interaction_mode, "error":run.error,
            "providerThreadId": run.provider_thread_id, "providerTurnId": run.provider_turn_id, "userMessageId": message_id,
            "rootNodeId": null, "activeAttemptId": null, "status": if queue_position.is_some() {json!("queued")} else {json!(run.status)},
            "queuePosition":queue_position, "queueHeld":false,
            "icePendingQuestions":run.questions, "icePendingApprovals":run.approvals,
            "iceContextUsage":run.context_usage,
            "iceEditablePrompt":queue_position.is_none() && thread.can_edit_history() && run.has_editable_prompt(),
            "iceCanRollback":can_rollback,
            "requestedAt": run.requested_at, "startedAt": run.started_at,
            "completedAt": run.completed_at, "checkpointId": null, "contextHandoffId": null,
        });
        if let Some(count) = turn_count {
            projected_run["iceDiffTurnCount"] = json!(count);
        }
        if run.stop_requested && run.status.is_active() {
            projected_run["iceStopRequested"] = json!(true);
        }
        if let Some(wait) = run.provider_wait {
            projected_run["iceProviderWait"] = json!(wait);
        }
        if let Some(failure) = run.provider_failure {
            projected_run["iceProviderFailure"] = json!(failure);
            projected_run["iceCanRetryUnsent"] = json!(retryable == Some(run.id));
        }
        if let Some(position) = queue_position {
            let queued = &thread.queued[position - 1];
            projected_run["queueHeld"] = json!(queued.hold.is_some() || thread.metadata.queue_held);
            if let Some(reason) = queued.hold {
                projected_run["iceQueueHoldReason"] = json!(reason);
            }
            projected_run["freshContext"] = json!(queued.fresh_context);
            if let Some(target) = run.steer_when_ready_run_id {
                projected_run["steerWhenReadyRunId"] = json!(target);
            }
        }
        runs.push(projected_run);
        let timeline = if queue_position.is_some() {
            run.timeline()
        } else {
            run.chat_timeline()
        };
        let range = slice.cloned().unwrap_or(0..timeline.len());
        let include_requests = range.end == timeline.len();
        for entry in timeline.into_iter().skip(range.start).take(range.len()) {
            let (message, intent, attachments) = match entry {
                TimelineEntry::Prompt => (MessageView { id: run.message_id.clone(), text: &run.prompt,
                    created_at:&run.requested_at, updated_at:&run.requested_at, role:"user", streaming:false },
                    if queue_position.is_some() { "queued_turn" } else { "turn_start" }, run.attachments.as_slice()),
                TimelineEntry::Steer(m) => (MessageView {id:m.id.clone(), text:&m.text, created_at:&m.created_at,
                    updated_at:&m.created_at, role:"user", streaming:false},
                    if m.id == message_id { "turn_start" } else { "steer" }, m.attachments.as_slice()),
                TimelineEntry::Reply(m) => (MessageView {id:m.id.to_string(), text:&m.text, created_at:&m.created_at,
                    updated_at:&m.updated_at, role:"assistant", streaming:run.status.is_active() && run.items.last().is_some_and(|i| matches!(i,ice::orchestration::RunItem::Reply(id) if *id == m.id))}, "", &[][..]),
                TimelineEntry::Activity(activity) => {
                    let item_id = format!("{}:{}",run.id,activity.id);
                    let mut item = activity_item(activity, &driver_kind(&run.model.instance_id, catalogs), preview);
                    if preview {
                        history::preview_item(&mut item);
                    }
                    let ordinal = turns.len();
                    let base = json!({"id":item_id, "threadId":thread.id,"runId":run.id,"nodeId":null,"providerThreadId":run.provider_thread_id,
                        "providerTurnId":run.provider_turn_id,"nativeItemRef":null,"parentItemId":null,"ordinal":ordinal,
                        "status":activity.status,"title":activity.title,"startedAt":run.started_at,"completedAt":run.completed_at,
                        "updatedAt":run.completed_at.as_ref().unwrap_or(&thread.updated_at), "iceKind":activity.kind});
                    item.as_object_mut().expect("activity object").extend(base.as_object().expect("turn fields").clone());
                    if preview {
                        history::preview_field(&mut item, "title", history::DETAIL_LIMIT);
                    }
                    visible.push(json!({"position":visible.len(),"visibility":"local","sourceThreadId":thread.id,"sourceItemId":item_id,"item":item}));
                    turns.push(item);
                    continue;
                }
                TimelineEntry::Subagent(task_id) => {
                    let item_id = format!("{}:subagent:{task_id}", run.id);
                    let subagent_id = task_id.to_string();
                    let ordinal = turns.len();
                    let task = workspace.and_then(|ws| ws.delegated_tasks.get(&task_id));
                    let child = task.and_then(|task| workspace?.threads.summary(&task.child_thread));
                    let child_run = child.and_then(|child| child.runs.last());
                    let model = child_run
                        .map(|r| &r.model)
                        .or_else(|| child.map(|c| &c.model))
                        .unwrap_or(&run.model);
                    let model_options = child_run
                        .map(|r| &r.options)
                        .or_else(|| child.and_then(|c| c.metadata.model_options.as_ref()))
                        .cloned()
                        .unwrap_or_default();
                    let provider_instance_id = provider_instance_slug(&model.instance_id);
                    let driver = driver_kind(&model.instance_id, catalogs);
                    let status = if task.is_some_and(|t| t.cancelled) {
                        "interrupted"
                    } else {
                        turn_item_status(child_run.map(|r| r.status))
                    };
                    let started_at = child_run
                        .and_then(|r| r.started_at.as_ref())
                        .or_else(|| child_run.map(|r| &r.requested_at));
                    let completed_at = child_run.and_then(|r| r.completed_at.as_ref());
                    let updated_at = completed_at
                        .or_else(|| child.map(|c| &c.updated_at))
                        .unwrap_or(&thread.updated_at);
                    let prompt = child_run
                        .or_else(|| child.and_then(|c| c.runs.first()))
                        .map(|r| r.prompt.as_str())
                        .unwrap_or_default();
                    let result = child_run.and_then(|r| {
                        r.replies
                            .last()
                            .map(|reply| reply.text.as_str())
                            .filter(|text| !text.trim().is_empty())
                            .or(r.error.as_deref())
                    });
                    let child_thread_id = child.map(|c| c.id.as_str());
                    let title = child.map(|c| c.title.as_str());
                    let mut item = json!({
                        "id": item_id, "threadId": thread.id, "runId": run.id, "nodeId": null,
                        "providerThreadId": run.provider_thread_id, "providerTurnId": run.provider_turn_id,
                        "nativeItemRef": null, "parentItemId": null, "ordinal": ordinal,
                        "type": "subagent", "subagentId": subagent_id, "taskId": task_id,
                        "origin": "app_owned", "driver": driver, "providerInstanceId": provider_instance_id,
                        "childThreadId": child_thread_id,
                        "prompt": prompt, "result": result,
                        "status": status,
                        "title": title,
                        "error": child_run.and_then(|r| r.error.as_ref()),
                        "startedAt": started_at, "completedAt": completed_at,
                        "updatedAt": updated_at,
                    });
                    if preview {
                        history::preview_item(&mut item);
                    }
                    if seen_subagents.insert(task_id) {
                        subagents.push(json!({
                            "id": task_id.to_string(),
                            "threadId": thread.id,
                            "runId": run.id,
                            "parentNodeId": run.id.to_string(),
                            "origin": "app_owned",
                            "createdBy": "agent",
                            "driver": driver,
                            "providerInstanceId": provider_instance_id,
                            "providerThreadId": child.and_then(|c| c.native_id.as_deref()),
                            "childThreadId": child_thread_id,
                            "nativeTaskRef": null,
                            "prompt": item["prompt"],
                            "title": title,
                            "model": model.model,
                            "modelSelection": ice::provider::catalog_model_config(catalogs, model, &model_options),
                            "status": status,
                            "result": item["result"],
                            "startedAt": started_at,
                            "completedAt": completed_at,
                            "updatedAt": updated_at,
                        }));
                    }
                    visible.push(json!({"position":visible.len(),"visibility":"local","sourceThreadId":thread.id,"sourceItemId":item_id,"item":item}));
                    turns.push(item);
                    continue;
                }
            };
            let attachments: Vec<_> = attachments.iter().map(attachment).collect();
            let id = &message.id;
            let delegated_completion = if matches!(entry, TimelineEntry::Prompt) {
                run.delegated_task_completion_id().map(|task_id| {
                    let parent_run_id = Uuid::parse_str(task_id)
                        .ok()
                        .and_then(|id| workspace.and_then(|ws| ws.delegated_tasks.get(&id)))
                        .map_or(run.id, |task| task.parent_run);
                    json!({
                        "parentRunId": parent_run_id,
                        "generation": 1,
                        "taskIds": [task_id],
                    })
                })
            } else {
                None
            };
            let is_user = message.role == "user";
            let actor = if is_user && delegated_completion.is_none() {
                "user"
            } else {
                "agent"
            };
            let source = if delegated_completion.is_some() {
                "server"
            } else if is_user {
                "web"
            } else {
                "provider"
            };
            let item_id = format!("message:{id}");
            let (text, context) = if is_user {
                ice::prompt_context::to_wire(message.text)
            } else {
                (std::borrow::Cow::Borrowed(message.text), None)
            };
            let ordinal = turns.len();
            let mut projected_message = json!({
                "id": id, "threadId": thread.id, "runId": run.id, "nodeId": null,
                "role": message.role, "text": text, "attachments": attachments,
                "createdBy": actor, "creationSource": source, "streaming": message.streaming,
                "createdAt": message.created_at, "updatedAt": message.updated_at,
            });
            if let Some(completion) = delegated_completion {
                projected_message["delegatedCompletion"] = completion;
            }
            if let TimelineEntry::Steer(steer) = entry
                && let Some(receipt) = steer.receipt
            {
                projected_message["iceSteerReceipt"] = json!(receipt);
            }
            if let Some(snapshot) = &context {
                projected_message["context"] = snapshot.clone();
            }
            if preview {
                history::preview_field(&mut projected_message, "text", history::MESSAGE_LIMIT);
            }
            messages.push(projected_message);
            let mut item = json!({
                "id": item_id, "threadId": thread.id, "runId": run.id, "nodeId": null,
                "providerThreadId": null, "providerTurnId": null, "nativeItemRef": null,
                "parentItemId": null, "ordinal": ordinal,
                "status": if message.streaming { "running" } else { "completed" },
                "title": null, "type": if is_user { "user_message" } else { "assistant_message" },
                "messageId": id, "text": text, "attachments": attachments,
                "startedAt": message.created_at,
                "completedAt": (!message.streaming).then_some(message.updated_at),
                "updatedAt": message.updated_at,
            });
            if is_user {
                if let Some(snapshot) = context {
                    item["context"] = snapshot;
                }
                item["inputIntent"] = json!(intent);
                if let TimelineEntry::Steer(steer) = entry
                    && let Some(receipt) = steer.receipt
                {
                    item["iceSteerReceipt"] = json!(receipt);
                }
                item["createdBy"] = json!(actor);
                item["creationSource"] = json!(source);
            } else {
                item["streaming"] = json!(message.streaming);
            }
            if preview {
                history::preview_field(&mut item, "text", history::MESSAGE_LIMIT);
            }
            turns.push(item.clone());
            if queue_position.is_none() {
                visible.push(json!({
                    "position": visible.len(), "visibility": "local", "sourceThreadId": thread.id,
                    "sourceItemId": item_id, "item": item,
                }));
            }
        }
        if !include_requests {
            continue;
        }
        if queue_position.is_none() && (!run.approvals.is_empty() || !run.questions.is_empty()) {
            pending_requests(thread, run, &mut requests, &mut turns, &mut visible);
        }
        for request in &run.secret_requests {
            let ordinal = turns.len();
            let label = request.label.trim();
            let mut item = json!({
                "id":request.id,"threadId":thread.id,"runId":run.id,"nodeId":null,
                "providerThreadId":null,"providerTurnId":null,"nativeItemRef":null,
                "parentItemId":null,"ordinal":ordinal,"title":null,
                "type":"secret_request","label":if label.is_empty() { "Secret" } else { label },"reason":request.reason,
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
        for request in &run.link_requests {
            let ordinal = turns.len();
            let mut item = json!({
                "id": request.id, "threadId": thread.id, "runId": run.id, "nodeId": null,
                "providerThreadId": null, "providerTurnId": null, "nativeItemRef": null,
                "parentItemId": null, "ordinal": ordinal, "title": null,
                "type": "link_request",
                "reason": request.reason,
                "linkStatus": request.status,
                "status": if request.status == LinkRequestStatus::Pending { "running" } else { "completed" },
                "startedAt": request.created_at, "completedAt": run.completed_at,
                "updatedAt": thread.updated_at,
            });
            if let Some(url) = request
                .url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                item["url"] = json!(url);
            }
            if let Some(env_id) = request
                .environment_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                item["environmentId"] = json!(env_id);
            }
            if let Some(hint) = &request.hint {
                item["hint"] = json!(hint);
            }
            if let Some(access) = request
                .requested_access
                .as_deref()
                .filter(|a| valid_link_access(a))
            {
                item["requestedAccess"] = json!(access);
            }
            if let Some(linked_id) = request
                .linked_environment_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                item["linkedEnvironmentId"] = json!(linked_id);
            }
            if let Some(linked_label) = &request.linked_label {
                item["linkedLabel"] = json!(linked_label);
            }
            if let Some(linked_access) = request
                .linked_access
                .as_deref()
                .filter(|a| valid_link_access(a))
            {
                item["linkedAccess"] = json!(linked_access);
            }
            if let Some(failure) = &request.failure {
                item["failure"] = json!(failure);
            }
            visible.push(json!({
                "position": visible.len(), "visibility": "local", "sourceThreadId": thread.id,
                "sourceItemId": request.id, "item": item,
            }));
            turns.push(item);
        }
    }
    if let Some(window) = window {
        for (index, item) in turns.iter_mut().enumerate() {
            item["ordinal"] = json!(window.offset + index);
        }
        for (index, row) in visible.iter_mut().enumerate() {
            row["position"] = json!(window.offset + index);
            row["item"]["ordinal"] = row["position"].clone();
        }
    }
    let mut projection = json!({
        "thread": thread_header(thread, catalogs),
        "iceInheritedRunCount": thread.runs.iter().take(thread.metadata.inherited_runs)
            .filter(|run| run.chat_message_id().is_some()).count(),
        "iceSubagents":thread.subagents, "runs": runs, "messages": messages, "turnItems": turns, "visibleTurnItems": visible,
        "attempts": [], "nodes": [], "subagents": subagents, "providerSessions": [],
        "providerThreads": [], "providerTurns": [], "runtimeRequests": requests, "plans": [],
        "checkpointScopes": [], "checkpoints": [], "contextHandoffs": [], "contextTransfers": [],
        "updatedAt": thread.updated_at,
    });
    let usage = window.map_or_else(|| thread.context_usage(), |w| w.index.usage.clone());
    active::project(&mut projection, thread, workspace, catalogs, usage);
    projection
}

struct MessageView<'a> {
    id: String,
    text: &'a str,
    created_at: &'a str,
    updated_at: &'a str,
    role: &'static str,
    streaming: bool,
}

fn attachment(file: &Attachment) -> Value {
    json!({"id":file.id,"name":file.name,"type":file.kind,"sizeBytes":file.bytes,
    "mimeType":file.mime_type.as_deref().unwrap_or_else(|| {
        if file.kind == ice::orchestration::AttachmentKind::Image {
            match std::path::Path::new(&file.name).extension().and_then(|e|e.to_str()).unwrap_or_default().to_ascii_lowercase().as_str() {
                "jpg" | "jpeg" => "image/jpeg", "webp" => "image/webp", "gif" => "image/gif", _ => "image/png",
            }
        } else {"application/octet-stream"}
    })})
}

fn activity_item(activity: &Activity, driver: &str, preview: bool) -> Value {
    // Limit borrowed output before json! copies it into the response.
    let detail = activity.detail.as_deref();
    let excerpt = detail
        .filter(|_| preview)
        .and_then(|text| history::excerpt(text, history::DETAIL_LIMIT));
    let detail = excerpt.as_deref().or(detail);
    let mut item = match activity.kind {
        ActivityKind::Reasoning => {
            json!({"type":"reasoning","text":detail.unwrap_or(""),
            "streaming":activity.status == ActivityStatus::Running})
        }
        ActivityKind::Command => json!({"type":"command_execution","input":activity.title}),
        ActivityKind::Edit => {
            let file_name = detail
                .and_then(|d| d.lines().next())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    let title = activity.title.trim();
                    (!title.is_empty()).then_some(title)
                })
                .unwrap_or("file");
            json!({"type":"file_change","fileName":file_name})
        }
        ActivityKind::Search if activity.title == "Search the web" => {
            json!({"type":"web_search","patterns":detail.into_iter().collect::<Vec<_>>()})
        }
        ActivityKind::Search if !activity.is_read() => {
            json!({"type":"file_search","pattern":detail.unwrap_or(&activity.title)})
        }
        ActivityKind::Compaction => {
            json!({"type":"compaction","driver":driver,"iceKind":"compaction","title":activity.title})
        }
        ActivityKind::ProviderRetry(retry) => {
            let class = match retry.reason {
                ice::orchestration::RetryReason::Http(_)
                | ice::orchestration::RetryReason::Other => "provider_error",
                _ => "transport_error",
            };
            json!({
                "type": "error",
                "failure": {
                    "class": class, "message": retry.reason.description(),
                    "code": null, "retryable": true,
                },
                "retry": {
                    "attempt": retry.attempt, "maxAttempts": retry.max_attempts,
                    "retryDelayMs": null,
                },
            })
        }
        _ => {
            let tool_name = activity.title.trim();
            json!({
                "type":"dynamic_tool",
                "toolName": (!tool_name.is_empty()).then_some(tool_name),
                "input": activity.read_paths.first().map(|p|json!({"path":p})),
            })
        }
    };
    if activity.is_read() {
        item["readPaths"] = json!(activity.read_paths);
    }
    if let Some((server, tool)) = activity.integration() {
        item["toolName"] = json!(format!("mcp__{server}__{tool}"));
        item["toolSource"] = json!({"kind":"integration","key":server,"name":server.chars().take(160).collect::<String>()});
    }
    if excerpt.is_some() {
        item["iceTruncated"] = json!(true);
        if matches!(
            item["type"].as_str(),
            Some("command_execution" | "dynamic_tool")
        ) {
            item["outputOmitted"] = json!(true);
        }
    }
    if let Some(detail) = detail {
        match item["type"].as_str() {
            Some("command_execution" | "dynamic_tool") => item["output"] = json!(detail),
            Some("file_change") => item["iceDetail"] = json!(detail),
            Some("compaction") => {
                item["summary"] = json!(detail);
                item["iceDetail"] = json!(detail);
            }
            _ => {}
        }
    }
    item
}

#[cfg(test)]
mod tests {
    use super::*;
    use ice::orchestration::{ModelSelection, QueuedRun, Run, SteeredMessage};

    #[test]
    fn provider_retry_projects_as_a_live_error_without_tool_output() {
        use ice::orchestration::{ProviderRetry, RetryReason};
        let retry = ProviderRetry {
            attempt: 2,
            max_attempts: Some(5),
            reason: RetryReason::StreamTimeout,
        };
        let activity = Activity {
            id: "retry".into(),
            kind: ActivityKind::ProviderRetry(retry),
            status: ActivityStatus::Running,
            title: "Provider retry".into(),
            detail: None,
            read_paths: vec![],
        };
        for preview in [true, false] {
            let item = activity_item(&activity, "codex", preview);
            assert_eq!(item["type"], "error");
            assert_eq!(
                item["retry"],
                json!({"attempt":2, "maxAttempts":5, "retryDelayMs":null})
            );
            assert_eq!(item["failure"]["class"], "transport_error");
            assert_eq!(item["failure"]["message"], retry.reason.description());
            assert!(item.get("toolName").is_none());
        }
    }

    #[test]
    fn shell_reports_the_actionable_request_and_classifies_a_failed_run() -> std::io::Result<()> {
        use crate::provider::registry;
        use ice::orchestration::{
            ApprovalKind, ApprovalPrompt, PendingApproval, PendingQuestion, RunStatus,
        };
        use uuid::Uuid;
        let model = ModelSelection {
            instance_id: "codex".into(),
            model: "fixture".into(),
        };
        let mut workspace = Workspace::default();
        workspace.add_project("p".into(), std::env::temp_dir(), "Project".into(), None)?;
        workspace.open_thread("t".into(), "p".into(), "Thread".into(), model.clone())?;
        let thread = workspace.thread_mut("t")?;
        let mut run = Run::new(
            model,
            Default::default(),
            "m".into(),
            "prompt".into(),
            vec![],
        );
        run.start();
        run.provider_thread_id = Some("native-thread".into());
        run.provider_turn_id = Some("native-turn".into());
        thread.native_id = run.provider_thread_id.clone();
        thread.metadata.worktree_path = Some(std::env::temp_dir());
        let approval = Uuid::new_v4();
        let question = Uuid::new_v4();
        run.approvals.push(PendingApproval {
            created_at: run.requested_at.clone(),
            id: approval,
            prompt: ApprovalPrompt {
                kind: ApprovalKind::Command,
                detail: Some("git status".into()),
                directory: None,
                reason: Some("Check changes".into()),
                can_approve: true,
            },
        });
        run.questions.push(PendingQuestion {
            created_at: run.requested_at.clone(),
            id: question,
            questions: vec![
                json!({"id":"q","header":"Question","question":"Private text",
                "options":[{"label":"Yes","description":""}]}),
            ],
            message_response: false,
        });
        thread.runs.push(run);
        let request = &thread_shell(thread, &Default::default())["pendingRuntimeRequest"];
        assert_eq!(request["kind"], "command");
        assert_eq!(request["id"], json!(approval));
        let configs = registry::with_builtins(Default::default());
        let catalogs = ProviderCatalogs::from([(
            "codex".into(),
            registry::catalog("codex", &configs["codex"]),
        )]);
        let projection = thread_projection(thread, None, &catalogs);
        let pending = &projection["runtimeRequests"][0];
        assert_eq!(pending["id"], request["id"]);
        assert_eq!(pending["status"], "pending");
        let session_id = &projection["providerSessions"][0]["id"];
        assert!(session_id.is_string());
        let live = json!({"type":"live","providerSessionId":session_id});
        assert_eq!(pending["responseCapability"], live);
        assert_eq!(projection["runtimeRequests"][1]["responseCapability"], live);
        let item = &projection["turnItems"][1];
        assert_eq!(item["type"], "approval_request");
        assert_eq!(item["requestId"], pending["id"]);
        assert_eq!(item["prompt"], "git status");
        assert_eq!(item["reason"], "Check changes");
        assert_eq!(item["options"][0]["decision"], "accept");
        assert_eq!(item["options"][1]["decision"], "decline");
        assert_eq!(projection["visibleTurnItems"][1]["item"], *item);
        thread.runs[0].approvals[0].prompt.can_approve = false;
        let restricted = thread_projection(thread, None, &Default::default());
        assert_eq!(
            restricted["turnItems"][1]["options"],
            json!([{"decision":"decline","label":"Decline"}])
        );
        thread.runs[0].approvals.clear();
        let request = &thread_shell(thread, &Default::default())["pendingRuntimeRequest"];
        assert_eq!(request["kind"], "user_input");
        assert_eq!(request["id"], json!(question));
        assert!(request.get("questions").is_none());
        assert!(
            !thread_shell(thread, &Default::default())
                .to_string()
                .contains("Private text")
        );
        let projection = thread_projection(thread, None, &Default::default());
        assert_eq!(
            projection["runtimeRequests"].as_array().map(Vec::len),
            Some(1)
        );
        assert_eq!(projection["runtimeRequests"][0]["id"], json!(question));
        assert_eq!(projection["turnItems"][1]["type"], "user_input_request");
        assert_eq!(
            projection["turnItems"][1]["questions"][0]["options"][0]["description"],
            "Yes"
        );
        assert_eq!(
            projection["runs"][0]["icePendingQuestions"][0]["questions"][0]["question"],
            "Private text"
        );
        thread.runs[0].status = RunStatus::Completed;
        thread.runs[0].questions[0].message_response = true;
        let request = &thread_shell(thread, &Default::default())["pendingRuntimeRequest"];
        assert_eq!(request["kind"], "user_input");
        assert_eq!(request["blocking"], false);
        let completed = thread_projection(thread, None, &Default::default());
        assert_eq!(
            completed["runtimeRequests"][0]["responseCapability"],
            json!({"type":"message"})
        );
        assert_eq!(completed["turnItems"][1]["responseMode"], "message");
        thread.runs[0].status = RunStatus::Failed;
        thread.runs[0].usage_limit_reached = true;
        let header = thread_shell(thread, &Default::default());
        assert!(header["pendingRuntimeRequest"].is_null());
        assert_eq!(
            thread_projection(thread, None, &Default::default())["runtimeRequests"],
            json!([])
        );
        assert_eq!(header["lastErrorClass"], "usage_limit");
        assert!(header.get("iceLastProviderFailure").is_none());

        use ice::provider::failure::{FailureCode, FailureStage, ProviderFailure};
        thread.begin("retry".into(), "Keep this message".into(), None)?;
        let run = &mut thread.runs[1];
        let failure =
            ProviderFailure::new(FailureCode::ModelOptionsUnavailable, FailureStage::Resume);
        run.finish(RunStatus::Failed, Some(failure.to_string()));
        run.provider_failure = Some(failure);
        let header = thread_shell(thread, &Default::default());
        let projection = thread_projection(thread, None, &Default::default());
        let entry = &projection["runs"][1];
        assert_eq!(
            entry["iceProviderFailure"],
            json!({"code":"model_options_unavailable","stage":"resume"})
        );
        assert_eq!(
            entry["iceProviderFailure"],
            header["iceLastProviderFailure"]
        );
        assert_eq!(entry["error"], header["lastError"]);
        assert_eq!(entry["iceCanRetryUnsent"], true);
        thread.metadata.queue_held = true;
        let held = thread_projection(thread, None, &Default::default());
        assert_eq!(held["runs"][1]["iceCanRetryUnsent"], false);
        Ok(())
    }

    #[test]
    fn context_does_not_cross_compaction_or_native_session_boundaries() -> std::io::Result<()> {
        let mut ws = Workspace::default();
        let model = ModelSelection {
            instance_id: "codex".into(),
            model: "fixture".into(),
        };
        ws.add_project("p".into(), std::env::temp_dir(), "Project".into(), None)?;
        ws.open_thread("t".into(), "p".into(), "Thread".into(), model.clone())?;
        let thread = ws.thread_mut("t")?;
        thread.native_id = Some("session".into());
        let mut previous = Run::new(
            model.clone(),
            Default::default(),
            "first".into(),
            "One".into(),
            vec![],
        );
        previous.provider_thread_id = thread.native_id.clone();
        let usage = ice::orchestration::ContextUsage {
            used_tokens: 91,
            max_tokens: Some(100),
            ..Default::default()
        };
        previous.context_usage = Some(usage.clone());
        thread.runs.push(previous);
        let mut current = Run::new(
            model,
            Default::default(),
            "next".into(),
            "Two".into(),
            vec![],
        );
        current.provider_thread_id = thread.native_id.clone();
        thread.runs.push(current);
        assert_eq!(thread.context_usage(), Some(usage.clone()));
        thread.native_id = Some("different".into());
        assert_eq!(thread.context_usage(), None);
        thread.native_id = Some("session".into());
        thread.runs[1].prompt = "/compact".into();
        thread.runs[1].finish(RunStatus::Completed, None);
        assert_eq!(thread.context_usage(), None);
        thread.runs[1].prompt = "Two".into();
        thread.runs[1].record_activity(Activity {
            id: "compact".into(),
            kind: ActivityKind::Compaction,
            status: ActivityStatus::Completed,
            title: "Compact".into(),
            detail: None,
            read_paths: vec![],
        });
        assert_eq!(thread.context_usage(), None);
        let after = ice::orchestration::ContextUsage {
            used_tokens: 11,
            ..usage
        };
        thread.runs[1].context_usage = Some(after.clone());
        assert_eq!(thread.context_usage(), Some(after));
        thread.model.model = "another-model".into();
        assert_eq!(thread.context_usage(), None);
        Ok(())
    }

    #[test]
    fn web_timeline_preserves_steering_tool_order_and_queue() -> std::io::Result<()> {
        let mut ws = Workspace::default();
        let model = ModelSelection {
            instance_id: "codex".into(),
            model: "fixture".into(),
        };
        ws.add_project("p".into(), std::env::temp_dir(), "Project".into(), None)?;
        ws.open_thread("t".into(), "p".into(), "Thread".into(), model.clone())?;
        let thread = ws.thread_mut("t")?;
        let mut run = Run::new(
            model.clone(),
            Default::default(),
            "first".into(),
            "Original".into(),
            vec![],
        );
        run.start();
        run.record_activity(Activity {
            id: "1".into(),
            title: "cargo check".into(),
            kind: ActivityKind::Command,
            status: ActivityStatus::Completed,
            read_paths: vec![],
            detail: None,
        });
        run.record_steering(SteeredMessage {
            id: "follow".into(),
            receipt: Some(ice::orchestration::SteerReceipt::Included),
            text: "Inserted".into(),
            created_at: run.requested_at.clone(),
            attachments: vec![],
        });
        run.record_activity(Activity {
            id: "2".into(),
            title: "realontext/search".into(),
            kind: ActivityKind::Tool,
            status: ActivityStatus::Running,
            read_paths: vec![],
            detail: None,
        });
        run.update_reply("native".into(), "Reply", false);
        run.provider_wait = Some(ice::orchestration::ProviderWait {
            stage: ice::orchestration::WaitStage::Tool,
            idle_seconds: 300,
        });
        run.provider_thread_id = Some("native-thread".into());
        run.provider_turn_id = Some("native-turn".into());
        run.context_usage = Some(ice::orchestration::ContextUsage {
            used_tokens: 25785,
            max_tokens: Some(258400),
            total_processed_tokens: Some(47211),
            ..Default::default()
        });
        thread.native_id = run.provider_thread_id.clone();
        thread.runs.push(run);
        thread.queued.push(QueuedRun {
            hold: None,
            run: Run::new(
                model,
                Default::default(),
                "queued".into(),
                "Later".into(),
                vec![],
            ),
            fresh_context: false,
        });
        use crate::provider::registry;
        let configs = registry::with_builtins(Default::default());
        let catalogs = ProviderCatalogs::from([(
            "codex".into(),
            registry::catalog("codex", &configs["codex"]),
        )]);
        thread.queued[0].run.steer_when_ready_run_id = Some(thread.runs[0].id);
        let projection = thread_projection(&ws.threads["t"], Some(&ws), &catalogs);
        let active = &projection["runs"][0];
        assert_eq!(projection["runs"][1]["steerWhenReadyRunId"], active["id"]);
        assert!(active["activeAttemptId"].is_string());
        assert_eq!(
            projection["providerTurns"][0]["runAttemptId"],
            active["activeAttemptId"]
        );
        assert_eq!(projection["providerTurns"][0]["status"], "running");
        let usage = json!({"usedTokens":25785,"maxTokens":258400,"totalProcessedTokens":47211});
        assert_eq!(active["iceContextUsage"], usage);
        assert_eq!(projection["providerThreads"][0]["contextUsage"], usage);
        assert!(projection["runs"][1]["iceContextUsage"].is_null());
        assert_eq!(
            projection["providerThreads"][0]["providerSessionId"],
            projection["providerSessions"][0]["id"]
        );
        let turns = &projection["providerSessions"][0]["capabilities"]["turns"];
        assert_eq!(turns["supportsActiveSteering"], true);
        assert_eq!(turns["activeSteeringDuringCompaction"], true);
        let items = projection["visibleTurnItems"].as_array().expect("timeline");
        let types: Vec<_> = items.iter().map(|v| v["item"]["type"].as_str()).collect();
        assert_eq!(
            types,
            [
                "user_message",
                "command_execution",
                "user_message",
                "dynamic_tool",
                "assistant_message"
            ]
            .map(Some)
        );
        assert_eq!(items[2]["item"]["inputIntent"], "steer");
        assert_eq!(
            active["iceProviderWait"],
            json!({"stage":"tool","idleSeconds":300})
        );
        assert_eq!(items[2]["item"]["iceSteerReceipt"], "included");
        assert_eq!(projection["messages"][1]["iceSteerReceipt"], "included");
        assert_eq!(items[3]["item"]["toolSource"]["name"], "realontext");
        assert_eq!(items[3]["item"]["status"], "running");
        assert_eq!(projection["runs"][1]["status"], "queued");
        assert_eq!(projection["runs"][1]["queuePosition"], 1);
        assert_eq!(projection["turnItems"][5]["inputIntent"], "queued_turn");
        assert_eq!(projection["messages"][3]["text"], "Later");
        let snapshot = ice::prompt_context::Reference::terminal(
            "term-1",
            "shell",
            2,
            3,
            "cargo test\nok".into(),
        );
        let prompt = ice::prompt_context::compose("check", &[snapshot]);
        let thread = ws.thread_mut("t")?;
        thread.runs[0].prompt = prompt.clone();
        thread.runs[0].steering[0].text = prompt.clone();
        thread.queued[0].run.prompt = prompt.clone();
        let contextual = thread_projection(&ws.threads["t"], Some(&ws), &catalogs);
        for item in [
            &contextual["messages"][0],
            &contextual["messages"][1],
            &contextual["messages"][3],
            &contextual["visibleTurnItems"][2]["item"],
            &contextual["turnItems"][5],
        ] {
            assert_eq!(item["context"]["records"][0]["text"], "cargo test\nok");
            let text = item["text"]
                .as_str()
                .ok_or_else(|| std::io::Error::other("missing prompt"))?;
            assert!(!text.contains("?snapshot="));
            assert_eq!(
                ice::prompt_context::from_wire(text.to_owned(), item.get("context"))?,
                prompt
            );
        }
        let thread = ws.thread_mut("t")?;
        thread.runs[0].stop_requested = true;
        thread.metadata.queue_held = true;
        let stopping = thread_projection(&ws.threads["t"], Some(&ws), &catalogs);
        assert_eq!(stopping["runs"][0]["iceStopRequested"], true);
        assert_eq!(stopping["runs"][1]["queueHeld"], true);
        assert!(stopping["runs"][0]["activeAttemptId"].is_null());
        ws.thread_mut("t")?.runs[0].finish(RunStatus::Completed, None);
        let idle = thread_projection(&ws.threads["t"], Some(&ws), &catalogs);
        assert!(idle["runs"][0].get("iceStopRequested").is_none());
        assert!(idle["runs"][0].get("iceProviderWait").is_none());
        assert_eq!(idle["providerSessions"], json!([]));
        assert_eq!(idle["providerTurns"], json!([]));
        let provider = &idle["providerThreads"][0];
        assert_eq!(provider["id"], "native-thread");
        assert_eq!(provider["status"], "idle");
        assert_eq!(provider["providerSessionId"], Value::Null);
        assert_eq!(provider["contextUsage"], usage);
        assert_eq!(provider["supportsManualCompaction"], true);
        ws.thread_mut("t")?.native_id = Some("new-session".into());
        let changed = thread_projection(&ws.threads["t"], Some(&ws), &catalogs);
        assert!(changed["providerThreads"][0]["contextUsage"].is_null());
        Ok(())
    }

    #[test]
    fn subagent_projection_uses_child_status_and_timestamps() -> std::io::Result<()> {
        use ice::orchestration::{DelegatedTask, RunStatus};
        use uuid::Uuid;

        let mut ws = Workspace::default();
        let model = ModelSelection {
            instance_id: "codex".into(),
            model: "fixture".into(),
        };
        ws.add_project("p".into(), std::env::temp_dir(), "Project".into(), None)?;
        ws.open_thread("parent".into(), "p".into(), "Parent".into(), model.clone())?;
        ws.open_thread(
            "child".into(),
            "p".into(),
            "Child task".into(),
            model.clone(),
        )?;
        let task_id = Uuid::new_v4();
        let mut parent_run = Run::new(
            model.clone(),
            Default::default(),
            "m1".into(),
            "Go".into(),
            vec![],
        );
        parent_run.start();
        parent_run.record_subagent(task_id);
        parent_run.finish(RunStatus::Completed, None);
        let parent_run_id = parent_run.id;
        ws.thread_mut("parent")?.runs.push(parent_run);

        let mut child_run = Run::new(
            model,
            Default::default(),
            "c1".into(),
            "Do work".into(),
            vec![],
        );
        child_run.start();
        child_run.finish(RunStatus::Failed, Some("503 upstream failed".into()));
        ws.thread_mut("child")?.runs.push(child_run);

        ws.delegated_tasks.insert(
            task_id,
            DelegatedTask {
                id: task_id,
                parent_thread: "parent".into(),
                parent_run: parent_run_id,
                child_thread: "child".into(),
                wake_parent: true,
                cancelled: false,
                acknowledged: false,
                delivered: false,
            },
        );
        let parent = &ws.threads["parent"];
        let projection = thread_projection(parent, Some(&ws), &Default::default());
        let subagent = projection["visibleTurnItems"]
            .as_array()
            .ok_or_else(|| std::io::Error::other("missing visibleTurnItems"))?
            .iter()
            .find(|v| v["item"]["type"] == "subagent")
            .ok_or_else(|| std::io::Error::other("missing subagent item"))?;
        assert_eq!(subagent["item"]["subagentId"], task_id.to_string());
        assert_eq!(subagent["item"]["origin"], "app_owned");
        assert_eq!(subagent["item"]["driver"], "codex");
        assert_eq!(subagent["item"]["providerInstanceId"], "codex");
        assert_eq!(subagent["item"]["childThreadId"], "child");
        assert_eq!(subagent["item"]["prompt"], "Do work");
        assert_eq!(subagent["item"]["result"], "503 upstream failed");
        assert_eq!(subagent["item"]["status"], "failed");
        assert_eq!(subagent["item"]["title"], "Child task");
        assert_eq!(subagent["item"]["error"], "503 upstream failed");
        assert_eq!(projection["subagents"][0]["id"], task_id.to_string());
        assert_eq!(projection["subagents"][0]["status"], "failed");

        // Starting child run maps to V2 TurnItemStatus "pending" rather than invalid "starting".
        ws.thread_mut("child")?.runs[0].status = RunStatus::Starting;
        let starting_projection =
            thread_projection(&ws.threads["parent"], Some(&ws), &Default::default());
        let starting_item = starting_projection["turnItems"]
            .as_array()
            .ok_or_else(|| std::io::Error::other("missing turnItems"))?
            .iter()
            .find(|v| v["type"] == "subagent")
            .ok_or_else(|| std::io::Error::other("missing starting subagent"))?;
        assert_eq!(starting_item["status"], "pending");
        Ok(())
    }

    #[test]
    fn queued_delegated_completion_marks_message_for_queue_exclusion() -> std::io::Result<()> {
        use ice::orchestration::DelegatedTask;

        let mut ws = Workspace::default();
        let model = ModelSelection {
            instance_id: "codex".into(),
            model: "fixture".into(),
        };
        ws.add_project("p".into(), std::env::temp_dir(), "Project".into(), None)?;
        ws.open_thread("parent".into(), "p".into(), "Parent".into(), model.clone())?;
        ws.open_thread(
            "child".into(),
            "p".into(),
            "Child task".into(),
            model.clone(),
        )?;
        let task_id = Uuid::new_v4();
        let mut parent_run = Run::new(
            model.clone(),
            Default::default(),
            "m1".into(),
            "Delegate".into(),
            vec![],
        );
        parent_run.start();
        let parent_run_id = parent_run.id;
        ws.thread_mut("parent")?.runs.push(parent_run);
        ws.delegated_tasks.insert(
            task_id,
            DelegatedTask {
                id: task_id,
                parent_thread: "parent".into(),
                parent_run: parent_run_id,
                child_thread: "child".into(),
                wake_parent: true,
                cancelled: false,
                acknowledged: false,
                delivered: true,
            },
        );
        let completion_id = format!("ice-task-completion:{task_id}");
        ws.thread_mut("parent")?.queued.push(QueuedRun {
            hold: None,
            run: Run::new(
                model,
                Default::default(),
                completion_id.clone(),
                "Your delegated task has ended.".into(),
                vec![],
            ),
            fresh_context: false,
        });

        let projection = thread_projection(&ws.threads["parent"], Some(&ws), &Default::default());
        let message = projection["messages"]
            .as_array()
            .ok_or_else(|| std::io::Error::other("missing messages"))?
            .iter()
            .find(|m| m["id"] == completion_id)
            .ok_or_else(|| std::io::Error::other("missing completion message"))?;
        assert_eq!(message["createdBy"], "agent");
        assert_eq!(message["creationSource"], "server");
        assert_eq!(
            message["delegatedCompletion"]["parentRunId"],
            parent_run_id.to_string()
        );
        assert_eq!(message["delegatedCompletion"]["generation"], 1);
        assert_eq!(
            message["delegatedCompletion"]["taskIds"][0],
            task_id.to_string()
        );
        // Old clients ran each completion as a new turn. Keep the raw DB record
        // while excluding the automatic prompt and its review from chat.
        let parent = ws.thread_mut("parent")?;
        parent.runs[0].finish(RunStatus::Completed, None);
        let mut wake = parent.queued.remove(0).run;
        wake.start();
        wake.update_reply("auto".into(), "Automatic review", true);
        wake.finish(RunStatus::Completed, None);
        parent.runs.push(wake);
        let view = thread_projection(parent, None, &Default::default());
        assert_eq!(view["runs"].as_array().map(Vec::len), Some(1));
        assert_eq!(view["messages"].as_array().map(Vec::len), Some(1));
        assert_eq!(
            thread_shell(parent, &Default::default())["latestRunId"],
            parent_run_id.to_string()
        );
        let legacy = &mut parent.runs[1];
        legacy.record_steering(SteeredMessage {
            id: "actual-input".into(),
            receipt: None,
            text: "User follow-up".into(),
            created_at: legacy.requested_at.clone(),
            attachments: vec![],
        });
        legacy.update_reply("answer".into(), "Answer to follow-up", true);
        let view = thread_projection(parent, None, &Default::default());
        assert_eq!(view["runs"][1]["userMessageId"], "actual-input");
        assert_eq!(view["messages"].as_array().map(Vec::len), Some(3));
        assert_eq!(view["messages"][1]["text"], "User follow-up");
        assert_eq!(view["messages"][2]["text"], "Answer to follow-up");
        assert_eq!(parent.runs[1].replies.len(), 2);
        assert!(
            ice::orchestration::message_matches(parent, "automatic review")
                .next()
                .is_none()
        );
        assert_eq!(
            ice::orchestration::message_matches(parent, "follow-up").count(),
            2
        );
        Ok(())
    }
}
