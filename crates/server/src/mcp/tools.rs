use std::{io, sync::Arc};

use ice::orchestration::{InteractionMode, PermissionMode, Thread, TurnOptions, Workspace};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use uuid::Uuid;

use super::{
    Caller, attachments, environment, forge, issues, orchestrator, peer, projects, pull_requests,
    scheduled, secrets, theme, threads, worktrees,
};
use crate::orchestration::Orchestration;

pub(super) const INSTRUCTIONS: &str = "\
## Ice Code orchestration

Ordinary coding tasks need no Ice Code tools.

- Use `delegate_task` for subagents when delegating to another provider's model, user-asked settings, a separate checkout (`isolation:\"worktree\"`), background work, or when asked for `delegate_task` by name. Call `orchestrator_capabilities` once per thread before the first `delegate_task`, and again only after an error or a user-named provider change. Settings go in `target.options`. If a provider or model is unavailable, say so; never switch unasked or fall back to CLIs. Never make a child's checkout in the shell or in `task`.
- Every new delegate review or re-check is a new `delegate_task`, never an `ice_thread_send`. Follow a running delegate's `next`; do not poll `task_status` in a loop. Stop a delegate run you replace or no longer need with `task_cancel`, never `ice_thread_interrupt` on a `childThreadId`.
- As a subagent or child, do the work yourself. Start no subagents unless your task says to.

- `ice_thread_launch` and `create_threads` make new top-level threads only when the user asks for a new thread; \"subagent\", \"delegate\", and \"parallel\" never mean one. Given a thread id, call `ice_thread_read` before answering about it. Asked to settle or organize a thread, call `ice_thread_organize`.
- Another machine: `ice_environment_links` lists linked environments. Pass its `environmentId` and that machine's `threadId` to Ice Code tools. Continuing this thread there uses `ice_thread_handoff`, not a delegate. Unlinked machine: call `ice_environment_link` with a `hint` from the user's words.
- In your reply, mention a thread by the `link` returned by a tool verbatim, never a plain title or bare id. Reuse `clientRequestId` when retrying a mutation.
- A login, token, PIN, pairing code or sudo password only the user can give: call `request_secret` instead of asking in chat. Asked only to schedule: call `schedule_task` without running its prompt. Adding or changing an MCP server for Ice Code's agents: call `ice_mcp_server_update`.
- Ice Code tools may load late via `tool_search`. Try the name once before calling it absent.

### Visuals and preview

- For data trends, comparisons, or visuals the user asks to see inline, pass HTML to `html_preview` then `html_render`. Never start a server for it.
- Never use `preview_*` unasked to verify your own edits; use them when the current request asks for browser work or names a page or tab.";

pub(super) use ice_code_mcp::{Error, Result};

pub(super) struct Context<'a> {
    pub(super) service: &'a Arc<Orchestration>,
    pub(super) caller: &'a Caller,
    pub(super) origin: &'a str,
}

impl Context<'_> {
    pub(super) fn authorize_caller(&self, workspace: &Workspace) -> io::Result<()> {
        if self.caller.is_peer() {
            return Ok(());
        }
        self.active_caller(workspace).map(|_| ())
    }

    pub(super) fn optional_caller<'a>(
        &self,
        workspace: &'a Workspace,
    ) -> io::Result<Option<&'a Thread>> {
        if self.caller.is_peer() {
            return Ok(None);
        }
        self.active_caller(workspace).map(Some)
    }

    pub(super) fn active_caller<'a>(&self, workspace: &'a Workspace) -> io::Result<&'a Thread> {
        let thread = workspace
            .threads
            .get(&self.caller.thread_id)
            .filter(|thread| {
                thread.metadata.archived_at.is_none()
                    && thread
                        .runs
                        .last()
                        .is_some_and(|run| run.id == self.caller.run_id && run.status.is_active())
            });
        thread.map(std::sync::Arc::as_ref).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::PermissionDenied,
                "The calling thread no longer has a live run",
            )
        })
    }

    pub(super) fn thread_id<'a>(&'a self, input: Option<&'a str>) -> &'a str {
        input.unwrap_or(&self.caller.thread_id)
    }

    pub(super) fn link(&self, id: &str, title: &str) -> String {
        self.service.environment().thread_markdown_link(id, title)
    }

    pub(super) fn write_thread<'a>(
        &self,
        workspace: &'a Workspace,
        id: &str,
    ) -> io::Result<&'a Thread> {
        self.authorize_caller(workspace)?;
        if self.caller.read_only {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "This linked environment has read-only access.",
            ));
        }
        let target = thread(workspace, id)?;
        if self.caller.is_peer() || id != self.caller.thread_id {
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
        if self.caller.read_only
            || self.caller.options.permissions != Some(PermissionMode::FullAccess)
            || self.caller.options.interaction_mode != InteractionMode::Default
            || self
                .caller
                .peer_scopes
                .as_ref()
                .is_some_and(|scopes| !scopes.iter().any(|scope| scope == "environment:maintain"))
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Changing projects or environment settings requires a live full-access/default calling thread.",
            ));
        }
        Ok(())
    }
}

