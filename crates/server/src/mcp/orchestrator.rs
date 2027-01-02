use std::{io, time::Duration};

use ice::orchestration::{ApprovalKind, DelegatedTask, InteractionMode, PermissionMode};
use ice_code_mcp::delegation::{self, ProviderTarget};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    threads,
    tools::{self, Context, Error, Result},
    worktrees,
};
use crate::orchestration::{
    delegated_status, pending_delegated, task_result_run, task_result_summary,
};

pub(super) fn completion_next(task: &DelegatedTask, run: Uuid) -> Value {
    let wait = json!({
        "threadId": task.child_thread,
        "runId": run,
        "untilDelegatedWorkSettled": true,
    });
    let status = json!({"taskId": task.id});
    Value::String(format!(
        "If you need this result, call ice_thread_wait {wait}. On timeout, repeat that wait only if still needed. \
         Handle pending approvals or questions first. Then call task_status {status} before finishing. \
         Do not sleep or poll task_status. Completion cannot reopen a finished turn."
    ))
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
        if let Some(thread) = context.optional_caller(workspace)? {
            Ok::<_, std::io::Error>((
                Some(thread.id.clone()),
                thread.project_id.clone(),
                thread.model.clone(),
                context.caller.options.clone(),
            ))
        } else {
            let project_id = workspace
                .projects
                .keys()
                .next()
                .cloned()
                .unwrap_or_default();
            let catalogs = context.service.catalog.borrow();
            let model = catalogs
                .values()
                .find(|c| c.available && !c.models.is_empty())
                .and_then(|c| {
                    c.models
                        .first()
                        .map(|m| ice::orchestration::ModelSelection {
                            instance_id: c.instance_id.clone(),
                            model: m.slug.clone(),
                        })
                })
                .unwrap_or_else(|| ice::orchestration::ModelSelection {
                    instance_id: crate::orchestration::CODEX_INSTANCE.into(),
                    model: String::new(),
                });
            Ok((None, project_id, model, context.caller.options.clone()))
        }
    })??;
    let catalogs = context.service.catalog.borrow();
    let mode = options
        .permissions
        .unwrap_or(PermissionMode::AutoAcceptEdits);
    let providers: Vec<_> = catalogs
        .values()
        .map(|catalog| {
            delegation::provider_capabilities(catalog, &model, &project_id, mode, search.as_deref())
        })
        .collect();
    Ok(json!({
        "parentThreadId":thread_id,"inheritedProviderInstanceId":model.instance_id,
        "inheritedModel":model.model,"inheritedOptions":delegation::model_config(&catalogs,&model,&options)["options"],
        "runtimeMode":options.permissions.unwrap_or(PermissionMode::AutoAcceptEdits),"interactionMode":options.interaction_mode,
        "providers":providers,
        "features":{"appOwnedSubagents":true,"asyncPolling":true,"cancellation":true,
            "batchThreadCreation":true,"threadManagement":true,"incrementalThreadRead":true,
            "scheduledTasks":true,"maxBatchThreads":20},
    }))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct Target {
    #[serde(flatten)]
    provider: ProviderTarget,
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
            let owner = task_owner(context);
            let status = context
                .service
                .cancel_task(&owner, input.task_id, |workspace| {
                    context.authorize_caller(workspace)
                })
                .map_err(task_error)?;
            Ok(json!({"taskId":input.task_id,"status":status}))
        }
        _ => Err(Error::invalid("Unknown ICE Code orchestration tool.")),
    }
}

fn task_owner(context: &Context<'_>) -> String {
    context
        .caller
        .client_id
        .as_ref()
        .map(|id| format!("peer:{id}"))
        .unwrap_or_else(|| context.caller.thread_id.clone())
}

