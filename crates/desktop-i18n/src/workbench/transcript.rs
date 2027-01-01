use super::Locale;
use ice::orchestration::{ActivityStatus, ProviderRetry, RetryReason};

pub struct Text {
    pub new_thread: &'static str,
    pub jump_to_latest: &'static str,
    pub turn_diff: &'static str,
    pub no_text_patch: &'static str,
    pub starting: &'static str,
    pub working: &'static str,
    pub stopped: &'static str,
    pub failed: &'static str,
    pub completed: &'static str,
    pub steer: &'static str,
    pub steered_active_turn: &'static str,
    pub steer_submitted: &'static str,
    pub steer_included: &'static str,
    pub steer_receipt_hint: &'static str,
    pub restore_follow_up: &'static str,
    pub restore_hint: &'static str,
    pub draft_occupied: &'static str,
    pub wait_starting: &'static str,
    pub wait_response: &'static str,
    pub wait_tool: &'static str,
    pub stop_waiting: &'static str,
    pub copy_message: &'static str,
    pub edit_from_here: &'static str,
    pub show_in_folder: &'static str,
    pub changed_files: &'static str,
    pub open_diff: &'static str,
    pub copy_turn: &'static str,
    pub forking: &'static str,
    pub fork_from_response: &'static str,

    // Subagent card statuses
    pub subagent_cancelled: &'static str,
    pub subagent_running: &'static str,
    pub subagent_starting: &'static str,
    pub delegated_task_completed: &'static str,
    pub delegated_task_failed: &'static str,
    pub delegated_task_stopped: &'static str,

    // Context compaction markers
    pub compacting_context: &'static str,
    pub context_compacted: &'static str,
    pub context_compaction_failed: &'static str,
    pub context_compaction_stopped: &'static str,

    // Activity live & details
    pub reading_files: &'static str,
    pub thinking: &'static str,
    pub editing_files: &'static str,
    pub searching: &'static str,
    pub planning: &'static str,
    pub reasoning_fallback: &'static str,
    pub command: &'static str,
    pub copy_command: &'static str,
    pub output: &'static str,
    pub details: &'static str,
    pub copy_output: &'static str,

    // Link menu, navigation, prose, visualization
    pub open_in_editor: &'static str,
    pub open_in_browser: &'static str,
    pub open_in_system_browser: &'static str,
    pub show_more: &'static str,
    pub show_less: &'static str,
    pub copy_table: &'static str,
    pub table_markdown: &'static str,
    pub table_csv: &'static str,
    pub table_html: &'static str,
    pub table_chat: &'static str,
    pub table_png: &'static str,
    pub table_copied: &'static str,
    pub table_copy_failed: &'static str,
    pub table_too_large: &'static str,
    pub copy_relative_path: &'static str,
    pub copy_full_path: &'static str,
    pub user_message: &'static str,
    pub disable_line_wrap: &'static str,
    pub wrap_lines: &'static str,
    pub show_diagram: &'static str,
    pub show_source: &'static str,
    pub diagram_unavailable: &'static str,
    pub image_unavailable: &'static str,
    pub loading_image: &'static str,
    pub load_external_image: &'static str,
    pub open_interactive_preview: &'static str,
    pub loading_visualization: &'static str,
}

