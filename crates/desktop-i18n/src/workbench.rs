use super::Locale;

pub mod composer;
pub mod panels;
pub mod transcript;

pub struct Text {
    // Workbench header & empty states
    pub hide_thread_details: &'static str,
    pub show_thread_details: &'static str,
    pub hide_terminal: &'static str,
    pub show_bottom_terminal: &'static str,
    pub show_right_panel: &'static str,
    pub hide_right_panel: &'static str,
    pub restore_split_view: &'static str,
    pub expand_right_panel: &'static str,
    pub back_to_thread: &'static str,
    pub remote_checkout: &'static str,
    pub current_checkout: &'static str,
    pub fork_chat: &'static str,
    pub fork_hint: &'static str,
    pub edit_hint: &'static str,
    pub edit_in_new_thread: &'static str,
    pub edit_failed: &'static str,
    pub rollback: &'static str,
    pub rollback_hint: &'static str,
    pub rollback_pending: &'static str,
    pub rollback_confirm: &'static str,
    pub rolling_back: &'static str,
    pub check_rollback: &'static str,
    pub rollback_draft: &'static str,
    pub fork_snapshot_timeout: &'static str,
    pub choose_workspace: &'static str,
    pub source_folder: &'static str,
    pub new_worktree: &'static str,
    pub worktree_hint: &'static str,
    pub worktree_base: &'static str,
    pub worktree_branch: &'static str,
    pub branch_auto: &'static str,
    pub worktree_unavailable: &'static str,
    pub local: &'static str,
    pub open_workspace: &'static str,
    pub opening_workspace: &'static str,
    pub add_project: &'static str,
    pub archived_thread_unavailable: &'static str,
    pub could_not_open_file: &'static str,
    pub no_supported_editor: &'static str,
    pub could_not_open_link: &'static str,
    pub thread_in_another_environment: &'static str,
    pub settings_title: &'static str,
    pub connect_workspace_regenerate: &'static str,
    pub title_regenerated: &'static str,
    pub thread_action_failed: &'static str,
    pub could_not_regenerate_title: &'static str,
    pub could_not_fork_response: &'static str,

    // Sidebar header & toolbar
    pub toggle_sidebar: &'static str,
    pub back: &'static str,
    pub forward: &'static str,
    pub new_thread_shortcut: &'static str,
    pub usage_title: &'static str,
    pub search_placeholder: &'static str,
    pub projects_title: &'static str,
    pub regenerating: &'static str,
    pub regenerating_title: &'static str,
    pub pending_approval: &'static str,
    pub subagent_approval: &'static str,
    pub side_chat_approval: &'static str,
    pub awaiting_input: &'static str,

    // Sidebar sections & empty states
    pub section_drafts: &'static str,
    pub section_pinned: &'static str,
    pub section_active: &'static str,
    pub section_working: &'static str,
    pub section_settled: &'static str,
    pub section_snoozed: &'static str,
    pub section_archived: &'static str,
    pub empty_add_project: &'static str,
    pub empty_no_matching_threads: &'static str,
    pub empty_no_project_threads: &'static str,
    pub unsent_draft: &'static str,
    pub draft_heading_stacked: &'static str,
    pub draft_heading_prefix: &'static str,
    pub draft_heading_suffix: &'static str,
    pub draft_terminal: &'static str,

