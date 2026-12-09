use super::super::Locale;
use ice::provider::claude::IdleCompaction;

pub(in crate::app) struct Text {
    // Environment & scope
    pub(in crate::app) remote_environment: &'static str,
    pub(in crate::app) connecting: &'static str,
    pub(in crate::app) disconnect: &'static str,
    pub(in crate::app) connect_pairing_desc: &'static str,
    pub(in crate::app) pairing_url_placeholder: &'static str,
    pub(in crate::app) connect: &'static str,
    pub(in crate::app) applying_settings_for: &'static str,
    pub(in crate::app) scope_on: &'static str,
    pub(in crate::app) waiting_remote_env: &'static str,

    // Add provider dialog & toolbar
    pub(in crate::app) add_provider: &'static str,
    pub(in crate::app) provider_title: &'static str,
    pub(in crate::app) provider_driver_desc: &'static str,
    pub(in crate::app) provider_id_title: &'static str,
    pub(in crate::app) provider_id_desc: &'static str,
    pub(in crate::app) display_name_title: &'static str,
    pub(in crate::app) display_name_desc: &'static str,
    pub(in crate::app) binary_path_title: &'static str,
    pub(in crate::app) command_title: &'static str,
    pub(in crate::app) binary_discover_desc: &'static str,
    pub(in crate::app) command_desc: &'static str,
    pub(in crate::app) enabled_desc: &'static str,
    pub(in crate::app) waiting_provider_status: &'static str,
    pub(in crate::app) refresh_provider_status: &'static str,
    pub(in crate::app) checked_just_now: &'static str,

    // Status & details
    pub(in crate::app) status_title: &'static str,
    pub(in crate::app) status_sign_in_required: &'static str,
    pub(in crate::app) status_unavailable: &'static str,
    pub(in crate::app) status_not_found: &'static str,
    pub(in crate::app) status_checking: &'static str,
    pub(in crate::app) status_authenticated: &'static str,
    pub(in crate::app) status_available: &'static str,
    pub(in crate::app) override_badge: &'static str,
    pub(in crate::app) claude_setup_required: &'static str,
    pub(in crate::app) install_runtime: &'static str,
    pub(in crate::app) unsaved_changes: &'static str,
    pub(in crate::app) save_changes: &'static str,
    pub(in crate::app) reset_display_name_tooltip: &'static str,
    pub(in crate::app) clear_binary_path_tooltip: &'static str,
    pub(in crate::app) remove_provider_instance_tooltip: &'static str,
    pub(in crate::app) project_setting_title: &'static str,
    pub(in crate::app) project_override: &'static str,
    pub(in crate::app) inherited_from_env: &'static str,
    pub(in crate::app) use_env_setting: &'static str,
    pub(in crate::app) runtime_heading: &'static str,
    pub(in crate::app) detected_cli_title: &'static str,
    pub(in crate::app) models_heading: &'static str,

    // Usage / Advanced / Text generators on Providers page
    pub(in crate::app) usage_group: &'static str,
    pub(in crate::app) include_other_usage_title: &'static str,
    pub(in crate::app) include_other_usage_desc: &'static str,
    pub(in crate::app) compact_idle_title: &'static str,
    pub(in crate::app) compact_idle_env_desc: &'static str,
    pub(in crate::app) compact_idle_instance_desc: &'static str,
    pub(in crate::app) text_generators_group: &'static str,
    pub(in crate::app) thread_title_model_title: &'static str,
    pub(in crate::app) thread_title_model_desc: &'static str,
    pub(in crate::app) follow_thread_model: &'static str,

    // Claude / Launch settings
    pub(in crate::app) usage_access_title: &'static str,
    pub(in crate::app) usage_access_desc: &'static str,
    pub(in crate::app) launch_args_title: &'static str,
    pub(in crate::app) launch_args_pi_desc: &'static str,
    pub(in crate::app) launch_args_desc: &'static str,
    pub(in crate::app) launch_args_pi_placeholder: &'static str,
    pub(in crate::app) launch_args_placeholder: &'static str,
    pub(in crate::app) claude_config_dir_title: &'static str,
    pub(in crate::app) claude_config_dir_desc: &'static str,
    pub(in crate::app) auto_compact_title: &'static str,
    pub(in crate::app) auto_compact_desc: &'static str,
    pub(in crate::app) auto_compact_placeholder: &'static str,
    pub(in crate::app) environment_heading: &'static str,
    pub(in crate::app) variables_title: &'static str,
    pub(in crate::app) variables_desc: &'static str,
    pub(in crate::app) add_variable: &'static str,
    pub(in crate::app) var_name_placeholder: &'static str,
    pub(in crate::app) var_source_placeholder: &'static str,
    pub(in crate::app) var_saved_placeholder: &'static str,
    pub(in crate::app) var_value_placeholder: &'static str,
    pub(in crate::app) use_value: &'static str,
    pub(in crate::app) from_environment: &'static str,
    pub(in crate::app) sensitive: &'static str,
    pub(in crate::app) accent_color_title: &'static str,