const EN: Text = Text {
    new_thread: "New thread",
    jump_to_latest: "Jump to latest",
    turn_diff: "Turn diff",
    no_text_patch: "No text patch for this file",
    starting: "Starting…",
    working: "Working…",
    stopped: "Stopped",
    failed: "Failed",
    completed: "Completed",
    steer: "Steer",
    steered_active_turn: "Steered the active turn",
    steer_submitted: "Submitted · inclusion unconfirmed",
    steer_included: "Added to conversation",
    steer_receipt_hint: "Only some providers confirm inclusion. This status does not indicate whether the request ran.",
    restore_follow_up: "Restore to draft",
    restore_hint: "Check what already ran before sending again. Restoring only fills the composer.",
    draft_occupied: "Keep or stash your current draft before restoring this message.",
    wait_starting: "No startup progress for at least {minutes} min. You can keep waiting.",
    wait_response: "No new response for at least {minutes} min. You can keep waiting.",
    wait_tool: "No tool updates for at least {minutes} min. The tool may still be running.",
    stop_waiting: "Stop turn",
    copy_message: "Copy message",
    edit_from_here: "Edit from here",
    show_in_folder: "Show in folder",
    changed_files: "Changed files",
    open_diff: "Open diff",
    copy_turn: "Copy turn",
    forking: "Forking…",
    fork_from_response: "Fork from this response",

    subagent_cancelled: "Cancelled",
    subagent_running: "Running",
    subagent_starting: "Starting",
    delegated_task_completed: "Delegated task completed",
    delegated_task_failed: "Delegated task failed",
    delegated_task_stopped: "Delegated task stopped",

    compacting_context: "Compacting context",
    context_compacted: "Context compacted",
    context_compaction_failed: "Context compaction failed",
    context_compaction_stopped: "Context compaction stopped",

    reading_files: "Reading files…",
    thinking: "Thinking…",
    editing_files: "Editing files…",
    searching: "Searching…",
    planning: "Planning…",
    reasoning_fallback: "Reasoning",
    command: "Command",
    copy_command: "Copy command",
    output: "Output",
    details: "Details",
    copy_output: "Copy output",

    open_in_editor: "Open in editor",
    open_in_browser: "Open in browser",
    open_in_system_browser: "Open in system browser",
    show_more: "Show more",
    show_less: "Show less",
    copy_table: "Copy table",
    table_markdown: "Copy as Markdown",
    table_csv: "Copy as CSV",
    table_html: "Copy as HTML",
    table_chat: "Copy for chat apps",
    table_png: "Copy as PNG",
    table_copied: "Table copied",
    table_copy_failed: "Could not copy table",
    table_too_large: "This table is too large to copy in this format.",
    copy_relative_path: "Copy relative path",
    copy_full_path: "Copy full path",
    user_message: "User message",
    disable_line_wrap: "Disable line wrap",
    wrap_lines: "Wrap lines",
    show_diagram: "Show diagram",
    show_source: "Show source",
    diagram_unavailable: "Could not preview this diagram. Showing source.",
    image_unavailable: "Image unavailable",
    loading_image: "Loading image…",
    load_external_image: "Click to load external image",
    open_interactive_preview: "Open interactive preview",
    loading_visualization: "Loading visualization…",
};

const ZH_CN: Text = Text {
    new_thread: "新建会话",
    jump_to_latest: "回到底部",
    turn_diff: "本轮差异",
    no_text_patch: "此文件没有文本差异",
    starting: "正在启动…",
    working: "正在处理…",
    stopped: "已停止",
    failed: "失败",
    completed: "已完成",
    steer: "立即引导",
    steered_active_turn: "已引导正在执行的回复",
    steer_submitted: "已提交 · 尚未确认纳入会话",
    steer_included: "已纳入会话",
    steer_receipt_hint: "仅部分提供方会确认消息已纳入会话。这个状态无法说明指令是否已执行。",
    restore_follow_up: "恢复到输入框",
    restore_hint: "只恢复草稿，不会自动发送。再次发送前请核对已执行的操作。",
    draft_occupied: "输入框里还有内容，请先暂存草稿或清空输入框。",
    wait_starting: "启动已至少 {minutes} 分钟没有新进展，可以继续等待。",
    wait_response: "已至少 {minutes} 分钟没有新回复，可以继续等待。",
    wait_tool: "工具已至少 {minutes} 分钟没有新进展，可能仍在运行。",
    stop_waiting: "停止本轮",
    copy_message: "复制消息",
    edit_from_here: "从这里编辑",
    show_in_folder: "在文件夹中显示",
    changed_files: "变更文件",
    open_diff: "查看差异",
    copy_turn: "复制本轮回复",
    forking: "正在分叉…",
    fork_from_response: "从此回复分叉新会话",

    subagent_cancelled: "已取消",
    subagent_running: "运行中",
    subagent_starting: "启动中",
    delegated_task_completed: "委派任务已完成",
    delegated_task_failed: "委派任务失败",
    delegated_task_stopped: "委派任务已停止",

    compacting_context: "正在压缩上下文",
    context_compacted: "上下文已压缩",
    context_compaction_failed: "上下文压缩失败",
    context_compaction_stopped: "上下文压缩已中断",

    reading_files: "正在读取文件…",
    thinking: "正在思考…",
    editing_files: "正在编辑文件…",
    searching: "正在搜索…",
    planning: "正在规划…",
    reasoning_fallback: "思考过程",
    command: "命令",
    copy_command: "复制命令",
    output: "输出",
    details: "详情",
    copy_output: "复制输出",

    open_in_editor: "在编辑器中打开",
    open_in_browser: "在浏览器中打开",
    open_in_system_browser: "在系统浏览器中打开",
    show_more: "展开更多",
    show_less: "收起",
    copy_table: "复制表格",
    table_markdown: "复制为 Markdown",
    table_csv: "复制为 CSV",
    table_html: "复制为 HTML",
    table_chat: "复制为聊天应用格式",
    table_png: "复制为 PNG",
    table_copied: "已复制表格",
    table_copy_failed: "复制表格失败",
    table_too_large: "表格过大，无法按此格式复制。",
    copy_relative_path: "复制相对路径",
    copy_full_path: "复制完整路径",
    user_message: "用户消息",
    disable_line_wrap: "关闭自动换行",
    wrap_lines: "开启自动换行",
    show_diagram: "显示图表",
    show_source: "显示源码",
    diagram_unavailable: "无法预览此图，已显示源码。",
    image_unavailable: "图片不可用",
    loading_image: "正在加载图片…",
    load_external_image: "点击加载外部图片",
    open_interactive_preview: "打开交互式预览",
    loading_visualization: "正在加载可视化…",
};