    // Sidebar context menu
    pub menu_path: &'static str,
    pub menu_branch: &'static str,
    pub menu_discard_draft: &'static str,
    pub menu_copy: &'static str,
    pub menu_export: &'static str,
    pub project_actions: &'static str,
    pub import_session: &'static str,
    pub import_title: &'static str,
    pub import_hint: &'static str,
    pub import_scanning: &'static str,
    pub import_empty: &'static str,
    pub import_linked: &'static str,
    pub import_action: &'static str,
    pub import_busy: &'static str,
    pub migrate_session: &'static str,
    pub migrate_title: &'static str,
    pub migrate_hint: &'static str,
    pub migrate_empty: &'static str,
    pub migrate_action: &'static str,
    pub migrate_busy: &'static str,
    pub menu_migration_source: &'static str,
    pub menu_migration_copies: &'static str,
    pub migration_checking: &'static str,
    pub migration_model: &'static str,
    pub migration_fallback: &'static str,
    pub migration_after_turn: &'static str,
    pub migration_waiting: &'static str,
    pub migration_reconnecting: &'static str,
    pub migration_done: &'static str,
    pub migration_cancel: &'static str,
    pub migration_cancelled: &'static str,
    pub migration_duplicate: &'static str,
    pub migration_upgrade: &'static str,
    pub migration_storage: &'static str,
    pub session_opening: &'static str,
    pub session_timeout: &'static str,
    pub session_changed: &'static str,
    pub session_search: &'static str,
    pub session_no_match: &'static str,
    pub export_markdown: &'static str,
    pub export_markdown_saved: &'static str,
    pub export_file_exists: &'static str,
    pub export_failed: &'static str,
    pub export_unavailable: &'static str,
    pub export_codex_copy: &'static str,
    pub codex_copy_hint: &'static str,
    pub codex_copy_action: &'static str,
    pub codex_copy_busy: &'static str,
    pub codex_copy_ready: &'static str,
    pub codex_copy_usage: &'static str,
    pub codex_copy_invalid: &'static str,
    pub native_handoff: &'static str,
    pub handoff_hint: &'static str,
    pub handoff_action: &'static str,
    pub handoff_busy: &'static str,
    pub handoff_ready: &'static str,
    pub handoff_usage: &'static str,
    pub handoff_read_only: &'static str,
    pub handoff_command: &'static str,
    pub handoff_reclaim: &'static str,
    pub handoff_syncing: &'static str,
    pub handoff_failed: &'static str,
    pub copy_directory: &'static str,
    pub copy_codex_id: &'static str,
    pub menu_project_settings: &'static str,
    pub menu_new_thread_in_project: &'static str,
    pub menu_unpin_thread: &'static str,
    pub menu_pin_thread: &'static str,
    pub menu_activate_thread: &'static str,
    pub menu_settle_thread: &'static str,
    pub quick_activate: &'static str,
    pub quick_settle: &'static str,
    pub menu_wake_thread: &'static str,
    pub menu_snooze: &'static str,
    pub menu_custom_snooze: &'static str,
    pub menu_regenerate_title: &'static str,
    pub menu_show_all_projects: &'static str,
    pub menu_restore_thread: &'static str,
    pub menu_archive_thread: &'static str,
    pub menu_rename_thread: &'static str,
    pub menu_mark_read: &'static str,
    pub menu_mark_unread: &'static str,
    pub menu_thread: &'static str,
    pub menu_thread_id: &'static str,

    // Snooze presets
    pub snooze_1h: &'static str,
    pub snooze_3h: &'static str,
    pub snooze_today_18: &'static str,
    pub snooze_tomorrow_9: &'static str,
    pub snooze_next_monday_9: &'static str,

    // Sidebar dialogs
    pub dialog_thread_title_placeholder: &'static str,
    pub dialog_rename_action: &'static str,
    pub dialog_snooze_title: &'static str,
    pub dialog_snooze_desc: &'static str,
    pub dialog_snooze_invalid: &'static str,
    pub dialog_unpin_action: &'static str,
    pub dialog_archive_action: &'static str,
    pub dialog_delete_title: &'static str,

