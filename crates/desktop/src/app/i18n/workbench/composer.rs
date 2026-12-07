use super::Locale;
use ice::orchestration::PermissionMode;

pub(in crate::app) struct Text {
    // Composer core & view
    pub(in crate::app) attach_files: &'static str,
    pub(in crate::app) attachment: &'static str,
    pub(in crate::app) remove_attachment: &'static str,
    pub(in crate::app) fresh_session_notice: &'static str,
    pub(in crate::app) placeholder: &'static str,
    #[cfg(windows)]
    pub(in crate::app) connect_env_to_paste: &'static str,
    pub(in crate::app) feedback_needs_message: &'static str,

    // Primary action
    pub(in crate::app) stopping: &'static str,
    pub(in crate::app) stop_generation: &'static str,
    pub(in crate::app) starting: &'static str,
    pub(in crate::app) submitting_message: &'static str,
    pub(in crate::app) queue_message: &'static str,

    // Approvals & questions
    pub(in crate::app) approve_command: &'static str,
    pub(in crate::app) approve_file_changes: &'static str,
    pub(in crate::app) approve_mcp_tool: &'static str,
    pub(in crate::app) decline: &'static str,
    pub(in crate::app) allow_once: &'static str,
    pub(in crate::app) question_header_fallback: &'static str,
    pub(in crate::app) answer_placeholder: &'static str,
    pub(in crate::app) custom_answer_placeholder: &'static str,
    pub(in crate::app) dismiss: &'static str,
    pub(in crate::app) submit_answers: &'static str,
    pub(in crate::app) open_setup_page: &'static str,
    pub(in crate::app) secret_placeholder: &'static str,
    pub(in crate::app) value_placeholder: &'static str,
    pub(in crate::app) save_secret: &'static str,
    pub(in crate::app) link_address_placeholder: &'static str,
    pub(in crate::app) link_credential_placeholder: &'static str,
    pub(in crate::app) link_environment: &'static str,
    pub(in crate::app) handoff_description: &'static str,
    pub(in crate::app) handoff_env_placeholder: &'static str,
    pub(in crate::app) handoff_project_placeholder: &'static str,
    pub(in crate::app) move_thread: &'static str,

    // Model picker & permissions
    pub(in crate::app) model_fallback: &'static str,
    pub(in crate::app) provider_models_unavailable: &'static str,
    pub(in crate::app) favorites: &'static str,
    pub(in crate::app) search_models: &'static str,
    pub(in crate::app) no_favorites: &'static str,
    pub(in crate::app) no_matching_models: &'static str,
    pub(in crate::app) remove_favorite: &'static str,
    pub(in crate::app) add_favorite: &'static str,
    pub(in crate::app) reasoning: &'static str,
    pub(in crate::app) no_reasoning_settings: &'static str,
    pub(in crate::app) default_badge: &'static str,
    pub(in crate::app) speed_standard: &'static str,
    pub(in crate::app) speed_fast: &'static str,
    pub(in crate::app) pi_requires_full_access: &'static str,
    pub(in crate::app) choose_supported_permission: &'static str,
    pub(in crate::app) workspace_access: &'static str,
    pub(in crate::app) permissions_title: &'static str,
    pub(in crate::app) perm_supervised: &'static str,
    pub(in crate::app) perm_supervised_desc: &'static str,
    pub(in crate::app) perm_auto_accept: &'static str,
    pub(in crate::app) perm_auto_accept_desc: &'static str,
    pub(in crate::app) perm_auto: &'static str,
    pub(in crate::app) perm_auto_desc: &'static str,
    pub(in crate::app) perm_full_access: &'static str,
    pub(in crate::app) perm_full_access_desc: &'static str,

    // Suggestions
    pub(in crate::app) searching_files: &'static str,
    pub(in crate::app) cmd_model_desc: &'static str,
    pub(in crate::app) cmd_side_desc: &'static str,
    pub(in crate::app) cmd_btw_desc: &'static str,
    pub(in crate::app) cmd_clear_desc: &'static str,
    pub(in crate::app) loading_commands_and_skills: &'static str,
    pub(in crate::app) workspace_unavailable: &'static str,
    pub(in crate::app) provider_unavailable: &'static str,
    pub(in crate::app) run_provider_command: &'static str,
    pub(in crate::app) run_provider_skill: &'static str,
    pub(in crate::app) no_matching_files: &'static str,
    pub(in crate::app) no_matching_command: &'static str,
    pub(in crate::app) no_skills_found: &'static str,
    pub(in crate::app) skill_source_app: &'static str,
    pub(in crate::app) skill_source_repo: &'static str,
    pub(in crate::app) skill_source_project: &'static str,
    pub(in crate::app) skill_source_personal: &'static str,
    pub(in crate::app) skill_source_system: &'static str,
    pub(in crate::app) skill_source_provider: &'static str,
}

