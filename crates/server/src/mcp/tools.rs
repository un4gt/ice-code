use std::{io, sync::Arc};

use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use t3coder_core::orchestration::{
    InteractionMode, PermissionMode, Thread, TurnOptions, Workspace,
};
use uuid::Uuid;

use super::{
    Caller, attachments, environment, forge, issues, orchestrator, projects, pull_requests,
    scheduled, secrets, theme, threads, worktrees,
};
use crate::orchestration::Orchestration;

pub(super) const INSTRUCTIONS: &str = "Use Ice Code tools for registered projects and threads. \
    Read a thread with ice_thread_read before reporting its contents. Reuse clientRequestId when \
    retrying a mutation. Use the link returned by a tool when referring to a thread. \
    A delegated child receives only the task and the role you pass it. When a tool returns next, follow its guidance.";

pub(super) use ice_code_mcp::{Error, Result};

pub(super) struct Context<'a> {
    pub(super) service: &'a Arc<Orchestration>,
    pub(super) caller: &'a Caller,
    pub(super) origin: &'a str,
}

impl Context<'_> {
    pub(super) fn active_caller<'a>(&self, workspace: &'a Workspace) -> io::Result<&'a Thread> {
        let thread = workspace
            .threads
            .get(&self.caller.thread_id)
            .filter(|thread| {
                !thread.is_side_chat()
                    && thread.metadata.archived_at.is_none()
                    && thread
                        .runs
                        .last()
                        .is_some_and(|run| run.id == self.caller.run_id && run.status.is_active())
            });
        thread.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "The calling thread no longer has a live run",
            )
        })
    }

    pub(super) fn thread_id<'a>(&'a self, input: Option<&'a str>) -> &'a str {
        input.unwrap_or(&self.caller.thread_id)
    }

    pub(super) fn link(&self, id: &str) -> String {
        self.service.environment().thread_reference(id)
    }

    pub(super) fn write_thread<'a>(
        &self,
        workspace: &'a Workspace,
        id: &str,
    ) -> io::Result<&'a Thread> {
        self.active_caller(workspace)?;
        let target = thread(workspace, id)?;
        if id != self.caller.thread_id {
            let options = threads::defaults(target);
            let caller = &self.caller.options;
            let runtime = |options: &TurnOptions| {
                options
                    .permissions
                    .unwrap_or(PermissionMode::AutoAcceptEdits)
            };
            let active = target
                .local_runs()
                .last()
                .filter(|run| run.status.is_active())
                .map(|run| &run.options);
            if [Some(&options), active]
                .into_iter()
                .flatten()
                .any(|options| {
                    runtime_rank(runtime(options)) > runtime_rank(runtime(caller))
                        || (caller.interaction_mode == InteractionMode::Plan
                            && options.interaction_mode != InteractionMode::Plan)
                })
            {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "The target thread's modes exceed the calling thread's modes.",
                ));
            }
        }
        Ok(target)
    }

    pub(super) fn can_write_environment(&self) -> io::Result<()> {
        if self.caller.options.permissions != Some(PermissionMode::FullAccess)
            || self.caller.options.interaction_mode != InteractionMode::Default
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Changing projects or environment settings requires a live full-access/default calling thread.",
            ));
        }
        Ok(())
    }
}

pub(super) use ice_code_mcp::delegation::runtime_rank;

pub(super) fn thread<'a>(workspace: &'a Workspace, id: &str) -> io::Result<&'a Thread> {
    workspace
        .threads
        .get(id)
        .filter(|thread| !thread.is_side_chat())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "The thread was not found."))
}

pub(super) fn decode<T: DeserializeOwned>(arguments: Value) -> Result<T> {
    serde_json::from_value(arguments).map_err(|error| Error::invalid(error.to_string()))
}

pub(super) fn default_on_null<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

fn hidden_from_child(name: &str) -> bool {
    matches!(name, "watch_pull_request" | "unwatch_pull_request")
}