    // File actions
    pub reveal_in_file_manager: &'static str,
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
    fork_chat: "Fork conversation",
    edit_hint: "A new conversation will keep the history before this message and put the message in the composer. Nothing is sent automatically. The original conversation and files stay as they are.",
    edit_in_new_thread: "Edit in new conversation",
    edit_failed: "Could not edit this message",
    rollback: "Revert this conversation (experimental)…",
    rollback_hint: "This permanently removes the selected message, its reply and all later messages. Your message will return to the composer. Files stay unchanged. If interrupted, this conversation stays read-only until ICE Code verifies the Codex history.",
    rollback_pending: "Revert pending verification · This conversation is read-only. If it stays locked, check Codex and storage access, then restart the server for this environment.",
    rollback_confirm: "Revert and edit",
    rolling_back: "Reverting conversation…",
    check_rollback: "Checking whether this conversation can be reverted…",
    rollback_draft: "To revert this conversation, stash your draft first and turn off fresh context.",
    fork_hint: "The new conversation includes this reply and everything before it.",
    fork_snapshot_timeout: "Fork created. Once the sidebar syncs, open the new conversation there.",
    choose_workspace: "Choose workspace",
    source_folder: "Same folder",
    new_worktree: "New worktree",
    worktree_hint: "Git creates a separate folder from the selected commit. Uncommitted changes stay in the original folder.",
    worktree_base: "Base branch, tag or commit",
    worktree_branch: "New branch",
    branch_auto: "Generate automatically",
    worktree_unavailable: "The connected server must support worktrees and grant source control write access.",
    local: "Local",
    open_workspace: "Open a workspace",
    opening_workspace: "Opening workspace…",
    add_project: "Add project",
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
    new_thread_shortcut: "New thread (Ctrl+N)",
    usage_title: "Usage",
    search_placeholder: "Search",
    projects_title: "Projects",
    regenerating: "Regenerating…",
    regenerating_title: "Regenerating title…",
    pending_approval: "Pending Approval",
    subagent_approval: "Subagent Approval",
    side_chat_approval: "Side Chat Approval",
    awaiting_input: "Awaiting Input",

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

