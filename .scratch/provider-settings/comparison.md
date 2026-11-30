# 桌面 provider 设置对照与模块建议

对照 Ice 工作树（根提交 `ec27677`，含本地改动）与 t3code 桌面参考版本 `024dba27`。截图中的差距集中在 provider 状态、环境与项目切换，以及模型管理。[当前地图](map.md)

## 从截图追到状态和存储

| 能力 | t3code desktop | Ice Code 当前工作树 |
| --- | --- | --- |
| 默认 provider | server 补出四个默认条目。未配置时 Codex、Claude 启用，Pi、OpenCode 停用。[默认条目](../../refrence/t3code/apps/server/src/provider/ProviderInstanceRegistryHydration.ts#L55) · [默认启停](../../refrence/t3code/packages/contracts/src/settings.ts#L1632) | 注册表已有四个默认 ID，缺省全部启用。对齐时沿用环境已保存的启停值。[Ice 缺省值](../../crates/server/src/provider/registry.rs#L84) |
| 环境与项目 | 清除项目覆盖后继承环境。环境停用、某项目明确启用时，server 也会探测该 provider。[覆盖优先级](../../refrence/t3code/packages/contracts/src/settings.ts#L1658) · [服务端探测范围](../../refrence/t3code/apps/server/src/provider/ProviderInstanceRegistryHydration.ts#L68) | 桌面顶部的环境与项目仍是标签。server 刷新时只检查环境配置中的启停值。[现有探测条件](../../crates/server/src/orchestration.rs#L371) |
| 模型管理 | 显示名称、slug 和能力，支持收藏、排序、显隐及自定义模型。 | 设置页只列出模型名。工作台已有搜索、选择和收藏，收藏保存在设备设置。 |
| 发现与状态 | 目标环境的驱动探测 CLI 和模型。例如 Codex 从 `initialize.userAgent` 解析版本，写入 provider 快照。[Codex 探测](../../refrence/t3code/apps/server/src/provider/CodexProvider.ts#L756) · [快照赋值](../../refrence/t3code/apps/server/src/provider/CodexProvider.ts#L1177) | Ice 的 Codex 本地目录已有版本，RPC 投影把 `version` 固定写成 `null`。实现修复是透传已取得的值。[本地目录](../../crates/server/src/orchestration.rs#L426) · [RPC 投影](../../crates/server/src/rpc/projection.rs#L32) |
| 远端读写 | 设置操作针对所选环境。 | Web RPC 可读配置、订阅目录和刷新 provider，Iced 的远端设置写入需要接入同一套后端操作。 |

t3code 设置页读取所选环境的设置和驱动快照。隐藏、收藏及排序生成模型偏好变更，写回该环境。聊天输入框结合 provider 快照、设置和当前项目生成可选项。Ice 对应的接入点是设置页、已有的工作台收藏和桌面 backend。[t3code 设置页取数](../../refrence/t3code/apps/web/src/components/settings/ProviderSettingsPanel.tsx#L580) · [模型偏好操作](../../refrence/t3code/apps/web/src/components/settings/ProviderSettingsPanel.tsx#L1477) · [写回所选环境](../../refrence/t3code/apps/web/src/hooks/useSettings.ts#L456) · [聊天选择器](../../refrence/t3code/apps/web/src/components/chat/useComposerProviderModel.ts#L56) · [Ice 设置模型列表](../../crates/desktop/src/app/settings/providers.rs#L667) · [设备收藏](../../crates/desktop/src/app/settings.rs#L664) · [本地连接](../../crates/desktop/src/app/backend.rs#L34)

## 四个默认驱动如何启动

t3code 把 `ClaudeDriver` 注册为内建驱动。server 调用驱动的 `create` 建立实例，该实例同时提供状态快照 `snapshot` 和会话适配器 `orchestrationAdapter`。设置页读取前者，聊天启动走后者。[内建驱动注册](../../refrence/t3code/apps/server/src/provider/builtInDrivers.ts#L33) · [实例创建](../../refrence/t3code/apps/server/src/provider/ProviderInstanceRegistry.ts#L322) · [Claude 驱动返回值](../../refrence/t3code/apps/server/src/provider/Drivers/ClaudeDriver.ts#L420)

| 驱动 | t3code 默认链路 | Ice 已有的实现与缺口 |
| --- | --- | --- |
| Codex | server 用目标环境的程序启动 `app-server`，握手后用 `model/list` 读取目录。[启动与握手](../../refrence/t3code/apps/server/src/provider/CodexProvider.ts#L650) · [模型请求](../../refrence/t3code/apps/server/src/provider/CodexProvider.ts#L526) | 已有 stdio 握手、版本读取和 Windows 的 PATH、注册表、PowerShell、npm 入口处理。双击场景沿现有查找器修复。[Ice 连接](../../crates/server/src/provider/codex/connection.rs#L82) · [Windows 查找](../../crates/server/src/provider/codex/command/windows.rs#L74) |
| Claude | server 用 `claude --version` 查版本。SDK 能力探测和会话共用入口解析器，Windows 上把已识别的 npm、WinGet 脚本还原为原生程序或 npm 的 `cli.js`。[版本](../../refrence/t3code/apps/server/src/provider/ClaudeProvider.ts#L706) · [解析器](../../refrence/t3code/apps/server/src/provider/Drivers/ClaudeExecutable.ts#L44) · [探测](../../refrence/t3code/apps/server/src/provider/ClaudeProvider.ts#L501) · [会话](../../refrence/t3code/apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts#L15163) | Rust 适配器和 Node Agent SDK sidecar 已有。未指定路径时会取 SDK 随包程序。目标 server 需将环境中解析出的 CLI 传给 sidecar，使探测和会话使用同一份安装。[Ice 默认入口](../../crates/server/src/provider/claude/sidecar/sdk.mjs#L43) · [SDK 启动](../../crates/server/src/provider/claude/sidecar/sdk.mjs#L128) |
| Pi | 启用后读取 CLI 版本，通过 RPC 获取 `get_state` 和 `get_available_models`。[版本](../../refrence/t3code/packages/provider-pi/src/server/status.ts#L341) · [目录](../../refrence/t3code/packages/provider-pi/src/server/status.ts#L196) | 已有 `pi --mode rpc`、Windows npm 入口处理及无会话模型探测。通用探测分支只传回模型，还需传实际入口和版本。[Pi 启动](../../crates/server/src/provider/pi/launch.rs#L33) · [Ice 探测结果](../../crates/server/src/orchestration.rs#L392) |
| OpenCode | 启用本地 CLI 后，用 `--version` 检查版本并启动 `serve`。2.x 通过服务按工作目录读取模型。[版本](../../refrence/t3code/packages/provider-opencode/src/server/versionProbe.ts#L72) · [启动](../../refrence/t3code/packages/provider-opencode/src/server/OpenCodeRuntime.ts#L610) · [目录](../../refrence/t3code/packages/provider-opencode/src/server/openCode2Catalog.ts#L27) | 已用同一程序检查版本、启动服务并按工作目录读取模型。Windows 目前只接受原生 `.exe`，按命令名查找时仅使用进程 PATH。[入口限制](../../crates/server/src/provider/opencode/process.rs#L115) · [启动](../../crates/server/src/provider/opencode/instance.rs#L100) · [目录](../../crates/server/src/provider/opencode/instance.rs#L150) |

同一份 CLI 还要读到目标环境的默认配置。t3code 的 Claude 能力探测读取 `user`、`project`、`local` 设置，Ice 的 SDK 调用传入空列表。t3code 受管的 OpenCode 2 服务传递运行环境，Ice 重设 `XDG_CONFIG_HOME` 并移除 `OPENCODE_CONFIG`、`OPENCODE_CONFIG_DIR`。对齐默认行为时，用目标项目已配置的模型核对结果。[t3code Claude 探测](../../refrence/t3code/apps/server/src/provider/ClaudeProvider.ts#L235) · [Ice Claude 设置来源](../../crates/server/src/provider/claude/sidecar/sdk.mjs#L129) · [t3code OpenCode 环境](../../refrence/t3code/packages/provider-opencode/src/server/v2/OpenCode2Server.ts#L48) · [Ice OpenCode 环境](../../crates/server/src/provider/opencode/process.rs#L96)

Windows 桌面启动的 PATH 合并与 Ice 已确认的 shell 补查顺序分别记在发现票中。Zeron 的实现用来定位和修复 Ice 的已知差距。[运行环境如何找到实际使用的 CLI 并报告状态](issues/02-runtime-discovery.md#windows-双击与终端启动的验收依据) · [Zeron 的三处 provider 实现参考](issues/08-zeron-runtime.md)

## 建议的模块位置

| 位置 | 本轮职责 |
| --- | --- |
| `core::orchestration`、`core::environment`、`core::config` | 沿用模型选择、环境偏好与配置更新。共享 provider 状态、模型快照，以及供桌面展示和服务端校验调用的项目启停规则。 |
| `server::provider`、`server::orchestration` | 在目标环境保存设置，把环境启用或任一项目显式启用的驱动纳入探测，发布状态和模型。启动会话时按具体项目校验启停。实际进程和环境变量由 server 持有。 |
| `server::local::Session`、`server::rpc` | 将本地与远端的读取、写入、启停、刷新和订阅交给同一套编排操作。 |
| `desktop::app::backend`、`settings::providers`、工作台模型选择器 | backend 定位所选环境，设置页提交变更并显示环境状态。选择器基于该环境的快照、模型偏好和当前项目的启停规则展示可选项。[桌面设置与模型管理](issues/07-desktop-provider-editor.md) |

桌面内嵌服务和独立 `ice-server` 各自打开目标环境的 `Orchestration`。持久化沿用已有的 `[providers.<id>]` 和项目记录。[本地 Session](../../crates/server/src/local.rs#L79) · [独立服务](../../crates/server/src/launch.rs#L69) · [配置更新](../../crates/core/src/config.rs#L38) · [环境与项目](issues/04-environment-project.md)

### server 的本地与远端入口

t3code 的 `server.getConfig` 和 `subscribeServerConfig` 都从 `loadServerConfig` 取当前环境的设置及 `ProviderRegistry` 快照。设置写入后，server 监听变化并重新应用各驱动的配置。注册表合并驱动报告的新状态，发布给订阅该环境的桌面。[配置读取](../../refrence/t3code/apps/server/src/ws.ts#L1844) · [配置 RPC](../../refrence/t3code/apps/server/src/ws.ts#L2400) · [设置变更监听](../../refrence/t3code/apps/server/src/provider/ProviderInstanceRegistryHydration.ts#L154) · [注册表发布](../../refrence/t3code/apps/server/src/provider/ProviderRegistry.ts#L625) · [订阅快照与状态变更](../../refrence/t3code/apps/server/src/ws.ts#L3471)

`ProviderDriver`、`ProviderCatalog` 目前由 server 注册表定义，通过 `server::local` 公开。迁移共享契约时保留既有 Rust 导入路径。配置解码、驱动命令和探测错误留在 server。变更 CLI 的 Windows 查找策略只需调整驱动层。[注册表类型](../../crates/server/src/provider/registry.rs#L139) · [现有公开导出](../../crates/server/src/local.rs#L28) · [桌面读取方](../../crates/desktop/src/app/workbench/composer/model_picker.rs#L5)

现有 `Session::configure_provider`、`set_provider_enabled` 包含写入和刷新流程。建议收在编排层，供 Session 和远端写入共同调用。读取沿用 `Orchestration::refresh_catalog` 发布的目录，本地 Session 订阅与 RPC 的初次读取、刷新、推送共用这份结果。[当前写入](../../crates/server/src/local.rs#L213) · [目录发布](../../crates/server/src/orchestration.rs#L382) · [本地订阅](../../crates/server/src/local.rs#L189) · [RPC 刷新](../../crates/server/src/rpc.rs#L399) · [RPC 推送](../../crates/server/src/rpc.rs#L329)

### 共享契约的演进与验收

按 t3code 的项目启停行为验收。在已安装 Pi 且有可用模型的环境中默认停用 Pi，再为其中一个项目启用它。刷新后，该项目能列出模型并启动会话，继承环境设置的项目继续显示停用。分别经本地 Session 和远端 RPC 走同一操作。维护共享规则时，核对桌面可选项与服务端启动判断一致。[t3code 聊天选择](../../refrence/t3code/apps/web/src/components/chat/useComposerProviderModel.ts#L56) · [服务端启动校验](../../refrence/t3code/apps/server/src/orchestration-v2/ThreadManagementService.ts#L660) · [Ice 共享契约决议](issues/09-server-core-contract.md#answer)