    // Antigravity
    pub(in crate::app) auth_title: &'static str,
    pub(in crate::app) auth_desc: &'static str,
    pub(in crate::app) google_account: &'static str,
    pub(in crate::app) gemini_api_key: &'static str,
    pub(in crate::app) refresh_instance: &'static str,
    pub(in crate::app) refreshing_instance: &'static str,
    pub(in crate::app) refresh_quota: &'static str,
    pub(in crate::app) replace_saved_key: &'static str,
    pub(in crate::app) enter_key: &'static str,
    pub(in crate::app) key_configured: &'static str,
    pub(in crate::app) key_required: &'static str,
    pub(in crate::app) google_sign_in: &'static str,
    pub(in crate::app) open_google_sign_in: &'static str,
    pub(in crate::app) copy_sign_in_link: &'static str,
    pub(in crate::app) sign_in_link_copied: &'static str,
    pub(in crate::app) auth_response: &'static str,
    pub(in crate::app) paste_code_or_url: &'static str,
    pub(in crate::app) cancel_sign_in: &'static str,
    pub(in crate::app) complete_sign_in: &'static str,
    pub(in crate::app) using_env_agy_login: &'static str,
    pub(in crate::app) switch_account: &'static str,
    pub(in crate::app) sign_in: &'static str,
    pub(in crate::app) sign_out: &'static str,
    pub(in crate::app) quota_title: &'static str,
    pub(in crate::app) installing_antigravity: &'static str,
    pub(in crate::app) cancel_download: &'static str,
    pub(in crate::app) managed_runtime: &'static str,
    pub(in crate::app) update_or_repair: &'static str,
    pub(in crate::app) install_antigravity: &'static str,
    pub(in crate::app) uninstall: &'static str,
    pub(in crate::app) runtime_source: &'static str,
    pub(in crate::app) instance_title: &'static str,
    pub(in crate::app) reset_instance: &'static str,
    pub(in crate::app) remove_instance: &'static str,
    pub(in crate::app) confirm_uninstall_runtime: &'static str,
    pub(in crate::app) confirm_sign_out_instance: &'static str,
    pub(in crate::app) confirm_remove_instance: &'static str,
    pub(in crate::app) confirm_action: &'static str,

    // Models list
    pub(in crate::app) filter_models_placeholder: &'static str,
    pub(in crate::app) disable_all: &'static str,
    pub(in crate::app) enable_all: &'static str,
    pub(in crate::app) add_custom_model: &'static str,
    pub(in crate::app) models_saved_note: &'static str,
    pub(in crate::app) custom_model_id_placeholder: &'static str,
    pub(in crate::app) custom_model_duplicate: &'static str,
    pub(in crate::app) group_favorites: &'static str,
    pub(in crate::app) group_hidden: &'static str,
    pub(in crate::app) custom_model_always_shown: &'static str,
    pub(in crate::app) remove_custom_model_tooltip: &'static str,
    pub(in crate::app) edit_custom_model_tooltip: &'static str,
    pub(in crate::app) shown_in_picker: &'static str,
    pub(in crate::app) remove_from_favorites: &'static str,
    pub(in crate::app) add_to_favorites: &'static str,
    pub(in crate::app) fast_mode: &'static str,
    pub(in crate::app) custom_badge: &'static str,
    pub(in crate::app) move_up: &'static str,
    pub(in crate::app) move_down: &'static str,
    pub(in crate::app) no_models_reported: &'static str,
    pub(in crate::app) no_models_match: &'static str,