    menu_path: "Path",
    menu_branch: "Branch",
    menu_discard_draft: "Discard draft",
    menu_copy: "Copy",
    menu_export: "Export conversation",
    project_actions: "Project actions",
    import_session: "Import agent session…",
    import_title: "Import agent session",
    import_hint: "Select a session in this project. ICE Code continues the original session when supported. Already linked sessions open directly.",
    import_scanning: "Looking for sessions in this project…",
    import_empty: "No sessions found for this project. Check the folder and the built-in providers in this environment.",
    import_linked: "Already linked",
    import_action: "Import and open",
    import_busy: "Importing…",
    migrate_session: "Migrate chat (Experimental)…",
    migrate_title: "Migrate to another environment (Experimental)",
    migrate_hint: "Pick a project in another environment with the same provider instance. Only the visible prompts and replies will be copied. The source stays intact. Files, attachments and the native session link stay behind. The independent copy shows the full text, with up to 64 KiB of history for the next prompt.",
    migrate_empty: "Connect another environment with read and write access, then open a project there. Both servers need to support migration.",
    migrate_action: "Migrate and open",
    migrate_busy: "Migrating…",
    menu_migration_source: "Open source conversation",
    menu_migration_copies: "Open migrated copy",
    migration_checking: "Checking the destination…",
    migration_model: "Destination model",
    migration_fallback: "The original model is unavailable. Confirm the replacement before migrating.",
    migration_after_turn: "Migrate after this turn",
    migration_waiting: "Waiting for this turn to finish",
    migration_reconnecting: "Migration will resume after reconnecting",
    migration_done: "Conversation migrated",
    migration_cancel: "Cancel migration",
    migration_cancelled: "Migration cancelled",
    migration_duplicate: "This conversation already has a pending migration.",
    migration_upgrade: "Update the destination server to check its models before migrating.",
    migration_storage: "Could not update the pending migration on this device.",
    session_opening: "Waiting for the conversation list to refresh…",
    session_timeout: "The conversation was saved. The list has not refreshed yet. Open it from the destination project when it appears.",
    session_changed: "The environment, project, conversation or your access changed. Close this dialog and try again.",
    session_search: "Filter by title, provider or folder",
    session_no_match: "No matches",
    export_markdown: "Save Markdown…",
    export_markdown_saved: "Markdown saved",
    export_file_exists: "This file already exists. Please choose another name.",
    export_failed: "Could not export conversation",
    export_unavailable: "The conversation or your access changed. Reopen the export menu.",
    export_codex_copy: "Create Codex copy…",
    codex_copy_hint: "Create an independent copy in the same environment using your current Codex configuration. Only the verified history of this Codex session is copied. Other providers’ messages and workspace files are excluded.",
    codex_copy_action: "Create copy",
    codex_copy_busy: "Creating copy…",
    codex_copy_ready: "Codex copy created",
    codex_copy_usage: "In this environment, open the folder below and run the command with the same Codex configuration.",
    codex_copy_invalid: "Codex returned an invalid session ID.",
    native_handoff: "Continue in Codex…",
    handoff_hint: "Continue the same session in the Codex CLI. ICE Code will stay read-only until you close the CLI and sync the new turns back here.",
    handoff_action: "Hand off and show command",
    handoff_busy: "Releasing session…",
    handoff_ready: "Continue in the Codex CLI",
    handoff_usage: "Run this command in the folder and environment below with the same Codex configuration. Exit the CLI before syncing back to ICE Code.",
    handoff_read_only: "This session is read-only in ICE Code. Exit the Codex CLI before syncing.",
    handoff_command: "Show command",
    handoff_reclaim: "Sync and return to ICE Code",
    handoff_syncing: "Syncing…",
    handoff_failed: "Could not transfer the Codex session",
    copy_directory: "Copy folder path",
    copy_codex_id: "Copy ID",
    menu_project_settings: "Project settings",
    menu_new_thread_in_project: "New thread in project",
    menu_unpin_thread: "Unpin thread",
    menu_pin_thread: "Pin thread",
    menu_activate_thread: "Activate thread",
    menu_settle_thread: "Settle thread",
    quick_activate: "Activate",
    quick_settle: "Settle",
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
    fork_chat: "分叉会话",
    edit_hint: "新会话会保留这条消息之前的记录，把这条消息放回输入框，等你编辑后发送。原会话和文件保持不变。",
    edit_in_new_thread: "在新会话中编辑",
    edit_failed: "无法编辑这条消息",
    rollback: "回退当前会话（实验性）…",
    rollback_hint: "将永久移除选中的消息、对应回复及其后的全部消息。选中的消息会放回输入框，文件保持不变。若中途发生异常，当前会话在核对 Codex 历史前将保持只读。",
    rollback_pending: "回退待核对 · 当前会话暂时只读。若持续未恢复，请确认 Codex 和存储可用，再重启该环境的服务端。",
    rollback_confirm: "确认回退并编辑",
    rolling_back: "正在回退会话…",
    check_rollback: "正在检查当前会话是否支持回退…",
    rollback_draft: "要回退当前会话，请先暂存草稿并关闭全新上下文。",
    fork_hint: "新会话会保留到这条回复为止的对话记录。",
    fork_snapshot_timeout: "分叉已创建，侧栏还在同步。同步完成后可从侧栏打开新会话。",
    choose_workspace: "选择工作目录",
    source_folder: "沿用原目录",
    new_worktree: "独立工作树",
    worktree_hint: "Git 会从指定提交创建独立目录，原目录中未提交的修改不会复制过去。",
    worktree_base: "起始分支、标签或提交",
    worktree_branch: "新分支名称",
    branch_auto: "留空自动生成",
    worktree_unavailable: "需要远端支持工作树并授予版本控制写入权限。",
    local: "本地",
    open_workspace: "打开工作区",
    opening_workspace: "正在打开工作区…",
    add_project: "添加项目",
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
    new_thread_shortcut: "新建会话 (Ctrl+N)",
    usage_title: "用量",
    search_placeholder: "搜索",
    projects_title: "项目",
    regenerating: "正在重新生成…",
    regenerating_title: "正在重新生成标题…",
    pending_approval: "等待审批",
    subagent_approval: "子智能体待审批",
    side_chat_approval: "旁路对话待审批",
    awaiting_input: "等待输入",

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