pub struct ActivityAction {
    pub group: &'static str,
    pub count: usize,
    pub specific: Option<String>,
}

pub struct ActivitySummary<'a> {
    pub ice_actions: Vec<ActivityAction>,
    pub integrations: Vec<&'a str>,
    pub commands: usize,
    pub reads: usize,
    pub edits: usize,
    pub searches: usize,
    pub tools: usize,
    pub agents: usize,
    pub plans: usize,
}

#[derive(Clone, Copy)]
pub struct McpToolCopy {
    pub running: &'static str,
    pub completed: &'static str,
    pub summary_group: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum McpToolKind {
    OrchestratorCapabilities,
    DelegateTask,
    TaskStatus,
    TaskCancel,
    CreateThreads,
    ThreadList,
    ThreadRead,
    ThreadSearch,
    ThreadLaunch,
    ThreadSend,
    ThreadWait,
    ThreadInterrupt,
    ThreadUpdate,
    ThreadConfigure,
    ThreadOrganize,
    ThreadTransfer,
    ThreadHandoff,
    ThreadImport,
    ThreadSendAttachments,
    AttachmentPrepareUpload,
    AttachmentDiscard,
    Queue,
    PendingRequest,
    EnvironmentRead,
    EnvironmentPreferencesUpdate,
    EnvironmentLinks,
    EnvironmentLink,
    EnvironmentUnlink,
    McpServersRead,
    McpServerUpdate,
    ProjectList,
    ProjectRead,
    ProjectCreate,
    ProjectUpdate,
    ProjectDelete,
    ProjectClone,
    WorktreeStatus,
    WorktreeList,
    WorktreeHandoff,
    ThemeRead,
    ThemeSet,
    ScheduleTask,
    ListScheduledTasks,
    DeleteScheduledTask,
    RunScheduledTaskNow,
    RequestSecret,
    SendToUser,
    SubmitOutput,
    BackgroundWait,
    Workflow,
    HtmlPreview,
    HtmlRender,
    ToolSearch,
    ToolCall,
    Issues,
    PullRequests,
    PreviewBrowser,
}

const fn mcp_copy(
    running: &'static str,
    completed: &'static str,
    summary_group: &'static str,
) -> McpToolCopy {
    McpToolCopy {
        running,
        completed,
        summary_group,
    }
}

impl Locale {
    pub fn provider_retry(self, retry: ProviderRetry, status: ActivityStatus) -> String {
        let label = match (self, status) {
            (Self::En, ActivityStatus::Running) => "Retrying provider",
            (Self::En, ActivityStatus::Completed) => "Provider recovered",
            (Self::En, ActivityStatus::Failed) => "Provider retry failed",
            (Self::En, ActivityStatus::Interrupted) => "Provider retry stopped",
            (Self::ZhCn, ActivityStatus::Running) => "正在重试",
            (Self::ZhCn, ActivityStatus::Completed) => "连接已恢复",
            (Self::ZhCn, ActivityStatus::Failed) => "重试失败",
            (Self::ZhCn, ActivityStatus::Interrupted) => "已停止重试",
        };
        let reason = match self {
            Self::En => retry.reason.description(),
            Self::ZhCn => match retry.reason {
                RetryReason::StreamClosed => "响应未完成，数据流提前关闭".into(),
                RetryReason::StreamTimeout => "等待下一段响应超时".into(),
                RetryReason::StreamDisconnected => "响应传输中断".into(),
                RetryReason::Network => "网络连接不可用".into(),
                RetryReason::Http(code) => format!("提供方返回 HTTP {code}"),
                RetryReason::Other => "提供方报告临时错误".into(),
            },
        };
        format!("{label} ({retry}) · {reason}")
    }

    pub const fn transcript(self) -> &'static Text {
        match self {
            Self::En => &EN,
            Self::ZhCn => &ZH_CN,
        }
    }

    pub fn changed_files_count(self, count: usize) -> String {
        match self {
            Self::En => match count {
                0 => EN.changed_files.into(),
                1 => "1 changed file".into(),
                n => format!("{n} changed files"),
            },
            Self::ZhCn => match count {
                0 => ZH_CN.changed_files.into(),
                n => format!("{n} 个变更文件"),
            },
        }
    }

