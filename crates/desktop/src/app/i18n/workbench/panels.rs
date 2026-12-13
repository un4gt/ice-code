use crate::app::i18n::Locale;

pub(in crate::app) struct Text {
    // Details pane
    pub(in crate::app) local_environment: &'static str,
    #[expect(dead_code, reason = "待实现：Thread Details 的项目脚本入口")]
    pub(in crate::app) add_project_script: &'static str,
    pub(in crate::app) lineage: &'static str,
    pub(in crate::app) previous_agents: &'static str,
    pub(in crate::app) reading_agent_history: &'static str,
    pub(in crate::app) retry_history: &'static str,
    pub(in crate::app) agent_status_recorded: &'static str,
    pub(in crate::app) agent_status_pending: &'static str,
    pub(in crate::app) agent_status_running: &'static str,
    pub(in crate::app) agent_status_completed: &'static str,
    pub(in crate::app) agent_status_interrupted: &'static str,
    pub(in crate::app) agent_status_failed: &'static str,
    pub(in crate::app) agent_status_closed: &'static str,
    pub(in crate::app) open_in_editor: &'static str,
    pub(in crate::app) finding_local_editors: &'static str,
    pub(in crate::app) finding_local_editors_ellipsis: &'static str,
    pub(in crate::app) no_supported_local_editors: &'static str,
    #[expect(dead_code, reason = "待实现：多仓库工作区扩展入口")]
    pub(in crate::app) other_repositories: &'static str,
    pub(in crate::app) git_operation: &'static str,
    pub(in crate::app) commit: &'static str,
    pub(in crate::app) push_repository: &'static str,
    pub(in crate::app) commit_message: &'static str,
    pub(in crate::app) generating: &'static str,
    pub(in crate::app) generate_message: &'static str,
    pub(in crate::app) stage_all_changes: &'static str,
    pub(in crate::app) commit_changes: &'static str,
    pub(in crate::app) committing: &'static str,
    pub(in crate::app) detached_head: &'static str,
    pub(in crate::app) changes: &'static str,

    // Right panel surfaces & launcher
    pub(in crate::app) surface_browser: &'static str,
    pub(in crate::app) surface_terminal: &'static str,
    pub(in crate::app) surface_files: &'static str,
    pub(in crate::app) surface_diff: &'static str,
    pub(in crate::app) surface_pull_request: &'static str,
    pub(in crate::app) surface_linked_items: &'static str,
    pub(in crate::app) surface_device: &'static str,
    pub(in crate::app) surface_side_chat: &'static str,
    pub(in crate::app) opening_terminal: &'static str,
    pub(in crate::app) open_a_surface: &'static str,

    // Files panel
    pub(in crate::app) refresh_files: &'static str,
    pub(in crate::app) empty_directory: &'static str,
    pub(in crate::app) loading_files: &'static str,
    pub(in crate::app) open_with: &'static str,
    pub(in crate::app) copy_mention: &'static str,
    pub(in crate::app) add_to_chat: &'static str,
    pub(in crate::app) loading_preview: &'static str,
    pub(in crate::app) copy_preview_text: &'static str,
    pub(in crate::app) opening_editor: &'static str,
    pub(in crate::app) empty_file: &'static str,
    pub(in crate::app) preview_lines_shortened: &'static str,

    // Diff & patch panel
    pub(in crate::app) uncommitted: &'static str,
    pub(in crate::app) refresh_changes: &'static str,
    pub(in crate::app) loading_changes: &'static str,
    pub(in crate::app) diff_limits_both: &'static str,
    pub(in crate::app) diff_limit_files: &'static str,
    pub(in crate::app) diff_limit_renames: &'static str,
    pub(in crate::app) diff_worktree_verification_limited: &'static str,
    pub(in crate::app) no_changed_files: &'static str,
    pub(in crate::app) select_file_for_diff: &'static str,
    pub(in crate::app) open_file: &'static str,
    pub(in crate::app) loading_patch: &'static str,
    pub(in crate::app) retry_patch: &'static str,
    pub(in crate::app) file_metadata_changed: &'static str,
    pub(in crate::app) binary_file_changed: &'static str,
    pub(in crate::app) file_too_large_for_patch: &'static str,
    pub(in crate::app) patch_preview_limit: &'static str,
    pub(in crate::app) patch_first_5000_lines: &'static str,