pub(super) fn is_read_only_tool(name: &str) -> bool {
    matches!(
        name,
        "orchestrator_capabilities"
            | "task_status"
            | "ice_environment_read"
            | "ice_theme_read"
            | "ice_mcp_servers_read"
            | "ice_project_list"
            | "ice_project_read"
            | "ice_thread_list"
            | "ice_thread_search"
            | "ice_thread_read"
            | "ice_thread_wait"
            | "ice_worktree_status"
            | "ice_worktree_list"
            | "list_scheduled_tasks"
            | "list_issues"
            | "read_issue"
            | "list_thread_issues"
            | "list_thread_pull_requests"
            | "pull_request_read"
            | "pull_request_list"
            | "read_pull_request_guide"
            | "ci_logs"
            | "preview_snapshot"
            | "preview_status"
            | "ice_preview_list"
    )
}

pub(super) use ice_code_mcp::delegation::runtime_rank;

pub(super) fn thread<'a>(workspace: &'a Workspace, id: &str) -> io::Result<&'a Thread> {
    workspace
        .threads
        .get(id)
        .map(std::sync::Arc::as_ref)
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
    let child = if caller.is_peer() {
        false
    } else {
        let Ok(Ok(child)) = service.read(|workspace| {
            context
                .active_caller(workspace)
                .map(|t| t.metadata.delegated_task.is_some())
        }) else {
            return Vec::new();
        };
        child
    };
    let forge = forge::project(&context, None, None)
        .await
        .is_ok_and(|scope| !scope.repos.is_empty());
    ice_code_mcp::tools()
        .filter(|tool| tool.name != "t3_workflow")
        .filter(|tool| {
            !caller.is_peer()
                || !matches!(
                    tool.name.as_ref(),
                    "t3_environment_links"
                        | "t3_environment_link"
                        | "t3_environment_unlink"
                        | "t3_thread_handoff"
                )
        })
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
    service.read(|workspace| context.authorize_caller(workspace))??;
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

fn remote_environment_target(name: &str, arguments: &Value, local_id: Uuid) -> Option<String> {
    let peer_env_param = matches!(
        name,
        "ice_environment_link"
            | "ice_environment_unlink"
            | "ice_thread_handoff"
            | "ice_thread_import"
    );
    if peer_env_param {
        return None;
    }
    let env_id = arguments
        .get("environmentId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            if name != "delegate_task" {
                return None;
            }
            match arguments.get("target")? {
                Value::Object(map) => map
                    .get("environmentId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned),
                Value::String(raw) => serde_json::from_str::<Value>(raw)
                    .ok()?
                    .get("environmentId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned),
                _ => None,
            }
        })?;
    if Uuid::parse_str(&env_id).ok() == Some(local_id) {
        return None;
    }
    Some(env_id)
}

#[tracing::instrument(name = "mcp", skip_all, fields(run_id = %caller.run_id))]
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
    let child = if caller.is_peer() {
        false
    } else {
        service.read(|workspace| {
            context
                .active_caller(workspace)
                .map(|t| t.metadata.delegated_task.is_some())
        })??
    };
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
    if caller.is_peer() {
        if matches!(
            name,
            "ice_environment_links"
                | "ice_environment_link"
                | "ice_environment_unlink"
                | "ice_thread_handoff"
        ) {
            return Err(Error::denied(
                "Work from a linked environment cannot use this environment's links.",
            ));
        }
        if caller.read_only && !is_read_only_tool(name) {
            return Err(Error::denied(
                "This linked environment has read-only access.",
            ));
        }
    }
    let reference = ice_code_mcp::reference_name(name);
    ice_code_mcp::validate_arguments(&reference, &arguments)
        .map_err(|error| Error::invalid(error.message.to_string()))?;
    // Only built-in names that passed schema validation may enter the log.
    let started = std::time::Instant::now();
    tracing::debug!(tool = name, peer = caller.is_peer(), "MCP call started");
    let result = dispatch(context, name, arguments).await;
    let elapsed_ms = started.elapsed().as_millis();
    match &result {
        Ok(_) => tracing::debug!(tool = name, elapsed_ms, "MCP call completed"),
        Err(error) => tracing::warn!(
            tool = name,
            elapsed_ms,
            code = error.error_code(),
            "MCP call failed"
        ),
    }
    result
}

async fn dispatch(context: Context<'_>, name: &str, arguments: Value) -> Result<Value> {
    let service = context.service;
    let caller = context.caller;
    if let Some(env_id) = remote_environment_target(name, &arguments, service.environment().id) {
        if caller.is_peer() {
            return Err(Error::denied(
                "Work from a linked environment cannot use this environment's links.",
            ));
        }
        return peer::forward_call(&context, &env_id, name, arguments).await;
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
        "ice_environment_links"
        | "ice_environment_link"
        | "ice_environment_unlink"
        | "ice_thread_handoff" => peer::call(&context, name, arguments).await,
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