pub(super) fn text<'a>(value: &'a str, name: &str, max: usize) -> Result<&'a str> {
    let value = value.trim();
    if value.is_empty() || value.encode_utf16().count() > max {
        return Err(Error::invalid(format!(
            "{name} must be nonempty and at most {max} characters"
        )));
    }
    Ok(value)
}

pub(super) fn page_limit(limit: Option<usize>, default: usize, max: usize) -> Result<usize> {
    let limit = limit.unwrap_or(default);
    if limit == 0 {
        return Err(Error::invalid("limit must be positive"));
    }
    Ok(limit.min(max))
}

#[derive(Deserialize)]
struct Search {
    query: String,
}

pub(super) async fn available(
    service: &Arc<Orchestration>,
    caller: &Caller,
) -> Vec<&'static rmcp::model::Tool> {
    let context = Context {
        service,
        caller,
        origin: "",
    };
    let Ok(Ok(child)) = service.read(|workspace| {
        context
            .active_caller(workspace)
            .map(|t| t.metadata.delegated_task.is_some())
    }) else {
        return Vec::new();
    };
    let forge = forge::project(&context, None, None)
        .await
        .is_ok_and(|scope| !scope.repos.is_empty());
    ice_code_mcp::tools()
        .filter(|tool| tool.name != "t3_workflow")
        .filter(|tool| !child || !hidden_from_child(&tool.name))
        .filter(|tool| forge || !pull_requests::forge_only(&tool.name))
        .collect()
}

pub(super) async fn search(
    service: &Arc<Orchestration>,
    caller: &Caller,
    arguments: Value,
    mode: ice_code_mcp::Exposure,
) -> Result<Vec<Value>> {
    let context = Context {
        service,
        caller,
        origin: "",
    };
    service.read(|workspace| context.active_caller(workspace).map(|_| ()))??;
    ice_code_mcp::validate_arguments("tool_search", &arguments)
        .map_err(|error| Error::invalid(error.message.to_string()))?;
    let input: Search = decode(arguments)?;
    let query = text(&input.query, "query", 500)?;
    Ok(mode.search(&available(service, caller).await, query, true))
}

#[derive(Deserialize)]
struct UserMessage {
    message: String,
}

fn send_to_user(context: &Context<'_>, input: UserMessage) -> Result<Value> {
    if input.message.is_empty() || input.message.encode_utf16().count() > 4000 {
        return Err(Error::invalid("message must contain 1–4000 characters"));
    }
    context.service.edit(|workspace| {
        context.active_caller(workspace)?;
        let run = workspace
            .thread_mut(&context.caller.thread_id)?
            .runs
            .last_mut()
            .expect("live run");
        run.update_reply(
            format!("ice-user-message:{}", Uuid::new_v4()),
            &input.message,
            true,
        );
        Ok(())
    })?;
    Ok(json!({"sentMessage":input.message,"message":"Shown to the user. Don't repeat it."}))
}