    // Pull request panel
    pub(in crate::app) pr_section_summary: &'static str,
    pub(in crate::app) pr_section_discussion: &'static str,
    pub(in crate::app) pr_section_files: &'static str,
    pub(in crate::app) pr_section_checks: &'static str,
    pub(in crate::app) pr_select_heading: &'static str,
    pub(in crate::app) pr_none_matching: &'static str,
    pub(in crate::app) pr_list_button: &'static str,
    pub(in crate::app) pr_open_draft: &'static str,
    pub(in crate::app) pr_open: &'static str,
    pub(in crate::app) pr_unknown_author: &'static str,
    pub(in crate::app) pr_open_on_github: &'static str,
    pub(in crate::app) pr_browser_error: &'static str,
    pub(in crate::app) pr_no_comments: &'static str,
    pub(in crate::app) pr_patch_omitted: &'static str,
    pub(in crate::app) pr_back_to_files: &'static str,
    pub(in crate::app) pr_check_runs: &'static str,
    pub(in crate::app) pr_no_check_runs: &'static str,
    pub(in crate::app) pr_commit_statuses: &'static str,
    pub(in crate::app) pr_no_commit_statuses: &'static str,
    pub(in crate::app) pr_load_more: &'static str,
    pub(in crate::app) pr_list_incomplete: &'static str,

    // Side chat panel
    pub(in crate::app) side_chat_context_from: &'static str,
    pub(in crate::app) side_chat_parent_thread: &'static str,
    pub(in crate::app) side_chat_open_parent: &'static str,
    pub(in crate::app) side_chat_add_to_chat_tip: &'static str,
    pub(in crate::app) side_chat_add_to_chat_disabled: &'static str,
    pub(in crate::app) side_chat_delete: &'static str,
    pub(in crate::app) side_chat_close: &'static str,
    pub(in crate::app) side_chat_deleted: &'static str,
    pub(in crate::app) side_chat_open_in_main: &'static str,
    pub(in crate::app) side_chat_open_in_panel: &'static str,
    pub(in crate::app) side_chat_close_others: &'static str,
    pub(in crate::app) side_chat_close_all: &'static str,
    pub(in crate::app) side_chats_section: &'static str,
    pub(in crate::app) side_chat_waiting: &'static str,
    pub(in crate::app) side_chat_open_approval: &'static str,
    pub(in crate::app) side_chat_open_question: &'static str,

    // Terminal panel
    pub(in crate::app) terminal_connecting: &'static str,
    pub(in crate::app) terminal_closing: &'static str,
    pub(in crate::app) terminal_starting: &'static str,
    pub(in crate::app) terminal_exited: &'static str,
    pub(in crate::app) terminal_error: &'static str,
    pub(in crate::app) terminal_new: &'static str,
    pub(in crate::app) terminal_restart: &'static str,
    pub(in crate::app) terminal_clear: &'static str,
    pub(in crate::app) terminal_close: &'static str,
    pub(in crate::app) terminal_back_to_surfaces: &'static str,
    pub(in crate::app) terminal_connection_ended: &'static str,
    pub(in crate::app) terminal_input_too_large: &'static str,

    // Search, Command Palette & Find bar
    pub(in crate::app) palette_placeholder: &'static str,
    pub(in crate::app) files_placeholder: &'static str,
    pub(in crate::app) files_open_project_notice: &'static str,
    pub(in crate::app) files_local_only_notice: &'static str,
    pub(in crate::app) files_indexing_notice: &'static str,
    pub(in crate::app) files_none_found: &'static str,
    pub(in crate::app) files_no_matches: &'static str,
    pub(in crate::app) find_placeholder: &'static str,
    pub(in crate::app) find_previous: &'static str,
    pub(in crate::app) find_next: &'static str,
    pub(in crate::app) find_close: &'static str,
    pub(in crate::app) action_new_thread: &'static str,
    pub(in crate::app) action_go_to_file: &'static str,
    pub(in crate::app) action_find_in_thread: &'static str,
    pub(in crate::app) action_open_workspace: &'static str,
    pub(in crate::app) action_search_threads: &'static str,
    pub(in crate::app) palette_group_actions: &'static str,
    pub(in crate::app) palette_group_projects: &'static str,
    pub(in crate::app) palette_group_threads: &'static str,
    pub(in crate::app) palette_no_results: &'static str,
    pub(in crate::app) palette_navigate: &'static str,
    pub(in crate::app) palette_select: &'static str,