    // Custom model editor
    pub(in crate::app) custom_model_kind_select: &'static str,
    pub(in crate::app) custom_model_kind_boolean: &'static str,
    pub(in crate::app) custom_model_preset_custom: &'static str,
    pub(in crate::app) custom_model_options_heading: &'static str,
    pub(in crate::app) custom_model_copy_from: &'static str,
    pub(in crate::app) custom_model_no_options: &'static str,
    pub(in crate::app) custom_model_add_custom_option: &'static str,
    pub(in crate::app) custom_model_option_id_placeholder: &'static str,
    pub(in crate::app) custom_model_label_placeholder: &'static str,
    pub(in crate::app) custom_model_choice_value_placeholder: &'static str,
    pub(in crate::app) custom_model_remove_choice_tooltip: &'static str,
    pub(in crate::app) custom_model_add_choice: &'static str,
}

const EN: Text = Text {
    remote_environment: "Remote environment",
    connecting: "Connecting…",
    disconnect: "Disconnect",
    connect_pairing_desc: "Connect with the pairing URL printed by ice-server.",
    pairing_url_placeholder: "Pairing URL",
    connect: "Connect",
    applying_settings_for: "Applying settings for",
    scope_on: "on",
    waiting_remote_env: "Waiting for the remote environment",

    add_provider: "Add provider",
    provider_title: "Provider",
    provider_driver_desc: "The driver used by this instance.",
    provider_id_title: "Provider ID",
    provider_id_desc: "Identifier used in configuration and model selections.",
    display_name_title: "Display name",
    display_name_desc: "Name shown in the model picker.",
    binary_path_title: "Binary path",
    command_title: "Command",
    binary_discover_desc: "Leave empty to discover the provider binary.",
    command_desc: "Executable and arguments used to start the agent.",
    enabled_desc: "Make this provider available to new threads.",
    waiting_provider_status: "Waiting for provider status",
    refresh_provider_status: "Refresh provider status",
    checked_just_now: "Checked just now",

    status_title: "Status",
    status_sign_in_required: "Sign-in required",
    status_unavailable: "Unavailable",
    status_not_found: "Not found",
    status_checking: "Checking…",
    status_authenticated: "Authenticated",
    status_available: "Available",
    override_badge: "· Override",
    claude_setup_required: "Claude runtime setup required.",
    install_runtime: "Install runtime",
    unsaved_changes: "Unsaved changes",
    save_changes: "Save changes",
    reset_display_name_tooltip: "Reset display name to default",
    clear_binary_path_tooltip: "Clear custom binary path",
    remove_provider_instance_tooltip: "Remove provider instance",
    project_setting_title: "Project setting",
    project_override: "Project override",
    inherited_from_env: "Inherited from environment",
    use_env_setting: "Use environment setting",
    runtime_heading: "Runtime",
    detected_cli_title: "Detected CLI",
    models_heading: "Models",

    usage_group: "Usage",
    include_other_usage_title: "Include other provider usage",
    include_other_usage_desc: "Include history from disabled or unconfigured providers and other local CLI directories.",
    compact_idle_title: "Compact idle threads",
    compact_idle_env_desc: "Default idle compaction behavior for Claude instances.",
    compact_idle_instance_desc: "When to compact an idle thread over 200,000 tokens.",
    text_generators_group: "Text generators",
    thread_title_model_title: "Thread title model",
    thread_title_model_desc: "Choose the model Codex uses to generate thread titles.",
    follow_thread_model: "Follow thread model",

    usage_access_title: "Usage access",
    usage_access_desc: "Read this instance’s local session history for environment usage.",
    launch_args_title: "Launch arguments",
    launch_args_pi_desc: "Additional CLI arguments passed to pi --mode rpc on session start.",
    launch_args_desc: "Additional CLI arguments passed on session start.",
    launch_args_pi_placeholder: "e.g. --approve",
    launch_args_placeholder: "e.g. --chrome",
    claude_config_dir_title: "CLAUDE_CONFIG_DIR path",
    claude_config_dir_desc: "Custom Claude home and configuration directory.",
    auto_compact_title: "Auto-compact after",
    auto_compact_desc: "Compact after 100,000 to 1,000,000 tokens. Leave empty to use Claude’s default.",
    auto_compact_placeholder: "e.g. 300000",
    environment_heading: "Environment",
    variables_title: "Variables",
    variables_desc: "API keys, base URLs, and other per-instance CLI settings.",
    add_variable: "Add variable",
    var_name_placeholder: "Name",
    var_source_placeholder: "Source variable",
    var_saved_placeholder: "Saved value",
    var_value_placeholder: "Value",
    use_value: "Use value",
    from_environment: "From environment",
    sensitive: "Sensitive",
    accent_color_title: "Accent color",

    auth_title: "Authentication",
    auth_desc: "Credentials used by this instance.",
    google_account: "Google Account",
    gemini_api_key: "Gemini API key",
    refresh_instance: "Refresh instance",
    refreshing_instance: "Refreshing…",
    refresh_quota: "Refresh quota",
    replace_saved_key: "Replace saved key",
    enter_key: "Enter key",
    key_configured: "Key configured",
    key_required: "Key required",
    google_sign_in: "Google sign-in",
    open_google_sign_in: "Open Google sign-in",
    copy_sign_in_link: "Copy sign-in link",
    sign_in_link_copied: "Copied",
    auth_response: "Authorization response",
    paste_code_or_url: "Paste code or callback URL",
    cancel_sign_in: "Cancel sign-in",
    complete_sign_in: "Complete sign-in",
    using_env_agy_login: "Using the environment’s agy login",
    switch_account: "Switch account",
    sign_in: "Sign in",
    sign_out: "Sign out",
    quota_title: "Quota",
    installing_antigravity: "Installing Antigravity",
    cancel_download: "Cancel download",
    managed_runtime: "Managed runtime",
    update_or_repair: "Update or repair",
    install_antigravity: "Install Antigravity",
    uninstall: "Uninstall",
    runtime_source: "Runtime source",
    instance_title: "Instance",
    reset_instance: "Reset instance",
    remove_instance: "Remove instance",
    confirm_uninstall_runtime: "Uninstall the shared runtime in this environment?",
    confirm_sign_out_instance: "Sign out of this instance?",
    confirm_remove_instance: "Remove this instance’s settings and credentials?",
    confirm_action: "Confirm",

    filter_models_placeholder: "Filter models",
    disable_all: "Disable all",
    enable_all: "Enable all",
    add_custom_model: "Add custom model",
    models_saved_note: "Model preferences and custom models are saved on the selected environment and shared across connected devices.",
    custom_model_id_placeholder: "Custom model ID",
    custom_model_duplicate: "That model is already in this provider.",
    group_favorites: "Favorites",
    group_hidden: "Hidden from picker",
    custom_model_always_shown: "Custom models are always shown in the picker",
    remove_custom_model_tooltip: "Remove custom model",
    edit_custom_model_tooltip: "Edit name and options",
    shown_in_picker: "Shown in picker",
    remove_from_favorites: "Remove from favorites",
    add_to_favorites: "Add to favorites",
    fast_mode: "Fast mode",
    custom_badge: "custom",
    move_up: "Move up",
    move_down: "Move down",
    no_models_reported: "No models reported for this provider yet.",
    no_models_match: "No models match.",

    custom_model_kind_select: "Choices",
    custom_model_kind_boolean: "Toggle",
    custom_model_preset_custom: "Custom…",
    custom_model_options_heading: "Options shown in the composer",
    custom_model_copy_from: "Copy from…",
    custom_model_no_options: "No custom options. The composer uses the provider's default options.",
    custom_model_add_custom_option: "Custom option",
    custom_model_option_id_placeholder: "optionId",
    custom_model_label_placeholder: "Label",
    custom_model_choice_value_placeholder: "value",
    custom_model_remove_choice_tooltip: "Remove choice",
    custom_model_add_choice: "Add choice",
};

