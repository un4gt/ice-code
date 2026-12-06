use super::Locale;

pub(in crate::app) struct Text {
    pub(in crate::app) new_thread: &'static str,
    pub(in crate::app) jump_to_latest: &'static str,
    pub(in crate::app) turn_diff: &'static str,
    pub(in crate::app) no_text_patch: &'static str,
    pub(in crate::app) starting: &'static str,
    pub(in crate::app) working: &'static str,
    pub(in crate::app) stopped: &'static str,
    pub(in crate::app) failed: &'static str,
    pub(in crate::app) completed: &'static str,
    pub(in crate::app) steer: &'static str,
    pub(in crate::app) steered_active_turn: &'static str,
    pub(in crate::app) copy_message: &'static str,
    pub(in crate::app) show_in_folder: &'static str,
    pub(in crate::app) changed_files: &'static str,
    pub(in crate::app) open_diff: &'static str,
    pub(in crate::app) copy_turn: &'static str,
    pub(in crate::app) forking: &'static str,
    pub(in crate::app) fork_from_response: &'static str,

    // Activity live & details
    pub(in crate::app) reading_files: &'static str,
    pub(in crate::app) thinking: &'static str,
    pub(in crate::app) editing_files: &'static str,
    pub(in crate::app) searching: &'static str,
    pub(in crate::app) planning: &'static str,
    pub(in crate::app) reasoning_fallback: &'static str,
    pub(in crate::app) output: &'static str,
    pub(in crate::app) details: &'static str,
    pub(in crate::app) copy_output: &'static str,

    // Link menu, navigation, prose, visualization
    pub(in crate::app) open_in_editor: &'static str,
    pub(in crate::app) copy_relative_path: &'static str,
    pub(in crate::app) copy_full_path: &'static str,
    pub(in crate::app) user_message: &'static str,
    pub(in crate::app) disable_line_wrap: &'static str,
    pub(in crate::app) wrap_lines: &'static str,
    pub(in crate::app) image_unavailable: &'static str,
    pub(in crate::app) loading_image: &'static str,
    pub(in crate::app) open_interactive_preview: &'static str,
    pub(in crate::app) loading_visualization: &'static str,
    pub(in crate::app) visualization_requires_local: &'static str,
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
    copy_message: "Copy message",
    show_in_folder: "Show in folder",
    changed_files: "Changed files",
    open_diff: "Open diff",
    copy_turn: "Copy turn",
    forking: "Forking…",
    fork_from_response: "Fork from this response",

    reading_files: "Reading files…",
    thinking: "Thinking…",
    editing_files: "Editing files…",
    searching: "Searching…",
    planning: "Planning…",
    reasoning_fallback: "Reasoning",
    output: "Output",
    details: "Details",
    copy_output: "Copy output",

    open_in_editor: "Open in editor",
    copy_relative_path: "Copy relative path",
    copy_full_path: "Copy full path",
    user_message: "User message",
    disable_line_wrap: "Disable line wrap",
    wrap_lines: "Wrap lines",
    image_unavailable: "Image unavailable",
    loading_image: "Loading image…",
    open_interactive_preview: "Open interactive preview",
    loading_visualization: "Loading visualization…",
    visualization_requires_local: "Visualization requires the local workspace",
};