    // Workspace Picker
    pub(in crate::app) picker_sources_group: &'static str,
    pub(in crate::app) picker_search_sources: &'static str,
    pub(in crate::app) picker_local_folder: &'static str,
    pub(in crate::app) picker_local_folder_desc: &'static str,
    pub(in crate::app) picker_new_project: &'static str,
    pub(in crate::app) picker_new_project_desc: &'static str,
    pub(in crate::app) picker_repo_url: &'static str,
    pub(in crate::app) picker_repo_url_desc: &'static str,
    pub(in crate::app) picker_github_repo: &'static str,
    pub(in crate::app) picker_github_repo_desc: &'static str,
    pub(in crate::app) picker_remote_folder: &'static str,
    pub(in crate::app) picker_directories_group: &'static str,
    pub(in crate::app) picker_clone_destination_group: &'static str,
    pub(in crate::app) picker_parent_folder_group: &'static str,
    pub(in crate::app) picker_repository_group: &'static str,
    pub(in crate::app) picker_add_action: &'static str,
    pub(in crate::app) picker_create_and_add_action: &'static str,
    pub(in crate::app) picker_create_action: &'static str,
    pub(in crate::app) picker_continue_action: &'static str,
    pub(in crate::app) picker_clone_action: &'static str,
    pub(in crate::app) picker_use_folder: &'static str,
    pub(in crate::app) picker_change_folder: &'static str,
    pub(in crate::app) picker_open_in_file_manager: &'static str,
    pub(in crate::app) picker_tab_complete: &'static str,
    pub(in crate::app) picker_path_placeholder: &'static str,
    pub(in crate::app) picker_git_url_placeholder: &'static str,
    pub(in crate::app) picker_github_placeholder: &'static str,
    pub(in crate::app) picker_project_name: &'static str,
    pub(in crate::app) picker_loading_folders: &'static str,
    pub(in crate::app) picker_create_folder_hint: &'static str,
    pub(in crate::app) picker_git_url_hint: &'static str,
    pub(in crate::app) picker_github_hint: &'static str,
    pub(in crate::app) picker_clone_dest_hint: &'static str,
    pub(in crate::app) picker_incomplete_github_repo: &'static str,
    pub(in crate::app) picker_invalid_destination: &'static str,
    pub(in crate::app) picker_cloning: &'static str,
    pub(in crate::app) picker_creating: &'static str,
    pub(in crate::app) picker_service_unavailable: &'static str,

    // Gallery overlay
    pub(in crate::app) gallery_loading: &'static str,
    pub(in crate::app) gallery_unavailable: &'static str,
    pub(in crate::app) gallery_show_in_folder: &'static str,

    // Subagent viewer
    pub(in crate::app) subagent_loading: &'static str,
    pub(in crate::app) subagent_parent: &'static str,
    pub(in crate::app) subagent_refresh: &'static str,
    pub(in crate::app) subagent_env_unavailable: &'static str,

    // Remote workspace notices
    pub(in crate::app) remote_conversation: &'static str,
    pub(in crate::app) remote_thread_search: &'static str,
    pub(in crate::app) requires_local_workspace: &'static str,

    // Accessibility-only labels (Windows UI Automation)
    #[cfg(windows)]
    pub(in crate::app) accessible_prev_image: &'static str,
    #[cfg(windows)]
    pub(in crate::app) accessible_next_image: &'static str,
    #[cfg(windows)]
    pub(in crate::app) accessible_conversations: &'static str,
    #[cfg(windows)]
    pub(in crate::app) accessible_message: &'static str,
    #[cfg(windows)]
    pub(in crate::app) accessible_send: &'static str,
    #[cfg(windows)]
    pub(in crate::app) accessible_stop: &'static str,
    #[cfg(windows)]
    pub(in crate::app) accessible_choose_model: &'static str,
    #[cfg(windows)]
    pub(in crate::app) accessible_command_palette: &'static str,
    #[cfg(windows)]
    pub(in crate::app) accessible_conversation: &'static str,
    #[cfg(windows)]
    pub(in crate::app) accessible_toggle_right_panel: &'static str,
}