const EN: Text = Text {
    attach_files: "Attach files",
    attachment: "Attachment",
    remove_attachment: "Remove attachment",
    fresh_session_notice: "Next message starts a fresh session",
    placeholder: "Ask anything. @ files, $ skills, / commands",
    #[cfg(windows)]
    connect_env_to_paste: "Connect to an environment to paste attachments.",
    feedback_needs_message: "Send a message before submitting Codex feedback.",

    stopping: "Stopping…",
    stop_generation: "Stop generation",
    starting: "Starting…",
    submitting_message: "Submitting message",
    queue_message: "Queue message",

    approve_command: "Approve command",
    approve_file_changes: "Approve file changes",
    approve_mcp_tool: "Approve MCP tool",
    decline: "Decline",
    allow_once: "Allow once",
    question_header_fallback: "Question",
    answer_placeholder: "Answer",
    custom_answer_placeholder: "Or type your own answer…",
    dismiss: "Dismiss",
    submit_answers: "Submit answers",
    open_setup_page: "Open setup page",
    secret_placeholder: "Secret",
    value_placeholder: "Value",
    save_secret: "Save secret",
    link_address_placeholder: "Peer URL or pairing link (e.g. http://host:3773/pair#token=...)",
    link_credential_placeholder: "Pairing code (leave empty if included in link)",
    link_environment: "Link environment",
    handoff_description: "This moves the conversation and current Git worktree snapshot to the target environment.",
    handoff_env_placeholder: "Target linked environment ID (optional if only one is linked)",
    handoff_project_placeholder: "Target project ID (optional — auto-matched by name)",
    move_thread: "Move thread",

    model_fallback: "Model",
    provider_models_unavailable: "Provider models unavailable",
    favorites: "Favorites",
    search_models: "Search models",
    no_favorites: "No favorites yet",
    no_matching_models: "No matching models",
    remove_favorite: "Remove from favorites",
    add_favorite: "Add to favorites",
    reasoning: "Reasoning",
    no_reasoning_settings: "No reasoning settings",
    default_badge: "Default",
    speed_standard: "Standard",
    speed_fast: "Fast",
    pi_requires_full_access: "Pi requires selecting Full access in the model picker.",
    choose_supported_permission: "Choose a permission mode supported by this provider.",
    workspace_access: "Workspace access",
    permissions_title: "Permissions",
    perm_supervised: "Supervised",
    perm_supervised_desc: "Ask before commands and file changes.",
    perm_auto_accept: "Auto-accept edits",
    perm_auto_accept_desc: "Auto-approve workspace edits, ask before other actions.",
    perm_auto: "Auto",
    perm_auto_desc: "Supported providers approve routine actions; others still ask.",
    perm_full_access: "Full access",
    perm_full_access_desc: "Allow commands and edits without prompts.",

    searching_files: "Searching files…",
    cmd_model_desc: "Switch response model for this thread",
    cmd_side_desc: "Ask a side question in a new side chat",
    cmd_btw_desc: "Same as /side",
    cmd_clear_desc: "Start a fresh session; earlier messages stay visible",
    loading_commands_and_skills: "Loading provider commands and skills…",
    workspace_unavailable: "Workspace unavailable",
    provider_unavailable: "Provider unavailable",
    run_provider_command: "Run provider command",
    run_provider_skill: "Run provider skill",
    no_matching_files: "No matching files",
    no_matching_command: "No matching command",
    no_skills_found: "No skills found. Try / to browse provider commands.",
    skill_source_app: "App",
    skill_source_repo: "Repo",
    skill_source_project: "Project",
    skill_source_personal: "Personal",
    skill_source_system: "System",
    skill_source_provider: "Provider",
};

