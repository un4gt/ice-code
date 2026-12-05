//! Semantic labels and icons for Ice Code's built-in MCP tools.

use ice::orchestration::{Activity, ActivityStatus};
use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ToolIcon {
    Ice,
    Browser,
    PullRequest,
    Tool,
}

#[derive(Clone, Copy)]
struct ToolPresentation {
    running: &'static str,
    completed: &'static str,
    summary_group: &'static str,
    icon: ToolIcon,
}

pub(super) fn is_ice_server(server: &str) -> bool {
    matches!(
        server.to_ascii_lowercase().as_str(),
        "ice-code"
            | "ice_code"
            | "icecode"
            | "ice-code-direct"
            | "ice_code_direct"
            | "t3-code"
            | "t3_code"
            | "t3code"
            | "t3-code-direct"
            | "t3_code_direct"
    )
}

pub(super) fn resolve_tool_name(activity: &Activity) -> Option<&str> {
    if let Some((server, tool)) = activity.integration() {
        return is_ice_server(server).then_some(tool);
    }
    let trimmed = activity.title.trim();
    for prefix in [
        "mcp__ice-code__",
        "mcp__ice_code__",
        "mcp__ice-code-direct__",
        "mcp__t3-code__",
        "mcp__t3_code__",
        "mcp__t3-code-direct__",
        "ice-code/",
        "ice-code-direct/",
        "t3-code/",
        "t3-code-direct/",
    ] {
        if let Some(tool) = trimmed.strip_prefix(prefix) {
            return Some(tool);
        }
    }
    lookup(trimmed).map(|_| trimmed)
}

pub(in crate::app::workbench::transcript) fn is_delegate_task(activity: &Activity) -> bool {
    resolve_tool_name(activity) == Some("delegate_task")
}

fn canonical(name: &str) -> &str {
    name.strip_prefix("ice_")
        .or_else(|| name.strip_prefix("t3_"))
        .unwrap_or(name)
}