const EN: Text = Text {
    local_environment: "Local environment",
    add_project_script: "Add project script",
    lineage: "Lineage",
    previous_agents: "Previous agents",
    reading_agent_history: "Reading agent history…",
    retry_history: "Retry history",
    agent_status_recorded: "Recorded",
    agent_status_pending: "Pending",
    agent_status_running: "Running",
    agent_status_completed: "Completed",
    agent_status_interrupted: "Interrupted",
    agent_status_failed: "Failed",
    agent_status_closed: "Closed",
    open_in_editor: "Open in editor",
    finding_local_editors: "Finding local editors",
    finding_local_editors_ellipsis: "Finding local editors…",
    no_supported_local_editors: "No supported local editors detected",
    other_repositories: "Other repositories…",
    git_operation: "Git operation…",
    commit: "Commit",
    push_repository: "Push repository",
    commit_message: "Commit message",
    generating: "Generating…",
    generate_message: "Generate message",
    stage_all_changes: "Stage all repository changes",
    commit_changes: "Commit changes",
    committing: "Committing…",
    detached_head: "Detached HEAD",
    changes: "Changes",

    surface_browser: "Browser",
    surface_terminal: "Terminal",
    surface_files: "Files",
    surface_diff: "Diff",
    surface_pull_request: "Pull request",
    surface_linked_items: "Linked items",
    surface_device: "Device",
    surface_side_chat: "Side chat",
    opening_terminal: "Opening terminal…",
    open_a_surface: "Open a surface",

    refresh_files: "Refresh files",
    empty_directory: "Empty directory",
    loading_files: "Loading files…",
    open_with: "Open with",
    copy_mention: "Copy mention",
    add_to_chat: "Add to chat",
    loading_preview: "Loading preview…",
    copy_preview_text: "Copy preview text",
    opening_editor: "Opening editor…",
    empty_file: "Empty file",
    preview_lines_shortened: "Some lines shortened or omitted in the preview",

    uncommitted: "Uncommitted",
    refresh_changes: "Refresh changes",
    loading_changes: "Loading changes…",
    diff_limits_both: "File list and rename detection reached their limits.",
    diff_limit_files: "Showing the first 500 changed files.",
    diff_limit_renames: "Rename detection reached its limit.",
    diff_worktree_verification_limited: "Some changes could not be checked against the worktree.",
    no_changed_files: "No changed files.",
    select_file_for_diff: "Select a file to view its diff.",
    open_file: "Open file",
    loading_patch: "Loading patch…",
    retry_patch: "Retry patch",
    file_metadata_changed: "File metadata changed.",
    binary_file_changed: "Binary file changed.",
    file_too_large_for_patch: "This file is too large to display a patch.",
    patch_preview_limit: "The patch preview reached its display limit.",
    patch_first_5000_lines: "Showing the first 5,000 lines of this patch.",

    pr_section_summary: "Summary",
    pr_section_discussion: "Discussion",
    pr_section_files: "Files",
    pr_section_checks: "Checks",
    pr_select_heading: "Select a pull request",
    pr_none_matching: "No open pull requests match the published branch.",
    pr_list_button: "Pull requests",
    pr_open_draft: "Open draft",
    pr_open: "Open",
    pr_unknown_author: "Unknown author",
    pr_open_on_github: "Open on GitHub",
    pr_browser_error: "Could not open GitHub in the browser.",
    pr_no_comments: "No discussion comments.",
    pr_patch_omitted: "GitHub omitted the patch or it exceeds the display limit.",
    pr_back_to_files: "Back to files",
    pr_check_runs: "Check runs",
    pr_no_check_runs: "No check runs.",
    pr_commit_statuses: "Commit statuses",
    pr_no_commit_statuses: "No commit statuses.",
    pr_load_more: "Load more",
    pr_list_incomplete: "The list is incomplete. Open GitHub for all results.",

    side_chat_context_from: "Context from",
    side_chat_parent_thread: "Parent thread",
    side_chat_open_parent: "Open parent thread",
    side_chat_add_to_chat_tip: "Adds this side chat to the main thread's next message.",
    side_chat_add_to_chat_disabled: "Available after the first message.",
    side_chat_delete: "Delete side chat",
    side_chat_close: "Close side chat",
    side_chat_deleted: "This side chat was deleted.",
    side_chat_open_in_main: "Open in main view",
    side_chat_open_in_panel: "Open in side panel",
    side_chat_close_others: "Close others",
    side_chat_close_all: "Close all",
    side_chats_section: "Side chats",
    side_chat_waiting: "Side chat waiting",
    side_chat_open_approval: "Open approval",
    side_chat_open_question: "Open question",

    terminal_connecting: "Connecting to terminal…",
    terminal_closing: "Closing…",
    terminal_starting: "Starting…",
    terminal_exited: "Exited",
    terminal_error: "Terminal error",
    terminal_new: "New terminal",
    terminal_restart: "Restart terminal",
    terminal_clear: "Clear terminal",
    terminal_close: "Close terminal",
    terminal_back_to_surfaces: "Back to surfaces",
    terminal_connection_ended: "Terminal connection ended",
    terminal_input_too_large: "Terminal input exceeds 256 KiB",

    palette_placeholder: "Search commands, projects, and threads…",
    files_placeholder: "Search files…",
    files_open_project_notice: "Open a project to search its files.",
    files_local_only_notice: "File previews are available in local workspaces.",
    files_indexing_notice: "Indexing workspace files…",
    files_none_found: "No files found.",
    files_no_matches: "No matching files.",
    find_placeholder: "Find in thread",
    find_previous: "Previous match",
    find_next: "Next match",
    find_close: "Close find",
    action_new_thread: "New thread",
    action_go_to_file: "Go to file",
    action_find_in_thread: "Find in current thread",
    action_open_workspace: "Open workspace",
    action_search_threads: "Search threads",
    palette_group_actions: "Actions",
    palette_group_projects: "Projects",
    palette_group_threads: "Threads",
    palette_no_results: "No results found.",
    palette_navigate: "Navigate",
    palette_select: "Select",

    picker_sources_group: "Sources",
    picker_search_sources: "Search…",
    picker_local_folder: "Local folder",
    picker_local_folder_desc: "Browse a folder on disk",
    picker_new_project: "New project",
    picker_new_project_desc: "Start a new Git repository from a name",
    picker_repo_url: "Git URL",
    picker_repo_url_desc: "Clone from a remote URL",
    picker_github_repo: "GitHub repository",
    picker_github_repo_desc: "Clone GitHub owner/repo",
    picker_remote_folder: "Remote folder",
    picker_directories_group: "Directories",
    picker_clone_destination_group: "Select where to clone",
    picker_parent_folder_group: "Choose parent folder",
    picker_repository_group: "Repository",
    picker_add_action: "Add",
    picker_create_and_add_action: "Create & Add",
    picker_create_action: "Create",
    picker_continue_action: "Continue",
    picker_clone_action: "Clone",
    picker_use_folder: "Use folder",
    picker_change_folder: "Change folder",
    #[cfg(target_os = "windows")]
    picker_open_in_file_manager: "Open in File Explorer",
    #[cfg(target_os = "macos")]
    picker_open_in_file_manager: "Open in Finder",
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    picker_open_in_file_manager: "Open in File Manager",
    picker_tab_complete: "Complete",
    picker_path_placeholder: "Enter path (e.g. ~/projects/my-app)",
    picker_git_url_placeholder: "Enter Git clone URL",
    picker_github_placeholder: "Enter GitHub repository (owner/repo)",
    picker_project_name: "Project name",
    picker_loading_folders: "Loading folders…",
    picker_create_folder_hint: "Press Enter to create this folder and add it as a project.",
    picker_git_url_hint: "Enter a Git clone URL or GitHub link and press Enter to continue.",
    picker_github_hint: "Enter owner/repo and press Enter to choose a destination folder.",
    picker_clone_dest_hint: "Choose a destination path and press Enter to clone.",
    picker_incomplete_github_repo: "Enter the full owner/repository name.",
    picker_invalid_destination: "Enter a destination folder path.",
    picker_cloning: "Cloning…",
    picker_creating: "Creating…",
    picker_service_unavailable: "The workspace service is unavailable",

    gallery_loading: "Loading image…",
    gallery_unavailable: "Image file is unavailable",
    gallery_show_in_folder: "Show in folder",

    subagent_loading: "Loading subagent…",
    subagent_parent: "Parent subagent",
    subagent_refresh: "Refresh conversation",
    subagent_env_unavailable: "Environment unavailable",

    remote_conversation: "Remote conversation",
    remote_thread_search: "Remote thread search",
    requires_local_workspace: "This action requires the local workspace",

    #[cfg(windows)]
    accessible_prev_image: "Previous image",
    #[cfg(windows)]
    accessible_next_image: "Next image",
    #[cfg(windows)]
    accessible_conversations: "Conversations",
    #[cfg(windows)]
    accessible_message: "Message",
    #[cfg(windows)]
    accessible_send: "Send",
    #[cfg(windows)]
    accessible_stop: "Stop",
    #[cfg(windows)]
    accessible_choose_model: "Choose model",
    #[cfg(windows)]
    accessible_command_palette: "Command palette",
    #[cfg(windows)]
    accessible_conversation: "Conversation",
    #[cfg(windows)]
    accessible_toggle_right_panel: "Toggle right panel",
};