const ZH_CN: Text = Text {
    attach_files: "添加附件",
    attachment: "附件",
    remove_attachment: "移除附件",
    fresh_session_notice: "下一条消息将开启全新上下文",
    placeholder: "尽管提问。@ 引用文件，$ 调用技能，/ 输入命令",
    #[cfg(windows)]
    connect_env_to_paste: "请先连接到运行环境后再粘贴附件。",
    feedback_needs_message: "提交 Codex 反馈前请先发送一条消息。",

    stopping: "正在停止…",
    stop_generation: "停止生成",
    starting: "正在启动…",
    submitting_message: "正在发送消息",
    queue_message: "加入排队",

    approve_command: "审批命令",
    approve_file_changes: "审批文件修改",
    approve_mcp_tool: "审批 MCP 工具",
    decline: "拒绝",
    allow_once: "允许本次",
    question_header_fallback: "提问",
    answer_placeholder: "输入回答",
    custom_answer_placeholder: "或输入自定义回答…",
    dismiss: "忽略",
    submit_answers: "提交回答",
    open_setup_page: "打开配置页面",
    secret_placeholder: "密钥",
    value_placeholder: "内容",
    save_secret: "保存密钥",
    link_address_placeholder: "对端地址或配对链接（如 http://host:3773/pair#token=...）",
    link_credential_placeholder: "配对码（若链接中已包含则留空）",
    link_environment: "关联环境",
    handoff_description: "此操作会将当前对话和 Git 工作树快照迁移至目标环境。",
    handoff_env_placeholder: "目标关联环境 ID（若仅关联一个环境可留空）",
    handoff_project_placeholder: "目标项目 ID（可选，默认按名称自动匹配）",
    move_thread: "迁移会话",

    model_fallback: "模型",
    provider_models_unavailable: "Provider 模型不可用",
    favorites: "收藏",
    search_models: "搜索模型",
    no_favorites: "暂无收藏模型",
    no_matching_models: "没有匹配的模型",
    remove_favorite: "取消收藏",
    add_favorite: "添加到收藏",
    reasoning: "推理强度",
    no_reasoning_settings: "无推理强度选项",
    default_badge: "默认",
    speed_standard: "标准",
    speed_fast: "快速",
    pi_requires_full_access: "Pi 需要在模型选择器中选择“完全权限”。",
    choose_supported_permission: "请选择此 Provider 支持的权限模式。",
    workspace_access: "工作区权限",
    permissions_title: "权限模式",
    perm_supervised: "受控确认",
    perm_supervised_desc: "执行命令或修改文件前均需询问确认。",
    perm_auto_accept: "自动接受编辑",
    perm_auto_accept_desc: "自动批准工作区文件修改，其他操作仍需询问。",
    perm_auto: "自动",
    perm_auto_desc: "支持的 Provider 会自动批准常规操作，其余操作仍会询问。",
    perm_full_access: "完全权限",
    perm_full_access_desc: "无需确认即可直接执行命令与修改文件。",

    searching_files: "正在搜索文件…",
    cmd_model_desc: "切换当前会话的模型选择",
    cmd_side_desc: "在新的旁路对话中提出附加问题",
    cmd_btw_desc: "与 /side 相同",
    cmd_clear_desc: "开启全新上下文，历史消息仍保持可见",
    loading_commands_and_skills: "正在加载 Provider 命令与技能…",
    workspace_unavailable: "工作区不可用",
    provider_unavailable: "Provider 不可用",
    run_provider_command: "运行 Provider 命令",
    run_provider_skill: "运行 Provider 技能",
    no_matching_files: "没有匹配的文件",
    no_matching_command: "没有匹配的命令",
    no_skills_found: "未找到技能。输入 / 可浏览 Provider 命令。",
    skill_source_app: "应用",
    skill_source_repo: "仓库",
    skill_source_project: "项目",
    skill_source_personal: "个人",
    skill_source_system: "系统",
    skill_source_provider: "Provider",
};

