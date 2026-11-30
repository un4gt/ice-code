use std::{io, time::Duration};

use serde::Deserialize;
use serde_json::{Value, json};
use t3coder_core::orchestration::{
    ApprovalKind, DelegatedTask, InteractionMode, PermissionMode, ProviderModel,
};
use uuid::Uuid;

use super::{
    threads,
    tools::{self, Context, Error, Result},
    worktrees,
};
use crate::orchestration::{
    delegated_status, pending_delegated, task_result_run, task_result_summary,
};

pub(super) const COMPLETION_NEXT: &str =
    "Completion wakes this thread. Continue other work and end your turn when none is left.";

pub(super) fn definitions() -> Vec<Value> {
    let string = json!({"type":"string"});
    let target = json!({"type":"object","properties":{
        "providerInstanceId":string,"driverKind":string,"model":string,"projectId":string,"environmentId":string,
        "options":{"type":"array","items":{"type":"object","properties":{"id":string,"value":{}},"required":["id","value"]}}
    }});
    let runtime =
        json!({"enum":["inherit","approval-required","auto-accept-edits","auto","full-access"]});
    let interaction = json!({"enum":["inherit","default","plan"]});
    vec![
        tools::definition(
            "orchestrator_capabilities",
            "Inspect inherited provider, model and modes, plus available provider model options and orchestration features.",
            json!({"search":{"type":"string","description":"Match model ids and labels."}}),
            &[],
            true,
        ),
        tools::local_definition(
            "delegate_task",
            "Delegate a task to a child thread. Shared uses your checkout. Worktree uses a new checkout from its committed HEAD.",
            json!({"task":string,"title":string,"role":{"enum":["implementation","research","review","design","test","general"]},
            "target":target,"isolation":{"enum":["shared","worktree"]},"mode":{"enum":["async","wait"]},"timeoutMs":{"type":"number"},
            "clientRequestId":string,"runtimeMode":runtime,"interactionMode":interaction}),
            &["task"],
            false,
        ),
        tools::local_definition(
            "task_status",
            "Read a delegated task's status, summary and pending question or approval.",
            json!({"taskId":string}),
            &["taskId"],
            true,
        ),
        tools::local_definition(
            "task_cancel",
            "Cancel an active task delegated by this thread.",
            json!({"taskId":string,"reason":string,"clientRequestId":string}),
            &["taskId"],
            false,
        ),
        tools::local_definition(
            "create_threads",
            "Create one to twenty top-level threads. Omit the prompt to leave a thread idle.",
            json!({"threads":{"type":"array","minItems":1,"maxItems":20,"items":{"type":"object","properties":{
            "prompt":string,"title":string,"target":target,"runtimeMode":runtime,"interactionMode":interaction
        }}},"clientRequestId":string}),
            &["threads"],
            false,
        ),
        tools::definition(
            "ice_workflow_stop",
            "Stop a Claude workflow by its coordinator ID.",
            json!({"threadId":string,"subagentId":string}),
            &["threadId", "subagentId"],
            false,
        ),
    ]
}

#[derive(Deserialize)]
struct Capabilities {
    search: Option<String>,
}