const ZH_CN: Text = Text {
    local_environment: "本地运行环境",
    add_project_script: "添加项目脚本",
    lineage: "子智能体",
    previous_agents: "历史子智能体",
    reading_agent_history: "正在读取智能体历史…",
    retry_history: "重试读取历史",
    agent_status_recorded: "已记录",
    agent_status_pending: "等待中",
    agent_status_running: "运行中",
    agent_status_completed: "已完成",
    agent_status_interrupted: "已中断",
    agent_status_failed: "失败",
    agent_status_closed: "已关闭",
    open_in_editor: "在编辑器中打开",
    finding_local_editors: "正在查找本地编辑器",
    finding_local_editors_ellipsis: "正在查找本地编辑器…",
    no_supported_local_editors: "未检测到受支持的本地编辑器",
    other_repositories: "其他仓库…",
    git_operation: "Git 操作中…",
    commit: "提交",
    push_repository: "推送仓库",
    commit_message: "提交说明",
    generating: "生成中…",
    generate_message: "生成提交说明",
    stage_all_changes: "暂存仓库中的全部更改",
    commit_changes: "提交更改",
    committing: "提交中…",
    detached_head: "分离 HEAD",
    changes: "更改",

    surface_browser: "浏览器",
    surface_terminal: "终端",
    surface_files: "文件",
    surface_diff: "差异",
    surface_pull_request: "拉取请求",
    surface_linked_items: "关联项",
    surface_device: "设备",
    surface_side_chat: "旁路对话",
    opening_terminal: "正在打开终端…",
    open_a_surface: "打开面板",

    refresh_files: "刷新文件列表",
    empty_directory: "空目录",
    loading_files: "正在加载文件…",
    open_with: "打开方式",
    copy_mention: "复制路径引用",
    add_to_chat: "添加到对话",
    loading_preview: "正在加载预览…",
    copy_preview_text: "复制预览文本",
    opening_editor: "正在打开编辑器…",
    empty_file: "空文件",
    preview_lines_shortened: "预览中部分行已截断或省略",

    uncommitted: "未提交",
    refresh_changes: "刷新更改",
    loading_changes: "正在加载更改…",
    diff_limits_both: "文件列表与重命名检测均已达上限。",
    diff_limit_files: "仅显示前 500 个变更文件。",
    diff_limit_renames: "重命名检测已达上限。",
    diff_worktree_verification_limited: "部分更改无法与 worktree 核对。",
    no_changed_files: "没有变更文件。",
    select_file_for_diff: "请选择文件以查看差异。",
    open_file: "打开文件",
    loading_patch: "正在加载补丁…",
    retry_patch: "重试加载补丁",
    file_metadata_changed: "文件元数据已变更。",
    binary_file_changed: "二进制文件已变更。",
    file_too_large_for_patch: "此文件过大，无法显示补丁。",
    patch_preview_limit: "补丁预览已达显示上限。",
    patch_first_5000_lines: "仅显示此补丁的前 5,000 行。",

    pr_section_summary: "概览",
    pr_section_discussion: "讨论",
    pr_section_files: "文件",
    pr_section_checks: "检查",
    pr_select_heading: "选择拉取请求",
    pr_none_matching: "没有与已发布分支匹配的打开状态拉取请求。",
    pr_list_button: "拉取请求",
    pr_open_draft: "打开（草稿）",
    pr_open: "打开",
    pr_unknown_author: "未知作者",
    pr_open_on_github: "在 GitHub 上打开",
    pr_browser_error: "无法在浏览器中打开 GitHub。",
    pr_no_comments: "暂无讨论评论。",
    pr_patch_omitted: "GitHub 省略了该补丁，或补丁超出了显示上限。",
    pr_back_to_files: "返回文件列表",
    pr_check_runs: "检查运行",
    pr_no_check_runs: "暂无检查运行。",
    pr_commit_statuses: "提交状态",
    pr_no_commit_statuses: "暂无提交状态。",
    pr_load_more: "加载更多",
    pr_list_incomplete: "列表未完全显示，请在 GitHub 上查看全部结果。",

    side_chat_context_from: "上下文来自",
    side_chat_parent_thread: "父会话",
    side_chat_open_parent: "打开父会话",
    side_chat_add_to_chat_tip: "将此旁路对话作为参考添加到主会话的下条消息。",
    side_chat_add_to_chat_disabled: "发送第一条消息后可用。",
    side_chat_delete: "删除旁路对话",
    side_chat_close: "关闭旁路对话",
    side_chat_deleted: "该旁路对话已被删除。",
    side_chat_open_in_main: "在主视图中打开",
    side_chat_open_in_panel: "在右侧面板中打开",
    side_chat_close_others: "关闭其他标签页",
    side_chat_close_all: "关闭全部标签页",
    side_chats_section: "旁路对话",
    side_chat_waiting: "旁路对话等待响应",
    side_chat_open_approval: "查看审批",
    side_chat_open_question: "查看提问",

    terminal_connecting: "正在连接终端…",
    terminal_closing: "正在关闭…",
    terminal_starting: "正在启动…",
    terminal_exited: "已退出",
    terminal_error: "终端错误",
    terminal_new: "新建终端",
    terminal_restart: "重启终端",
    terminal_clear: "清空终端",
    terminal_close: "关闭终端",
    terminal_back_to_surfaces: "返回面板列表",
    terminal_connection_ended: "终端连接已断开",
    terminal_input_too_large: "终端输入超过 256 KiB",

    palette_placeholder: "搜索命令、项目和会话…",
    files_placeholder: "搜索文件…",
    files_open_project_notice: "请先打开项目以搜索其中的文件。",
    files_local_only_notice: "文件预览仅在本地工作区中可用。",
    files_indexing_notice: "正在索引工作区文件…",
    files_none_found: "未找到文件。",
    files_no_matches: "没有匹配的文件。",
    find_placeholder: "在会话中查找",
    find_previous: "上一个匹配项",
    find_next: "下一个匹配项",
    find_close: "关闭查找",
    action_new_thread: "新建会话",
    action_go_to_file: "转到文件",
    action_find_in_thread: "在当前会话中查找",
    action_open_workspace: "打开工作区",
    action_search_threads: "搜索会话",
    palette_group_actions: "操作",
    palette_group_projects: "项目",
    palette_group_threads: "会话",
    palette_no_results: "未找到结果。",
    palette_navigate: "导航",
    palette_select: "选择",

    picker_sources_group: "来源",
    picker_search_sources: "搜索…",
    picker_local_folder: "本地文件夹",
    picker_local_folder_desc: "浏览磁盘上的目录",
    picker_new_project: "新建项目",
    picker_new_project_desc: "输入名称创建新的 Git 仓库",
    picker_repo_url: "Git URL",
    picker_repo_url_desc: "从远端 Git 地址克隆",
    picker_github_repo: "GitHub 仓库",
    picker_github_repo_desc: "克隆 GitHub owner/repo",
    picker_remote_folder: "远端文件夹",
    picker_directories_group: "目录",
    picker_clone_destination_group: "选择克隆位置",
    picker_parent_folder_group: "选择存放目录",
    picker_repository_group: "仓库",
    picker_add_action: "添加",
    picker_create_and_add_action: "创建并添加",
    picker_create_action: "创建",
    picker_continue_action: "继续",
    picker_clone_action: "克隆",
    picker_use_folder: "使用此目录",
    picker_change_folder: "更改目录",
    #[cfg(target_os = "windows")]
    picker_open_in_file_manager: "在文件资源管理器中打开",
    #[cfg(target_os = "macos")]
    picker_open_in_file_manager: "在访达中打开",
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    picker_open_in_file_manager: "在文件管理器中打开",
    picker_tab_complete: "补全",
    picker_path_placeholder: "输入路径（如 ~/projects/my-app）",
    picker_git_url_placeholder: "输入 Git 克隆地址",
    picker_github_placeholder: "输入 GitHub 仓库（owner/repo）",
    picker_project_name: "项目名称",
    picker_loading_folders: "正在加载目录…",
    picker_create_folder_hint: "按 Enter 创建该目录并添加为项目。",
    picker_git_url_hint: "输入 Git 克隆地址或 GitHub 链接，按 Enter 继续。",
    picker_github_hint: "输入 owner/repo，按 Enter 选择克隆目标目录。",
    picker_clone_dest_hint: "选择目标路径后按 Enter 开始克隆。",
    picker_incomplete_github_repo: "请输入完整的 owner/repository 名称。",
    picker_invalid_destination: "请输入有效的目标文件夹路径。",
    picker_cloning: "正在克隆…",
    picker_creating: "正在创建…",
    picker_service_unavailable: "工作区服务不可用",

    gallery_loading: "正在加载图片…",
    gallery_unavailable: "图片文件不可用",
    gallery_show_in_folder: "在文件夹中显示",

    subagent_loading: "正在加载子智能体…",
    subagent_parent: "上级子智能体",
    subagent_refresh: "刷新对话",
    subagent_env_unavailable: "运行环境不可用",

    remote_conversation: "远端对话",
    remote_thread_search: "远端会话搜索",
    requires_local_workspace: "此操作需要本地工作区",

    #[cfg(windows)]
    accessible_prev_image: "上一张图片",
    #[cfg(windows)]
    accessible_next_image: "下一张图片",
    #[cfg(windows)]
    accessible_conversations: "会话列表",
    #[cfg(windows)]
    accessible_message: "消息输入框",
    #[cfg(windows)]
    accessible_send: "发送",
    #[cfg(windows)]
    accessible_stop: "停止",
    #[cfg(windows)]
    accessible_choose_model: "选择模型",
    #[cfg(windows)]
    accessible_command_palette: "命令面板",
    #[cfg(windows)]
    accessible_conversation: "对话内容",
    #[cfg(windows)]
    accessible_toggle_right_panel: "切换右侧面板",
};