const ZH_CN: Text = Text {
    new_thread: "新建会话",
    jump_to_latest: "回到底部",
    turn_diff: "本轮差异",
    no_text_patch: "此文件没有文本差异",
    starting: "正在启动…",
    working: "正在处理…",
    stopped: "已停止",
    failed: "执行失败",
    completed: "已完成",
    steer: "引导",
    steered_active_turn: "已引导正在执行的回复",
    copy_message: "复制消息",
    show_in_folder: "在文件夹中显示",
    changed_files: "已更改文件",
    open_diff: "查看差异",
    copy_turn: "复制本轮回复",
    forking: "正在分叉…",
    fork_from_response: "从此回复分叉新会话",

    reading_files: "正在读取文件…",
    thinking: "正在思考…",
    editing_files: "正在编辑文件…",
    searching: "正在搜索…",
    planning: "正在规划…",
    reasoning_fallback: "思考过程",
    output: "输出",
    details: "详情",
    copy_output: "复制输出",

    open_in_editor: "在编辑器中打开",
    copy_relative_path: "复制相对路径",
    copy_full_path: "复制完整路径",
    user_message: "用户消息",
    disable_line_wrap: "关闭自动换行",
    wrap_lines: "开启自动换行",
    image_unavailable: "图片不可用",
    loading_image: "正在加载图片…",
    open_interactive_preview: "打开交互式预览",
    loading_visualization: "正在加载可视化…",
    visualization_requires_local: "可视化需要本地工作区",
};

impl Locale {
    pub(in crate::app) const fn transcript(self) -> &'static Text {
        match self {
            Self::En => &EN,
            Self::ZhCn => &ZH_CN,
        }
    }

    pub(in crate::app) fn changed_files_count(self, count: usize) -> String {
        match self {
            Self::En => match count {
                0 => EN.changed_files.into(),
                1 => "1 changed file".into(),
                n => format!("{n} changed files"),
            },
            Self::ZhCn => match count {
                0 => ZH_CN.changed_files.into(),
                n => format!("{n} 个已更改文件"),
            },
        }
    }

    pub(in crate::app) fn worked_for(self, seconds: i64) -> String {
        match self {
            Self::En => {
                if seconds < 60 {
                    format!("Worked for {seconds}s")
                } else {
                    format!("Worked for {}m {}s", seconds / 60, seconds % 60)
                }
            }
            Self::ZhCn => {
                if seconds < 60 {
                    format!("耗时 {seconds} 秒")
                } else {
                    format!("耗时 {} 分 {} 秒", seconds / 60, seconds % 60)
                }
            }
        }
    }

    pub(in crate::app) fn activity_using_integration(
        self,
        integration: &str,
        tool: &str,
    ) -> String {
        match self {
            Self::En => format!("Using {integration} · {tool}"),
            Self::ZhCn => format!("正在使用 {integration} · {tool}"),
        }
    }

    pub(in crate::app) fn activity_running(self, command: &str) -> String {
        match self {
            Self::En => format!("Running {command}"),
            Self::ZhCn => format!("正在运行 {command}"),
        }
    }

    pub(in crate::app) fn activity_using_tool(self, tool: &str) -> String {
        match self {
            Self::En => format!("Using {tool}"),
            Self::ZhCn => format!("正在使用 {tool}"),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::app) fn activity_summary<'a>(
        self,
        integrations: impl Iterator<Item = &'a str>,
        commands: usize,
        reads: usize,
        edits: usize,
        searches: usize,
        tools: usize,
        agents: usize,
        plans: usize,
    ) -> Option<String> {
        let mut parts: Vec<String> = integrations
            .map(|name| match self {
                Self::En => format!("used {name} integration"),
                Self::ZhCn => format!("使用 {name} 集成"),
            })
            .collect();
        match self {
            Self::En => {
                for (count, verb, noun, plural) in [
                    (commands, "ran", "command", "commands"),
                    (reads, "read", "file", "files"),
                    (edits, "made", "edit", "edits"),
                    (searches, "ran", "search", "searches"),
                    (tools, "made", "tool call", "tool calls"),
                    (agents, "ran", "agent action", "agent actions"),
                    (plans, "updated", "plan", "plans"),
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
                title[..1].make_ascii_uppercase();
                Some(title)
            }
            Self::ZhCn => {
                for (count, verb, unit) in [
                    (commands, "执行", "条命令"),
                    (reads, "读取", "个文件"),
                    (edits, "完成", "处编辑"),
                    (searches, "执行", "次搜索"),
                    (tools, "调用", "次工具"),
                    (agents, "执行", "项智能体操作"),
                    (plans, "更新", "次计划"),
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
}