pub(super) fn capabilities(context: &Context<'_>, arguments: Value) -> Result<Value> {
    let input: Capabilities = tools::decode(arguments)?;
    let search = input
        .search
        .as_deref()
        .map(|search| tools::text(search, "search", 200))
        .transpose()?
        .map(str::to_lowercase);
    let (thread_id, project_id, model, options) = context.service.read(|workspace| {
        let thread = context.active_caller(workspace)?;
        Ok::<_, std::io::Error>((
            thread.id.clone(),
            thread.project_id.clone(),
            thread.model.clone(),
            context.caller.options.clone(),
        ))
    })??;
    let catalogs = context.service.catalog.borrow();
    let modes = modes_below(
        options
            .permissions
            .unwrap_or(PermissionMode::AutoAcceptEdits),
    );
    let providers: Vec<_> = catalogs.values().filter(|catalog| catalog.available && catalog.enabled_for(Some(&project_id))).map(|catalog| {
        let same_instance = catalog.instance_id == model.instance_id;
        let mut models: Vec<_> = catalog.models.iter().filter(|entry| {
            search.as_ref().is_none_or(|search| {
                entry.slug.to_lowercase().contains(search) || entry.name.to_lowercase().contains(search)
            })
        }).collect();
        let limit = if search.is_some() { 25 } else { 8 };
        if search.is_none() {
            models.sort_by_key(|entry| (!same_instance || entry.slug != model.model, !entry.is_default));
        }
        let omitted = models.len().saturating_sub(limit);
        models.truncate(limit);
        json!({"providerInstanceId":catalog.instance_id,"driverKind":catalog.driver.driver_kind(),
            "displayName":catalog.display_name,"models":models.into_iter().map(describe_model).collect::<Vec<_>>(),
            "omittedModels":omitted,"runtimeModes":modes,"canRunChildTask":same_instance,
            "canRunCrossProviderChildTask":false,"constraints":[]})
    }).collect();
    Ok(json!({
        "parentThreadId":thread_id,"inheritedProviderInstanceId":model.instance_id,
        "inheritedModel":model.model,"inheritedOptions":threads::model_config(&model,&options)["options"],
        "runtimeMode":options.permissions.unwrap_or(PermissionMode::AutoAcceptEdits),"interactionMode":options.interaction_mode,
        "providers":providers,
        "features":{"appOwnedSubagents":true,"asyncPolling":true,"cancellation":true,
            "batchThreadCreation":true,"threadManagement":true,"incrementalThreadRead":true,
            "scheduledTasks":true,"maxBatchThreads":20},
    }))
}

fn modes_below(mode: PermissionMode) -> &'static [PermissionMode] {
    let modes = &[
        PermissionMode::Supervised,
        PermissionMode::AutoAcceptEdits,
        PermissionMode::Auto,
        PermissionMode::FullAccess,
    ];
    let count = modes
        .iter()
        .position(|candidate| *candidate == mode)
        .expect("declared permission mode");
    &modes[..=count]
}

