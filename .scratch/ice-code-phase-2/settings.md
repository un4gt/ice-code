# T3 Desktop 设置调研

参考版本为本地 `refrence/t3code` 的 `024dba27`。截图中的导航分组和该版本一致。设置是桌面工作台上的模态页面，左侧搜索和导航独立滚动，右侧为面包屑、关闭按钮、分区和设置行。General 的头部有 Restore device defaults。搜索按设置项匹配，选中结果后进入对应页面并定位到该行。窄窗口用图标栏。 [设置路由](../../refrence/t3code/apps/web/src/routes/_chat.settings.tsx) · [布局](../../refrence/t3code/apps/web/src/components/settings/settingsLayout.tsx) · [导航和图标](../../refrence/t3code/apps/web/src/components/settings/SettingsSidebarNav.tsx) · [搜索索引](../../refrence/t3code/apps/web/src/components/settings/settingsSearch.ts)

## 导航与设置项

| 分组 | 页面 | 源图标 | 设置项和行为 |
| --- | --- | --- | --- |
| | General | Settings2 | 通知显示模式、应用内通知、项目分组、项目排序、Working section、取消置顶确认、归档确认、删除确认、关闭终端确认、退出确认、语言、时间格式。恢复设备默认值覆盖设备偏好。 |
| | Appearance | Palette | 色彩模式、主题与主题导入编辑、对比度、透明度、聊天宽度、Thread details 元素、思考级别显示、公式渲染、面板动画、环境标识、界面／输入／代码／终端字体和字号、分离字体、字体平滑、换行、输入上下文条。 |
| | Chat | MessageSquareText | 富文本输入、Enter／Ctrl+Enter 两种多行模式、Slash 菜单显示技能、后续消息排队或 steer、副线程在侧栏或主视图打开、工具调用可见度、读屏播报与窗口标题。 |
| | Diffs & pull requests | FileDiff | Unified／Split 布局、忽略空白、文件初始展开／折叠、差异配色、主动打开变更／PR 面板、应用内打开 PR 链接。 |
| | Keybindings | Keyboard | 现有快捷键搜索、按类别浏览、录制或清除绑定、恢复默认、冲突反馈。 |
| | Voice | Mic | 保留入口与图标，页面占位。 |
| | SnapShots | SnapShot | 保留入口与图标，页面占位。使用 `SettingsSidebarNav.tsx` 中的取景框路径、圆角矩形及圆形。 |
| Agents | Providers | Bot | 选中环境的 Provider 列表、状态、型号、实例启停及配置、添加／移除实例、自定义型号、使用量来源、文本生成器、空闲压缩、健康检查间隔。Provider 实例的字段随驱动变化。 |
| Agents | Threads | MessagesSquare | 新线程的默认和备用模型、权限、工作区模式、新项目初始目录、clone 按主机分组、稍后处理、额度恢复、合并／空闲自动收尾、PR 保留和天数、生成标题的模型及指令、响应流式方式。 |
| Agents | Browser | Globe | Agent 浏览器访问、浏览器 Profile 与默认 Profile、默认视口／缩放／外观、录屏帧率及输入显示、链接打开方式、搜索引擎、自动打开浮动预览。 |
| Agents | Devices | Smartphone | 保留入口与图标，页面占位。 |
| Agents | Scheduled tasks | CalendarClock | 按环境／项目查询，展示任务状态和运行记录，创建、编辑、启停、立即运行、删除。任务及历史存入工作区数据。 |
| Code | Projects | PanelsTopLeft | 查找项目、查看项目目录与关联仓库、修改项目名称、设置 tracked folders、项目及 checkout 的 actions。 |
| Code | Source control & issues | GitBranch | 环境 Git 和 CLI 状态、配置源码托管与 issue tracker、自动 pull、合并方式、移除 agent 署名、提交和 PR 写作风格、跟随模板、写作模型、review guides 和模型／说明。 |
| Code | Worktrees | FolderTree | 工作树根目录、从远程创建、submodules 策略、分支命名、清理期限、保留有改动的工作树。 |
| Connections | Environments | Server | 本地环境身份和版本、添加和维护远端环境、链接环境、连接状态、分流权重和 PR 分享。 |
| Connections | Sharing & access | ShieldCheck | 环境图标、本机／网络访问、Tailscale HTTPS、WSL、授权客户端、设备批准、活动发布、离线 webhook 及预览 tunnel。Sign in to T3 Connect 按需求省略。 |
| Connections | Secrets | KeyRound | 参考源码按环境能力动态显示的页面，管理签发给工具的 secret provider。截图的环境未显示该页。 |
| | Maintenance | Wrench | Provider 更新检查、重启后继续线程、Agent 运行时保持唤醒、后台活动配置、Git fetch 周期、清理 artifacts／日志、诊断及 OpenTelemetry export。 |
| | Labs | FlaskConical | 按项目的简洁侧栏、双行目录项、guest links、linked environments、后续提示建议、Simlock host、快速 worktree checkout。其中部分依赖环境能力或操作系统。 |
| | About | Info | 应用版本、更新通道、CLI 命令、移动端和欢迎页、隐私政策、开源许可详情。显示 Ice Code 的应用元数据，保留参考页面的层级与控件。 |
| | Archive | Archive | 按项目展示归档线程，搜索和打开、恢复与永久删除。 |