fn lookup(name: &str) -> Option<ToolPresentation> {
    let tool = |running, completed, summary_group, icon| {
        Some(ToolPresentation {
            running,
            completed,
            summary_group,
            icon,
        })
    };
    match canonical(name) {
        "orchestrator_capabilities" => tool(
            "Checking orchestration capabilities…",
            "Checked orchestration capabilities",
            "checked orchestration capabilities",
            ToolIcon::Tool,
        ),
        "delegate_task" => tool(
            "Delegating a child task…",
            "Delegated a child task",
            "delegated child task",
            ToolIcon::Ice,
        ),
        "task_status" => tool(
            "Checking delegated task status…",
            "Checked delegated task status",
            "checked delegated task status",
            ToolIcon::Ice,
        ),
        "task_cancel" => tool(
            "Canceling delegated task…",
            "Canceled delegated task",
            "canceled delegated task",
            ToolIcon::Ice,
        ),
        "create_threads" => tool(
            "Creating threads…",
            "Created threads",
            "created threads",
            ToolIcon::Ice,
        ),
        "thread_list" => tool(
            "Listing threads…",
            "Listed threads",
            "listed threads",
            ToolIcon::Ice,
        ),
        "thread_read" => tool(
            "Reading thread…",
            "Read thread",
            "read thread",
            ToolIcon::Ice,
        ),
        "thread_search" => tool(
            "Searching threads…",
            "Searched threads",
            "searched threads",
            ToolIcon::Ice,
        ),
        "thread_launch" | "thread_start" => tool(
            "Launching thread…",
            "Launched thread",
            "launched thread",
            ToolIcon::Ice,
        ),
        "thread_send" => tool(
            "Sending message to thread…",
            "Sent message to thread",
            "sent message to thread",
            ToolIcon::Ice,
        ),
        "thread_wait" => tool(
            "Waiting for thread…",
            "Waited for thread",
            "waited for thread",
            ToolIcon::Ice,
        ),
        "thread_interrupt" => tool(
            "Interrupting thread…",
            "Interrupted thread",
            "interrupted thread",
            ToolIcon::Ice,
        ),
        "thread_update" => tool(
            "Updating thread metadata…",
            "Updated thread metadata",
            "updated thread metadata",
            ToolIcon::Ice,
        ),
        "thread_configure" | "thread_configuration" => tool(
            "Configuring thread…",
            "Configured thread",
            "configured thread",
            ToolIcon::Ice,
        ),
        "thread_organize" => tool(
            "Organizing thread…",
            "Organized thread",
            "organized thread",
            ToolIcon::Ice,
        ),
        "thread_transfer" | "thread_fork" | "thread_merge_back" | "thread_transfers" => tool(
            "Transferring thread context…",
            "Transferred thread context",
            "transferred thread context",
            ToolIcon::Ice,
        ),
        "thread_handoff" => tool(
            "Proposing thread handoff…",
            "Proposed thread handoff",
            "proposed thread handoff",
            ToolIcon::Ice,
        ),
        "thread_import" => tool(
            "Importing thread…",
            "Imported thread",
            "imported thread",
            ToolIcon::Ice,
        ),
        "thread_send_attachments" => tool(
            "Sending attachments…",
            "Sent attachments",
            "sent attachments",
            ToolIcon::Ice,
        ),
        "attachment_prepare_upload" => tool(
            "Preparing attachment upload…",
            "Prepared attachment upload",
            "prepared attachment upload",
            ToolIcon::Ice,
        ),
        "attachment_discard" => tool(
            "Discarding attachment…",
            "Discarded attachment",
            "discarded attachment",
            ToolIcon::Ice,
        ),
        "queue"
        | "queue_list"
        | "queue_read"
        | "queue_edit"
        | "queue_cancel"
        | "queue_reorder"
        | "queue_promote_to_steer" => tool(
            "Managing queued messages…",
            "Managed queued messages",
            "managed queued messages",
            ToolIcon::Ice,
        ),
        "pending_request"
        | "pending_request_list"
        | "pending_request_read"
        | "pending_request_respond" => tool(
            "Handling pending requests…",
            "Handled pending requests",
            "handled pending requests",
            ToolIcon::Ice,
        ),
        "environment_read" => tool(
            "Reading environment settings…",
            "Read environment settings",
            "read environment settings",
            ToolIcon::Ice,
        ),
        "environment_preferences_update" => tool(
            "Updating environment settings…",
            "Updated environment settings",
            "updated environment settings",
            ToolIcon::Ice,
        ),
        "environment_links" => tool(
            "Checking linked environments…",
            "Checked linked environments",
            "checked linked environments",
            ToolIcon::Ice,
        ),
        "environment_link" => tool(
            "Requesting environment link…",
            "Requested environment link",
            "requested environment link",
            ToolIcon::Ice,
        ),
        "environment_unlink" => tool(
            "Unlinking environment…",
            "Unlinked environment",
            "unlinked environment",
            ToolIcon::Ice,
        ),
        "mcp_servers_read" => tool(
            "Reading MCP servers…",
            "Read MCP servers",
            "read MCP servers",
            ToolIcon::Ice,
        ),
        "mcp_server_update" => tool(
            "Updating MCP server…",
            "Updated MCP server",
            "updated MCP server",
            ToolIcon::Ice,
        ),
        "project_list" => tool(
            "Listing projects…",
            "Listed projects",
            "listed projects",
            ToolIcon::Ice,
        ),
        "project_read" => tool(
            "Reading project…",
            "Read project",
            "read project",
            ToolIcon::Ice,
        ),
        "project_create" => tool(
            "Registering project…",
            "Registered project",
            "registered project",
            ToolIcon::Ice,
        ),
        "project_update" => tool(
            "Updating project…",
            "Updated project",
            "updated project",
            ToolIcon::Ice,
        ),
        "project_delete" => tool(
            "Removing project…",
            "Removed project",
            "removed project",
            ToolIcon::Ice,
        ),
        "project_clone" => tool(
            "Cloning repository…",
            "Cloned repository",
            "cloned repository",
            ToolIcon::Ice,
        ),
        "worktree_status" => tool(
            "Checking worktree status…",
            "Checked worktree status",
            "checked worktree status",
            ToolIcon::Ice,
        ),
        "worktree_list" => tool(
            "Listing worktrees…",
            "Listed worktrees",
            "listed worktrees",
            ToolIcon::Ice,
        ),
        "worktree_handoff" => tool(
            "Moving thread to worktree…",
            "Moved thread to worktree",
            "moved thread to worktree",
            ToolIcon::Ice,
        ),
        "theme_read" => tool(
            "Reading themes…",
            "Read themes",
            "read themes",
            ToolIcon::Ice,
        ),
        "theme_set" => tool(
            "Updating theme…",
            "Updated theme",
            "updated theme",
            ToolIcon::Ice,
        ),
        "schedule_task" => tool(
            "Scheduling task…",
            "Scheduled task",
            "scheduled task",
            ToolIcon::Ice,
        ),
        "list_scheduled_tasks" => tool(
            "Listing scheduled tasks…",
            "Listed scheduled tasks",
            "listed scheduled tasks",
            ToolIcon::Ice,
        ),
        "delete_scheduled_task" => tool(
            "Deleting scheduled task…",
            "Deleted scheduled task",
            "deleted scheduled task",
            ToolIcon::Ice,
        ),
        "run_scheduled_task_now" => tool(
            "Running scheduled task…",
            "Started scheduled task",
            "started scheduled task",
            ToolIcon::Ice,
        ),
        "request_secret" => tool(
            "Asking for a secret…",
            "Asked for a secret",
            "asked for a secret",
            ToolIcon::Ice,
        ),
        "send_to_user" => tool(
            "Sending message…",
            "Sent message",
            "sent message",
            ToolIcon::Ice,
        ),
        "submit_output" => tool(
            "Submitting output…",
            "Submitted output",
            "submitted output",
            ToolIcon::Ice,
        ),
        "background_wait" => tool(
            "Updating background waits…",
            "Updated background waits",
            "updated background waits",
            ToolIcon::Ice,
        ),
        "workflow" | "workflow_stop" => tool(
            "Managing workflow…",
            "Managed workflow",
            "managed workflow",
            ToolIcon::Ice,
        ),
        "html_preview" => tool(
            "Previewing HTML…",
            "Previewed HTML",
            "previewed HTML",
            ToolIcon::Browser,
        ),
        "html_render" => tool(
            "Rendering HTML…",
            "Rendered HTML",
            "rendered HTML",
            ToolIcon::Browser,
        ),
        "tool_search" => tool(
            "Searching Ice Code tools…",
            "Searched Ice Code tools",
            "searched Ice Code tools",
            ToolIcon::Tool,
        ),
        "tool_call" => tool(
            "Running Ice Code tool…",
            "Ran Ice Code tool",
            "ran Ice Code tool",
            ToolIcon::Tool,
        ),
        "list_issues" | "read_issue" | "create_issue" | "comment_on_issue" | "set_issue_state"
        | "link_issue" | "unlink_issue" | "list_thread_issues" => tool(
            "Working with issues…",
            "Worked with issues",
            "worked with issues",
            ToolIcon::Ice,
        ),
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
        | "pull_request_merge"
        | "ci_logs"
        | "ci_rerun" => tool(
            "Working with pull requests…",
            "Worked with pull requests",
            "worked with pull requests",
            ToolIcon::PullRequest,
        ),
        other if other.starts_with("preview_") => tool(
            "Using preview browser…",
            "Used preview browser",
            "used preview browser",
            ToolIcon::Browser,
        ),
        _ => None,
    }
}

