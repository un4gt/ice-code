use super::Locale;

pub(in crate::app) mod composer;
pub(in crate::app) mod panels;
pub(in crate::app) mod transcript;

pub(in crate::app) struct Text {
    // Workbench header & empty states
    pub(in crate::app) hide_thread_details: &'static str,
    pub(in crate::app) show_thread_details: &'static str,
    pub(in crate::app) hide_terminal: &'static str,
    pub(in crate::app) show_bottom_terminal: &'static str,
    pub(in crate::app) show_right_panel: &'static str,
    pub(in crate::app) hide_right_panel: &'static str,
    pub(in crate::app) restore_split_view: &'static str,
    pub(in crate::app) expand_right_panel: &'static str,
    pub(in crate::app) back_to_thread: &'static str,
    #[allow(dead_code)]
    pub(in crate::app) remote_checkout: &'static str,
    #[allow(dead_code)]
    pub(in crate::app) current_checkout: &'static str,
    pub(in crate::app) local: &'static str,
    pub(in crate::app) local_ready: &'static str,
    pub(in crate::app) local_workspace_ready: &'static str,
    pub(in crate::app) remote_workspace_ready: &'static str,
    pub(in crate::app) open_workspace: &'static str,
    pub(in crate::app) opening_workspace: &'static str,
    pub(in crate::app) add_project: &'static str,
    pub(in crate::app) home_title: &'static str,
    pub(in crate::app) home_subtitle: &'static str,
    pub(in crate::app) home_connecting: &'static str,
    pub(in crate::app) home_action_local_desc: &'static str,
    pub(in crate::app) home_action_new_desc: &'static str,
    pub(in crate::app) home_action_clone_desc: &'static str,
    pub(in crate::app) home_recent_projects: &'static str,
    pub(in crate::app) home_recent_threads: &'static str,
    pub(in crate::app) home_agents_title: &'static str,
    pub(in crate::app) home_agents_configure: &'static str,
    pub(in crate::app) home_agents_empty: &'static str,
    pub(in crate::app) home_shortcuts_title: &'static str,
    pub(in crate::app) home_shortcut_palette: &'static str,
    pub(in crate::app) home_shortcut_open: &'static str,
    pub(in crate::app) home_shortcut_terminal: &'static str,
    pub(in crate::app) archived_thread_unavailable: &'static str,
    pub(in crate::app) could_not_open_file: &'static str,
    pub(in crate::app) no_supported_editor: &'static str,
    pub(in crate::app) could_not_open_link: &'static str,
    pub(in crate::app) thread_in_another_environment: &'static str,
    pub(in crate::app) settings_title: &'static str,
    pub(in crate::app) connect_workspace_regenerate: &'static str,
    pub(in crate::app) title_regenerated: &'static str,
    pub(in crate::app) thread_action_failed: &'static str,
    pub(in crate::app) could_not_regenerate_title: &'static str,
    pub(in crate::app) could_not_fork_response: &'static str,

    // Sidebar header & toolbar
    pub(in crate::app) toggle_sidebar: &'static str,
    pub(in crate::app) back: &'static str,
    pub(in crate::app) forward: &'static str,
    pub(in crate::app) new_conversation: &'static str,
    pub(in crate::app) new_thread_shortcut: &'static str,
    pub(in crate::app) usage_title: &'static str,
    pub(in crate::app) search_placeholder: &'static str,
    #[allow(dead_code)]
    pub(in crate::app) hide_projects: &'static str,
    #[allow(dead_code)]
    pub(in crate::app) show_projects: &'static str,
    pub(in crate::app) projects_title: &'static str,
    pub(in crate::app) regenerating: &'static str,
    pub(in crate::app) regenerating_title: &'static str,

