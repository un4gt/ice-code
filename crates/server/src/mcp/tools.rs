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

pub(super) struct Error {
    code: &'static str,
    message: String,
}

pub(super) type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub(super) fn invalid(message: impl Into<String>) -> Self {
        Self {
            code: "invalid_request",
            message: message.into(),
        }
    }

    pub(super) fn denied(message: impl Into<String>) -> Self {
        Self {
            code: "capability_denied",
            message: message.into(),
        }
    }

    pub(super) fn code(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub(super) fn json(self) -> Value {
        json!({ "_tag": "OrchestratorMcpFailure", "code": self.code, "message": self.message })
    }

    pub(super) fn into_message(self) -> String {
        self.message
    }
}

impl From<io::Error> for Error {
    fn from(error: io::Error) -> Self {
        let code = match error.kind() {
            io::ErrorKind::InvalidInput
            | io::ErrorKind::NotFound
            | io::ErrorKind::AlreadyExists
            | io::ErrorKind::WouldBlock => "invalid_request",
            io::ErrorKind::PermissionDenied => "capability_denied",
            _ => "orchestration_error",
        };
        Self {
            code,
            message: error.to_string(),
        }
    }
}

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

pub(super) fn runtime_rank(mode: PermissionMode) -> u8 {
    match mode {
        PermissionMode::Supervised => 0,
        PermissionMode::AutoAcceptEdits => 1,
        PermissionMode::Auto => 2,
        PermissionMode::FullAccess => 3,
    }
}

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

pub(super) fn definition(
    name: &str,
    description: &str,
    mut fields: Value,
    required: &[&str],
    read_only: bool,
) -> Value {
    fields["environmentId"] =
        json!({ "type": "string", "description": "Omit for this environment." });
    local_definition(name, description, fields, required, read_only)
}

pub(super) fn local_definition(
    name: &str,
    description: &str,
    fields: Value,
    required: &[&str],
    read_only: bool,
) -> Value {
    json!({
        "name": name, "description": description,
        "inputSchema": { "type": "object", "properties": fields, "required": required },
        "annotations": { "readOnlyHint": read_only, "destructiveHint": !read_only },
    })
}

pub(super) fn list() -> Vec<Value> {
    let mut tools = projects::definitions();
    tools.extend(threads::definitions());
    tools.extend(orchestrator::definitions());
    tools.extend(environment::definitions());
    tools.extend(worktrees::definitions());
    tools.extend(attachments::definitions());
    tools.extend(scheduled::definitions());
    tools.extend(issues::definitions());
    tools.extend(pull_requests::definitions());
    tools.extend(theme::definitions());
    tools.push(secrets::definition());
    tools.push(local_definition(
        "send_to_user",
        "Show the user a Markdown message verbatim in this thread before your turn ends.",
        json!({"message":{"type":"string","minLength":1,"maxLength":4000}}),
        &["message"],
        true,
    ));
    tools
}

#[derive(Deserialize)]
struct Search {
    query: String,
}

pub(super) async fn listed(service: &Arc<Orchestration>, caller: &Caller) -> Vec<Value> {
    let context = Context {
        service,
        caller,
        origin: "",
    };
    let forge = forge::project(&context, None, None)
        .await
        .is_ok_and(|scope| !scope.repos.is_empty());
    list()
        .into_iter()
        .filter(|tool| forge || !tool["name"].as_str().is_some_and(pull_requests::forge_only))
        .collect()
}

pub(super) async fn search(
    service: &Arc<Orchestration>,
    caller: &Caller,
    arguments: Value,
) -> Result<Vec<Value>> {
    let context = Context {
        service,
        caller,
        origin: "",
    };
    service.read(|workspace| context.active_caller(workspace).map(|_| ()))??;
    let input: Search = decode(arguments)?;
    let query = text(&input.query, "query", 200)?.to_ascii_lowercase();
    let terms = query
        .split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_'))
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>();
    let mut matches = listed(service, caller)
        .await
        .into_iter()
        .filter_map(|tool| {
            let name = tool["name"].as_str().expect("registered tool name");
            let description = tool["description"]
                .as_str()
                .expect("registered description");
            let lower = description.to_ascii_lowercase();
            let score: u32 = terms
                .iter()
                .map(|term| {
                    if *term == name {
                        100
                    } else if name.contains(term) {
                        3
                    } else if lower.contains(term) {
                        1
                    } else {
                        0
                    }
                })
                .sum();
            (score > 0).then(|| (score, json!({"name": name,"description":description})))
        })
        .collect::<Vec<_>>();
    matches.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    Ok(matches.into_iter().take(10).map(|(_, tool)| tool).collect())
}

pub(super) fn search_definition() -> Value {
    local_definition(
        "tool_search",
        "Find Ice Code tools by name or purpose and add the matches to this session's tool list.",
        json!({"query":{"type":"string"}}),
        &["query"],
        true,
    )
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
    service.read(|workspace| context.active_caller(workspace).map(|_| ()))??;
    if !arguments.is_object() {
        return Err(Error::invalid("Tool arguments must be an object"));
    }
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
        "orchestrator_capabilities"
        | "delegate_task"
        | "task_status"
        | "task_cancel"
        | "create_threads"
        | "ice_workflow_stop" => orchestrator::call(&context, name, arguments).await,
        "send_to_user" => send_to_user(&context, decode(arguments)?),
        "request_secret" => secrets::call(&context, arguments).await,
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
        | "pull_request_merge" => pull_requests::call(&context, name, arguments).await,
        name if name.starts_with("ice_project_") => projects::call(&context, name, arguments).await,
        _ => threads::call(&context, name, arguments).await,
    }
}