fn detail_thread_title(activity: &Activity) -> Option<String> {
    let detail = activity.detail.as_deref()?;
    let parsed: Value = serde_json::from_str(detail).ok()?;
    let title = parsed["thread"]["title"]
        .as_str()
        .or_else(|| parsed["title"].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    Some(super::super::super::sidebar::short(title, 64))
}

pub(super) fn running_label(activity: &Activity) -> Option<String> {
    let tool = resolve_tool_name(activity)?;
    let pres = lookup(tool)?;
    Some(pres.running.to_owned())
}

pub(super) fn entry_label(activity: &Activity) -> Option<(String, ToolIcon)> {
    let tool = resolve_tool_name(activity)?;
    let pres = lookup(tool)?;
    let is_running = activity.status == ActivityStatus::Running;
    let base = if is_running {
        pres.running
    } else {
        pres.completed
    };
    let label = if !is_running && canonical(tool) == "thread_read" {
        if let Some(title) = detail_thread_title(activity) {
            format!("Read thread “{title}”")
        } else {
            base.to_owned()
        }
    } else {
        base.to_owned()
    };
    Some((label, pres.icon))
}

pub(super) fn summary_phrase(activity: &Activity) -> Option<(&'static str, Option<String>)> {
    let tool = resolve_tool_name(activity)?;
    let pres = lookup(tool)?;
    if canonical(tool) == "thread_read"
        && let Some(title) = detail_thread_title(activity)
    {
        return Some((pres.summary_group, Some(format!("read thread “{title}”"))));
    }
    Some((pres.summary_group, None))
}