pub(super) async fn call(
    service: &Arc<Orchestration>,
    caller: &Caller,
    origin: &str,
    name: &str,
    arguments: Value,
) -> Result<Value> {
    let context = Context {
        service,
        caller,
        origin,
    };
    let child = service.read(|workspace| {
        context
            .active_caller(workspace)
            .map(|t| t.metadata.delegated_task.is_some())
    })??;
    if child && hidden_from_child(name) {
        return Err(Error::denied(
            "Watch pull requests from a top-level thread.",
        ));
    }
    let local = ice_code_mcp::ice_name(name);
    let name = local.as_ref();
    if name == "ice_workflow" {
        return Err(Error::denied(
            "Workflows require an authenticated client outside a thread",
        ));
    }
    let reference = ice_code_mcp::reference_name(name);
    ice_code_mcp::validate_arguments(&reference, &arguments)
        .map_err(|error| Error::invalid(error.message.to_string()))?;
    if let Some(environment) = arguments
        .get("environmentId")
        .filter(|value| !value.is_null())
    {
        let id = environment
            .as_str()
            .and_then(|value| Uuid::parse_str(value).ok());
        if id != Some(service.environment().id) {
            return Err(Error::denied("The requested environment is not linked."));
        }
    }
    match name {
        "ice_background_wait" | "ice_workflow_stop" => {
            use crate::provider::BackgroundCommand;
            let waiting = arguments["waiting"].as_bool().unwrap_or(true);
            let (target, command) = if name == "ice_workflow_stop" {
                let target = arguments["threadId"]
                    .as_str()
                    .ok_or_else(|| Error::invalid("Missing threadId"))?;
                (
                    target,
                    BackgroundCommand::StopWorkflow {
                        id: decode(arguments["subagentId"].clone())?,
                    },
                )
            } else {
                (
                    caller.thread_id.as_str(),
                    BackgroundCommand::Wait {
                        ids: decode(arguments["taskIds"].clone())?,
                        waiting,
                    },
                )
            };
            let id = service.read(|ws| {
                context
                    .write_thread(ws, target)?
                    .runs
                    .last()
                    .filter(|r| r.status.is_active())
                    .map(|r| r.id)
                    .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No live provider turn"))
            })??;
            let value = service.background(id, command).await.map_err(|e| {
                if e.kind() == io::ErrorKind::Unsupported {
                    Error::invalid(e.to_string())
                } else {
                    e.into()
                }
            })?;
            if waiting && value["matched"].as_array().is_some_and(Vec::is_empty) {
                return Err(Error::code(
                    "task_not_found",
                    "No matching background tasks",
                ));
            }
            Ok(value)
        }
        "orchestrator_capabilities"
        | "delegate_task"
        | "task_status"
        | "task_cancel"
        | "create_threads" => orchestrator::call(&context, name, arguments).await,
        "send_to_user" => send_to_user(&context, decode(arguments)?),
        "request_secret" => secrets::call(&context, arguments).await,
        "ice_mcp_servers_read" | "ice_mcp_server_update" => {
            super::configuration::call(&context, name, arguments)
        }
        name if name.starts_with("preview_")
            || matches!(
                name,
                "ice_preview_list" | "ice_preview_close" | "html_preview" | "html_render"
            ) =>
        {
            super::preview::call(&context, name, arguments).await
        }
        "ice_environment_read" | "ice_environment_preferences_update" => {
            environment::call(&context, name, arguments)
        }
        "ice_theme_read" | "ice_theme_set" => theme::call(&context, name, arguments),
        name if name.starts_with("ice_worktree_") => {
            worktrees::call(&context, name, arguments).await
        }
        "ice_attachment_prepare_upload"
        | "ice_attachment_discard"
        | "ice_thread_send_attachments" => attachments::call(&context, name, arguments).await,
        "schedule_task"
        | "list_scheduled_tasks"
        | "delete_scheduled_task"
        | "run_scheduled_task_now" => scheduled::call(&context, name, arguments),
        "list_issues" | "read_issue" | "create_issue" | "comment_on_issue" | "set_issue_state"
        | "link_issue" | "unlink_issue" | "list_thread_issues" => {
            issues::call(&context, name, arguments).await
        }
        "link_pull_request"
        | "link_pull_requests"
        | "unlink_pull_request"
        | "unlink_pull_requests"
        | "list_thread_pull_requests"
        | "watch_pull_request"
        | "unwatch_pull_request"
        | "write_pull_request_guides"
        | "read_pull_request_guide"
        | "pull_request_read"
        | "pull_request_list"
        | "pull_request_create"
        | "pull_request_update"
        | "pull_request_respond"
        | "pull_request_review"
        | "ci_logs"
        | "ci_rerun"
        | "pull_request_merge" => pull_requests::call(&context, name, arguments).await,
        name if name.starts_with("ice_project_") => projects::call(&context, name, arguments).await,
        _ => threads::call(&context, name, arguments).await,
    }
}