    pub fn duration_text(self, seconds: i64) -> String {
        match self {
            Self::En => {
                if seconds < 60 {
                    format!("{seconds}s")
                } else {
                    format!("{}m {}s", seconds / 60, seconds % 60)
                }
            }
            Self::ZhCn => {
                if seconds < 60 {
                    format!("{seconds} 秒")
                } else {
                    format!("{} 分 {} 秒", seconds / 60, seconds % 60)
                }
            }
        }
    }

    pub fn worked_for(self, seconds: i64) -> String {
        let duration = self.duration_text(seconds);
        match self {
            Self::En => format!("Worked for {duration}"),
            Self::ZhCn => format!("耗时 {duration}"),
        }
    }

    pub fn stopped_after(self, seconds: i64) -> String {
        let duration = self.duration_text(seconds);
        match self {
            Self::En => format!("Stopped after {duration}"),
            Self::ZhCn => format!("已停止 · 耗时 {duration}"),
        }
    }

    pub fn failed_after(self, seconds: i64) -> String {
        let duration = self.duration_text(seconds);
        match self {
            Self::En => format!("Failed after {duration}"),
            Self::ZhCn => format!("失败 · 耗时 {duration}"),
        }
    }

    pub fn activity_using_integration(self, integration: &str, tool: &str) -> String {
        match self {
            Self::En => format!("Using {integration} · {tool}"),
            Self::ZhCn => format!("正在使用 {integration} · {tool}"),
        }
    }

    pub fn activity_running(self, command: &str) -> String {
        match self {
            Self::En => format!("Running {command}"),
            Self::ZhCn => format!("正在运行 {command}"),
        }
    }

    pub fn activity_using_tool(self, tool: &str) -> String {
        match self {
            Self::En => format!("Using {tool}"),
            Self::ZhCn => format!("正在使用 {tool}"),
        }
    }

    pub fn activity_summary(self, summary: ActivitySummary<'_>) -> Option<String> {
        let mut parts: Vec<String> = summary
            .ice_actions
            .into_iter()
            .map(|action| {
                if let Some(specific) = action.specific
                    && action.count == 1
                {
                    specific
                } else {
                    match self {
                        Self::En if action.count == 1 => format!("{} 1 time", action.group),
                        Self::En => format!("{} {} times", action.group, action.count),
                        Self::ZhCn => format!("{} {} 次", action.group, action.count),
                    }
                }
            })
            .collect();
        parts.extend(summary.integrations.into_iter().map(|name| match self {
            Self::En => format!("used {name} integration"),
            Self::ZhCn => format!("使用 {name} 集成"),
        }));
        match self {
            Self::En => {
                for (count, verb, noun, plural) in [
                    (summary.commands, "ran", "command", "commands"),
                    (summary.reads, "read", "file", "files"),
                    (summary.edits, "made", "edit", "edits"),
                    (summary.searches, "ran", "search", "searches"),
                    (summary.tools, "made", "tool call", "tool calls"),
                    (summary.agents, "ran", "agent action", "agent actions"),
                    (summary.plans, "updated", "plan", "plans"),
                ] {
                    if count > 0 {
                        parts.push(format!(
                            "{verb} {count} {}",
                            if count == 1 { noun } else { plural }
                        ));
                    }
                }
                let last = parts.pop()?;
                let mut title = match parts.len() {
                    0 => last,
                    1 => format!("{} and {last}", parts[0]),
                    _ => format!("{}, and {last}", parts.join(", ")),
                };
                if let Some(first) = title.get_mut(..1) {
                    first.make_ascii_uppercase();
                }
                Some(title)
            }
            Self::ZhCn => {
                for (count, verb, unit) in [
                    (summary.commands, "执行", "条命令"),
                    (summary.reads, "读取", "个文件"),
                    (summary.edits, "完成", "处编辑"),
                    (summary.searches, "执行", "次搜索"),
                    (summary.tools, "调用", "次工具"),
                    (summary.agents, "执行", "项智能体操作"),
                    (summary.plans, "更新", "次计划"),
                ] {
                    if count > 0 {
                        parts.push(format!("{verb} {count} {unit}"));
                    }
                }
                if parts.is_empty() {
                    None
                } else {
                    Some(parts.join("、"))
                }
            }
        }
    }