fn target(
    context: &Context<'_>,
    selection: Option<TargetInput>,
    inherited_model: &ice::orchestration::ModelSelection,
    inherited_project: &str,
    requested: Option<PermissionMode>,
) -> Result<(Option<String>, threads::ModelConfig, PermissionMode)> {
    let target: Target = match selection {
        Some(TargetInput::Object(target)) => target,
        Some(TargetInput::Json(json)) => {
            serde_json::from_str(&json).map_err(|error| Error::invalid(error.to_string()))?
        }
        None => Target::default(),
    };
    if target
        .environment_id
        .is_some_and(|id| id != context.service.environment().id)
    {
        return Err(Error::denied("The requested environment is not linked."));
    }
    let catalogs = context.service.catalog.borrow();
    let model = target.provider.resolve(
        &catalogs,
        inherited_model,
        &context.caller.options,
        inherited_project,
        target.project_id.as_deref().unwrap_or(inherited_project),
    )?;
    let catalog = catalogs.get(&model.selection.instance_id).ok_or_else(|| {
        Error::code(
            "provider_unavailable",
            "The target instance is unavailable.",
        )
    })?;
    let parent = context
        .caller
        .options
        .permissions
        .unwrap_or(PermissionMode::AutoAcceptEdits);
    let runtime = delegation::runtime_mode(catalog.driver, parent, requested)?;
    Ok((target.project_id, model, runtime))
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
    let (parent, fallback_project, fallback_model, exists) =
        context.service.read(|workspace| -> io::Result<_> {
            let parent = context.optional_caller(workspace)?.cloned();
            let fallback_project = if parent.is_none() && workspace.projects.len() == 1 {
                workspace.projects.keys().next().cloned()
            } else {
                None
            };
            let fallback_model = if parent.is_none() {
                let catalogs = context.service.catalog.borrow();
                catalogs
                    .values()
                    .find(|c| c.available && !c.models.is_empty())
                    .and_then(|c| {
                        c.models
                            .first()
                            .map(|m| ice::orchestration::ModelSelection {
                                instance_id: c.instance_id.clone(),
                                model: m.slug.clone(),
                            })
                    })
            } else {
                None
            };
            Ok((
                parent,
                fallback_project,
                fallback_model,
                workspace.delegated_tasks.contains_key(&task_id),
            ))
        })??;
    let wait = matches!(input.mode, Some(Mode::Wait));
    if !exists {
        let base_project = parent
            .as_ref()
            .map(|p| p.project_id.clone())
            .or(fallback_project)
            .unwrap_or_default();
        let base_model = parent
            .as_ref()
            .map(|p| p.model.clone())
            .or(fallback_model)
            .unwrap_or_else(|| ice::orchestration::ModelSelection {
                instance_id: crate::orchestration::CODEX_INSTANCE.into(),
                model: String::new(),
            });
        let (project, model, runtime) = target(
            context,
            input.target,
            &base_model,
            &base_project,
            parse_mode(input.runtime_mode)?,
        )?;
        let resolved_project = project
            .clone()
            .or_else(|| (!base_project.is_empty()).then_some(base_project.clone()));
        if parent.is_none() && resolved_project.is_none() {
            return Err(Error::invalid(
                "Specify target.projectId when delegating to a linked environment.",
            ));
        }
        let same_project = parent.as_ref().is_some_and(|p| {
            project
                .as_ref()
                .is_none_or(|project| *project == p.project_id)
        });
        if parent.is_some()
            && !same_project
            && matches!(input.isolation, None | Some(Isolation::Shared))
        {
            return Err(Error::invalid(
                "A shared delegated task uses the parent checkout.",
            ));
        }
        let strategy = match input.isolation.unwrap_or(Isolation::Shared) {
            Isolation::Worktree => {
                let base = if same_project {
                    parent
                        .as_ref()
                        .and_then(|p| p.metadata.worktree_path.as_ref())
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
            Isolation::Shared => parent
                .as_ref()
                .and_then(|p| p.metadata.worktree_path.clone())
                .map_or_else(
                    || worktrees::Strategy::Root {
                        branch: parent.as_ref().and_then(|p| p.branch.clone()),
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
        let owner = task_owner(context);
        threads::launch_for_task(
            context,
            threads::Launch {
                project_id: resolved_project,
                title,
                message: Some(prompt),
                generate_title: false,
                model_selection: Some(model),
                runtime_mode: Some(runtime),
                interaction_mode: parse_mode(input.interaction_mode)?,
                workspace_strategy: Some(strategy),
                client_request_id: Some(format!("delegate-task:{task_id}")),
                scratch: false,
                attachments: Vec::new(),
                output_schema: None,
            },
            Some(DelegatedTask {
                id: task_id,
                parent_thread: owner,
                parent_run: context.caller.run_id,
                child_thread: String::new(),
                wake_parent: !wait && !context.caller.is_peer(),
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

fn task_error(error: io::Error) -> Error {
    if error.kind() == io::ErrorKind::NotFound {
        Error::code("task_not_found", error.to_string())
    } else {
        error.into()
    }
}

fn result(
    context: &Context<'_>,
    task_id: Uuid,
    timed_out: bool,
    acknowledge: bool,
) -> Result<Value> {
    let owner = task_owner(context);
    let value = context.service.read(|workspace| -> io::Result<_> {
        context.authorize_caller(workspace)?;
        let task = workspace.delegated_tasks.get(&task_id).filter(|task| task.parent_thread == owner)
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
            "taskId":task.id,"childNodeId":Uuid::new_v5(&task.id,b"child-root"),"childThreadId":child.id,"link":context.link(&child.id, &child.title),
            "childRunId":current.id,"status":status,"workState":state,"hasPendingChildRuns":has_children,
            "latestTerminalRunId":terminal.map(|run| run.id),"latestTerminalStatus":terminal.map(|run| delegated_status(task,run)),
            "latestTerminalSummary":terminal.and_then(task_result_summary),"latestTerminalResultContextTransferId":null,
            "providerInstanceId":current.model.instance_id,"model":current.model.model,"executedModel":current.model.model,
            "options":delegation::model_config(&context.service.catalog.borrow(),&current.model,&current.options)["options"],
            "summary":finished.and_then(task_result_summary),"resultContextTransferId":null,
            "hasPendingQuestion":!current.questions.is_empty(),"pendingApproval":approval,
            "waitTimedOut":timed_out && finished.is_none(),
        });
        if finished.is_none() && task.wake_parent && approval.is_none() && current.questions.is_empty() {
            result["next"] = completion_next(task, current.id);
        }
        Ok(result)
    })?.map_err(task_error)?;
    if acknowledge && value["workState"] == "result_available" {
        context.service.edit(|workspace| {
            context.authorize_caller(workspace)?;
            if let Some(task) = workspace
                .delegated_tasks
                .get_mut(&task_id)
                .filter(|task| task.parent_thread == owner)
            {
                task.acknowledged = true;
            }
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
        let (project, model, runtime) = target(
            context,
            request.target,
            &parent.model,
            &parent.project_id,
            parse_mode(request.runtime_mode)?,
        )?;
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
        let interaction = parse_mode::<InteractionMode>(request.interaction_mode)?;
        threads::target_interaction(context, interaction)?;
        context
            .service
            .validate_options(&model.selection, &model.turn_options(Some(runtime))?)?;
        requests.push(threads::Launch {
            project_id: project,
            title,
            message: request.prompt,
            generate_title: false,
            model_selection: Some(model),
            runtime_mode: Some(runtime),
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