General、Chat、Diffs、Threads、Maintenance、About 的控件和重置行为见 [SettingsPanels](../../refrence/t3code/apps/web/src/components/settings/SettingsPanels.tsx)。字体系与外观的状态见 [AppearanceSettingsPanel](../../refrence/t3code/apps/web/src/components/settings/AppearanceSettingsPanel.tsx) 和 [SettingsPanels](../../refrence/t3code/apps/web/src/components/settings/SettingsPanels.tsx)。Keybindings 的录制和冲突判定见 [KeybindingsSettings](../../refrence/t3code/apps/web/src/components/settings/KeybindingsSettings.tsx)。

实例与模型字段由驱动描述符决定，Provider 页面还需显示认证和 CLI 状态。 [ProviderSettingsPanel](../../refrence/t3code/apps/web/src/components/settings/ProviderSettingsPanel.tsx) · [ProviderSettingsForm](../../refrence/t3code/apps/web/src/components/settings/ProviderSettingsForm.tsx) · [ACP Registry](../../refrence/t3code/apps/web/src/components/settings/AcpRegistrySearchStep.tsx)

浏览器、计划任务、项目、源码托管、工作树、连接、实验功能和归档的实现入口分别是 [IntegrationsSettings](../../refrence/t3code/apps/web/src/components/settings/IntegrationsSettings.tsx) · [ScheduledTasksSettings](../../refrence/t3code/apps/web/src/components/settings/ScheduledTasksSettings.tsx) · [ProjectsSettings](../../refrence/t3code/apps/web/src/components/settings/ProjectsSettings.tsx) · [SourceControlSettings](../../refrence/t3code/apps/web/src/components/settings/SourceControlSettings.tsx) · [WorktreesSettings](../../refrence/t3code/apps/web/src/components/settings/WorktreesSettings.tsx) · [ConnectionsSettings](../../refrence/t3code/apps/web/src/components/settings/ConnectionsSettings.tsx) · [LabsSettingsPanel](../../refrence/t3code/apps/web/src/components/settings/LabsSettingsPanel.tsx) · [ArchivedThreadsPanel](../../refrence/t3code/apps/web/src/components/settings/ArchivedThreadsPanel.tsx)

## 配置作用域与 Ice Code 对应关系