    menu_path: "路径",
    menu_branch: "分支",
    menu_discard_draft: "丢弃草稿",
    menu_copy: "复制",
    menu_export: "导出会话",
    project_actions: "项目操作",
    import_session: "导入外部会话…",
    import_title: "导入外部会话",
    import_hint: "选择此项目中的会话。提供方支持时，ICE Code 会接续原生会话。已关联的会话可以直接打开。",
    import_scanning: "正在查找此项目的会话…",
    import_empty: "此项目下未找到会话。请检查项目目录和当前环境中的内置提供方。",
    import_linked: "已关联",
    import_action: "导入并打开",
    import_busy: "正在导入…",
    migrate_session: "迁移到其他环境（实验性）…",
    migrate_title: "迁移会话（实验性）",
    migrate_hint: "选择另一环境中已有的项目，目标需配置同名提供方实例。仅复制可见问答文字，保留源会话，不传输文件、附件或原生会话绑定。新会话独立，显示完整问答，下一次提问最多携带 64 KiB 历史。",
    migrate_empty: "请连接另一个有读写权限的环境，并在其中打开一个项目。两端服务均需支持会话迁移。",
    migrate_action: "迁移并打开",
    migrate_busy: "正在迁移…",
    menu_migration_source: "打开源会话",
    menu_migration_copies: "打开迁移副本",
    migration_checking: "正在检查目标环境…",
    migration_model: "目标模型",
    migration_fallback: "目标环境没有原模型，请确认是否使用替代模型。",
    migration_after_turn: "本轮结束后迁移",
    migration_waiting: "正在等待本轮结束",
    migration_reconnecting: "重新连接后将自动恢复迁移",
    migration_done: "会话已迁移",
    migration_cancel: "取消迁移",
    migration_cancelled: "已取消迁移",
    migration_duplicate: "这条会话已有待完成的迁移。",
    migration_upgrade: "请更新目标环境的服务端，以便在迁移前检查模型。",
    migration_storage: "无法更新本机的待迁移记录。",
    session_opening: "正在等待会话列表刷新…",
    session_timeout: "会话已保存，列表尚未刷新。请稍后从目标项目打开。",
    session_changed: "环境、项目、会话或权限已变化。请关闭窗口后重试。",
    session_search: "按标题、提供方或目录筛选",
    session_no_match: "没有匹配项",
    export_markdown: "保存为 Markdown…",
    export_markdown_saved: "Markdown 已保存",
    export_file_exists: "文件已存在，请换一个文件名。",
    export_failed: "无法导出会话",
    export_unavailable: "会话或权限已变化，请重新打开导出菜单。",
    export_codex_copy: "导出为 Codex 副本…",
    codex_copy_hint: "在同一环境中使用当前 Codex 配置创建独立副本。仅复制当前这段已核实的 Codex 原生历史，不包含其他提供方的消息和工作区文件。",
    codex_copy_action: "创建副本",
    codex_copy_busy: "正在创建副本…",
    codex_copy_ready: "已创建 Codex 副本",
    codex_copy_usage: "在此环境中打开下方目录，使用相同的 Codex 配置执行命令。",
    codex_copy_invalid: "Codex 返回的会话 ID 无效。",
    native_handoff: "在 Codex 中继续…",
    handoff_hint: "在 Codex CLI 中继续同一条会话。交接期间 ICE Code 只读，退出 CLI 后可在这里同步新增对话并继续。",
    handoff_action: "移交并查看命令",
    handoff_busy: "正在移交…",
    handoff_ready: "在 Codex CLI 中继续",
    handoff_usage: "请在下方环境和目录中，使用相同的 Codex 配置执行命令。回到 ICE Code 同步前，请先退出 CLI。",
    handoff_read_only: "此会话已交给 Codex，ICE Code 只读。请先退出 CLI 再同步。",
    handoff_command: "查看命令",
    handoff_reclaim: "同步并返回 ICE Code",
    handoff_syncing: "正在同步…",
    handoff_failed: "Codex 会话交接失败",
    copy_directory: "复制目录路径",
    copy_codex_id: "复制 ID",
    menu_project_settings: "项目设置",
    menu_new_thread_in_project: "在项目中新建会话",
    menu_unpin_thread: "取消置顶",
    menu_pin_thread: "置顶会话",
    menu_activate_thread: "恢复活跃",
    menu_settle_thread: "归置会话",
    quick_activate: "恢复",
    quick_settle: "归置",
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
    pub fn handoff_synced(self, count: usize) -> String {
        match self {
            Self::En if count == 1 => "Back in ICE Code · 1 new turn".into(),
            Self::En => format!("Back in ICE Code · {count} new turns"),
            Self::ZhCn => format!("已返回 ICE Code · 新增 {count} 轮"),
        }
    }