    // Sidebar sections & empty states
    pub(in crate::app) section_drafts: &'static str,
    pub(in crate::app) section_pinned: &'static str,
    pub(in crate::app) section_active: &'static str,
    pub(in crate::app) section_working: &'static str,
    pub(in crate::app) section_settled: &'static str,
    pub(in crate::app) section_snoozed: &'static str,
    pub(in crate::app) section_archived: &'static str,
    pub(in crate::app) empty_add_project: &'static str,
    pub(in crate::app) empty_no_matching_threads: &'static str,
    pub(in crate::app) empty_no_project_threads: &'static str,
    pub(in crate::app) unsent_draft: &'static str,
    pub(in crate::app) draft_heading_stacked: &'static str,
    pub(in crate::app) draft_heading_prefix: &'static str,
    pub(in crate::app) draft_heading_suffix: &'static str,
    pub(in crate::app) draft_terminal: &'static str,
    pub(in crate::app) draft_starter_explore_title: &'static str,
    pub(in crate::app) draft_starter_explore_desc: &'static str,
    pub(in crate::app) draft_starter_review_title: &'static str,
    pub(in crate::app) draft_starter_review_desc: &'static str,
    pub(in crate::app) draft_starter_build_title: &'static str,
    pub(in crate::app) draft_starter_build_desc: &'static str,

    // Sidebar context menu
    pub(in crate::app) menu_path: &'static str,
    pub(in crate::app) menu_branch: &'static str,
    pub(in crate::app) menu_discard_draft: &'static str,
    pub(in crate::app) menu_copy: &'static str,
    pub(in crate::app) menu_project_settings: &'static str,
    pub(in crate::app) menu_new_thread_in_project: &'static str,
    pub(in crate::app) menu_unpin_thread: &'static str,
    pub(in crate::app) menu_pin_thread: &'static str,
    pub(in crate::app) menu_activate_thread: &'static str,
    pub(in crate::app) menu_settle_thread: &'static str,
    pub(in crate::app) menu_wake_thread: &'static str,
    pub(in crate::app) menu_snooze: &'static str,
    pub(in crate::app) menu_custom_snooze: &'static str,
    pub(in crate::app) menu_regenerate_title: &'static str,
    pub(in crate::app) menu_show_all_projects: &'static str,
    pub(in crate::app) menu_restore_thread: &'static str,
    pub(in crate::app) menu_archive_thread: &'static str,
    pub(in crate::app) menu_rename_thread: &'static str,
    pub(in crate::app) menu_mark_read: &'static str,
    pub(in crate::app) menu_mark_unread: &'static str,
    pub(in crate::app) menu_thread: &'static str,
    pub(in crate::app) menu_thread_id: &'static str,

    // Snooze presets
    pub(in crate::app) snooze_1h: &'static str,
    pub(in crate::app) snooze_3h: &'static str,
    pub(in crate::app) snooze_today_18: &'static str,
    pub(in crate::app) snooze_tomorrow_9: &'static str,
    pub(in crate::app) snooze_next_monday_9: &'static str,

    // Sidebar dialogs
    pub(in crate::app) dialog_thread_title_placeholder: &'static str,
    pub(in crate::app) dialog_rename_action: &'static str,
    pub(in crate::app) dialog_snooze_title: &'static str,
    pub(in crate::app) dialog_snooze_desc: &'static str,
    pub(in crate::app) dialog_snooze_invalid: &'static str,
    pub(in crate::app) dialog_unpin_action: &'static str,
    pub(in crate::app) dialog_archive_action: &'static str,
    pub(in crate::app) dialog_delete_title: &'static str,

    // File actions
    pub(in crate::app) reveal_in_file_manager: &'static str,
}

