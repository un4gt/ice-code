//! Semantic labels and icons for Ice Code's built-in MCP tools.

use ice::orchestration::{Activity, ActivityStatus};
use serde_json::Value;

use crate::app::i18n::{self, workbench::transcript::McpToolKind};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ToolIcon {
    Ice,
    Browser,
    PullRequest,
    Tool,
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

fn lookup(name: &str) -> Option<(McpToolKind, ToolIcon)> {
    match canonical(name) {
        "orchestrator_capabilities" => {
            Some((McpToolKind::OrchestratorCapabilities, ToolIcon::Tool))
        }
        "delegate_task" => Some((McpToolKind::DelegateTask, ToolIcon::Ice)),
        "task_status" => Some((McpToolKind::TaskStatus, ToolIcon::Ice)),
        "task_cancel" => Some((McpToolKind::TaskCancel, ToolIcon::Ice)),
        "create_threads" => Some((McpToolKind::CreateThreads, ToolIcon::Ice)),
        "thread_list" => Some((McpToolKind::ThreadList, ToolIcon::Ice)),
        "thread_read" => Some((McpToolKind::ThreadRead, ToolIcon::Ice)),
        "thread_search" => Some((McpToolKind::ThreadSearch, ToolIcon::Ice)),
        "thread_launch" | "thread_start" => Some((McpToolKind::ThreadLaunch, ToolIcon::Ice)),
        "thread_send" => Some((McpToolKind::ThreadSend, ToolIcon::Ice)),
        "thread_wait" => Some((McpToolKind::ThreadWait, ToolIcon::Ice)),
        "thread_interrupt" => Some((McpToolKind::ThreadInterrupt, ToolIcon::Ice)),
        "thread_update" => Some((McpToolKind::ThreadUpdate, ToolIcon::Ice)),
        "thread_configure" | "thread_configuration" => {
            Some((McpToolKind::ThreadConfigure, ToolIcon::Ice))
        }
        "thread_organize" => Some((McpToolKind::ThreadOrganize, ToolIcon::Ice)),
        "thread_transfer" | "thread_fork" | "thread_merge_back" | "thread_transfers" => {
            Some((McpToolKind::ThreadTransfer, ToolIcon::Ice))
        }
        "thread_handoff" => Some((McpToolKind::ThreadHandoff, ToolIcon::Ice)),
        "thread_import" => Some((McpToolKind::ThreadImport, ToolIcon::Ice)),
        "thread_send_attachments" => Some((McpToolKind::ThreadSendAttachments, ToolIcon::Ice)),
        "attachment_prepare_upload" => Some((McpToolKind::AttachmentPrepareUpload, ToolIcon::Ice)),
        "attachment_discard" => Some((McpToolKind::AttachmentDiscard, ToolIcon::Ice)),
        "queue"
        | "queue_list"
        | "queue_read"
        | "queue_edit"
        | "queue_cancel"
        | "queue_reorder"
        | "queue_promote_to_steer" => Some((McpToolKind::Queue, ToolIcon::Ice)),
        "pending_request"
        | "pending_request_list"
        | "pending_request_read"
        | "pending_request_respond" => Some((McpToolKind::PendingRequest, ToolIcon::Ice)),
        "environment_read" => Some((McpToolKind::EnvironmentRead, ToolIcon::Ice)),
        "environment_preferences_update" => {
            Some((McpToolKind::EnvironmentPreferencesUpdate, ToolIcon::Ice))
        }
        "environment_links" => Some((McpToolKind::EnvironmentLinks, ToolIcon::Ice)),
        "environment_link" => Some((McpToolKind::EnvironmentLink, ToolIcon::Ice)),
        "environment_unlink" => Some((McpToolKind::EnvironmentUnlink, ToolIcon::Ice)),
        "mcp_servers_read" => Some((McpToolKind::McpServersRead, ToolIcon::Ice)),
        "mcp_server_update" => Some((McpToolKind::McpServerUpdate, ToolIcon::Ice)),
        "project_list" => Some((McpToolKind::ProjectList, ToolIcon::Ice)),
        "project_read" => Some((McpToolKind::ProjectRead, ToolIcon::Ice)),
        "project_create" => Some((McpToolKind::ProjectCreate, ToolIcon::Ice)),
        "project_update" => Some((McpToolKind::ProjectUpdate, ToolIcon::Ice)),
        "project_delete" => Some((McpToolKind::ProjectDelete, ToolIcon::Ice)),
        "project_clone" => Some((McpToolKind::ProjectClone, ToolIcon::Ice)),
        "worktree_status" => Some((McpToolKind::WorktreeStatus, ToolIcon::Ice)),
        "worktree_list" => Some((McpToolKind::WorktreeList, ToolIcon::Ice)),
        "worktree_handoff" => Some((McpToolKind::WorktreeHandoff, ToolIcon::Ice)),
        "theme_read" => Some((McpToolKind::ThemeRead, ToolIcon::Ice)),
        "theme_set" => Some((McpToolKind::ThemeSet, ToolIcon::Ice)),
        "schedule_task" => Some((McpToolKind::ScheduleTask, ToolIcon::Ice)),
        "list_scheduled_tasks" => Some((McpToolKind::ListScheduledTasks, ToolIcon::Ice)),
        "delete_scheduled_task" => Some((McpToolKind::DeleteScheduledTask, ToolIcon::Ice)),
        "run_scheduled_task_now" => Some((McpToolKind::RunScheduledTaskNow, ToolIcon::Ice)),
        "request_secret" => Some((McpToolKind::RequestSecret, ToolIcon::Ice)),
        "send_to_user" => Some((McpToolKind::SendToUser, ToolIcon::Ice)),
        "submit_output" => Some((McpToolKind::SubmitOutput, ToolIcon::Ice)),
        "background_wait" => Some((McpToolKind::BackgroundWait, ToolIcon::Ice)),
        "workflow" | "workflow_stop" => Some((McpToolKind::Workflow, ToolIcon::Ice)),
        "html_preview" => Some((McpToolKind::HtmlPreview, ToolIcon::Browser)),
        "html_render" => Some((McpToolKind::HtmlRender, ToolIcon::Browser)),
        "tool_search" => Some((McpToolKind::ToolSearch, ToolIcon::Tool)),
        "tool_call" => Some((McpToolKind::ToolCall, ToolIcon::Tool)),
        "list_issues" | "read_issue" | "create_issue" | "comment_on_issue" | "set_issue_state"
        | "link_issue" | "unlink_issue" | "list_thread_issues" => {
            Some((McpToolKind::Issues, ToolIcon::Ice))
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
        | "pull_request_merge"
        | "ci_logs"
        | "ci_rerun" => Some((McpToolKind::PullRequests, ToolIcon::PullRequest)),
        other if other.starts_with("preview_") => {
            Some((McpToolKind::PreviewBrowser, ToolIcon::Browser))
        }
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
    let (kind, _) = lookup(tool)?;
    Some(i18n::current().mcp_tool_copy(kind).running.to_owned())
}

pub(super) fn entry_label(activity: &Activity) -> Option<(String, ToolIcon)> {
    let tool = resolve_tool_name(activity)?;
    let (kind, icon) = lookup(tool)?;
    let locale = i18n::current();
    let copy = locale.mcp_tool_copy(kind);
    let is_running = activity.status == ActivityStatus::Running;
    let label = if is_running {
        copy.running.to_owned()
    } else if kind == McpToolKind::ThreadRead
        && let Some(title) = detail_thread_title(activity)
    {
        locale.mcp_read_thread_entry(&title)
    } else {
        copy.completed.to_owned()
    };
    Some((label, icon))
}

pub(super) fn summary_phrase(activity: &Activity) -> Option<(&'static str, Option<String>)> {
    let tool = resolve_tool_name(activity)?;
    let (kind, _) = lookup(tool)?;
    let locale = i18n::current();
    let copy = locale.mcp_tool_copy(kind);
    if kind == McpToolKind::ThreadRead
        && let Some(title) = detail_thread_title(activity)
    {
        return Some((
            copy.summary_group,
            Some(locale.mcp_read_thread_summary(&title)),
        ));
    }
    Some((copy.summary_group, None))
}
