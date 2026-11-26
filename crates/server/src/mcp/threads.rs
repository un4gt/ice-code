use std::{cmp::Reverse, io, time::Duration};

use serde::Deserialize;
use serde_json::{Value, json};
use t3coder_core::orchestration::{
    DelegatedTask, InteractionMode, ModelSelection, ModelSpeed, PermissionMode, Run, RunStatus,
    Thread, ThreadMutation, TurnOptions,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

use super::{
    attachments,
    tools::{self, Context, Error, Result},
    worktrees,
};
pub(super) use crate::orchestration::transfer::thread_options as defaults;
use crate::orchestration::transfer::thread_permissions as permissions;
use crate::orchestration::{DeliveryMode, NewThread, Prompt, validate_output_request};

mod questions;
mod queue;
mod timeline;
mod transfer;

pub(super) fn definitions() -> Vec<Value> {
    let field = json!({"type": "string"});
    let flag = json!({"type": "boolean"});
    let int = json!({"type": "integer"});
    let model = json!({
        "type": "object",
        "properties": {"instanceId": field, "model": field, "options": {"type": "array", "items": {
            "type": "object", "properties": {"id": field, "value": {}}, "required": ["id", "value"]
        }}},
        "required": ["instanceId", "model"]
    });
    let def = tools::definition;
    let mut tools = vec![
        def(
            "ice_thread_list",
            "List threads in your project, or across projects with allProjects.",
            json!({"projectId":field,"allProjects":flag,"statuses":{"type":"array","items":field},
                   "titleContains":field,"settled":flag,"snoozed":flag,"includeSubagents":flag,
                   "cursor":int,"limit":int}),
            &[],
            true,
        ),
        def(
            "ice_thread_read",
            "Read messages or activity from a thread. Omit cursors for the newest page.",
            json!({"threadId":field,"itemId":field,"textOffset":int,
                   "view":{"enum":["messages","activity"]},"afterPosition":int,"beforePosition":int,
                   "limit":int,"runLimit":int,"maxCharsPerItem":int}),
            &["threadId"],
            true,
        ),
        def(
            "ice_thread_search",
            "Search active thread titles and messages.",
            json!({"query":field,"projectId":field,"limit":int}),
            &["query"],
            true,
        ),
        def(
            "ice_thread_update",
            "Rename a thread or regenerate its title. Omit threadId for this thread.",
            json!({"threadId":field,"action":{"enum":["rename","regenerate_title"]},
                   "title":field,"clientRequestId":field}),
            &["action"],
            false,
        ),
        def(
            "ice_thread_configure",
            "Read or change a thread's model and model options. Omit threadId for this thread.",
            json!({"threadId":field,"modelSelection":model}),
            &[],
            false,
        ),
        def(
            "ice_thread_organize",
            "Pin, snooze, settle, archive, or mark a thread unread.",
            json!({"threadId":field,"action":{"enum":["pin","unpin","snooze","unsnooze","settle",
                   "unsettle","archive","unarchive","mark_unread"]},"snoozedUntil":field}),
            &["action"],
            false,
        ),
        def(
            "ice_thread_launch",
            "Create a top-level thread in a project or Scratch. Omit the message and attachments for an idle thread.",
            json!({"projectId":field,"title":field,"message":field,"generateTitle":flag,
                   "modelSelection":model,"runtimeMode":field,"interactionMode":{"enum":["default","plan"]},
                   "workspaceStrategy":worktrees::strategy_schema(),"scratch":flag,"attachments":attachments::schema(0),
                   "clientRequestId":field,"outputSchema":{"type":"object"}}),
            &["title"],
            false,
        ),
        def(
            "ice_thread_send",
            "Send a message to a thread. Auto steers an active run, queue waits, and restart interrupts and starts again. freshContext or outputSchema requires a separate turn.",
            json!({"threadId":field,"message":field,"mode":{"enum":["auto","queue","restart","steer"]},
                   "freshContext":flag,"outputSchema":{"type":"object"},"clientRequestId":field}),
            &["threadId", "message"],
            false,
        ),
        def(
            "ice_thread_wait",
            "Wait for a thread's run, or return its current status on timeout.",
            json!({"threadId":field,"runId":field,"timeoutMs":{"type":"number"},
                   "untilDelegatedWorkSettled":flag,"untilOutput":flag}),
            &["threadId"],
            true,
        ),
        def(
            "ice_thread_interrupt",
            "Interrupt a thread's active run or check the status of a completed run.",
            json!({"threadId":field,"runId":field,"reason":field,"stop":flag,"clientRequestId":field}),
            &["threadId"],
            false,
        ),
        tools::local_definition(
            "ice_submit_output",
            "Submit a requested result as JSON text matching the output schema provided with the message.",
            json!({"json":{"type":"string","maxLength":200000}}),
            &["json"],
            true,
        ),
    ];
    tools.push(queue::definition());
    tools.push(questions::definition());
    tools.push(transfer::definition());
    tools
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct List {
    project_id: Option<String>,
    #[serde(default)]
    all_projects: bool,
    statuses: Option<Vec<String>>,
    title_contains: Option<String>,
    settled: Option<bool>,
    snoozed: Option<bool>,
    #[serde(default)]
    include_subagents: bool,
    cursor: Option<usize>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Search {
    query: String,
    project_id: Option<String>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Update {
    thread_id: Option<String>,
    action: UpdateAction,
    title: Option<String>,
    client_request_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum UpdateAction {
    Rename,
    RegenerateTitle,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Configure {
    thread_id: Option<String>,
    model_selection: Option<ModelConfig>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Organize {
    thread_id: Option<String>,
    action: OrganizeAction,
    snoozed_until: Option<String>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum OrganizeAction {
    Pin,
    Unpin,
    Snooze,
    Unsnooze,
    Settle,
    Unsettle,
    Archive,
    Unarchive,
    MarkUnread,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ModelConfig {
    #[serde(flatten)]
    pub(super) selection: ModelSelection,
    #[serde(default)]
    options: Vec<ModelOption>,
}

#[derive(Deserialize)]
struct ModelOption {
    id: String,
    value: Value,
}

impl ModelConfig {
    pub(super) fn turn_options(&self, permissions: Option<PermissionMode>) -> Result<TurnOptions> {
        let mut result = TurnOptions {
            permissions,
            ..Default::default()
        };
        for option in &self.options {
            match (option.id.as_str(), &option.value) {
                ("reasoningEffort" | "effort", Value::String(effort)) => {
                    result.reasoning_effort = Some(effort.clone())
                }
                ("fastMode", Value::Bool(fast)) => {
                    result.speed = Some(if *fast {
                        ModelSpeed::Fast
                    } else {
                        ModelSpeed::Standard
                    })
                }
                _ => {
                    return Err(Error::invalid(format!(
                        "Unsupported Codex model option: {}",
                        option.id
                    )));
                }
            }
        }
        Ok(result)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Launch {
    pub(super) project_id: Option<String>,
    pub(super) title: String,
    pub(super) message: Option<String>,
    #[serde(default)]
    pub(super) generate_title: bool,
    pub(super) model_selection: Option<ModelConfig>,
    pub(super) runtime_mode: Option<PermissionMode>,
    pub(super) interaction_mode: Option<InteractionMode>,
    pub(super) workspace_strategy: Option<worktrees::Strategy>,
    pub(super) client_request_id: Option<String>,
    #[serde(default)]
    pub(super) scratch: bool,
    #[serde(default)]
    pub(super) attachments: Vec<attachments::Reference>,
    pub(super) output_schema: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Send {
    thread_id: String,
    message: String,
    mode: Option<DeliveryMode>,
    #[serde(default)]
    fresh_context: bool,
    client_request_id: Option<String>,
    output_schema: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Wait {
    thread_id: String,
    run_id: Option<Uuid>,
    timeout_ms: Option<f64>,
    #[serde(default)]
    until_delegated_work_settled: bool,
    #[serde(default)]
    until_output: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Interrupt {
    thread_id: String,
    run_id: Option<Uuid>,
    #[serde(default)]
    stop: bool,
    reason: Option<String>,
    client_request_id: Option<String>,
}

#[derive(Deserialize)]
struct Output {
    json: String,
}

pub(super) async fn call(context: &Context<'_>, name: &str, arguments: Value) -> Result<Value> {
    match name {
        "ice_thread_list" => list(context, tools::decode(arguments)?),
        "ice_thread_read" => timeline::read(context, tools::decode(arguments)?),
        "ice_thread_search" => search(context, tools::decode(arguments)?),
        "ice_thread_update" => update(context, tools::decode(arguments)?),
        "ice_thread_configure" => configure(context, tools::decode(arguments)?),
        "ice_thread_organize" => organize(context, tools::decode(arguments)?),
        "ice_thread_launch" => launch(context, tools::decode(arguments)?).await,
        "ice_thread_send" => send(context, tools::decode(arguments)?).await,
        "ice_thread_wait" => wait(context, tools::decode(arguments)?).await,
        "ice_thread_interrupt" => interrupt(context, tools::decode(arguments)?),
        "ice_queue" => queue::call(context, tools::decode(arguments)?).await,
        "ice_pending_request" => questions::call(context, tools::decode(arguments)?),
        "ice_thread_transfer" => transfer::call(context, tools::decode(arguments)?).await,
        "ice_submit_output" => {
            let input: Output = tools::decode(arguments)?;
            let id = context.service.submit_output(
                &context.caller.thread_id,
                context.caller.run_id,
                &input.json,
                |workspace| context.active_caller(workspace).map(|_| ()),
            )?;
            Ok(json!({"runId":id}))
        }
        _ => Err(Error::invalid("Unknown Ice Code tool")),
    }
}

pub(super) fn run_status(run: &Run) -> &'static str {
    match run.status {
        RunStatus::Starting => "starting",
        RunStatus::Running if !run.approvals.is_empty() || !run.questions.is_empty() => "waiting",
        RunStatus::Running => "running",
        RunStatus::Completed => "completed",
        RunStatus::Interrupted => "interrupted",
        RunStatus::Failed => "failed",
    }
}

fn status(thread: &Thread) -> &'static str {
    thread.local_runs().last().map_or("idle", run_status)
}

pub(super) fn target_mode(
    context: &Context<'_>,
    requested: Option<PermissionMode>,
) -> Result<PermissionMode> {
    let inherited = context
        .caller
        .options
        .permissions
        .unwrap_or(PermissionMode::AutoAcceptEdits);
    let selected = requested.unwrap_or(inherited);
    if tools::runtime_rank(selected) > tools::runtime_rank(inherited) {
        return Err(Error::code(
            "runtime_mode_escalation_denied",
            "The requested permission mode exceeds the calling thread's mode.",
        ));
    }
    Ok(selected)
}

pub(super) fn target_interaction(
    context: &Context<'_>,
    requested: Option<InteractionMode>,
) -> Result<InteractionMode> {
    let inherited = context.caller.options.interaction_mode;
    let selected = requested.unwrap_or(inherited);
    if inherited == InteractionMode::Plan && selected == InteractionMode::Default {
        return Err(Error::code(
            "interaction_mode_escalation_denied",
            "The requested interaction mode exceeds the calling thread's mode.",
        ));
    }
    Ok(selected)
}

pub(super) fn model_config(selection: &ModelSelection, options: &TurnOptions) -> Value {
    let mut values = Vec::new();
    if let Some(effort) = &options.reasoning_effort {
        values.push(json!({"id":"reasoningEffort","value":effort}));
    }
    if let Some(speed) = options.speed {
        values.push(json!({"id":"fastMode","value":speed == ModelSpeed::Fast}));
    }
    json!({"instanceId": selection.instance_id, "model": selection.model, "options": values})
}

fn list(context: &Context<'_>, input: List) -> Result<Value> {
    let cursor = input.cursor.unwrap_or(0);
    let limit = tools::page_limit(input.limit, 20, 100)?;
    let title = input
        .title_contains
        .as_deref()
        .map(|v| tools::text(v, "titleContains", 256))
        .transpose()?
        .map(str::to_lowercase);
    if input
        .statuses
        .as_ref()
        .is_some_and(|statuses| statuses.len() > 10)
    {
        return Err(Error::invalid("statuses accepts at most 10 values"));
    }
    let now = OffsetDateTime::now_utc();
    Ok(context.service.read(|workspace| -> io::Result<_> {
        let caller = context.active_caller(workspace)?;
        let project = input
            .project_id
            .as_deref()
            .or((!input.all_projects).then_some(caller.project_id.as_str()));
        if project.is_some_and(|id| !workspace.projects.contains_key(id)) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "The project was not found.",
            ));
        }
        let mut threads: Vec<_> = workspace
            .threads
            .values()
            .filter(|thread| {
                !thread.is_side_chat()
                    && thread.metadata.archived_at.is_none()
                    && (input.include_subagents || thread.metadata.delegated_task.is_none())
                    && project.is_none_or(|id| thread.project_id == id)
                    && input
                        .statuses
                        .as_ref()
                        .is_none_or(|statuses| statuses.iter().any(|s| s == status(thread)))
                    && title
                        .as_ref()
                        .is_none_or(|title| thread.title.to_lowercase().contains(title))
                    && input
                        .settled
                        .is_none_or(|settled| settled == thread.metadata.settled_at.is_some())
                    && input
                        .snoozed
                        .is_none_or(|expected| expected == snoozed(thread, now))
            })
            .collect();
        threads.sort_by_key(|thread| Reverse((&thread.updated_at, &thread.id)));
        let total = threads.len();
        let threads: Vec<_> = threads
            .into_iter()
            .skip(cursor)
            .take(limit)
            .map(|thread| summary(context, thread, now))
            .collect();
        let next = cursor.saturating_add(threads.len());
        Ok(
            json!({"projectId": project, "currentThreadId": caller.id, "threads": threads,
                  "nextCursor": (next < total).then_some(next), "total": total}),
        )
    })??)
}

fn snoozed(thread: &Thread, now: OffsetDateTime) -> bool {
    thread
        .metadata
        .snoozed_until
        .as_deref()
        .and_then(|until| OffsetDateTime::parse(until, &Rfc3339).ok())
        .is_some_and(|until| until > now)
}

fn summary(context: &Context<'_>, thread: &Thread, now: OffsetDateTime) -> Value {
    let agent = thread.metadata.created_by_agent;
    let mut result = json!({
        "threadId":thread.id, "projectId":thread.project_id, "title":thread.title, "link":context.link(&thread.id),
        "createdBy":if agent {"agent"} else {"user"}, "creationSource":if agent {"mcp"} else {"ui"},
        "status":status(thread), "latestRunId":thread.local_runs().last().map(|run| run.id),
        "providerInstanceId":thread.model.instance_id, "model":thread.model.model,
        "runtimeMode":permissions(thread), "interactionMode":defaults(thread).interaction_mode, "linkedPullRequest":null,
        "settled":thread.metadata.settled_at.is_some(), "settledAt":thread.metadata.settled_at,
        "snoozed":snoozed(thread, now), "snoozedUntil":thread.metadata.snoozed_until,
        "pinned":thread.metadata.pinned_at.is_some(), "parentThreadId":thread.metadata.parent_thread,
        "relationshipToParent":thread.metadata.parent_thread.as_ref().map(|_| if thread.metadata.delegated_task.is_some() { "subagent" } else { "fork" }),
        "itemCount":timeline::count(thread), "createdAt":thread.created_at, "updatedAt":thread.updated_at,
    });
    if !thread.metadata.pull_requests.is_empty() {
        result = super::forge::object_with(result, super::pull_requests::summary(thread));
    }
    result
}

fn search(context: &Context<'_>, input: Search) -> Result<Value> {
    let query = tools::text(&input.query, "query", 256)?.to_lowercase();
    let limit = tools::page_limit(input.limit, 20, 100)?;
    let matches = context.service.read(|workspace| -> io::Result<_> {
        let caller = context.active_caller(workspace)?;
        let project = input.project_id.as_ref().unwrap_or(&caller.project_id);
        let project = workspace
            .projects
            .get(project)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "The project was not found."))?;
        let mut threads: Vec<_> = workspace
            .threads
            .values()
            .filter(|thread| {
                !thread.is_side_chat()
                    && thread.metadata.archived_at.is_none()
                    && thread.metadata.delegated_task.is_none()
                    && thread.project_id == project.id
            })
            .collect();
        threads.sort_by_key(|thread| Reverse((&thread.updated_at, &thread.id)));
        Ok(threads
            .into_iter()
            .filter_map(|thread| {
                let metadata_matches = thread.title.to_lowercase().contains(&query)
                    || thread
                        .branch
                        .as_ref()
                        .is_some_and(|branch| branch.to_lowercase().contains(&query))
                    || project.title.to_lowercase().contains(&query)
                    || thread.metadata.pull_requests.iter().any(|link| {
                        ["title", "url"].into_iter().any(|field| {
                            link[field]
                                .as_str()
                                .is_some_and(|value| value.to_lowercase().contains(&query))
                        })
                    });
                let (kind, matched, created) = if metadata_matches {
                    ("title", None, None)
                } else {
                    let (kind, text, time) = thread.runs.iter().rev().find_map(|run| {
                        if run.prompt.to_lowercase().contains(&query) {
                            Some(("user", run.prompt.as_str(), run.requested_at.as_str()))
                        } else {
                            run.replies
                                .iter()
                                .rev()
                                .find(|reply| reply.text.to_lowercase().contains(&query))
                                .map(|reply| {
                                    ("assistant", reply.text.as_str(), reply.created_at.as_str())
                                })
                        }
                    })?;
                    (kind, Some(text), Some(time))
                };
                let mut value = json!({"threadId":thread.id,"projectId":thread.project_id,
                "title":thread.title,"source":kind,"link":context.link(&thread.id)});
                if let Some(matched) = matched {
                    value["snippet"] = json!(matched.chars().take(320).collect::<String>());
                    value["messageCreatedAt"] = json!(created);
                }
                Some(value)
            })
            .take(limit)
            .collect::<Vec<_>>())
    })??;
    Ok(json!({"currentThreadId":context.caller.thread_id,"matches":matches}))
}

pub(super) fn command_id(
    context: &Context<'_>,
    operation: &str,
    request: Option<&str>,
) -> Result<String> {
    Ok(match request {
        Some(request) => Uuid::new_v5(
            &context.service.environment().id,
            &serde_json::to_vec(&[
                &context.caller.thread_id,
                operation,
                tools::text(request, "clientRequestId", 256)?,
            ])
            .map_err(io::Error::other)?,
        )
        .to_string(),
        None => Uuid::new_v4().to_string(),
    })
}

fn update(context: &Context<'_>, input: Update) -> Result<Value> {
    let id = context.thread_id(input.thread_id.as_deref());
    let (action, title) = match input.action {
        UpdateAction::Rename => {
            let title =
                tools::text(input.title.as_deref().unwrap_or_default(), "title", 512)?.to_owned();
            ("rename", Some(title))
        }
        UpdateAction::RegenerateTitle => {
            if input.title.is_some() {
                return Err(Error::invalid("regenerate_title does not accept title"));
            }
            ("regenerate_title", None)
        }
    };
    let command = command_id(
        context,
        &format!("thread-title:{id}:{action}"),
        input.client_request_id.as_deref(),
    )?;
    context
        .service
        .update_title(id, &command, title, |workspace| {
            context.write_thread(workspace, id).map(|_| ())
        })
        .map_err(Error::from)
}

fn configure(context: &Context<'_>, input: Configure) -> Result<Value> {
    let id = context.thread_id(input.thread_id.as_deref());
    if let Some(model) = input.model_selection {
        let mut options = model.turn_options(None)?;
        context.service.validate_model(&model.selection)?;
        context
            .service
            .validate_options(&model.selection, &options)?;
        let (_, sequence) = context.service.edit(|workspace| {
            context.write_thread(workspace, id)?;
            let thread = workspace.thread_mut(id)?;
            options.permissions = Some(permissions(thread));
            options.interaction_mode = defaults(thread).interaction_mode;
            thread.select_model(model.selection)?;
            thread.metadata.model_options = Some(options);
            Ok(())
        })?;
        return Ok(json!({"sequence":sequence}));
    }
    Ok(context.service.read(|workspace| -> io::Result<_> {
        let thread = tools::thread(workspace, id)?;
        Ok(
            json!({"threadId":id,"modelSelection":model_config(&thread.model, &defaults(thread)),
                  "runtimeMode":permissions(thread),"interactionMode":defaults(thread).interaction_mode}),
        )
    })??)
}

fn organize(context: &Context<'_>, input: Organize) -> Result<Value> {
    let id = context.thread_id(input.thread_id.as_deref());
    let now = OffsetDateTime::now_utc();
    let mutation = match input.action {
        OrganizeAction::Pin => ThreadMutation::Pin(true),
        OrganizeAction::Unpin => ThreadMutation::Pin(false),
        OrganizeAction::Snooze => {
            let until = input
                .snoozed_until
                .as_deref()
                .ok_or_else(|| Error::invalid("snooze needs snoozedUntil"))?;
            ThreadMutation::Snooze(
                OffsetDateTime::parse(until, &Rfc3339)
                    .map_err(|_| Error::invalid("snoozedUntil must be an ISO timestamp"))?,
            )
        }
        OrganizeAction::Unsnooze => ThreadMutation::Wake,
        OrganizeAction::Settle => ThreadMutation::Settle,
        OrganizeAction::Unsettle => ThreadMutation::Activate,
        OrganizeAction::Archive => ThreadMutation::Archive(true),
        OrganizeAction::Unarchive => ThreadMutation::Archive(false),
        OrganizeAction::MarkUnread => ThreadMutation::SetUnread(true),
    };
    let (deferred, sequence) = context.service.edit(|workspace| {
        let thread = context.write_thread(workspace, id)?;
        if matches!(mutation, ThreadMutation::Settle)
            && id == context.caller.thread_id
            && let Some(run) = thread.runs.last().filter(|run| run.status.is_active())
        {
            let id_run = run.id;
            workspace.thread_mut(id)?.metadata.settle_after_run = Some(id_run);
            return Ok(true);
        }
        workspace.mutate_thread(id, mutation, now)?;
        Ok(false)
    })?;
    Ok(if deferred {
        json!({"settlesWhenTurnEnds":true})
    } else {
        json!({"sequence":sequence})
    })
}

pub(super) async fn launch(context: &Context<'_>, input: Launch) -> Result<Value> {
    launch_for_task(context, input, None).await
}

pub(super) async fn launch_for_task(
    context: &Context<'_>,
    input: Launch,
    mut task: Option<DelegatedTask>,
) -> Result<Value> {
    if input.scratch && (input.project_id.is_some() || input.workspace_strategy.is_some()) {
        return Err(Error::invalid(
            "scratch:true selects its own project and directory. Omit projectId and workspaceStrategy.",
        ));
    }
    let title = tools::text(&input.title, "title", 512)?.to_owned();
    let text = input.message.as_deref().unwrap_or_default();
    let has_attachments = !input.attachments.is_empty();
    if text.encode_utf16().count() > 120_000 {
        return Err(Error::invalid("message is too long"));
    }
    if input.generate_title && text.trim().is_empty() && !has_attachments {
        return Err(Error::invalid(
            "Title generation requires a message or attachments.",
        ));
    }
    let id = command_id(context, "launch", input.client_request_id.as_deref())?;
    let mode = target_mode(context, input.runtime_mode)?;
    let interaction = target_interaction(context, input.interaction_mode)?;
    let _launch = context.service.mcp_launch.lock().await;
    let (project_id, inherited_model, inherited_options, replay) =
        context.service.read(|workspace| -> io::Result<_> {
            let caller = context.active_caller(workspace)?;
            let project = if input.scratch {
                scratch_project_id(context)
            } else {
                input
                    .project_id
                    .clone()
                    .unwrap_or_else(|| caller.project_id.clone())
            };
            let existing = workspace.threads.get(&id).cloned();
            if existing.as_ref().is_some_and(|thread| {
                thread.project_id != project || !thread.metadata.created_by_agent
            }) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "A launch retry must use the original project.",
                ));
            }
            let model = if project == caller.project_id || input.scratch {
                caller.model.clone()
            } else {
                workspace
                    .projects
                    .get(&project)
                    .and_then(|project| project.default_model.clone())
                    .unwrap_or_else(|| caller.model.clone())
            };
            let options = if model == caller.model {
                defaults(caller)
            } else {
                workspace
                    .projects
                    .get(&project)
                    .and_then(|project| project.default_model_options.clone())
                    .unwrap_or_default()
            };
            Ok((project, model, options, existing))
        })??;
    if let Some(thread) = replay {
        return Ok(launch_result(context, &thread, &id));
    }
    let (model, mut options) = match input.model_selection {
        Some(model) => {
            let options = model.turn_options(Some(mode))?;
            (model.selection, options)
        }
        None => (inherited_model, inherited_options),
    };
    options.permissions = Some(mode);
    options.interaction_mode = interaction;
    context.service.validate_model(&model)?;
    context.service.validate_options(&model, &options)?;
    if let Some(schema) = &input.output_schema {
        let message = input
            .message
            .as_deref()
            .filter(|message| !message.trim().is_empty())
            .ok_or_else(|| Error::invalid("outputSchema requires a message."))?;
        validate_output_request(schema, message, has_attachments)?;
    }
    let claims = attachments::claim(context, None, input.attachments)?;
    let prompt = (!text.trim().is_empty() || has_attachments).then(|| Prompt {
        id: id.clone(),
        text: text.to_owned(),
        attachments: claims.attachments.clone(),
        model: None,
        options: options.clone(),
        output_schema: input.output_schema,
    });
    let data = context.service.userdata().to_path_buf();
    if input.scratch {
        let scratch = data.join("scratch");
        let root = tokio::task::spawn_blocking(move || {
            t3coder_core::workspace::open_directory(&scratch, &scratch, true)
        })
        .await
        .map_err(io::Error::other)??;
        context.service.edit(|workspace| {
            context.active_caller(workspace)?;
            workspace.add_project(project_id.clone(), root, "No project".into(), None)
        })?;
    }
    let (project, prefs) = context.service.read(|workspace| {
        workspace
            .projects
            .get(&project_id)
            .cloned()
            .map(|project| (project, workspace.environment_preferences.clone()))
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "The project was not found."))
    })??;
    let checkout = if input.scratch {
        let root = project.root.join(&id);
        let path = tokio::task::spawn_blocking(move || {
            t3coder_core::workspace::open_directory(&root, &root, true)
        })
        .await
        .map_err(io::Error::other)??;
        (Some(path), None, None)
    } else {
        let root = project.root.clone();
        let env_mode = project
            .default_thread_env_mode
            .or(prefs.default_thread_env_mode);
        let checkout = tokio::task::spawn_blocking(move || {
            let strategy = input
                .workspace_strategy
                .or_else(|| {
                    (env_mode == Some(t3coder_core::environment::ThreadEnvironmentMode::Worktree))
                        .then(|| crate::local::repository::current_branch(&root))
                        .flatten()
                        .map(|base_ref| worktrees::Strategy::Worktree {
                            base_ref,
                            branch: None,
                            start_from_origin: None,
                            repositories: None,
                        })
                })
                .unwrap_or(worktrees::Strategy::Root { branch: None });
            worktrees::prepare(
                &root,
                &data,
                strategy,
                prefs.new_worktrees_start_from_origin,
            )
        })
        .await
        .map_err(io::Error::other)??;
        (
            checkout.path.clone(),
            checkout.branch.clone(),
            Some(checkout),
        )
    };
    let (thread, _) = context.service.open_thread_with(
        NewThread {
            id: id.clone(),
            project_id,
            title,
            model,
            branch: checkout.1,
        },
        prompt,
        |workspace, created| {
            context.active_caller(workspace)?;
            if created {
                let thread = workspace.thread_mut(&id)?;
                thread.metadata.created_by_agent = true;
                thread.metadata.model_options = Some(options.clone());
                thread.metadata.worktree_path = checkout.0.clone();
                if let Some(mut task) = task.take() {
                    task.child_thread.clone_from(&id);
                    thread.metadata.parent_thread = Some(task.parent_thread.clone());
                    thread.metadata.delegated_task = Some(task.id);
                    workspace.delegated_tasks.insert(task.id, task);
                }
            }
            Ok(())
        },
    )?;
    claims.keep();
    if let Some(worktree) = checkout.2 {
        let started = worktree.created_new();
        worktree.keep();
        if started && let Some(path) = &checkout.0 {
            worktrees::setup_script(context, &id, path, &project.scripts).await;
        }
    }
    if input.generate_title {
        context.service.start_initial_title(&id, None);
    }
    Ok(launch_result(context, &thread, &id))
}

pub(super) fn scratch_project_id(context: &Context<'_>) -> String {
    Uuid::new_v5(&context.service.environment().id, b"ice-scratch-project").to_string()
}

fn launch_result(context: &Context<'_>, thread: &Thread, id: &str) -> Value {
    let run = thread.runs.iter().find(|run| run.message_id == id);
    json!({"threadId":id,"projectId":thread.project_id,"link":context.link(id),
              "modelSelection":model_config(&thread.model, &defaults(thread)),
              "runId":run.map(|run| run.id),"status":run.map(run_status)})
}

async fn send(context: &Context<'_>, input: Send) -> Result<Value> {
    let message = tools::text(&input.message, "message", 120_000)?.to_owned();
    if let Some(schema) = &input.output_schema {
        validate_output_request(schema, &message, false)?;
    }
    let id = command_id(context, "send", input.client_request_id.as_deref())?;
    let target = input.thread_id;
    let options = context
        .service
        .read(|workspace| context.write_thread(workspace, &target).map(defaults))??;
    let result = context
        .service
        .deliver(
            &target,
            Prompt {
                id: id.clone(),
                text: message,
                attachments: Vec::new(),
                model: None,
                options,
                output_schema: input.output_schema,
            },
            input.mode.unwrap_or_default(),
            input.fresh_context,
            |workspace| context.write_thread(workspace, &target).map(|_| ()),
        )
        .await?;
    Ok(
        json!({"threadId":target,"link":context.link(&target),"messageId":id,
        "runId":result.run_id,"status":result.status,"delivery":result.delivery}),
    )
}

async fn wait(context: &Context<'_>, input: Wait) -> Result<Value> {
    let mut updates = context.service.subscribe();
    let timeout = input.timeout_ms.unwrap_or(30_000.0).clamp(1.0, 45_000.0);
    let deadline = tokio::time::Instant::now() + Duration::from_secs_f64(timeout / 1000.0);
    let mut selected = input.run_id;
    let mut timed_out = false;
    loop {
        let (mut data, pending) = context.service.read(|workspace| -> io::Result<_> {
            context.active_caller(workspace)?;
            let thread = tools::thread(workspace, &input.thread_id)?;
            if selected.is_none() {
                selected = thread
                    .local_runs()
                    .last()
                    .map(|run| run.id)
                    .or_else(|| thread.queued.first().map(|queued| queued.run.id));
            }
            let Some(mut id) = selected else {
                return Ok((
                    json!({"threadId":thread.id,"runId":null,"status":"idle","timedOut":false}),
                    false,
                ));
            };
            while let Some(restart) = thread
                .local_runs()
                .iter()
                .chain(thread.queued.iter().map(|queued| &queued.run))
                .find(|run| run.restart_of == Some(id))
            {
                id = restart.id;
            }
            if id == context.caller.run_id {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "A run cannot wait on itself.",
                ));
            }
            let (run, status, active) =
                if let Some(run) = thread.local_runs().iter().find(|run| run.id == id) {
                    (Some(run), run_status(run), run.status.is_active())
                } else if thread.queued.iter().any(|queued| queued.run.id == id) {
                    (None, "queued", true)
                } else if thread.cancelled_queue.contains_key(&id) {
                    (None, "cancelled", false)
                } else {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        "The run was not found.",
                    ));
                };
            let owes_output = run.is_some_and(|run| {
                input.until_output
                    && run.status == RunStatus::Completed
                    && run.output_schema.is_some()
                    && run.output.is_none()
            });
            let delegated = input.until_delegated_work_settled
                && (crate::orchestration::pending_delegated(workspace, &thread.id)
                    || super::pull_requests::waiting(thread)
                    || thread.runs.last().is_some_and(|run| run.status.is_active())
                    || (!thread.metadata.queue_held && !thread.queued.is_empty()));
            let pending = active || owes_output || delegated;
            let mut result =
                json!({"threadId":thread.id,"runId":id,"status":status,"timedOut":false});
            if let Some(output) = run.and_then(|run| run.output.as_ref()) {
                result["output"] = output.value.clone();
            }
            if input.until_delegated_work_settled
                && !pending
                && let Some(result_run) = thread.runs.last().filter(|run| !run.status.is_active())
            {
                result["resultRun"] =
                    json!({"runId":result_run.id,"status":run_status(result_run)});
            }
            if timed_out
                && pending
                && status != "waiting"
                && let Some(task) = thread
                    .metadata
                    .delegated_task
                    .and_then(|id| workspace.delegated_tasks.get(&id))
                && task.parent_thread == context.caller.thread_id
                && task.wake_parent
                && !task.acknowledged
            {
                result["next"] = json!(super::orchestrator::COMPLETION_NEXT);
            }
            Ok((result, pending))
        })??;
        if !pending || timed_out {
            data["timedOut"] = json!(pending);
            return Ok(data);
        }
        match tokio::time::timeout_at(deadline, updates.changed()).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => return Err(io::Error::other(error).into()),
            Err(_) => timed_out = true,
        }
    }
}

fn interrupt(context: &Context<'_>, input: Interrupt) -> Result<Value> {
    if input
        .reason
        .as_ref()
        .is_some_and(|reason| reason.encode_utf16().count() > 2_000)
    {
        return Err(Error::invalid("reason accepts at most 2000 characters"));
    }
    command_id(context, "interrupt", input.client_request_id.as_deref())?;
    let (run, status) = context.service.interrupt_delivery(
        &input.thread_id,
        input.run_id,
        input.stop,
        |workspace| {
            context
                .write_thread(workspace, &input.thread_id)
                .map(|_| ())
        },
    )?;
    Ok(json!({"threadId":input.thread_id,"runId":run,"status":status}))
}