const ZH_CN: Text = Text {
    remote_environment: "远端运行环境",
    connecting: "连接中…",
    disconnect: "断开连接",
    connect_pairing_desc: "使用 ice-server 输出的配对链接进行连接。",
    pairing_url_placeholder: "配对链接",
    connect: "连接",
    applying_settings_for: "当前配置范围：",
    scope_on: "位于",
    waiting_remote_env: "正在等待远端运行环境就绪",

    add_provider: "添加 Provider",
    provider_title: "Provider 驱动",
    provider_driver_desc: "此实例使用的 Provider 驱动。",
    provider_id_title: "Provider 标识",
    provider_id_desc: "用于配置文件与模型选择的稳定标识。",
    display_name_title: "显示名称",
    display_name_desc: "在模型选择器中展示的名称。",
    binary_path_title: "可执行文件路径",
    command_title: "启动命令",
    binary_discover_desc: "留空则自动查找该 Provider 的可执行文件。",
    command_desc: "用于启动该智能体的可执行文件与参数。",
    enabled_desc: "允许新建会话使用此 Provider。",
    waiting_provider_status: "正在等待 Provider 状态",
    refresh_provider_status: "刷新 Provider 状态",
    checked_just_now: "刚刚检查",

    status_title: "状态",
    status_sign_in_required: "需要登录",
    status_unavailable: "不可用",
    status_not_found: "未找到",
    status_checking: "检查中…",
    status_authenticated: "已认证",
    status_available: "可用",
    override_badge: "· 已覆盖",
    claude_setup_required: "需要安装 Claude 运行时。",
    install_runtime: "安装运行时",
    unsaved_changes: "有未保存的更改",
    save_changes: "保存更改",
    reset_display_name_tooltip: "重置为默认显示名称",
    clear_binary_path_tooltip: "清除自定义可执行文件路径",
    remove_provider_instance_tooltip: "移除 Provider 实例",
    project_setting_title: "项目启用覆盖",
    project_override: "已按项目覆盖",
    inherited_from_env: "继承运行环境设置",
    use_env_setting: "恢复继承环境设置",
    runtime_heading: "运行时",
    detected_cli_title: "检测到的 CLI",
    models_heading: "模型列表",

    usage_group: "用量",
    include_other_usage_title: "包含其他 Provider 用量",
    include_other_usage_desc: "纳入已停用或未配置 Provider 及其他本地 CLI 目录的历史用量。",
    compact_idle_title: "压缩空闲会话",
    compact_idle_env_desc: "Claude 实例默认的空闲会话压缩策略。",
    compact_idle_instance_desc: "当空闲会话超过 200,000 tokens 时何时自动压缩。",
    text_generators_group: "文本生成",
    thread_title_model_title: "会话标题模型",
    thread_title_model_desc: "选择 Codex 生成会话标题时使用的模型。",
    follow_thread_model: "跟随当前会话模型",

    usage_access_title: "用量读取权限",
    usage_access_desc: "读取此实例的本地会话记录用于运行环境用量统计。",
    launch_args_title: "启动参数",
    launch_args_pi_desc: "会话启动时附加传递给 pi --mode rpc 的 CLI 参数。",
    launch_args_desc: "会话启动时附加传递的 CLI 参数。",
    launch_args_pi_placeholder: "例如 --approve",
    launch_args_placeholder: "例如 --chrome",
    claude_config_dir_title: "CLAUDE_CONFIG_DIR 路径",
    claude_config_dir_desc: "自定义 Claude 主目录与配置目录。",
    auto_compact_title: "自动压缩阈值",
    auto_compact_desc: "在 100,000 至 1,000,000 tokens 间自动压缩，留空使用 Claude 默认值。",
    auto_compact_placeholder: "例如 300000",
    environment_heading: "环境变量",
    variables_title: "变量列表",
    variables_desc: "API 密钥、Base URL 及其他实例级 CLI 配置。",
    add_variable: "添加变量",
    var_name_placeholder: "变量名",
    var_source_placeholder: "来源环境变量",
    var_saved_placeholder: "已保存的值",
    var_value_placeholder: "变量值",
    use_value: "填写明文值",
    from_environment: "引用环境变量",
    sensitive: "敏感",
    accent_color_title: "标识强调色",

    auth_title: "身份验证",
    auth_desc: "此实例所使用的凭据方式。",
    google_account: "Google 账号",
    gemini_api_key: "Gemini API 密钥",
    refresh_instance: "刷新实例",
    refreshing_instance: "刷新中…",
    refresh_quota: "刷新配额",
    replace_saved_key: "替换已保存的密钥",
    enter_key: "输入密钥",
    key_configured: "已配置密钥",
    key_required: "需要填写密钥",
    google_sign_in: "Google 登录",
    open_google_sign_in: "打开 Google 登录页",
    copy_sign_in_link: "复制登录链接",
    sign_in_link_copied: "已复制",
    auth_response: "授权回调内容",
    paste_code_or_url: "粘贴授权码或回调 URL",
    cancel_sign_in: "取消登录",
    complete_sign_in: "完成登录",
    using_env_agy_login: "正在复用运行环境中的 agy 登录",
    switch_account: "切换账号",
    sign_in: "登录",
    sign_out: "退出登录",
    quota_title: "配额",
    installing_antigravity: "正在安装 Antigravity",
    cancel_download: "取消下载",
    managed_runtime: "托管运行时",
    update_or_repair: "更新或修复",
    install_antigravity: "安装 Antigravity",
    uninstall: "卸载",
    runtime_source: "运行时来源",
    instance_title: "实例管理",
    reset_instance: "重置实例",
    remove_instance: "移除实例",
    confirm_uninstall_runtime: "确定卸载此运行环境中的共享运行时吗？",
    confirm_sign_out_instance: "确定退出此实例的登录吗？",
    confirm_remove_instance: "确定移除此实例的设置与凭据吗？",
    confirm_action: "确认",

    filter_models_placeholder: "筛选模型",
    disable_all: "全部隐藏",
    enable_all: "全部显示",
    add_custom_model: "添加自定义模型",
    models_saved_note: "模型偏好与自定义模型保存在所选运行环境中，并在已连接设备间共享。",
    custom_model_id_placeholder: "自定义模型 ID",
    custom_model_duplicate: "该模型已存在于此 Provider 中。",
    group_favorites: "收藏",
    group_hidden: "已在选择器中隐藏",
    custom_model_always_shown: "自定义模型始终显示在选择器中",
    remove_custom_model_tooltip: "移除自定义模型",
    edit_custom_model_tooltip: "编辑名称与选项",
    shown_in_picker: "在选择器中显示",
    remove_from_favorites: "取消收藏",
    add_to_favorites: "添加到收藏",
    fast_mode: "快速模式",
    custom_badge: "自定义",
    move_up: "上移",
    move_down: "下移",
    no_models_reported: "该 Provider 尚未上报可用模型。",
    no_models_match: "没有匹配的模型。",

    custom_model_kind_select: "单选",
    custom_model_kind_boolean: "开关",
    custom_model_preset_custom: "自定义…",
    custom_model_options_heading: "在输入框中显示的选项",
    custom_model_copy_from: "从模型复制…",
    custom_model_no_options: "暂无自定义选项，输入框将使用 Provider 的默认选项。",
    custom_model_add_custom_option: "自定义选项",
    custom_model_option_id_placeholder: "选项 ID",
    custom_model_label_placeholder: "标签",
    custom_model_choice_value_placeholder: "选项值",
    custom_model_remove_choice_tooltip: "移除可选项",
    custom_model_add_choice: "添加可选项",
};