impl Locale {
    pub(in crate::app) const fn composer(self) -> &'static Text {
        match self {
            Self::En => &EN,
            Self::ZhCn => &ZH_CN,
        }
    }

    pub(in crate::app) const fn permission_copy(
        self,
        mode: PermissionMode,
    ) -> (&'static str, &'static str) {
        let t = self.composer();
        match mode {
            PermissionMode::Supervised => (t.perm_supervised, t.perm_supervised_desc),
            PermissionMode::AutoAcceptEdits => (t.perm_auto_accept, t.perm_auto_accept_desc),
            PermissionMode::Auto => (t.perm_auto, t.perm_auto_desc),
            PermissionMode::FullAccess => (t.perm_full_access, t.perm_full_access_desc),
        }
    }

    pub(in crate::app) fn effort_label(self, effort: &str) -> String {
        match self {
            Self::En => {
                if effort == "xhigh" {
                    return "Extra High".into();
                }
                let mut chars = effort.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().chain(chars).collect(),
                    None => String::new(),
                }
            }
            Self::ZhCn => match effort {
                "none" => "无".into(),
                "minimal" => "极低".into(),
                "low" => "低".into(),
                "medium" => "中".into(),
                "high" => "高".into(),
                "xhigh" => "极高".into(),
                "max" => "最高".into(),
                other => {
                    let mut chars = other.chars();
                    match chars.next() {
                        Some(first) => first.to_uppercase().chain(chars).collect(),
                        None => String::new(),
                    }
                }
            },
        }
    }

    pub(in crate::app) fn usage_limit_window(
        self,
        label: &str,
        used_percent: f64,
        resets_at: Option<&str>,
    ) -> String {
        let now = time::OffsetDateTime::now_utc();
        let reset = resets_at
            .map(|stamp| {
                let formatted = self
                    .quota_reset_at(stamp, now)
                    .map(|info| format!("{} ({})", info.relative, info.absolute))
                    .unwrap_or_else(|| stamp.to_owned());
                format!(" · {formatted}")
            })
            .unwrap_or_default();
        let remaining = (100.0 - used_percent).clamp(0.0, 100.0);
        match self {
            Self::En => format!("{label} · {remaining:.0}% left{reset}"),
            Self::ZhCn => format!("{label} · 剩余 {remaining:.0}%{reset}"),
        }
    }

    pub(in crate::app) fn feedback_sent(self, id: &str) -> String {
        match self {
            Self::En => format!("Feedback sent · {id}"),
            Self::ZhCn => format!("反馈已发送 · {id}"),
        }
    }

    pub(in crate::app) fn max_attachments_error(self, max: usize) -> String {
        match self {
            Self::En => format!("Select up to {max} attachments per message"),
            Self::ZhCn => format!("每条消息最多选择 {max} 个附件"),
        }
    }

    pub(in crate::app) fn queued_message(self, position: usize, preview: &str) -> String {
        match self {
            Self::En => format!("Queued {position} · {preview}"),
            Self::ZhCn => format!("排队中 {position} · {preview}"),
        }
    }

    pub(in crate::app) fn send_with_shortcut(self, key: &str) -> String {
        match self {
            Self::En => format!("Send ({key})"),
            Self::ZhCn => format!("发送 ({key})"),
        }
    }

    pub(in crate::app) fn steer_or_queue_hint(self, key: &str) -> String {
        match self {
            Self::En => format!("Click to steer, Ctrl-click or {key} to queue"),
            Self::ZhCn => format!("点击立即引导；Ctrl+点击或按 {key} 加入排队"),
        }
    }

    pub(in crate::app) fn queue_or_steer_hint(self, key: &str) -> String {
        match self {
            Self::En => format!("Click to queue, Ctrl-click or {key} to steer"),
            Self::ZhCn => format!("点击加入排队；Ctrl+点击或按 {key} 立即引导"),
        }
    }

    pub(in crate::app) fn skill_badge(self, source: &str) -> String {
        match self {
            Self::En => format!("{source} Skill"),
            Self::ZhCn => format!("{source}技能"),
        }
    }

    pub(in crate::app) fn link_environment_heading(self, hint: Option<&str>) -> String {
        match (self, hint) {
            (Self::En, Some(hint)) => format!("Link environment — {hint}"),
            (Self::En, None) => "Link another environment".into(),
            (Self::ZhCn, Some(hint)) => format!("关联环境 — {hint}"),
            (Self::ZhCn, None) => "关联其他环境".into(),
        }
    }

    pub(in crate::app) fn requested_access(self, access: &str) -> String {
        match self {
            Self::En => format!("Requested access: {access}"),
            Self::ZhCn => format!("请求权限：{access}"),
        }
    }

    pub(in crate::app) fn move_thread_heading(self, label: Option<&str>) -> String {
        match (self, label) {
            (Self::En, Some(label)) => format!("Move thread to {label}"),
            (Self::En, None) => "Move thread to another environment".into(),
            (Self::ZhCn, Some(label)) => format!("将会话迁移至 {label}"),
            (Self::ZhCn, None) => "将会话迁移至其他环境".into(),
        }
    }
}