const EN: Text = Text {
    hide_thread_details: "Hide thread details (Ctrl+Shift+B)",
    show_thread_details: "Show thread details (Ctrl+Shift+B)",
    hide_terminal: "Hide terminal (Ctrl+J)",
    show_bottom_terminal: "Show bottom terminal (Ctrl+J)",
    show_right_panel: "Show right panel (Ctrl+Alt+B)",
    hide_right_panel: "Hide right panel (Ctrl+Alt+B)",
    restore_split_view: "Restore split view (Ctrl+Alt+E)",
    expand_right_panel: "Expand right panel (Ctrl+Alt+E)",
    back_to_thread: "Back to thread",
    remote_checkout: "Remote checkout",
    current_checkout: "Current checkout",
    local: "Local",
    local_ready: "Local ready",
    local_workspace_ready: "Local workspace ready",
    remote_workspace_ready: "Remote workspace",
    open_workspace: "Open a workspace",
    opening_workspace: "Opening workspace…",
    add_project: "Add project",
    home_title: "Home",
    home_subtitle: "Open a local repository, start a fresh folder, or clone from Git to begin.",
    home_connecting: "Connecting to local workspace…",
    home_action_local_desc: "Open an existing repository on this machine",
    home_action_new_desc: "Initialize a fresh project folder",
    home_action_clone_desc: "Clone a Git repository from URL",
    home_recent_projects: "Recent workspaces",
    home_recent_threads: "Recent threads",
    home_agents_title: "Agents",
    home_agents_configure: "Configure",
    home_agents_empty: "No coding agents detected yet",
    home_shortcuts_title: "Shortcuts",
    home_shortcut_palette: "Command palette",
    home_shortcut_open: "Open project",
    home_shortcut_terminal: "Toggle terminal",
    archived_thread_unavailable: "The archived thread is unavailable",
    could_not_open_file: "Could not open file",
    no_supported_editor: "No supported local editor detected",
    could_not_open_link: "Could not open link",
    thread_in_another_environment: "Thread is in another environment",
    settings_title: "Settings",
    connect_workspace_regenerate: "Connect to the workspace to regenerate its title",
    title_regenerated: "Thread title regenerated",
    thread_action_failed: "Thread action failed",
    could_not_regenerate_title: "Could not regenerate title",
    could_not_fork_response: "Could not fork this response",

    toggle_sidebar: "Toggle sidebar (Ctrl+B)",
    back: "Back",
    forward: "Forward",
    new_conversation: "New conversation",
    new_thread_shortcut: "New thread (Ctrl+N)",
    usage_title: "Usage",
    search_placeholder: "Search",
    hide_projects: "Hide projects",
    show_projects: "Show projects",
    projects_title: "Projects",
    regenerating: "Regenerating…",
    regenerating_title: "Regenerating title…",

    section_drafts: "Drafts",
    section_pinned: "Pinned",
    section_active: "Active",
    section_working: "Working",
    section_settled: "Settled",
    section_snoozed: "Snoozed",
    section_archived: "Archived",
    empty_add_project: "Add a project to get started.",
    empty_no_matching_threads: "No matching threads",
    empty_no_project_threads: "No threads in this project",
    unsent_draft: "Unsent draft",
    draft_heading_stacked: "What should we build?",
    draft_heading_prefix: "What should we build in",
    draft_heading_suffix: "",
    draft_terminal: "Terminal",
    draft_starter_explore_title: "Explore codebase",
    draft_starter_explore_desc: "Summarize modules and main entry points",
    draft_starter_review_title: "Review & debug",
    draft_starter_review_desc: "Audit edge cases and recent regressions",
    draft_starter_build_title: "Build a feature",
    draft_starter_build_desc: "Plan architecture first, then implement",

    menu_path: "Path",
    menu_branch: "Branch",
    menu_discard_draft: "Discard draft",
    menu_copy: "Copy",
    menu_project_settings: "Project settings",
    menu_new_thread_in_project: "New thread in project",
    menu_unpin_thread: "Unpin thread",
    menu_pin_thread: "Pin thread",
    menu_activate_thread: "Activate thread",
    menu_settle_thread: "Settle thread",
    menu_wake_thread: "Wake thread",
    menu_snooze: "Snooze",
    menu_custom_snooze: "Custom…",
    menu_regenerate_title: "Regenerate title",
    menu_show_all_projects: "Show all projects",
    menu_restore_thread: "Restore thread",
    menu_archive_thread: "Archive thread",
    menu_rename_thread: "Rename thread",
    menu_mark_read: "Mark as read",
    menu_mark_unread: "Mark unread",
    menu_thread: "Thread",
    menu_thread_id: "Thread ID",

    snooze_1h: "In 1 hour",
    snooze_3h: "In 3 hours",
    snooze_today_18: "Today at 18:00",
    snooze_tomorrow_9: "Tomorrow at 09:00",
    snooze_next_monday_9: "Next Monday at 09:00",

    dialog_thread_title_placeholder: "Thread title",
    dialog_rename_action: "Rename",
    dialog_snooze_title: "Snooze thread",
    dialog_snooze_desc: "Enter a future date and time in your local time zone.",
    dialog_snooze_invalid: "Enter a valid future time as YYYY-MM-DD HH:MM.",
    dialog_unpin_action: "Unpin",
    dialog_archive_action: "Archive",
    dialog_delete_title: "Delete thread",

    #[cfg(windows)]
    reveal_in_file_manager: "Reveal in File Explorer",
    #[cfg(not(windows))]
    reveal_in_file_manager: "Reveal in file manager",
};