- T3 的客户端 schema 定义设备级偏好和默认值。服务端 schema 定义环境级偏好，适用的项还可由项目及 checkout 覆盖。设置页的环境、项目、checkout 选择共同确定写入目标。被继承的值和显式覆盖在行内区分，清除覆盖回落到所属目标默认值。Provider 与 Secrets 使用单环境设置。 [设置契约](../../refrence/t3code/packages/contracts/src/settings.ts) · [作用域](../../refrence/t3code/apps/web/src/components/settings/SettingsScopeSentence.tsx) · [继承](../../refrence/t3code/apps/web/src/components/settings/SettingInheritance.tsx)
- Ice 已有 General、Appearance、Keybindings、Providers 和项目重命名页面。设备偏好、收藏模型、标题模型、右侧面板状态和用量图偏好目前在 `userdata/desktop-settings.json`，从 `Settings::load` 进入，写入采用同目录临时文件替换。当前快捷键列表是只读的，模型目录是单实例。 [桌面设置](../../crates/desktop/src/app/settings.rs) · [快捷键](../../crates/desktop/src/app/windows.rs) · [模型选择](../../crates/desktop/src/app/workbench/composer/model_picker.rs)
- Ice 的 `Workspace` 包含 `environment_preferences`、`themes`、`review_guides_enabled`，和项目、会话、任务数据一起写到 `userdata/workspace.json`。环境偏好已有后台活动、Provider 更新检查、默认工作区模式、选择远程分支、PR 写作样式等字段。相同服务同时供桌面、RPC 和 `ice_environment_preferences_update` 调用。 [Workspace](../../crates/core/src/orchestration.rs) · [环境类型](../../crates/core/src/environment.rs) · [服务](../../crates/server/src/orchestration.rs) · [环境工具](../../crates/server/src/mcp/environment.rs)
- 项目、归档线程、Git 状态、PR、worktree、计划任务已有业务代码，桌面设置应复用其服务入口。浏览器、远端环境、T3 Connect 相关能力需要对应服务才能生效。浏览器设置范围与目前留空的浏览器工具实现独立。 [本地服务](../../crates/server/src/local.rs) · [计划任务](../../crates/server/src/orchestration/scheduled.rs) · [工作树](../../crates/server/src/mcp/worktrees.rs) · [运行时绑定](../../crates/core/src/runtime.rs)

## 迁移及验证路径