pub(in crate::app) const fn text(locale: Locale) -> &'static Text {
    match locale {
        Locale::En => &EN,
        Locale::ZhCn => &ZH_CN,
    }
}

pub(in crate::app) struct QuotaResetText {
    pub(in crate::app) relative: String,
    pub(in crate::app) absolute: String,
}

impl Locale {
    pub(in crate::app) fn quota_reset_at(
        self,
        resets_at: &str,
        now: time::OffsetDateTime,
    ) -> Option<QuotaResetText> {
        use time::{OffsetDateTime, UtcOffset, format_description::well_known::Rfc3339};
        let target = OffsetDateTime::parse(resets_at, &Rfc3339).ok()?;
        let seconds = (target - now).whole_seconds();
        let relative = match self {
            Self::En => {
                if seconds <= 0 {
                    "Resets now".to_owned()
                } else if seconds < 60 {
                    "Resets in <1m".to_owned()
                } else {
                    let days = seconds / 86_400;
                    let hours = (seconds % 86_400) / 3_600;
                    let minutes = (seconds % 3_600) / 60;
                    if days > 0 {
                        if hours > 0 {
                            format!("Resets in {days}d {hours}h")
                        } else {
                            format!("Resets in {days}d")
                        }
                    } else if hours > 0 {
                        if minutes > 0 {
                            format!("Resets in {hours}h {minutes}m")
                        } else {
                            format!("Resets in {hours}h")
                        }
                    } else {
                        format!("Resets in {minutes}m")
                    }
                }
            }
            Self::ZhCn => {
                if seconds <= 0 {
                    "即将重置".to_owned()
                } else if seconds < 60 {
                    "1 分钟内重置".to_owned()
                } else {
                    let days = seconds / 86_400;
                    let hours = (seconds % 86_400) / 3_600;
                    let minutes = (seconds % 3_600) / 60;
                    if days > 0 {
                        if hours > 0 {
                            format!("{days} 天 {hours} 小时后重置")
                        } else {
                            format!("{days} 天后重置")
                        }
                    } else if hours > 0 {
                        if minutes > 0 {
                            format!("{hours} 小时 {minutes} 分钟后重置")
                        } else {
                            format!("{hours} 小时后重置")
                        }
                    } else {
                        format!("{minutes} 分钟后重置")
                    }
                }
            }
        };
        let offset = UtcOffset::local_offset_at(target).unwrap_or(target.offset());
        let local = target.to_offset(offset);
        let stamp = format!("{} {:02}:{:02}", local.date(), local.hour(), local.minute());
        let absolute = match self {
            Self::En => format!("Resets at {stamp}"),
            Self::ZhCn => format!("重置时间：{stamp}"),
        };
        Some(QuotaResetText { relative, absolute })
    }