const ZH_CN: Text = Text {
    hide_thread_details: "隐藏会话详情栏 (Ctrl+Shift+B)",
    show_thread_details: "显示会话详情栏 (Ctrl+Shift+B)",
    hide_terminal: "隐藏终端 (Ctrl+J)",
    show_bottom_terminal: "显示底部终端 (Ctrl+J)",
    show_right_panel: "显示右侧面板 (Ctrl+Alt+B)",
    hide_right_panel: "隐藏右侧面板 (Ctrl+Alt+B)",
    restore_split_view: "还原分栏视图 (Ctrl+Alt+E)",
    expand_right_panel: "展开右侧面板 (Ctrl+Alt+E)",
    back_to_thread: "返回主会话",
    remote_checkout: "远端目录",
    current_checkout: "当前目录",
    local: "本地",
    local_ready: "本地就绪",
    local_workspace_ready: "本地工作区就绪",
    remote_workspace_ready: "远端工作区",
    open_workspace: "打开工作区",
    opening_workspace: "正在打开工作区…",
    add_project: "添加项目",
    home_title: "首页",
    home_subtitle: "选择一个本地代码仓库、新建项目目录或克隆 Git 仓库即可开始协作。",
    home_connecting: "正在连接本地工作区…",
    home_action_local_desc: "打开本机已有的代码目录",
    home_action_new_desc: "初始化一个全新的项目目录",
    home_action_clone_desc: "从远端地址克隆 Git 仓库",
    home_recent_projects: "最近工作区",
    home_recent_threads: "最近会话",
    home_agents_title: "可用代理",
    home_agents_configure: "配置",
    home_agents_empty: "暂未检测到已就绪的代理",
    home_shortcuts_title: "快捷键",
    home_shortcut_palette: "命令面板",
    home_shortcut_open: "打开项目",
    home_shortcut_terminal: "切换终端",
    archived_thread_unavailable: "该已归档会话不可用",
    could_not_open_file: "无法打开文件",
    no_supported_editor: "未检测到受支持的本地编辑器",
    could_not_open_link: "无法打开链接",
    thread_in_another_environment: "会话位于其他运行环境",
    settings_title: "设置",
    connect_workspace_regenerate: "请先连接到工作区以重新生成标题",
    title_regenerated: "会话标题已重新生成",
    thread_action_failed: "会话操作失败",
    could_not_regenerate_title: "无法重新生成标题",
    could_not_fork_response: "无法从此回复分叉",

    toggle_sidebar: "切换侧边栏 (Ctrl+B)",
    back: "后退",
    forward: "前进",
    new_conversation: "新会话",
    new_thread_shortcut: "新建会话 (Ctrl+N)",
    usage_title: "用量",
    search_placeholder: "搜索",
    hide_projects: "隐藏项目列表",
    show_projects: "显示项目列表",
    projects_title: "项目",
    regenerating: "正在重新生成…",
    regenerating_title: "正在重新生成标题…",

    section_drafts: "草稿",
    section_pinned: "已置顶",
    section_active: "活跃",
    section_working: "进行中",
    section_settled: "已归置",
    section_snoozed: "稍后提醒",
    section_archived: "已归档",
    empty_add_project: "添加一个项目即可开始。",
    empty_no_matching_threads: "没有匹配的会话",
    empty_no_project_threads: "此项目暂无会话",
    unsent_draft: "未发送草稿",
    draft_heading_stacked: "接下来想构建什么？",
    draft_heading_prefix: "想在",
    draft_heading_suffix: "中构建什么？",
    draft_terminal: "终端",
    draft_starter_explore_title: "梳理代码架构",
    draft_starter_explore_desc: "快速了解核心模块与入口流程",
    draft_starter_review_title: "审查代码与问题",
    draft_starter_review_desc: "检查近期改动中的边界与隐患",
    draft_starter_build_title: "构建新功能模块",
    draft_starter_build_desc: "先拟定实现方案再逐步编码验证",

    menu_path: "路径",
    menu_branch: "分支",
    menu_discard_draft: "丢弃草稿",
    menu_copy: "复制",
    menu_project_settings: "项目设置",
    menu_new_thread_in_project: "在项目中新建会话",
    menu_unpin_thread: "取消置顶",
    menu_pin_thread: "置顶会话",
    menu_activate_thread: "恢复活跃",
    menu_settle_thread: "归置会话",
    menu_wake_thread: "立即唤醒",
    menu_snooze: "稍后提醒",
    menu_custom_snooze: "自定义时间…",
    menu_regenerate_title: "重新生成标题",
    menu_show_all_projects: "显示全部项目",
    menu_restore_thread: "恢复会话",
    menu_archive_thread: "归档会话",
    menu_rename_thread: "重命名会话",
    menu_mark_read: "标为已读",
    menu_mark_unread: "标为未读",
    menu_thread: "会话链接",
    menu_thread_id: "会话 ID",

    snooze_1h: "1 小时后",
    snooze_3h: "3 小时后",
    snooze_today_18: "今天 18:00",
    snooze_tomorrow_9: "明天 09:00",
    snooze_next_monday_9: "下周一 09:00",

    dialog_thread_title_placeholder: "会话标题",
    dialog_rename_action: "重命名",
    dialog_snooze_title: "稍后提醒会话",
    dialog_snooze_desc: "请输入本地时区中的一个未来日期和时间。",
    dialog_snooze_invalid: "请按 YYYY-MM-DD HH:MM 格式输入有效的未来时间。",
    dialog_unpin_action: "取消置顶",
    dialog_archive_action: "归档",
    dialog_delete_title: "删除会话",

    #[cfg(windows)]
    reveal_in_file_manager: "在文件资源管理器中显示",
    #[cfg(not(windows))]
    reveal_in_file_manager: "在文件管理器中显示",
};