    pub const fn mcp_tool_copy(self, kind: McpToolKind) -> McpToolCopy {
        match (self, kind) {
            (Self::En, McpToolKind::OrchestratorCapabilities) => mcp_copy(
                "Checking orchestration capabilities…",
                "Checked orchestration capabilities",
                "checked orchestration capabilities",
            ),
            (Self::ZhCn, McpToolKind::OrchestratorCapabilities) => {
                mcp_copy("正在检查编排能力…", "已检查编排能力", "检查编排能力")
            }
            (Self::En, McpToolKind::DelegateTask) => mcp_copy(
                "Delegating a child task…",
                "Delegated a child task",
                "delegated child task",
            ),
            (Self::ZhCn, McpToolKind::DelegateTask) => {
                mcp_copy("正在委派子任务…", "已委派子任务", "委派子任务")
            }
            (Self::En, McpToolKind::TaskStatus) => mcp_copy(
                "Checking delegated task status…",
                "Checked delegated task status",
                "checked delegated task status",
            ),
            (Self::ZhCn, McpToolKind::TaskStatus) => mcp_copy(
                "正在检查委派任务状态…",
                "已检查委派任务状态",
                "检查委派任务状态",
            ),
            (Self::En, McpToolKind::TaskCancel) => mcp_copy(
                "Canceling delegated task…",
                "Canceled delegated task",
                "canceled delegated task",
            ),
            (Self::ZhCn, McpToolKind::TaskCancel) => {
                mcp_copy("正在取消委派任务…", "已取消委派任务", "取消委派任务")
            }
            (Self::En, McpToolKind::CreateThreads) => {
                mcp_copy("Creating threads…", "Created threads", "created threads")
            }
            (Self::ZhCn, McpToolKind::CreateThreads) => {
                mcp_copy("正在创建会话…", "已创建会话", "创建会话")
            }
            (Self::En, McpToolKind::ThreadList) => {
                mcp_copy("Listing threads…", "Listed threads", "listed threads")
            }
            (Self::ZhCn, McpToolKind::ThreadList) => {
                mcp_copy("正在列出会话…", "已列出会话", "列出会话")
            }
            (Self::En, McpToolKind::ThreadRead) => {
                mcp_copy("Reading thread…", "Read thread", "read thread")
            }
            (Self::ZhCn, McpToolKind::ThreadRead) => {
                mcp_copy("正在读取会话…", "已读取会话", "读取会话")
            }
            (Self::En, McpToolKind::ThreadSearch) => {
                mcp_copy("Searching threads…", "Searched threads", "searched threads")
            }
            (Self::ZhCn, McpToolKind::ThreadSearch) => {
                mcp_copy("正在搜索会话…", "已搜索会话", "搜索会话")
            }
            (Self::En, McpToolKind::ThreadLaunch) => {
                mcp_copy("Launching thread…", "Launched thread", "launched thread")
            }
            (Self::ZhCn, McpToolKind::ThreadLaunch) => {
                mcp_copy("正在启动会话…", "已启动会话", "启动会话")
            }
            (Self::En, McpToolKind::ThreadSend) => mcp_copy(
                "Sending message to thread…",
                "Sent message to thread",
                "sent message to thread",
            ),
            (Self::ZhCn, McpToolKind::ThreadSend) => {
                mcp_copy("正在向会话发送消息…", "已向会话发送消息", "向会话发送消息")
            }
            (Self::En, McpToolKind::ThreadWait) => mcp_copy(
                "Waiting for thread…",
                "Waited for thread",
                "waited for thread",
            ),
            (Self::ZhCn, McpToolKind::ThreadWait) => {
                mcp_copy("正在等待会话…", "已等待会话", "等待会话")
            }
            (Self::En, McpToolKind::ThreadInterrupt) => mcp_copy(
                "Interrupting thread…",
                "Interrupted thread",
                "interrupted thread",
            ),
            (Self::ZhCn, McpToolKind::ThreadInterrupt) => {
                mcp_copy("正在中断会话…", "已中断会话", "中断会话")
            }
            (Self::En, McpToolKind::ThreadUpdate) => mcp_copy(
                "Updating thread metadata…",
                "Updated thread metadata",
                "updated thread metadata",
            ),
            (Self::ZhCn, McpToolKind::ThreadUpdate) => {
                mcp_copy("正在更新会话信息…", "已更新会话信息", "更新会话信息")
            }
            (Self::En, McpToolKind::ThreadConfigure) => mcp_copy(
                "Configuring thread…",
                "Configured thread",
                "configured thread",
            ),
            (Self::ZhCn, McpToolKind::ThreadConfigure) => {
                mcp_copy("正在配置会话…", "已配置会话", "配置会话")
            }
            (Self::En, McpToolKind::ThreadOrganize) => {
                mcp_copy("Organizing thread…", "Organized thread", "organized thread")
            }
            (Self::ZhCn, McpToolKind::ThreadOrganize) => {
                mcp_copy("正在整理会话…", "已整理会话", "整理会话")
            }
            (Self::En, McpToolKind::ThreadTransfer) => mcp_copy(
                "Transferring thread context…",
                "Transferred thread context",
                "transferred thread context",
            ),
            (Self::ZhCn, McpToolKind::ThreadTransfer) => {
                mcp_copy("正在转移会话上下文…", "已转移会话上下文", "转移会话上下文")
            }
            (Self::En, McpToolKind::ThreadHandoff) => mcp_copy(
                "Proposing thread handoff…",
                "Proposed thread handoff",
                "proposed thread handoff",
            ),
            (Self::ZhCn, McpToolKind::ThreadHandoff) => {
                mcp_copy("正在发起会话迁移…", "已发起会话迁移", "发起会话迁移")
            }
            (Self::En, McpToolKind::ThreadImport) => {
                mcp_copy("Importing thread…", "Imported thread", "imported thread")
            }
            (Self::ZhCn, McpToolKind::ThreadImport) => {
                mcp_copy("正在导入会话…", "已导入会话", "导入会话")
            }
            (Self::En, McpToolKind::ThreadSendAttachments) => mcp_copy(
                "Sending attachments…",
                "Sent attachments",
                "sent attachments",
            ),
            (Self::ZhCn, McpToolKind::ThreadSendAttachments) => {
                mcp_copy("正在发送附件…", "已发送附件", "发送附件")
            }
            (Self::En, McpToolKind::AttachmentPrepareUpload) => mcp_copy(
                "Preparing attachment upload…",
                "Prepared attachment upload",
                "prepared attachment upload",
            ),
            (Self::ZhCn, McpToolKind::AttachmentPrepareUpload) => {
                mcp_copy("正在准备上传附件…", "已准备上传附件", "准备上传附件")
            }
            (Self::En, McpToolKind::AttachmentDiscard) => mcp_copy(
                "Discarding attachment…",
                "Discarded attachment",
                "discarded attachment",
            ),
            (Self::ZhCn, McpToolKind::AttachmentDiscard) => {
                mcp_copy("正在丢弃附件…", "已丢弃附件", "丢弃附件")
            }
            (Self::En, McpToolKind::Queue) => mcp_copy(
                "Managing queued messages…",
                "Managed queued messages",
                "managed queued messages",
            ),
            (Self::ZhCn, McpToolKind::Queue) => {
                mcp_copy("正在管理排队消息…", "已管理排队消息", "管理排队消息")
            }
            (Self::En, McpToolKind::PendingRequest) => mcp_copy(
                "Handling pending requests…",
                "Handled pending requests",
                "handled pending requests",
            ),
            (Self::ZhCn, McpToolKind::PendingRequest) => {
                mcp_copy("正在处理待办请求…", "已处理待办请求", "处理待办请求")
            }
            (Self::En, McpToolKind::EnvironmentRead) => mcp_copy(
                "Reading environment settings…",
                "Read environment settings",
                "read environment settings",
            ),
            (Self::ZhCn, McpToolKind::EnvironmentRead) => {
                mcp_copy("正在读取环境设置…", "已读取环境设置", "读取环境设置")
            }
            (Self::En, McpToolKind::EnvironmentPreferencesUpdate) => mcp_copy(
                "Updating environment settings…",
                "Updated environment settings",
                "updated environment settings",
            ),
            (Self::ZhCn, McpToolKind::EnvironmentPreferencesUpdate) => {
                mcp_copy("正在更新环境设置…", "已更新环境设置", "更新环境设置")
            }
            (Self::En, McpToolKind::EnvironmentLinks) => mcp_copy(
                "Checking linked environments…",
                "Checked linked environments",
                "checked linked environments",
            ),
            (Self::ZhCn, McpToolKind::EnvironmentLinks) => {
                mcp_copy("正在检查关联环境…", "已检查关联环境", "检查关联环境")
            }
            (Self::En, McpToolKind::EnvironmentLink) => mcp_copy(
                "Requesting environment link…",
                "Requested environment link",
                "requested environment link",
            ),
            (Self::ZhCn, McpToolKind::EnvironmentLink) => {
                mcp_copy("正在请求关联环境…", "已请求关联环境", "请求关联环境")
            }
            (Self::En, McpToolKind::EnvironmentUnlink) => mcp_copy(
                "Unlinking environment…",
                "Unlinked environment",
                "unlinked environment",
            ),
            (Self::ZhCn, McpToolKind::EnvironmentUnlink) => {
                mcp_copy("正在解除环境关联…", "已解除环境关联", "解除环境关联")
            }
            (Self::En, McpToolKind::McpServersRead) => mcp_copy(
                "Reading MCP servers…",
                "Read MCP servers",
                "read MCP servers",
            ),
            (Self::ZhCn, McpToolKind::McpServersRead) => mcp_copy(
                "正在读取 MCP 服务器…",
                "已读取 MCP 服务器",
                "读取 MCP 服务器",
            ),
            (Self::En, McpToolKind::McpServerUpdate) => mcp_copy(
                "Updating MCP server…",
                "Updated MCP server",
                "updated MCP server",
            ),
            (Self::ZhCn, McpToolKind::McpServerUpdate) => mcp_copy(
                "正在更新 MCP 服务器…",
                "已更新 MCP 服务器",
                "更新 MCP 服务器",
            ),
            (Self::En, McpToolKind::ProjectList) => {
                mcp_copy("Listing projects…", "Listed projects", "listed projects")
            }
            (Self::ZhCn, McpToolKind::ProjectList) => {
                mcp_copy("正在列出项目…", "已列出项目", "列出项目")
            }
            (Self::En, McpToolKind::ProjectRead) => {
                mcp_copy("Reading project…", "Read project", "read project")
            }
            (Self::ZhCn, McpToolKind::ProjectRead) => {
                mcp_copy("正在读取项目…", "已读取项目", "读取项目")
            }
            (Self::En, McpToolKind::ProjectCreate) => mcp_copy(
                "Registering project…",
                "Registered project",
                "registered project",
            ),
            (Self::ZhCn, McpToolKind::ProjectCreate) => {
                mcp_copy("正在注册项目…", "已注册项目", "注册项目")
            }
            (Self::En, McpToolKind::ProjectUpdate) => {
                mcp_copy("Updating project…", "Updated project", "updated project")
            }
            (Self::ZhCn, McpToolKind::ProjectUpdate) => {
                mcp_copy("正在更新项目…", "已更新项目", "更新项目")
            }
            (Self::En, McpToolKind::ProjectDelete) => {
                mcp_copy("Removing project…", "Removed project", "removed project")
            }
            (Self::ZhCn, McpToolKind::ProjectDelete) => {
                mcp_copy("正在移除项目…", "已移除项目", "移除项目")
            }
            (Self::En, McpToolKind::ProjectClone) => mcp_copy(
                "Cloning repository…",
                "Cloned repository",
                "cloned repository",
            ),
            (Self::ZhCn, McpToolKind::ProjectClone) => {
                mcp_copy("正在克隆仓库…", "已克隆仓库", "克隆仓库")
            }
            (Self::En, McpToolKind::WorktreeStatus) => mcp_copy(
                "Checking worktree status…",
                "Checked worktree status",
                "checked worktree status",
            ),
            (Self::ZhCn, McpToolKind::WorktreeStatus) => {
                mcp_copy("正在检查工作树状态…", "已检查工作树状态", "检查工作树状态")
            }
            (Self::En, McpToolKind::WorktreeList) => {
                mcp_copy("Listing worktrees…", "Listed worktrees", "listed worktrees")
            }
            (Self::ZhCn, McpToolKind::WorktreeList) => {
                mcp_copy("正在列出工作树…", "已列出工作树", "列出工作树")
            }
            (Self::En, McpToolKind::WorktreeHandoff) => mcp_copy(
                "Moving thread to worktree…",
                "Moved thread to worktree",
                "moved thread to worktree",
            ),
            (Self::ZhCn, McpToolKind::WorktreeHandoff) => mcp_copy(
                "正在将会话迁至工作树…",
                "已将会话迁至工作树",
                "将会话迁至工作树",
            ),
            (Self::En, McpToolKind::ThemeRead) => {
                mcp_copy("Reading themes…", "Read themes", "read themes")
            }
            (Self::ZhCn, McpToolKind::ThemeRead) => {
                mcp_copy("正在读取主题…", "已读取主题", "读取主题")
            }
            (Self::En, McpToolKind::ThemeSet) => {
                mcp_copy("Updating theme…", "Updated theme", "updated theme")
            }
            (Self::ZhCn, McpToolKind::ThemeSet) => {
                mcp_copy("正在更新主题…", "已更新主题", "更新主题")
            }
            (Self::En, McpToolKind::ScheduleTask) => {
                mcp_copy("Scheduling task…", "Scheduled task", "scheduled task")
            }
            (Self::ZhCn, McpToolKind::ScheduleTask) => {
                mcp_copy("正在创建定时任务…", "已创建定时任务", "创建定时任务")
            }
            (Self::En, McpToolKind::ListScheduledTasks) => mcp_copy(
                "Listing scheduled tasks…",
                "Listed scheduled tasks",
                "listed scheduled tasks",
            ),
            (Self::ZhCn, McpToolKind::ListScheduledTasks) => {
                mcp_copy("正在列出定时任务…", "已列出定时任务", "列出定时任务")
            }
            (Self::En, McpToolKind::DeleteScheduledTask) => mcp_copy(
                "Deleting scheduled task…",
                "Deleted scheduled task",
                "deleted scheduled task",
            ),
            (Self::ZhCn, McpToolKind::DeleteScheduledTask) => {
                mcp_copy("正在删除定时任务…", "已删除定时任务", "删除定时任务")
            }
            (Self::En, McpToolKind::RunScheduledTaskNow) => mcp_copy(
                "Running scheduled task…",
                "Started scheduled task",
                "started scheduled task",
            ),
            (Self::ZhCn, McpToolKind::RunScheduledTaskNow) => {
                mcp_copy("正在运行定时任务…", "已启动定时任务", "启动定时任务")
            }
            (Self::En, McpToolKind::RequestSecret) => mcp_copy(
                "Asking for a secret…",
                "Asked for a secret",
                "asked for a secret",
            ),
            (Self::ZhCn, McpToolKind::RequestSecret) => {
                mcp_copy("正在请求密钥…", "已请求密钥", "请求密钥")
            }
            (Self::En, McpToolKind::SendToUser) => {
                mcp_copy("Sending message…", "Sent message", "sent message")
            }
            (Self::ZhCn, McpToolKind::SendToUser) => {
                mcp_copy("正在发送消息…", "已发送消息", "发送消息")
            }
            (Self::En, McpToolKind::SubmitOutput) => {
                mcp_copy("Submitting output…", "Submitted output", "submitted output")
            }
            (Self::ZhCn, McpToolKind::SubmitOutput) => {
                mcp_copy("正在提交输出…", "已提交输出", "提交输出")
            }
            (Self::En, McpToolKind::BackgroundWait) => mcp_copy(
                "Updating background waits…",
                "Updated background waits",
                "updated background waits",
            ),
            (Self::ZhCn, McpToolKind::BackgroundWait) => {
                mcp_copy("正在更新后台等待…", "已更新后台等待", "更新后台等待")
            }
            (Self::En, McpToolKind::Workflow) => {
                mcp_copy("Managing workflow…", "Managed workflow", "managed workflow")
            }
            (Self::ZhCn, McpToolKind::Workflow) => {
                mcp_copy("正在管理工作流…", "已管理工作流", "管理工作流")
            }
            (Self::En, McpToolKind::HtmlPreview) => {
                mcp_copy("Previewing HTML…", "Previewed HTML", "previewed HTML")
            }
            (Self::ZhCn, McpToolKind::HtmlPreview) => {
                mcp_copy("正在预览 HTML…", "已预览 HTML", "预览 HTML")
            }
            (Self::En, McpToolKind::HtmlRender) => {
                mcp_copy("Rendering HTML…", "Rendered HTML", "rendered HTML")
            }
            (Self::ZhCn, McpToolKind::HtmlRender) => {
                mcp_copy("正在渲染 HTML…", "已渲染 HTML", "渲染 HTML")
            }
            (Self::En, McpToolKind::ToolSearch) => mcp_copy(
                "Searching ICE Code tools…",
                "Searched ICE Code tools",
                "searched ICE Code tools",
            ),
            (Self::ZhCn, McpToolKind::ToolSearch) => mcp_copy(
                "正在搜索 ICE Code 工具…",
                "已搜索 ICE Code 工具",
                "搜索 ICE Code 工具",
            ),
            (Self::En, McpToolKind::ToolCall) => mcp_copy(
                "Running ICE Code tool…",
                "Ran ICE Code tool",
                "ran ICE Code tool",
            ),
            (Self::ZhCn, McpToolKind::ToolCall) => mcp_copy(
                "正在运行 ICE Code 工具…",
                "已运行 ICE Code 工具",
                "运行 ICE Code 工具",
            ),
            (Self::En, McpToolKind::Issues) => mcp_copy(
                "Working with issues…",
                "Worked with issues",
                "worked with issues",
            ),
            (Self::ZhCn, McpToolKind::Issues) => {
                mcp_copy("正在处理议题…", "已处理议题", "处理议题")
            }
            (Self::En, McpToolKind::PullRequests) => mcp_copy(
                "Working with pull requests…",
                "Worked with pull requests",
                "worked with pull requests",
            ),
            (Self::ZhCn, McpToolKind::PullRequests) => {
                mcp_copy("正在处理拉取请求…", "已处理拉取请求", "处理拉取请求")
            }
            (Self::En, McpToolKind::PreviewBrowser) => mcp_copy(
                "Using preview browser…",
                "Used preview browser",
                "used preview browser",
            ),
            (Self::ZhCn, McpToolKind::PreviewBrowser) => {
                mcp_copy("正在使用预览浏览器…", "已使用预览浏览器", "使用预览浏览器")
            }
        }
    }

    pub fn mcp_read_thread_entry(self, title: &str) -> String {
        match self {
            Self::En => format!("Read thread “{title}”"),
            Self::ZhCn => format!("已读取会话“{title}”"),
        }
    }

    pub fn mcp_read_thread_summary(self, title: &str) -> String {
        match self {
            Self::En => format!("read thread “{title}”"),
            Self::ZhCn => format!("读取会话“{title}”"),
        }
    }
}