    pub(in crate::app) fn quota_percent_left(self, remaining_percent: f64) -> String {
        let clamped = remaining_percent.clamp(0.0, 100.0);
        match self {
            Self::En => format!("{clamped:.0}% left"),
            Self::ZhCn => format!("剩余 {clamped:.0}%"),
        }
    }

    pub(in crate::app) fn quota_window_name(
        self,
        kind: &str,
        duration_mins: Option<u64>,
        fallback: &str,
    ) -> String {
        match (self, kind, duration_mins) {
            (Self::En, "session", Some(300)) => "5-hour".to_owned(),
            (Self::ZhCn, "session", Some(300)) => "5 小时".to_owned(),
            (Self::En, "session", Some(m)) if m % 60 == 0 => format!("{}-hour", m / 60),
            (Self::ZhCn, "session", Some(m)) if m % 60 == 0 => format!("{} 小时", m / 60),
            (Self::En, "weekly", _) => "Weekly".to_owned(),
            (Self::ZhCn, "weekly", _) => "每周".to_owned(),
            (Self::En, "monthly", _) => "Monthly".to_owned(),
            (Self::ZhCn, "monthly", _) => "每月".to_owned(),
            _ => fallback.to_owned(),
        }
    }
}

impl Locale {
    pub(in crate::app) const fn providers(self) -> &'static Text {
        text(self)
    }

    pub(in crate::app) fn idle_compaction_label(self, mode: IdleCompaction) -> &'static str {
        match (self, mode) {
            (Self::En, IdleCompaction::Default) => "Use default",
            (Self::En, IdleCompaction::OnReturn) => "When you return",
            (Self::En, IdleCompaction::BeforeCacheExpires) => "Before cache expires",
            (Self::En, IdleCompaction::Off) => "Never",
            (Self::ZhCn, IdleCompaction::Default) => "使用默认策略",
            (Self::ZhCn, IdleCompaction::OnReturn) => "返回时压缩",
            (Self::ZhCn, IdleCompaction::BeforeCacheExpires) => "缓存过期前压缩",
            (Self::ZhCn, IdleCompaction::Off) => "从不压缩",
        }
    }

    pub(in crate::app) fn model_unavailable_label(self, slug: &str) -> String {
        match self {
            Self::En => format!("{slug} (unavailable)"),
            Self::ZhCn => format!("{slug}（不可用）"),
        }
    }

    pub(in crate::app) fn provider_binary_desc(self, driver_label: &str) -> String {
        match self {
            Self::En => format!("Path to the {driver_label} binary used by this instance."),
            Self::ZhCn => format!("此实例使用的 {driver_label} 可执行文件路径。"),
        }
    }

    pub(in crate::app) fn checked_ago(self, minutes: i64) -> String {
        if minutes < 1 {
            self.providers().checked_just_now.to_owned()
        } else if minutes < 60 {
            match self {
                Self::En => format!("Checked {minutes}m ago"),
                Self::ZhCn => format!("{minutes} 分钟前检查"),
            }
        } else {
            let hours = minutes / 60;
            match self {
                Self::En => format!("Checked {hours}h ago"),
                Self::ZhCn => format!("{hours} 小时前检查"),
            }
        }
    }

    pub(in crate::app) fn authenticated_with(self, label: &str) -> String {
        match self {
            Self::En => format!("Authenticated · {label}"),
            Self::ZhCn => format!("已认证 · {label}"),
        }
    }

    pub(in crate::app) fn models_summary(
        self,
        total: usize,
        favorites: usize,
        hidden: usize,
    ) -> String {
        let mut summary = match self {
            Self::En => match total {
                1 => "1 model".to_owned(),
                count => format!("{count} models"),
            },
            Self::ZhCn => format!("共 {total} 个模型"),
        };
        if favorites > 0 {
            match self {
                Self::En => summary.push_str(&format!(
                    " · {favorites} favorite{}",
                    if favorites == 1 { "" } else { "s" }
                )),
                Self::ZhCn => summary.push_str(&format!(" · {favorites} 个已收藏")),
            }
        }
        if hidden > 0 {
            match self {
                Self::En => summary.push_str(&format!(" · {hidden} hidden")),
                Self::ZhCn => summary.push_str(&format!(" · {hidden} 个已隐藏")),
            }
        }
        summary
    }

    pub(in crate::app) fn downloaded_mib(self, mib: u64) -> String {
        match self {
            Self::En => format!("{mib} MiB downloaded"),
            Self::ZhCn => format!("已下载 {mib} MiB"),
        }
    }

    pub(in crate::app) fn confirm_remove_provider(self, name: &str) -> String {
        match self {
            Self::En => format!("Remove \"{name}\"?"),
            Self::ZhCn => format!("确定移除“{name}”？"),
        }
    }

    pub(in crate::app) fn custom_model_option_number(self, position: usize) -> String {
        match self {
            Self::En => format!("Option {position}"),
            Self::ZhCn => format!("选项 {position}"),
        }
    }

    pub(in crate::app) fn custom_model_remove_option_tooltip(self, position: usize) -> String {
        match self {
            Self::En => format!("Remove option {position}"),
            Self::ZhCn => format!("移除选项 {position}"),
        }
    }

    pub(in crate::app) fn custom_model_preset_label(
        self,
        id: &str,
        fallback: &'static str,
    ) -> &'static str {
        match self {
            Self::En => fallback,
            Self::ZhCn => match id {
                "reasoningEffort" | "effort" | "variant" => "推理强度",
                "serviceTier" => "速度",
                "fastMode" => "快速模式",
                "thinking" => "思考",
                "agent" => "智能体",
                _ => fallback,
            },
        }
    }

    pub(in crate::app) fn custom_model_choice_label(self, id: &str) -> Option<&'static str> {
        match (self, id) {
            (Self::En, "off") => Some("Off"),
            (Self::En, "minimal") => Some("Minimal"),
            (Self::En, "low") => Some("Low"),
            (Self::En, "medium") => Some("Medium"),
            (Self::En, "high") => Some("High"),
            (Self::En, "xhigh") => Some("Extra High"),
            (Self::En, "max") => Some("Max"),
            (Self::En, "default") => Some("Standard"),
            (Self::En, "fast" | "priority") => Some("Fast"),
            (Self::En, "build") => Some("Build"),
            (Self::En, "plan") => Some("Plan"),
            (Self::ZhCn, "off") => Some("关闭"),
            (Self::ZhCn, "minimal") => Some("极低"),
            (Self::ZhCn, "low") => Some("低"),
            (Self::ZhCn, "medium") => Some("中"),
            (Self::ZhCn, "high") => Some("高"),
            (Self::ZhCn, "xhigh") => Some("极高"),
            (Self::ZhCn, "max") => Some("最高"),
            (Self::ZhCn, "default") => Some("标准"),
            (Self::ZhCn, "fast" | "priority") => Some("快速"),
            (Self::ZhCn, "build") => Some("构建"),
            (Self::ZhCn, "plan") => Some("规划"),
            _ => None,
        }
    }

    pub(in crate::app) fn custom_model_option_needs_id(self, position: usize) -> String {
        match self {
            Self::En => format!("Option {position} needs an id."),
            Self::ZhCn => format!("选项 {position} 需要填写 ID。"),
        }
    }

    pub(in crate::app) fn custom_model_option_duplicate_id(
        self,
        position: usize,
        id: &str,
    ) -> String {
        match self {
            Self::En => format!("Option {position}: id \"{id}\" is used twice."),
            Self::ZhCn => format!("选项 {position}：ID“{id}”重复。"),
        }
    }

    pub(in crate::app) fn custom_model_option_needs_label(self, position: usize) -> String {
        match self {
            Self::En => format!("Option {position} needs a label."),
            Self::ZhCn => format!("选项 {position} 需要填写标签。"),
        }
    }

    pub(in crate::app) fn custom_model_option_needs_choice(self, position: usize) -> String {
        match self {
            Self::En => format!("Option {position} needs at least one choice."),
            Self::ZhCn => format!("选项 {position} 至少需要一个可选项。"),
        }
    }

    pub(in crate::app) fn custom_model_choice_needs_value(self, position: usize) -> String {
        match self {
            Self::En => format!("Option {position} has a choice without a value."),
            Self::ZhCn => format!("选项 {position} 中有可选项未填写值。"),
        }
    }

    pub(in crate::app) fn custom_model_choice_duplicate(
        self,
        position: usize,
        choice_id: &str,
    ) -> String {
        match self {
            Self::En => format!("Option {position}: choice \"{choice_id}\" is used twice."),
            Self::ZhCn => format!("选项 {position}：可选项“{choice_id}”重复。"),
        }
    }
}