pub(super) const fn text(locale: Locale) -> &'static Text {
    match locale {
        Locale::En => &EN,
        Locale::ZhCn => &ZH_CN,
    }
}

impl Locale {
    pub(in crate::app) fn turn_completed_notice(self, title: &str) -> String {
        match self {
            Self::En => format!("Turn completed · {title}"),
            Self::ZhCn => format!("回复已完成 · {title}"),
        }
    }

    pub(in crate::app) fn thread_in_another_environment_detail(
        self,
        target_id: &str,
        env_id: &str,
    ) -> String {
        match self {
            Self::En => {
                format!("Thread {target_id} belongs to environment {env_id}, not this workspace.")
            }
            Self::ZhCn => {
                format!("会话 {target_id} 属于运行环境 {env_id}，而非当前工作区。")
            }
        }
    }

    pub(in crate::app) fn filtered_by(self, project: &str) -> String {
        match self {
            Self::En => format!("Filtered by {project}"),
            Self::ZhCn => format!("已筛选：{project}"),
        }
    }

    pub(in crate::app) fn filter_by_project(self, project: &str) -> String {
        match self {
            Self::En => format!("Filter by {project}"),
            Self::ZhCn => format!("仅看项目：{project}"),
        }
    }

    pub(in crate::app) fn working_count(self, count: usize) -> String {
        match self {
            Self::En => format!("{count} working…"),
            Self::ZhCn => format!("{count} 个进行中…"),
        }
    }

    pub(in crate::app) fn new_thread_on_branch(self, branch: &str) -> String {
        match self {
            Self::En => format!("New thread on {branch}"),
            Self::ZhCn => format!("在分支 {branch} 上新建会话"),
        }
    }

    pub(in crate::app) fn confirm_unpin_desc(self, title: &str) -> String {
        match self {
            Self::En => format!("Unpin “{title}”?"),
            Self::ZhCn => format!("确定取消置顶“{title}”？"),
        }
    }