pub(in crate::app::i18n) const fn text(locale: Locale) -> &'static Text {
    match locale {
        Locale::En => &EN,
        Locale::ZhCn => &ZH_CN,
    }
}

impl Locale {
    pub(in crate::app) fn lineage_running(self, count: usize) -> String {
        match self {
            Self::En => format!("Lineage · {count} running"),
            Self::ZhCn => format!("子智能体 · {count} 个运行中"),
        }
    }

    pub(in crate::app) fn agent_fallback(self, suffix: &str) -> String {
        match self {
            Self::En => format!("Agent {suffix}"),
            Self::ZhCn => format!("智能体 {suffix}"),
        }
    }

    pub(in crate::app) fn open_in_editor(self, editor: &str) -> String {
        match self {
            Self::En => format!("Open in {editor}"),
            Self::ZhCn => format!("在 {editor} 中打开"),
        }
    }

    pub(in crate::app) fn changes_vs(self, base: &str) -> String {
        match self {
            Self::En => format!("Changes vs {base}"),
            Self::ZhCn => format!("相对 {base} 的更改"),
        }
    }

    pub(in crate::app) fn close_surface(self, name: &str) -> String {
        match self {
            Self::En => format!("Close {name}"),
            Self::ZhCn => format!("关闭{name}"),
        }
    }