    pub fn session_omissions(self, count: usize) -> String {
        match self {
            Self::En => {
                format!(
                    "ICE Code hides {count} earlier turns. The provider retains the full session."
                )
            }
            Self::ZhCn => format!("ICE Code 省略了较早的 {count} 轮问答，原生会话仍保留完整历史。"),
        }
    }

    pub fn turn_completed_notice(self, title: &str) -> String {
        match self {
            Self::En => format!("Turn completed · {title}"),
            Self::ZhCn => format!("回复已完成 · {title}"),
        }
    }

    pub fn thread_in_another_environment_detail(self, target_id: &str, env_id: &str) -> String {
        match self {
            Self::En => {
                format!("Thread {target_id} belongs to environment {env_id}, not this workspace.")
            }
            Self::ZhCn => {
                format!("会话 {target_id} 属于运行环境 {env_id}，而非当前工作区。")
            }
        }
    }

    pub fn filtered_by(self, project: &str) -> String {
        match self {
            Self::En => format!("Filtered by {project}"),
            Self::ZhCn => format!("已筛选：{project}"),
        }
    }

    pub fn filter_by_project(self, project: &str) -> String {
        match self {
            Self::En => format!("Filter by {project}"),
            Self::ZhCn => format!("仅看项目：{project}"),
        }
    }

    pub fn working_count(self, count: usize) -> String {
        match self {
            Self::En => format!("{count} working…"),
            Self::ZhCn => format!("{count} 个进行中…"),
        }
    }

    pub fn new_thread_on_branch(self, branch: &str) -> String {
        match self {
            Self::En => format!("New thread on {branch}"),
            Self::ZhCn => format!("在分支 {branch} 上新建会话"),
        }
    }

    pub fn confirm_unpin_desc(self, title: &str) -> String {
        match self {
            Self::En => format!("Unpin “{title}”?"),
            Self::ZhCn => format!("确定取消置顶“{title}”？"),
        }
    }

    pub fn confirm_archive_desc(self, title: &str) -> String {
        match self {
            Self::En => format!("Archive “{title}”?"),
            Self::ZhCn => format!("确定归档“{title}”？"),
        }
    }

    pub fn confirm_delete_desc(self, title: &str) -> String {
        match self {
            Self::En => format!(
                "Deleting “{title}” stops any running turn and removes its conversation history."
            ),
            Self::ZhCn => format!("删除“{title}”会中止正在进行的回复，并移除其对话记录。"),
        }
    }

    pub fn working_elapsed(self, duration: &str) -> String {
        match self {
            Self::En => format!("Working {duration}"),
            Self::ZhCn => format!("进行中 {duration}"),
        }
    }

    pub fn relative_elapsed(self, seconds: i64, working: bool) -> String {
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

    pub fn draft_attachments(self, count: usize) -> String {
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
}