    pub(in crate::app) fn confirm_archive_desc(self, title: &str) -> String {
        match self {
            Self::En => format!("Archive “{title}”?"),
            Self::ZhCn => format!("确定归档“{title}”？"),
        }
    }

    pub(in crate::app) fn confirm_delete_desc(self, title: &str) -> String {
        match self {
            Self::En => format!(
                "Deleting “{title}” stops any running turn and removes its conversation history."
            ),
            Self::ZhCn => format!("删除“{title}”会中止正在进行的回复，并移除其对话记录。"),
        }
    }

    pub(in crate::app) fn working_elapsed(self, duration: &str) -> String {
        match self {
            Self::En => format!("Working {duration}"),
            Self::ZhCn => format!("进行中 {duration}"),
        }
    }

    pub(in crate::app) fn relative_elapsed(self, seconds: i64, working: bool) -> String {
        let seconds = seconds.max(0);
        match self {
            Self::En => match seconds {
                0..=59 if working => format!("{seconds}s"),
                0..=59 => "Now".into(),
                60..=3599 => format!("{}m", seconds / 60),
                3600..=86399 => format!("{}h", seconds / 3600),
                _ if working => format!("{}h", seconds / 3600),
                _ => format!("{}d", seconds / 86400),
            },
            Self::ZhCn => match seconds {
                0..=59 if working => format!("{seconds}秒"),
                0..=59 => "刚刚".into(),
                60..=3599 => format!("{}分钟", seconds / 60),
                3600..=86399 => format!("{}小时", seconds / 3600),
                _ if working => format!("{}小时", seconds / 3600),
                _ => format!("{}天", seconds / 86400),
            },
        }
    }

    pub(in crate::app) fn draft_attachments(self, count: usize) -> String {
        match self {
            Self::En => {
                if count == 1 {
                    "1 attachment".into()
                } else {
                    format!("{count} attachments")
                }
            }
            Self::ZhCn => format!("{count} 个附件"),
        }
    }

    pub(in crate::app) fn home_project_threads(self, count: usize) -> String {
        match self {
            Self::En => {
                if count == 1 {
                    "1 thread".into()
                } else {
                    format!("{count} threads")
                }
            }
            Self::ZhCn => format!("{count} 个会话"),
        }
    }

    pub(in crate::app) fn home_agents_ready(self, ready: usize, total: usize) -> String {
        match self {
            Self::En => format!("{ready}/{total} ready"),
            Self::ZhCn => format!("{ready}/{total} 已就绪"),
        }
    }

    #[allow(dead_code)]
    pub(in crate::app) fn draft_starter_prompts(
        self,
        project: &str,
    ) -> [(&'static str, &'static str, String); 3] {
        let wt = self.workbench();
        match self {
            Self::En => [
                (
                    wt.draft_starter_explore_title,
                    wt.draft_starter_explore_desc,
                    format!(
                        "Walk me through the directory structure and main entry points of the {project} project."
                    ),
                ),
                (
                    wt.draft_starter_review_title,
                    wt.draft_starter_review_desc,
                    "Review the latest changes in this workspace and flag any edge cases or error handling gaps."
                        .into(),
                ),
                (
                    wt.draft_starter_build_title,
                    wt.draft_starter_build_desc,
                    format!(
                        "Help me design a clean, minimal implementation plan for a new feature in {project}."
                    ),
                ),
            ],
            Self::ZhCn => [
                (
                    wt.draft_starter_explore_title,
                    wt.draft_starter_explore_desc,
                    format!("请帮我梳理当前 {project} 项目的目录结构、核心模块与主要运行入口。"),
                ),
                (
                    wt.draft_starter_review_title,
                    wt.draft_starter_review_desc,
                    "请检查当前工作区最近的改动，重点排查潜在边界条件、错误处理和性能隐患。".into(),
                ),
                (
                    wt.draft_starter_build_title,
                    wt.draft_starter_build_desc,
                    format!("我想在 {project} 项目中新增一个功能模块，请先帮我拟定最小可行方案。"),
                ),
            ],
        }
    }
}