- `~/.config/ice/config.toml` 保存设备、环境和 Provider 的偏好。`RuntimePaths` 现有的 `--base-dir`、`ICE_HOME` 与 `~/.ice` 仍用于会话等运行数据。配置各节独立回填旧 JSON 设置，已有 TOML 优先，保留旧文件、未知配置键和其余章节。解析失败要通过桌面通知显示，后续更新避免覆盖无法解析的文件。CLI 凭据继续由各 Provider 和既有密钥服务存储。 [路径解析](../../crates/core/src/runtime.rs) · [密钥服务](../../crates/server/src/orchestration/secrets.rs) · [桌面通知](../../crates/desktop/src/app/workbench/notifications.rs)
- 设置值从启动、设置 UI、MCP 和任务调度的原有入口生效。复用 shadcn-iced 现有 Lucide 图标，使用参考源码的 SnapShot 路径。设置图标、分组和排序以截图和源码为准，详情页回到所属导航项。 [侧栏源图标](../../refrence/t3code/apps/web/src/components/settings/SettingsSidebarNav.tsx#L69)
- 验证各页进入与滚动、搜索定位、恢复默认、作用域切换、修改后即时生效及重启后的读取。用临时目录测试旧 JSON 导入、手改 TOML、并发更新不同节及坏文件保留。归档、调度和工作树走业务入口验证。Provider 进行无凭据协议测试，再按本机 CLI 和认证状态验证真实流式、停止和续聊。

## 当前接线

- Ice Desktop 的设置导航已按参考分组和图标实现。设置搜索可定位已接入的设置行。Voice、SnapShots、Devices 保留入口。 [导航](../../crates/desktop/src/app/settings/navigation.rs)
- 可编辑设备偏好包括应用内完成通知、主题、聊天宽度、时间戳显示、发送键、快捷键、侧栏偏好、自动收尾、Diff 布局及标题生成模型。内置 PR 面板可打开已经发现的匹配 PR，其他链接交给系统浏览器。 [桌面设置](../../crates/desktop/src/app/settings.rs) · [快捷键](../../crates/desktop/src/app/settings/keybindings.rs)
- 本地服务联通项目改名、归档查询和恢复／删除、计划任务、工作树、Review guides、提交和 PR 写作偏好及后台活动。 [设置面板](../../crates/desktop/src/app/settings/panels.rs) · [环境偏好](../../crates/server/src/orchestration/environment_settings.rs)
- Appearance 提供明暗及系统模式、内置主题预览、主题新建、编辑、T3 JSON 导入导出和移除。环境主题迁入 `[themes]`，桌面与主题工具共用存储。Typography 可调整聊天和输入框字体、字号和聊天代码块默认换行。 [外观](../../crates/desktop/src/app/settings/appearance.rs) · [排版](../../crates/desktop/src/app/settings/typography.rs)
- General 的时间格式应用到对话时间戳，取消置顶、归档及删除确认用于实际的线程菜单。 [设备偏好](../../crates/desktop/src/app/settings.rs) · [线程菜单](../../crates/desktop/src/app/workbench/sidebar/menu.rs)
- Threads 可在本地环境和项目间切换。默认模型、思考级别、权限及工作区覆盖用于新会话。环境自选工作树目录用于桌面会话、线程工具及 worktree handoff。 [线程设置](../../crates/desktop/src/app/settings/threads.rs) · [桌面会话入口](../../crates/server/src/local.rs) · [工作树创建](../../crates/server/src/mcp/worktrees.rs)
- Scheduled tasks 支持项目筛选、新建、编辑、删除、启停、立即运行及打开最近一次运行的线程。支持按时、一次和间隔三种本地触发器。 [计划任务界面](../../crates/desktop/src/app/settings/scheduled.rs) · [调度服务](../../crates/server/src/orchestration/scheduled.rs)
- Provider 从 `[providers.<实例 ID>]` 读取配置。内置实例包括 `codex`、`claude`、`opencode`、`pi`。Providers 页能修改实例的显示名、启用状态和启动路径，还可添加本地 ACP Agent。模型选择、审批选项和原生会话按实例区分。 [实例注册](../../crates/server/src/provider/registry.rs) · [Provider 设置](../../crates/desktop/src/app/settings/providers.rs) · [原生会话](../../crates/server/src/orchestration/native_sessions.rs)

Provider 配置使用各自适配器的字段。Codex 与 Pi 使用 `binary_path`。Claude 使用 `claude_path`，可用 `node_path` 与 `sidecar_path` 定位 Node 和 SDK。OpenCode 与 ACP 使用 `command`。ACP 的 `args` 为逐项传入的数组，可配置 `auth_method_id` 和 `default_model`。Pi 的原生 RPC 需要用户在模型选择器明确选择 Full access。 [Claude 资源布局](../../crates/server/src/provider/claude/sidecar/packaging.md) · [ACP 调研](acp.md) · [Pi 调研](pi.md) · [OpenCode 调研](opencode.md)

## Provider 分支

共同基线为 `e0288a2`。各分支从同一份源码启动，包含当时工作区的源码改动。主工作区通过补丁接入下列实现并增加实例目录和运行分派。

| 分支 | 适配器提交 | 接入方式 |
| --- | --- | --- |
| `feat/ice-provider-claude` | `d65f3b6` | Claude Agent SDK 0.3.321 sidecar |
| `feat/ice-provider-opencode` | `a2d345f` | OpenCode 2.4.2 HTTP/SSE，共享受管实例 |
| `feat/ice-provider-pi` | `84a644e` | Pi 1.6.1 原生 JSONL RPC |
| `feat/ice-provider-acp` | `c4cb3da` | ACP v1 stdio，按线程持有原生会话 |

## 验证

Windows 上完成 workspace 的格式、编译和 Clippy 检查。workspace 测试通过 76 项，单独运行的 Claude Rust 夹具通过 6 项，真实 SDK 对模拟 CLI 的 Node 测试通过 3 项。工作区验证包括旧桌面偏好迁移、TOML 未知键保留、坏文件保留、同一 ACP 原生会话连续两轮及 Windows 停止后的进程回收。

设置补齐后的 workspace 测试通过 79 项，覆盖主题迁移后重新加载、计划任务编辑保留下一次运行时间和历史，以及最小窗口尺寸下主题和任务弹窗的布局及取消操作。Windows 隔离实例启动后生成了 `[desktop]`、`[environment]` 和 `[themes]`。Computer Use 原生管道连接失败，设置交互由 Iced 渲染测试验证。 [桌面交互测试](../../crates/desktop/src/app/workbench/interaction_tests.rs)

OpenCode 的 worktree 使用原生 2.4.2 验证了握手、SSE、中文附件路径和重启续接。Pi 的 worktree 使用隔离 1.6.1 及本地模拟模型验证了发现模型和恢复上下文。真实帐号推理、完整可视验收以及新 Provider 的 Ice MCP 注入、标题生成和原生分叉仍待验证或接入。

## 待迁移

- 设置作用域还需 checkout 级覆盖和多环境切换。Environments、Sharing & access 目前展示本地状态。远端连接、授权客户端、网络共享和 webhook 接收需要对应服务。
- Browser 的内置面板、录制和 Profiles 仍待迁移。Voice、SnapShots、Devices 按需求占位。
- VS Code 主题导入、字体枚举、终端字体、设备语言、系统通知、后台清理、自动更新，以及各页剩余的细项和视觉对照仍待处理。