fn describe_model(model: &ProviderModel) -> Value {
    let mut options = Vec::new();
    if !model.reasoning_efforts.is_empty() {
        let mut effort = json!({"id":"reasoningEffort","values":model.reasoning_efforts});
        if let Some(default) = &model.default_reasoning_effort {
            effort["default"] = json!(default);
        }
        options.push(effort);
    }
    if model.supports_fast {
        options.push(json!({"id":"fastMode","values":[true,false],"default":false}));
    }
    let mut output = json!({"id":model.slug});
    if model.name != model.slug {
        output["label"] = json!(model.name);
    }
    if !options.is_empty() {
        output["options"] = json!(options);
    }
    output
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Target {
    provider_instance_id: Option<String>,
    driver_kind: Option<String>,
    model: Option<String>,
    options: Option<TargetOptions>,
    project_id: Option<String>,
    environment_id: Option<Uuid>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum TargetInput {
    Object(Target),
    Json(String),
}

#[derive(Deserialize)]
#[serde(untagged)]
enum TargetOptions {
    Selections(Vec<Value>),
    Values(std::collections::BTreeMap<String, Value>),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Delegate {
    task: String,
    title: Option<String>,
    role: Option<String>,
    target: Option<TargetInput>,
    isolation: Option<Isolation>,
    mode: Option<Mode>,
    timeout_ms: Option<f64>,
    client_request_id: Option<String>,
    runtime_mode: Option<String>,
    interaction_mode: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Isolation {
    Shared,
    Worktree,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Async,
    Wait,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TaskRequest {
    task_id: Uuid,
    reason: Option<String>,
    client_request_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Batch {
    threads: Vec<BatchThread>,
    client_request_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BatchThread {
    prompt: Option<String>,
    title: Option<String>,
    target: Option<TargetInput>,
    runtime_mode: Option<String>,
    interaction_mode: Option<String>,
}

pub(super) async fn call(context: &Context<'_>, name: &str, arguments: Value) -> Result<Value> {
    match name {
        "orchestrator_capabilities" => capabilities(context, arguments),
        "delegate_task" => delegate(context, tools::decode(arguments)?).await,
        "create_threads" => create_threads(context, tools::decode(arguments)?).await,
        "task_status" => {
            let input: TaskRequest = tools::decode(arguments)?;
            result(context, input.task_id, false, true)
        }
        "task_cancel" => {
            let input: TaskRequest = tools::decode(arguments)?;
            if input
                .reason
                .as_deref()
                .is_some_and(|reason| reason.encode_utf16().count() > 2_000)
            {
                return Err(Error::invalid("reason accepts at most 2000 characters"));
            }
            threads::command_id(context, "cancel", input.client_request_id.as_deref())?;
            let status = context.service.cancel_task(
                &context.caller.thread_id,
                input.task_id,
                |workspace| context.active_caller(workspace).map(|_| ()),
            )?;
            Ok(json!({"taskId":input.task_id,"status":status}))
        }
        "ice_workflow_stop" => Err(Error::denied(
            "The target provider does not support Claude workflow control.",
        )),
        _ => Err(Error::invalid("Unknown Ice Code orchestration tool.")),
    }
}

fn target(
    context: &Context<'_>,
    selection: Option<TargetInput>,
    inherited: &t3coder_core::orchestration::Thread,
) -> Result<(Option<String>, Option<threads::ModelConfig>)> {
    let target: Target = match selection {
        Some(TargetInput::Object(target)) => target,
        Some(TargetInput::Json(json)) => {
            serde_json::from_str(&json).map_err(|error| Error::invalid(error.to_string()))?
        }
        None => return Ok((None, None)),
    };
    if target
        .environment_id
        .is_some_and(|id| id != context.service.environment().id)
    {
        return Err(Error::denied("The requested environment is not linked."));
    }
    let catalogs = context.service.catalog.borrow();
    if target.driver_kind.as_deref().is_some_and(|driver| {
        catalogs
            .get(&inherited.model.instance_id)
            .is_none_or(|catalog| driver != catalog.driver.driver_kind())
    }) || target
        .provider_instance_id
        .as_deref()
        .is_some_and(|instance| instance != inherited.model.instance_id)
    {
        return Err(Error::code(
            "provider_unavailable",
            "The requested provider is unavailable.",
        ));
    }
    let model = if target.model.is_some() || target.options.is_some() {
        let model = target.model.as_deref().unwrap_or(&inherited.model.model);
        let options = match target.options {
            Some(TargetOptions::Selections(options)) => options,
            Some(TargetOptions::Values(options)) => options
                .into_iter()
                .map(|(id, value)| json!({"id":id,"value":value}))
                .collect(),
            None if model == inherited.model.model => {
                let defaults = threads::defaults(inherited);
                threads::model_config(&inherited.model, &defaults)["options"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            }
            None => Vec::new(),
        };
        Some(tools::decode(
            json!({"instanceId":inherited.model.instance_id,"model":model,"options":options}),
        )?)
    } else {
        None
    };
    Ok((target.project_id, model))
}

fn parse_mode<T: serde::de::DeserializeOwned>(value: Option<String>) -> Result<Option<T>> {
    value
        .filter(|mode| mode != "inherit")
        .map(|mode| tools::decode(Value::String(mode)))
        .transpose()
}

async fn delegate(context: &Context<'_>, input: Delegate) -> Result<Value> {
    let task = tools::text(&input.task, "task", 120_000)?;
    let role = input.role.as_deref().unwrap_or("general");
    if !matches!(
        role,
        "implementation" | "research" | "review" | "design" | "test" | "general"
    ) {
        return Err(Error::invalid("Unknown task role."));
    }
    let task_id = Uuid::parse_str(&threads::command_id(
        context,
        "delegate",
        input.client_request_id.as_deref(),
    )?)
    .map_err(io::Error::other)?;
    let (parent, exists) = context.service.read(|workspace| -> io::Result<_> {
        Ok((
            context.active_caller(workspace)?.clone(),
            workspace.delegated_tasks.contains_key(&task_id),
        ))
    })??;
    let wait = matches!(input.mode, Some(Mode::Wait));
    if !exists {
        let (project, model) = target(context, input.target, &parent)?;
        let same_project = project
            .as_ref()
            .is_none_or(|project| *project == parent.project_id);
        if !same_project && matches!(input.isolation, None | Some(Isolation::Shared)) {
            return Err(Error::invalid(
                "A shared delegated task uses the parent checkout.",
            ));
        }
        let strategy = match input.isolation.unwrap_or(Isolation::Shared) {
            Isolation::Worktree => {
                let base = if same_project {
                    parent
                        .metadata
                        .worktree_path
                        .as_ref()
                        .map(|path| {
                            let bytes = crate::local::repository::checked(
                                path,
                                &["rev-parse", "--verify", "HEAD"],
                            )?;
                            String::from_utf8(bytes)
                                .map(|sha| sha.trim().to_owned())
                                .map_err(io::Error::other)
                        })
                        .transpose()?
                        .unwrap_or("HEAD".into())
                } else {
                    "HEAD".into()
                };
                worktrees::Strategy::Worktree {
                    base_ref: base,
                    branch: None,
                    start_from_origin: Some(false),
                    repositories: None,
                }
            }
            Isolation::Shared => parent.metadata.worktree_path.clone().map_or(
                worktrees::Strategy::Root {
                    branch: parent.branch.clone(),
                },
                |path| worktrees::Strategy::ExistingWorktree {
                    worktree_path: path,
                    branch: None,
                },
            ),
        };
        let title = input
            .title
            .unwrap_or_else(|| task.chars().take(100).collect());
        let prompt = if role == "general" {
            task.to_owned()
        } else {
            format!("Act as the {role} sub-agent for this task.\n\n{task}")
        };
        threads::launch_for_task(
            context,
            threads::Launch {
                project_id: project,
                title,
                message: Some(prompt),
                generate_title: false,
                model_selection: model,
                runtime_mode: parse_mode(input.runtime_mode)?,
                interaction_mode: parse_mode(input.interaction_mode)?,
                workspace_strategy: Some(strategy),
                client_request_id: Some(format!("delegate-task:{task_id}")),
                scratch: false,
                attachments: Vec::new(),
                output_schema: None,
            },
            Some(DelegatedTask {
                id: task_id,
                parent_thread: parent.id,
                parent_run: context.caller.run_id,
                child_thread: String::new(),
                wake_parent: !wait,
                cancelled: false,
                acknowledged: false,
                delivered: false,
            }),
        )
        .await?;
    }
    if !wait {
        context.service.arm_task_wakeup(task_id)?;
        return result(context, task_id, false, true);
    }
    let max_millis = input.timeout_ms.unwrap_or(30_000.0).clamp(1.0, 45_000.0);
    let deadline = tokio::time::Instant::now() + Duration::from_secs_f64(max_millis / 1000.0);
    let mut updates = context.service.subscribe();
    loop {
        let snapshot = result(context, task_id, false, false)?;
        if snapshot["workState"] == "result_available" {
            return result(context, task_id, false, true);
        }
        if snapshot["hasPendingQuestion"] == true || !snapshot["pendingApproval"].is_null() {
            context.service.arm_task_wakeup(task_id)?;
            return Ok(snapshot);
        }
        match tokio::time::timeout_at(deadline, updates.changed()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return Err(io::Error::other(error).into()),
            Err(_) => {
                context.service.arm_task_wakeup(task_id)?;
                return result(context, task_id, true, true);
            }
        }
    }
}

fn result(
    context: &Context<'_>,
    task_id: Uuid,
    timed_out: bool,
    acknowledge: bool,
) -> Result<Value> {
    let value = context.service.read(|workspace| -> io::Result<_> {
        context.active_caller(workspace)?;
        let task = workspace.delegated_tasks.get(&task_id).filter(|task| task.parent_thread == context.caller.thread_id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "The task was not found."))?;
        let child = tools::thread(workspace, &task.child_thread)?;
        let current = child.runs.last().ok_or_else(|| io::Error::other("The child task has no run."))?;
        let finished = task_result_run(workspace, task);
        let terminal = child.runs.iter().rev().find(|run| !run.status.is_active());
        let state = if finished.is_some() { "result_available" } else if current.status.is_active() { "working" } else { "waiting_for_children" };
        let has_children = pending_delegated(workspace, &child.id);
        let approval = current.approvals.first().map(|approval| {
            let kind = match approval.prompt.kind {
                ApprovalKind::Command => "command-approval", ApprovalKind::FileChange => "file-change-approval",
                ApprovalKind::McpElicitation => "mcp-elicitation",
            };
            json!({"requestId":approval.id,"kind":kind,"runId":current.id})
        });
        let status = delegated_status(task, current);
        let mut result = json!({
            "taskId":task.id,"childNodeId":Uuid::new_v5(&task.id,b"child-root"),"childThreadId":child.id,"link":context.link(&child.id),
            "childRunId":current.id,"status":status,"workState":state,"hasPendingChildRuns":has_children,
            "latestTerminalRunId":terminal.map(|run| run.id),"latestTerminalStatus":terminal.map(|run| delegated_status(task,run)),
            "latestTerminalSummary":terminal.and_then(task_result_summary),"latestTerminalResultContextTransferId":null,
            "providerInstanceId":current.model.instance_id,"model":current.model.model,
            "options":threads::model_config(&current.model,&current.options)["options"],
            "summary":finished.and_then(task_result_summary),"resultContextTransferId":null,
            "hasPendingQuestion":!current.questions.is_empty(),"pendingApproval":approval,
            "waitTimedOut":timed_out && finished.is_none(),
        });
        if finished.is_none() && task.wake_parent && approval.is_none() && current.questions.is_empty() {
            result["next"] = json!(COMPLETION_NEXT);
        }
        Ok(result)
    })?.map_err(|error| if error.kind()==io::ErrorKind::NotFound { Error::code("task_not_found",error.to_string()) } else { error.into() })?;
    if acknowledge && value["workState"] == "result_available" {
        context.service.edit(|workspace| {
            context.active_caller(workspace)?;
            if let Some(task) = workspace
                .delegated_tasks
                .get_mut(&task_id)
                .filter(|task| task.parent_thread == context.caller.thread_id)
            {
                task.acknowledged = true;
            }
            let parent = workspace.thread_mut(&context.caller.thread_id)?;
            parent
                .queued
                .retain(|queued| queued.run.message_id != format!("ice-task-completion:{task_id}"));
            Ok(())
        })?;
    }
    Ok(value)
}

async fn create_threads(context: &Context<'_>, input: Batch) -> Result<Value> {
    if !(1..=20).contains(&input.threads.len()) {
        return Err(Error::invalid("Pass 1–20 threads."));
    }
    let parent = context
        .service
        .read(|workspace| context.active_caller(workspace).cloned())??;
    let key = threads::command_id(context, "batch", input.client_request_id.as_deref())?;
    let mut requests = Vec::new();
    for (index, request) in input.threads.into_iter().enumerate() {
        let (project, model) = target(context, request.target, &parent)?;
        let title = request.title.unwrap_or_else(|| {
            request
                .prompt
                .as_deref()
                .filter(|prompt| !prompt.trim().is_empty())
                .map_or_else(
                    || format!("{} (thread {})", parent.title, index + 1),
                    |prompt| prompt.chars().take(100).collect(),
                )
        });
        tools::text(&title, "title", 512)?;
        let runtime = parse_mode::<PermissionMode>(request.runtime_mode)?;
        let interaction = parse_mode::<InteractionMode>(request.interaction_mode)?;
        threads::target_mode(context, runtime)?;
        threads::target_interaction(context, interaction)?;
        if let Some(model) = &model {
            context
                .service
                .validate_options(&model.selection, &model.turn_options(runtime)?)?;
        }
        requests.push(threads::Launch {
            project_id: project,
            title,
            message: request.prompt,
            generate_title: false,
            model_selection: model,
            runtime_mode: runtime,
            interaction_mode: interaction,
            workspace_strategy: None,
            client_request_id: Some(format!("batch:{key}:{index}")),
            scratch: false,
            attachments: Vec::new(),
            output_schema: None,
        });
    }
    let mut results = Vec::new();
    for request in requests {
        let title = request.title.clone();
        let item = threads::launch(context, request).await?;
        results.push(json!({"threadId":item["threadId"],"link":item["link"],"runId":item["runId"],"title":title,
            "status":item["status"].as_str().unwrap_or("idle"),"createdBy":"agent","creationSource":"mcp",
            "providerInstanceId":item["modelSelection"]["instanceId"],"model":item["modelSelection"]["model"]}));
    }
    Ok(json!({"threads":results}))
}