    pub(in crate::app) fn git_checkout_error(self, error: &str) -> String {
        match self {
            Self::En => format!("Could not read the Git checkout: {error}"),
            Self::ZhCn => format!("无法读取 Git 检出目录：{error}"),
        }
    }

    pub(in crate::app) fn binary_file_bytes(self, bytes: u64) -> String {
        match self {
            Self::En => format!("Binary or non-UTF-8 file · {bytes} bytes"),
            Self::ZhCn => format!("二进制或非 UTF-8 文件 · {bytes} 字节"),
        }
    }

    pub(in crate::app) fn file_preview_truncated(self, bytes: u64, shortened: bool) -> String {
        match (self, shortened) {
            (Self::En, true) => {
                format!("First 1 MiB of {bytes} bytes · Some lines shortened or omitted")
            }
            (Self::En, false) => format!("First 1 MiB of {bytes} bytes"),
            (Self::ZhCn, true) => {
                format!("仅显示前 1 MiB（共 {bytes} 字节）· 部分行已截断或省略")
            }
            (Self::ZhCn, false) => format!("仅显示前 1 MiB（共 {bytes} 字节）"),
        }
    }

    pub(in crate::app) fn diff_base(self, label: &str) -> String {
        match self {
            Self::En => format!("Base · {label}"),
            Self::ZhCn => format!("基准 · {label}"),
        }
    }

    pub(in crate::app) fn pr_branch(self, branch: &str) -> String {
        match self {
            Self::En => format!("Branch: {branch}"),
            Self::ZhCn => format!("分支：{branch}"),
        }
    }

    pub(in crate::app) fn pr_into_base(self, base: &str) -> String {
        match self {
            Self::En => format!("Into {base}"),
            Self::ZhCn => format!("合并至 {base}"),
        }
    }

    pub(in crate::app) fn pr_loading(self, number: u64) -> String {
        match self {
            Self::En => format!("Loading pull request #{number}…"),
            Self::ZhCn => format!("正在加载拉取请求 #{number}…"),
        }
    }

    pub(in crate::app) fn pr_author_updated(self, author: &str, updated_at: &str) -> String {
        match self {
            Self::En => format!("{author} · Updated {updated_at}"),
            Self::ZhCn => format!("{author} · 更新于 {updated_at}"),
        }
    }

    pub(in crate::app) fn pr_head(self, sha: &str) -> String {
        match self {
            Self::En => format!("Head {sha}"),
            Self::ZhCn => format!("HEAD {sha}"),
        }
    }

    pub(in crate::app) fn pr_changed_files(self, count: u64) -> String {
        match self {
            Self::En => format!("{count} changed files"),
            Self::ZhCn => format!("{count} 个变更文件"),
        }
    }

    pub(in crate::app) fn pr_check_state(self, state: &str) -> String {
        match self {
            Self::En => state.replace('_', " "),
            Self::ZhCn => match state {
                "success" => "成功".into(),
                "failure" => "失败".into(),
                "error" => "错误".into(),
                "action_required" => "需要操作".into(),
                "timed_out" => "超时".into(),
                "startup_failure" => "启动失败".into(),
                "pending" => "等待中".into(),
                "queued" => "排队中".into(),
                "in_progress" => "进行中".into(),
                "waiting" => "等待中".into(),
                "requested" => "已请求".into(),
                "neutral" => "中性".into(),
                "cancelled" => "已取消".into(),
                "skipped" => "已跳过".into(),
                "stale" => "已过期".into(),
                "completed" => "已完成".into(),
                _ => state.replace('_', " "),
            },
        }
    }

    pub(in crate::app) fn side_chats_running(self, count: usize) -> String {
        match self {
            Self::En => format!("Side chats · {count} running"),
            Self::ZhCn => format!("旁路对话 · {count} 个运行中"),
        }
    }

    pub(in crate::app) fn side_chats_show_more(self, count: usize) -> String {
        match self {
            Self::En => format!("Show {count} more"),
            Self::ZhCn => format!("展开其余 {count} 项"),
        }
    }

    pub(in crate::app) fn side_chat_delete_confirm(self, title: &str) -> String {
        match self {
            Self::En => format!(
                "Delete side chat \"{title}\"? This permanently clears its conversation history."
            ),
            Self::ZhCn => {
                format!("确定删除旁路对话“{title}”吗？这将永久清除其对话记录。")
            }
        }
    }

    pub(in crate::app) fn terminal_tab(self, number: u32) -> String {
        match self {
            Self::En => format!("Terminal {number}"),
            Self::ZhCn => format!("终端 {number}"),
        }
    }

    pub(in crate::app) fn terminal_exited_code(self, code: u32) -> String {
        match self {
            Self::En => format!("Exited ({code})"),
            Self::ZhCn => format!("已退出 ({code})"),
        }
    }

    pub(in crate::app) fn new_thread_in_project(self, project: &str) -> String {
        match self {
            Self::En => format!("New thread in {project}"),
            Self::ZhCn => format!("在 {project} 中新建会话"),
        }
    }

    pub(in crate::app) fn picker_creates_path(self, path: &str) -> String {
        match self {
            Self::En => format!("Creates {path}"),
            Self::ZhCn => format!("将创建 {path}"),
        }
    }

    pub(in crate::app) fn picker_goes_in_root(self, root: &str) -> String {
        match self {
            Self::En => format!("Goes in {root}"),
            Self::ZhCn => format!("存放于 {root}"),
        }
    }
}
