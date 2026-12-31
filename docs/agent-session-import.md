# ICE Code 与原生编程助手之间的会话续接与迁移

2026-12-26 · 本地源码已接入外部历史、原生续聊和按轮分叉。会话菜单中的跨环境迁移为**实验性功能**。此前打好的 0.8.1 安装包不含这些改动。

在新构建上验证时，请从[会话功能手动验收清单](session-manual-acceptance.md)的 01～04 和 04b 开始。

**[在 Codex 中继续](#native-round-trip)** 可让 ICE Code 和 Codex CLI 轮流使用同一个原生 ID。需要两条互相独立的历史时，选[导出为 Codex 副本](#session-export)。前者需要显式交接，后者创建新 ID。

## 从已有会话开始

| 目标 | Desktop 操作 | 结果 |
|---|---|---|
| 导入外部 Agent 历史 | 在侧栏打开所属环境的项目菜单，选择「导入外部会话…」，核对实例、目录、标题与最近活动时间，选中一条后点「导入并打开」。 | 写入历史并打开对话。已绑定的记录直接打开。扫描和导入不向模型发送消息。 |
| 继续原生会话 | 在导入的对话里保留原提供方实例，发送下一条。 | 使用原生会话标识恢复，避免再次注入已有问答。原生恢复失败时保留绑定。切换实例或主动开启全新上下文会改变这条路径。 |
| 在 Codex CLI 和 ICE Code 间往返 | 右击空闲的 Codex 主会话，选「在 Codex 中继续…」。按提示运行命令。退出 CLI 后回到原对话，点「同步并返回 ICE Code」。 | 沿用原生 ID 和工作目录，补入 CLI 新增的问答后恢复输入。交接期间可以查看原记录，重启后仍能接回。 |
| 从某轮分叉 | 在已完成的助手回复旁选择分叉，可另选工作树。 | 新对话包含选中轮及之前的可见历史。Codex 有可验证的原生轮次时用原生分叉，其他情况给新会话交接有限上下文。默认共享文件目录，选择历史轮次不会回退文件。 |
| 跨环境迁移（实验性） | 在没有排队消息的主会话菜单中选择「迁移到其他环境（实验性）…」，核对目标项目与模型。空闲时点「迁移并打开」，运行中点「本轮结束后迁移」。 | 目标获得可见问答的独立副本，源会话仍可继续。首次发送时启动目标端自己的原生会话。向同一项目重复提交同一源轮次返回已有副本。 |

[Desktop 交互](../crates/desktop-app/src/app/sessions.rs) · [共享会话接口](../crates/session/src/lib.rs) · [项目扫描与绑定](../crates/server/src/agent_sessions.rs) · [分叉](../crates/server/src/orchestration/transfer.rs) · [迁移落库](../crates/server/src/agent_sessions/migration.rs) · [接口契约](openapi.json)

### Desktop 与 Server 如何共用会话逻辑

`ice-session` 定义 `SessionService`，由[本机服务](../crates/server/src/agent_sessions/service.rs)和[远端客户端](../crates/desktop-client/src/remote/sessions.rs)分别实现。Desktop 根据环境选择连接，调用同一个接口扫描、导入和迁移。弹窗、订阅、重连和打开会话由 Desktop 管理。Server 负责授权、访问原生历史、核对项目与模型，并在写入时再次检查目标。

共享库负责[迁移内容与限制](../crates/session/src/validation.rs)、[投递与重试判断](../crates/session/src/delivery.rs)以及[待迁移记录](../crates/session/src/pending.rs)。重启后按环境 ID 重新获取连接，先查目标是否已有副本。等待源端结束时只检查轮次，确认任务仍有效后才开始写入。新版 Desktop 提交时始终附带已确认的目标，Server 保留对旧客户端请求的兼容。

### 提供方与目录

| 内置提供方 | 导入与原生恢复范围 |
|---|---|
| [Codex](../crates/providers/codex/src/sessions.rs) | 按实际项目目录和关联工作树查询 app-server 索引，包含 CLI、VS Code、exec 与 app-server 来源。按原生 ID 和轮次 ID 读取，未被索引或正运行的记录可能不出现。 |
| [Claude Code](../crates/server/src/agent_sessions/claude.rs) | 按实例的配置目录读取项目 JSONL，过滤内部记录，使用 UUID 续接。 |
| [Pi](../crates/server/src/agent_sessions/pi.rs) | 读取外部会话目录中当前有效的分支。恢复前核对相对路径、文件 ID 和工作目录，沿用原文件。 |
| [OpenCode v2](../crates/providers/opencode/src/sessions.rs) | 通过同一实例的 v2 服务查询，核对会话目录和忙碌状态。ICE Code 管理的数据库与默认 CLI 数据库可能分开。未配置到同一存储的外部记录不会自动出现。 |
| [Antigravity](../crates/server/src/agent_sessions/antigravity.rs) | 按实例通过 ACP 的 `session/list` 和 `session/load` 读取，按 `session/resume` 继续。需 Agent 支持列举和回放。回放没有逐轮时间时用会话更新时间，缺少原生轮次 ID 时使用可移植分叉。 |

通用 ACP 只保留适配接口。导入与迁移要求目标实例可用并有可选择的模型。优先使用已识别的原模型，找不到时依次选同实例项目首选模型、实例默认模型和可用列表首项。发送前可在输入区核对。

### 跨环境迁移的确认与恢复

1. 选择目标环境已有的项目。目标端先检查项目目录、提供方实例和可用模型，此时还没传输正文。如果需要更换模型，确认框会显示原模型与目标模型。确认后模型或目录变化会中止迁移。
2. 正在执行的对话可以选择等待本轮结束。此时可继续处理审批或提问，也能取消等待。ICE Code 只等待选中的那一轮。若新增排队消息、开启新一轮、更换模型或撤销权限，迁移会停止，需要重新确认。
3. Desktop 在本机用户数据目录的 `pending-migrations/` 下原子保存已确认的来源、末轮、目标项目路径与模型选择。记录不含消息正文、附件、Cookie 或令牌。断线、休眠或应用重启后，客户端会在两端重新连接时核对是否已有副本，再决定是否重试。等待和重连期间可取消。成功或取消后清除本机待办记录。后台完成只通知，不抢占当前对话。
4. 标题、置顶时间、置顶与活跃列表的排序以及归置状态随会话复制。提醒、未读标记、审批权限、提供方原生身份和环境的全局偏好仍归各自环境所有。两端在线时，源会话菜单可「打开迁移副本」，副本菜单可「打开源会话」。链接同时核对环境与会话 ID。

### 交接范围与权限

- 本轮从已登记项目按需挑选单条记录。扫描最多包含 8 个目录、100 条候选，临时选择标识有效期 15 分钟。首次导入最多显示 100 轮，过长时保留首轮和最近 99 轮并报告省略数。原生存储不裁剪。再次打开已绑定对话不会重写 ICE Code 已有历史。
- 迁移携带已保存的可见问答和时间。上限为 2,000 条消息、每条 200,000 个 UTF-16 单元、整份迁移数据 4 MiB。超限会拒绝并保留源端。文件、附件实体、原生标识、隐藏工具状态和草稿留在源环境。正文中手动粘贴的内容会随消息一起迁移。
- 目标环境需有同名的内置实例。完整的迁移文本与首轮模型收到的上下文分别保存。后者复用 ICE Code 的约 64 KB 交接预算，尊重新上下文边界。更早的历史仍可阅读。迁移时不自动发起模型请求。
- 远端要求 `capabilities.agentSessions` 和 `orchestration:read`、`orchestration:operate`。外部历史扫描与导入另需 `providers:manage` 和 `filesystem:read`。通过 `agentSessions.scan`、`agentSessions.import` 调用所属环境。
- Desktop 跨环境迁移要求两端都支持 `capabilities.agentSessionMigrationPreflight`。仅支持 `agentSessions` 的旧远端仍可按权限导入外部历史。作为源端时不显示迁移入口，作为目标端时提示先升级。恢复待办时重新核对两端能力。
- 目标端 `agentSessions.preflightMigration` 查询已有副本或给出目标模型。源端 `agentSessions.migrationReady` 只读检查轮次，`agentSessions.prepareMigration` 在请求带 `includeMetadata: true` 时附加侧栏元数据。目标端 `POST /api/orchestration/session-migrations` 接收正文和 `expectedTarget` 并再次检查，避免 WebSocket 的 256 KiB 限制。

<a id="session-export"></a>

## 附加操作 · 导出

Desktop 在侧栏的对话菜单中提供导出操作，使用对话所属环境的服务。

| 当前提供方 | 导出 Markdown | 在原客户端继续独立副本 |
|---|---|---|
| Codex | 支持 | 支持，需核实原生历史和工作目录 |
| Claude Code、Pi、OpenCode、Antigravity | 支持 | 尚未接入 |

- **导出 Markdown**。选择本机的新文件名。服务端从当前分支已保存的消息生成文档，包含继承记录和已发出的追问。正文保留用户与助手的原文，分享前请检查正文中自行粘贴的敏感信息。已存在的文件不会被覆盖。远端单份下载上限为 64 MiB，超出时提示失败，不截断。
- **导出为 Codex 副本**。打开对话，等当前轮次结束并确认没有排队消息或活动子代理。选择导出并确认后，在提示的环境和工作目录中使用同一套 Codex 配置，执行复制得到的 `codex resume <新 ID>`。副本沿用工作目录和文件，聊天历史独立。此操作不会把外部新消息同步回原对话，也不会创建新工作树。
- **远端兼容**。服务端须声明 `threadExport`。Markdown 下载要求 `orchestration:read`，创建 Codex 副本还要求 `orchestration:operate`。旧服务器不展示入口。接口见 [OpenAPI](openapi.json)。

## 后续互通目标

| 用户操作 | 预期结果 | 身份与边界 |
|---|---|---|
| 在原客户端打开项目 | 进入会话所在环境的实际工作目录，包含关联工作树 | 只打开目录时不创建或猜测会话。仅打开过项目、尚无原生会话时也可用。 |
| 在原客户端继续这条对话 | 将当前会话交给原提供方的 CLI 或应用。回到 ICE Code 时补齐外部新增消息 | 相同环境、实例和原生存储，沿用同一原生 ID。双方轮流写入。 |
| 从原客户端回到 ICE Code | 已关联时回到原来的 ICE Code 对话，第一次打开时选择是否导入 | 无论从哪一端开始，反复打开都不应生成重复对话。 |
| 迁移到另一提供方、实例或环境 | 选择目标项目，预览可携带的内容，在目标端生成可独立继续的副本 | 使用目标端新 ID，保留源会话。源端之后的修改不自动写入副本。 |
| 导出到文件 | 离开 ICE Code 后仍能查看对话，必要时带到另一工具 | 区分可阅读的 Markdown、可再导入的结构化记录和提供方支持的原生格式。只读文件不能承诺可原生续聊。 |

**原生 ID 与 ICE Code 对话 ID 分开保存。** 打开同一目录不会自动获得原来的会话。若一个 ICE Code 对话曾切换提供方，需要指明将打开哪一段原生历史。目标端缺少较早消息时给出范围提示和导出完整可见记录的选项。

## T3 Code 的实际入口

对照仓库内的 `refrence/t3code`（`43dc7ddc9`）和 [GitHub 上游快照 `3d5ef443`][upstream]。以下是源码和上游测试中的行为，未运行 T3 GUI。

| 操作 | 实际行为 |
|---|---|
| [`t3 app [path]`][app] | 向正在运行的本机 Desktop 发送 `open-workspace`。默认使用当前目录，拒绝 SSH。请求里没有外部会话 ID。 |
| [`t3 thread`][thread]、[`t3 project`][project] | 操作 T3 自己的会话和项目。核对的两个版本都没有公开的外部会话导入子命令。隐藏的 [`__claude-history`][worker] 供打包后的内部进程读历史。 |
| [欢迎页和设置中的项目导入][welcome] | 选环境、勾选项目，导入近期 Codex、Claude Code、Pi 历史。完成后定位到项目，接口返回成功和跳过的数量。 |
| [ACP 会话管理][acp-ui] | 选项目和实例，列出原生会话，按会话导入或找到已有关联。受具体 Agent 能力限制。 |

### 在另一台机器上继续

另核对了 T3 Code 上游 `79b27ad6`。在[会话菜单][handoff-menu]选择 **Continue on another machine…**，可在[确认框][handoff-dialog]选择已链接的机器。仅在同一客户端看到两个环境，并不保证可以在它们之间交接。入口取决于[会话状态和操作权限][handoff-access]，还要求[服务端支持并允许环境链接][handoff-links]。

| 操作 | 目标端收到什么 | 成功后源会话的状态 |
|---|---|---|
| T3 Code 的跨机器交接 | [服务端][handoff-send]向已链接的机器传递问答和项目内容。Git 项目可携带未推送的提交和未提交的修改。 | [标记为已迁出][handoff-done]，源端只读，后续在目标端继续。 |
| ICE Code 会话菜单中的跨环境迁移（实验性） | 将可见问答和侧栏排序信息复制到目标环境已有的项目。目标端使用自己的文件和原生会话。 | 源端仍可继续，两边后续消息各自独立，在线时可互相跳转。 |

ICE Code 另有由 Agent 发起、经用户确认的 [MCP 会话交接](../crates/server/src/mcp/peer.rs)，可附带 Git 材料。这次的实验性标记只针对会话菜单中的跨环境迁移。

### 项目批量导入

1. 用户请求后才启动[当前环境的扫描][welcome]。[`agentSessions.scan`][ws] 返回项目路径、来源、数量、最近活动时间和已导入状态。同名目录不能据此合并。
2. [客户端][selection]复用同一环境的项目，或注册已经存在的目录。向 `agentSessions.import` 传 `projectId` 和 `expectedWorkspaceRoot`。服务端重新核对项目根目录。该[接口][contracts]没有单个会话选择器。
3. [扫描器][scanner]按提供方实例发现来源。关联工作树归入主仓，保留真实路径和分支。按文件修改时间筛选最近 30 天，每次项目导入最多处理 100 份符合条件的记录，另有字节和记录数上限。超长历史[保留第一条用户消息及最近消息][window]，最多 200 条，并提示省略数量。限制作用于界面导入的历史，不会裁剪原会话文件。
4. [导入器][importer]按实例和原生会话 ID 去重，写入历史消息、来源标记和原生恢复信息。导入的历史没有新运行记录。未在 T3 运行过的对话可在保护条件下补齐，已在 T3 继续的内容不能被重扫覆盖。文件指纹能复用未变化的导入结果。
5. [上游恢复测试][resume-test]区分三条路径。同一提供方成功续接时不重复注入旧消息。切换提供方时交接上下文。原会话恢复失败的测试场景使用新会话和历史摘要。后两条都要让用户知道上下文发生了变化。

### T3 的 ACP 按会话导入（仅供参考）

[服务端][acp]检查实例和加载或恢复能力，查询已有归属，必要时创建绑定原生 ID 的线程。[读取历史][acp-history]成功后才写入完成标记。读取失败允许重试修复，已经产生新运行的线程不会被覆盖。仅能恢复 ID 的 Agent 不一定能回放消息，需要分别验证。

## ICE Code 当前可以复用什么

| 位置 | 能力与缺口 |
|---|---|
| [CLI](../crates/cli/src/cli.rs) 和 [Desktop 激活协议](../crates/core/src/desktop_activation.rs) | `ice app` 已能打开工作区，当前协议只有 `OpenWorkspace`。要选中一条会话，需增加环境及会话定位能力。 |
| [Server RPC](../crates/server/src/rpc.rs) | 由项目 ID 查询候选，传临时选择标识导入。与 T3 的按项目批量导入略有区别，ICE Code 按单条确认。 |
| [原生绑定](../crates/server/src/rpc/projection/active.rs) 与 [运行记录](../crates/server/src/orchestration.rs) | 线程保存当前原生 ID，运行记录保存提供方会话 ID 和轮次 ID。接回时以当前这段原生历史的末轮为界，核对整段轮次 ID。 |
| [Codex 空闲连接](../crates/server/src/orchestration/codex_sessions.rs) | 移交时只释放选中会话的连接。接回成功后保留同一连接供下一轮复用，沿用正常空闲超时。 |
| [跨环境导入](../crates/server/src/mcp/threads/import.rs) | MCP 和 Desktop 共用幂等标识生成与历史构建。MCP 原有的可选 Git 材料仍走独立流程。 |
| [ICE Code 环境间交接](../crates/server/src/mcp/peer.rs) | 已能向另一环境传递上下文并可选携带 Git 材料。目标是原生客户端时需另行检查其支持的导入方式。 |
| [提供方切换](../crates/server/src/orchestration/transfer.rs) | 现有可移植上下文可用于换实例。原会话成功恢复时不再附送一次历史。 |
| [原地回退](../crates/server/src/orchestration/rollback.rs) | 依赖真实的提供方轮次 ID。导入时不能伪造 ID，也不能按可见消息数量推算回退范围。 |

## 隔离验证结果

使用独立的临时用户目录、人工样本和回环地址上的模拟模型接口。未读取日常会话，未使用真实模型。

<a id="native-round-trip-test"></a>

### 从 ICE Code 新建，转到 Codex，再回到 ICE Code

Windows 上使用本地包同批构建的 `ice.exe 0.8.1-nightly.20261225.1.1`、`ice serve` 的 WebSocket 接口及 Codex CLI 0.177.3。两端共用临时 `CODEX_HOME` 和工作目录。验证范围为服务端和 CLI，没有操作 Desktop 界面。

| 步骤 | 实测结果 |
|---|---|
| ICE Code 新建项目、创建对话并发送 A | ICE Code 完成第一轮，返回与 ICE Code 对话 ID 不同的 Codex 原生 ID。 |
| ICE Code 空闲时，用该 ID 执行 `codex exec resume` | 等待三秒后仍报 `already has an active writer`，没有新增模型请求。仅凭回复结束无法判定可以交接。 |
| 退出隔离测试服务，再用同一 ID 从 Codex 发送 B | 成功续接。模拟接口收到 A 和 B。退出测试服务只是验证释放后的行为，产品应只释放选中的会话。 |
| 重启同一份 ICE Code 测试数据，回到原对话并发送 C | 原生 ID 不变。模拟接口收到 A、B、C，原生 `thread/turns/list` 也读到三轮。但 ICE Code 的 `getThreadProjection` 只显示 A 和 C，发送前后都缺少 B。 |

**2026-12-26 本地源码复测**　上表保留 0.8.1 的问题作为对照。使用新编译的 Windows ICE Code Server、真实 Codex CLI 0.177.3 和本地模拟模型，在临时目录验证了以下流程。

- ICE Code 发 A，显式移交，CLI 用原 ID 发 B。ICE Code 同步后、发 C 前已经能看到 B，且只出现一次。C 使用原 ID，模拟模型看到了 A、B、C。共三次模型请求。改成 CLI 先发 A，再导入 ICE Code 后交接，同样通过。
- CLI 仍占用写入权时接回失败，关闭后可重试。无新增轮次时可直接接回。移交后重启服务仍只读，旧交接标识失效，新标识可同步第四轮。
- 在隔离的原生会话里从 CLI 回退第四轮，再接回时拒绝合并。ICE Code 的四条运行 ID 保持不变，仍禁止发送。
- 第二条 WebSocket 连接订阅同一对话，能收到移交、有新增问答的接回、零新增接回。另一次从 CLI 连续追加两轮再同步，中文、表情、换行和顺序都保留。
- Iced 无窗口交互测试验证只读时可再次查看原 ID、发送快捷键无法提交、接回后未发送的草稿仍在。远端侧栏刷新先于正文到达时，当前对话等正文更新再恢复输入。

本轮 Rust 八个相关包共 257 项通过、14 项按配置跳过。格式、编译和 Clippy 检查通过，保留 `local.rs` 参数数量和 `slash.rs` 测试模块位置两条原有警告。独立 Web 工作区在模拟环境中验证侧栏与标题菜单、只读草稿、接回与失败重试，Chromium 桌面宽度 40 项通过，单元测试 154 项通过。另有 7 项单元测试失败，在未修改的 `1ca8b8e5` 上复现了相同结果。

本轮没有手工操作安装版 Desktop，也没有在 WSL 或远端 Linux 重做同一 ID 往返。下文三环境实测覆盖跨环境独立副本。

### 从 ICE Code 导出 Codex 独立副本

使用本轮新编译的 Windows 服务端、临时 Codex 存储和本地模拟模型验证。保持 ICE Code 运行，导出返回新原生 ID 和相同工作目录，导出期间模型请求增加 0 次。官方 CLI 在副本追加一轮，ICE Code 在源会话追加另一轮，分别读取原生历史后确认两边只有共同起点和自己新增的消息。缺少任一必要权限、确认后末轮变更、原生记录已有 ICE Code 未同步的轮次时均拒绝创建副本。

### 从原生会话进入 ICE Code

- Codex 0.177.3 的外部 CLI 先发送 A、B。ICE Code 查询主目录和关联工作树，排除了第三个无关目录。导入和重试不新增模型请求。从 A 分叉发 C，模拟模型只看到 A、C。原对话发 C，仍使用原生 ID，模型看到 A、B、C。
- 将上述前两轮交给第二个隔离的 ICE Code 后端，另用一份 Codex 存储。导入和重试不产生模型调用，用户发 C 后得到新的原生 ID，模拟接口收到 A、B、C。在 Windows 回环上还验证了本机与远端客户端双向操作，尚未在真实 Ubuntu 桌面环境点验。
- OpenCode 2.6.6 通过同实例 v2 服务导入，继续时沿用会话 ID。108 轮样本保留 100 轮且报告省略 8 轮。Claude 使用 SDK 与模拟 CLI 验证原 UUID 和只发送新提示。Pi 使用临时文件和模拟 RPC 核对分支与恢复。
- Antigravity 真实 CLI 在临时空目录声明支持列举、加载与恢复，列表请求成功。带历史的消息回放使用 ACP 模拟进程测试，尚未以真实 Antigravity 历史验证续聊。

<a id="three-environment-tests"></a>

### 2026-12-26 三环境验证

Windows、WSL2 Ubuntu 24.04 和独立 Linux 服务器分别启动临时 ICE Code 服务端和真实 Codex CLI。Windows 使用 0.177.3，两个 Linux 环境使用 0.169.0。使用隔离的配置目录和人工样本，模型响应由各端回环测试服务提供。测试从 Windows 经 WebSocket 和 HTTP 操作三端，远端经 SSH 隧道访问，不需要对公网开放 ICE Code 端口。

| 来源 | Windows | WSL2 Ubuntu | 远端 Linux |
|---|---|---|---|
| Windows | — | 通过 | 通过 |
| WSL2 Ubuntu | 通过 | — | 通过 |
| 远端 Linux | 通过 | 通过 | — |

六个方向均检查约 396 KB 的中文、英文和表情历史、模型或目录变更拒绝、置顶与排序、重复投递、手动续聊上下文和原会话原生 ID。两轮测试交换了故障场景，每个方向都覆盖了目标端已接收但客户端未收到回执、并发提交相同请求两种情况。重试沿用同一副本，副本追加的消息不会被覆盖。每轮三条源会话与六次手动续聊共触发九次本地模型请求，迁移自身没有触发请求。

远端 glibc 为 2.35。WSL 编译的测试程序需要 2.39，测试时通过临时目录中的独立加载器和运行库启动，未替换系统库。测试结束后已移除临时服务、隧道、运行库与会话目录。

这些实测覆盖真实主机、协议、服务端与 Codex 进程。未在日常安装包上手工操作，未调用线上模型，也没有直接安装 WSL 编译产物到旧版 Linux。

随后用 Rust 和 Web 的自动化测试复核了两端的操作。Rust 六个相关包共 235 项通过、13 项按配置跳过，包括恢复已确认的轮次、取消后重新启动、切换项目时忽略较早的检查结果，以及跨环境同名会话的跳转。独立 Web 工作区使用模拟环境，110 项单元测试、46 项浏览器测试通过。提供方启动期间的临时等待用结构化错误标记 `Fail.error.retryable`，旧版提示兼容性与 HTTP 503 另有验证。没有实际让测试主机休眠。

**整理后复测**　同一批六个 Rust 包再次通过 235 项，按配置跳过 13 项。扩展了[远端能力检查](../crates/desktop-app/src/app/workbench/remote/tests.rs)和[提交条件检查](../crates/desktop-app/src/app/sessions.rs)，覆盖仅支持历史导入的旧远端、清空选项和防止重复提交。此次使用本地自动化测试，未重新执行上述三环境联测。

### 2026-12-25 首轮回归范围

- 主仓库 13 个相关包编译、格式与 Clippy 检查通过，测试 308 项通过、26 项按配置跳过。重新生成 OpenAPI 后，接口一致性检查与文档测试均通过。
- 在两个隔离的 Windows 服务端之间，目标端通过 HTTP 完整接收了 378,654 字节的请求，超过 WebSocket 的 256 KiB 限制。缺少协议头的请求被拒绝。
- 独立 Web 工作区报告 105 项单元测试与 37 项浏览器回归通过，使用模拟数据覆盖接近 4 MiB 的中文内容、鉴权和错误反馈。尚未在已安装的 Desktop 界面或真实 WSL 环境手动验收。

## 原客户端往返

「在原客户端继续」沿用原生 ID，涉及写入权交接。「导出会话」保留源记录，产生文件或带新 ID 的副本。两项分别验收，导出文件无需中断原会话。

<a id="native-round-trip"></a>

### 同一条 Codex 会话的往返

1. **移交**　打开已保存的内置 Codex 主会话，等待当前轮次、审批、提问、队列和子代理结束。右击会话，选择「在 Codex 中继续… → 移交并查看命令」。服务端核对末轮和原生历史，关闭对应连接，保存只读状态。
2. **在原环境继续**　在提示的环境和目录下，使用同一套 Codex 配置执行 `codex resume <原 ID>`。在 Windows 上操作 WSL 会话时，请在对应发行版运行命令。关掉提示框后可以在原对话底部再次查看命令。
3. **接回**　退出 CLI，点「同步并返回 ICE Code」。Codex 取得原会话写入权后，服务端核对工作目录和原生轮次顺序，按时间顺序追加新问答，连同解除只读状态一起保存。同步不调用模型、不执行工具、不自动发送草稿。若没有启动 CLI，也可直接接回。
4. **冲突**　CLI 仍占用时先退出再试。外部回退、旧轮次 ID 不匹配、导入时省略了部分原生历史或分页不完整时，ICE Code 拒绝合并。保留两端原记录，可将 ICE Code 现有可见问答另存为 Markdown。当前没有自动合并分歧或扫描未经交接的外部变动。

[通用 trait](../crates/providers/common/src/handoff.rs) 定义释放与接回。[服务端](../crates/server/src/orchestration/native_handoff.rs) 管理单会话互斥、持久化标识和提交。[Codex](../crates/providers/codex/src/handoff.rs) 使用原生 app-server，分页核对轮次摘要，仅对新增轮次获取正文。一次最多同步 2,000 轮和 4 MiB 可见问答，超限时保留只读状态。附件以占位文字表示，工具、用量和原始文件不会重放。Claude Code、Pi、OpenCode v2、Antigravity 和通用 ACP 暂未开放同 ID 交接。

远端需声明 `nativeSessionHandoff`，并授予 `orchestration:read`、`orchestration:operate`、`providers:manage`、`filesystem:read`。用 `agentSessions.releaseNative` 提交已确认的末轮 ID，使用当前 `nativeHandoffId` 调用 `agentSessions.reclaimNative`。重复移交可找回同一命令，之前的交接标识不能接回新一轮。见[实测记录](#native-round-trip-test)。

<a id="export-plan"></a>

## 导出实施顺序

下表只描述导出功能的顺序。前两项已在本地实现。第 4 项中的跨环境迁移（实验性）可直接复制可见问答，无需先生成会话包。其余扩展可以等原会话往返和多模型并行完成后再评估。

| 顺序 | 交付内容 | 验收条件 |
|---|---|---|
| 1 · 单条 Markdown | 从所属环境读取当前分支已保存的可见消息，保存到本机 `.md`。保留角色、时间、换行和代码块，标明导出截止位置、未同步的历史和未打包的附件。 | 关闭 ICE Code 后仍能阅读。长对话首尾齐全，折叠和未滚动加载的正文不丢失。正在生成的回复不混入已完成记录，取消后不留半份文件。 |
| 2 · 在原版 Codex 中继续副本 | 增加「导出为 Codex 副本」。核对原生存储、工作树和最后一个可验证的轮次，用原生分叉生成新 ID，释放副本的写入权，提供打开入口或恢复命令。 | 保持 ICE Code 开启，原版 CLI 能用新 ID 打开副本。手动在副本追加一轮，源会话不变且仍可继续。多提供方对话须列明此次仅包含的 Codex 历史段。 |
| 3 · 可重新导入的会话包 | 先定义带版本号的 JSON 记录和读取校验，再用 ZIP 收纳记录、所选附件及校验清单。同步交付「从会话包导入」。 | 在没有源目录的干净环境中导入，得到新对话。核对消息顺序、分支来源、附件内容和遗漏项。损坏的包或不支持的版本给出原因，不覆盖已有对话。 |
| 4 · 扩展跨环境与跨提供方迁出 | 现已能在同名内置实例之间迁移可见问答和侧栏元数据。后续评估另选实例。 | 继续核对不同提供方的可见历史和上下文范围。 |
| 5 · 扩展内置原生目标与批量导出 | 依次验证 Claude Code、Pi、OpenCode 和 Antigravity 的原生导出与恢复能力。随后在项目菜单支持多选会话，复用单条流程。 | 每个原生目标都用对应客户端重新打开并续聊验证。缺少原生能力时仍可导出文件。批量任务逐条报告结果，允许只重试失败项。 |

**实施依赖**

- 第 1 项按 [ICE Code 保存的会话时间线](../crates/core/src/orchestration/export.rs)读取可见消息。尚未同步的外部轮次不会出现在 Markdown 里。[跨提供方上下文](../crates/server/src/orchestration/transfer.rs)有长度预算，不能作为全文导出的数据源。
- 第 2 项由[独立的 Codex 进程](../crates/server/src/orchestration/codex_export.rs)核对历史、分叉并释放新副本的写入权。源会话的空闲连接继续保留。原生副本依赖对应的 Codex 存储，换机器时可使用实验性跨环境迁移。
- 第 3 项的内容清单可用于补充第 4 项的附件与文件能力。第 5 项的批量操作只开放已通过单条验收的方式。

后续会话包默认携带用户、助手的可见消息和必要的来源信息。附件、工具输出及代码改动逐项选择，说明遗漏项。跨机器前另选目标目录，必要时单独确认 Git 材料。排除凭据、环境变量、授权令牌、隐藏指令及未发送草稿。目标导入失败时保留源端，重试复用同一次迁移标识。

各提供方分别声明可列举、可读历史、可继续原会话、可在原客户端打开、可导出或导入副本。Desktop、CLI 和 Web 共享服务端判断。

## 服务端约束与验收

- **双向往返**。ICE Code 发 A，原客户端发 B，回 ICE Code 发 C。三个轮次出现在双方的同一原生会话中，顺序一致，各显示一次。保持 ICE Code 开启和重启 ICE Code 两种情况都要覆盖。再从原客户端起步逆向复测。没有交接时拒绝第二个写入方，其他会话不受影响。
- **独立迁出**。导出一条包含附件、分叉和多提供方记录的对话。核对可见内容、遗漏清单、目标可用性和源端完整性。取消、失败、重试均不得覆盖源记录或产生重复副本。
- **环境与权限**。同名项目在 Windows、WSL 和远端隔离。由所属环境解析候选，写入前复查根目录、工作树、实例和权限。仅有会话读取权限的分享链接无法扫描或导入外部历史。
- **避免重复**。按环境、提供方实例、原生存储和会话标识查归属，包含 ICE Code 自己创建的会话。扫描排除子代理和内部辅助会话，已关联记录只可打开或刷新。双击、并发、失败重试都只产生一份绑定。导入后有新消息时不覆盖。源文件不移动、不删除。
- **历史真实性**。保留原时间、角色、标题和工作树。验证回退后的 Codex 历史、Pi 分支、大图、损坏尾行和超长记录。截断或缺失附件要可见。导入不会执行工具、启动新轮次、触发排队发送或重复累计用量。
- **控制开销**。只按需查询，优先提供方分页和索引。Codex 此版本支持 `useStateDbOnly`，索引不全时须区分「尚未索引」与「没有记录」。仅读取本次选中的正文，限制并发和字节数。关闭对话框后停止未完成的扫描。
- **首次发言**。同实例恢复时校验原 ID。旧消息能展示且不会二次拼入提示词。切换实例、原会话丢失、目标目录变更时明确提示。验证重新启动后的定位、引用、分叉、回退边界与用量统计。

[upstream]: https://github.com/pingdotgg/t3code/tree/3d5ef443020da0f8b543ca26f6b025f44c526599
[handoff-menu]: https://github.com/pingdotgg/t3code/blob/79b27ad65a69f98e0268246424a8b77e90088926/apps/web/src/components/threadActionMenu.logic.ts#L453-L460
[handoff-access]: https://github.com/pingdotgg/t3code/blob/79b27ad65a69f98e0268246424a8b77e90088926/apps/web/src/hooks/useThreadActionMenu.ts#L170-L175
[handoff-links]: https://github.com/pingdotgg/t3code/blob/79b27ad65a69f98e0268246424a8b77e90088926/packages/client-runtime/src/linkRequest.ts#L27-L32
[handoff-dialog]: https://github.com/pingdotgg/t3code/blob/79b27ad65a69f98e0268246424a8b77e90088926/apps/web/src/components/chat/ThreadHandoffDialog.tsx#L76-L130
[handoff-send]: https://github.com/pingdotgg/t3code/blob/79b27ad65a69f98e0268246424a8b77e90088926/apps/server/src/peer/handoff/ThreadHandoff.ts#L796-L884
[handoff-done]: https://github.com/pingdotgg/t3code/blob/79b27ad65a69f98e0268246424a8b77e90088926/apps/server/src/peer/handoff/ThreadHandoff.ts#L1041-L1050
[app]: https://github.com/pingdotgg/t3code/blob/3d5ef443020da0f8b543ca26f6b025f44c526599/apps/server/src/cli/app.ts
[thread]: https://github.com/pingdotgg/t3code/blob/3d5ef443020da0f8b543ca26f6b025f44c526599/apps/server/src/cli/thread.ts
[project]: https://github.com/pingdotgg/t3code/blob/3d5ef443020da0f8b543ca26f6b025f44c526599/apps/server/src/cli/project.ts
[worker]: https://github.com/pingdotgg/t3code/blob/3d5ef443020da0f8b543ca26f6b025f44c526599/apps/server/src/cli/claudeHistory.ts
[welcome]: https://github.com/pingdotgg/t3code/blob/3d5ef443020da0f8b543ca26f6b025f44c526599/apps/web/src/components/onboarding/WelcomePage.tsx#L186-L193
[selection]: https://github.com/pingdotgg/t3code/blob/3d5ef443020da0f8b543ca26f6b025f44c526599/apps/web/src/components/onboarding/WelcomePage.tsx#L1800-L1875
[ws]: https://github.com/pingdotgg/t3code/blob/3d5ef443020da0f8b543ca26f6b025f44c526599/apps/server/src/ws.ts#L4838-L4840
[contracts]: https://github.com/pingdotgg/t3code/blob/3d5ef443020da0f8b543ca26f6b025f44c526599/packages/contracts/src/agentSessions.ts
[scanner]: https://github.com/pingdotgg/t3code/blob/3d5ef443020da0f8b543ca26f6b025f44c526599/apps/server/src/project/AgentSessionScanner.ts#L2552-L2636
[window]: https://github.com/pingdotgg/t3code/blob/3d5ef443020da0f8b543ca26f6b025f44c526599/apps/server/src/project/AgentSessionScanner.ts#L929-L936
[importer]: https://github.com/pingdotgg/t3code/blob/3d5ef443020da0f8b543ca26f6b025f44c526599/apps/server/src/project/AgentSessionImporter.ts#L236-L344
[resume-test]: https://github.com/pingdotgg/t3code/blob/43dc7ddc9/apps/server/src/orchestration-v2/testkit/ProviderSwitch.integration.test.ts#L1660-L1694
[acp-ui]: https://github.com/pingdotgg/t3code/blob/3d5ef443020da0f8b543ca26f6b025f44c526599/apps/web/src/components/settings/AcpSessionManagementSection.tsx
[acp]: https://github.com/pingdotgg/t3code/blob/3d5ef443020da0f8b543ca26f6b025f44c526599/apps/server/src/provider/AcpRegistrySessions.ts#L176-L271
[acp-history]: https://github.com/pingdotgg/t3code/blob/3d5ef443020da0f8b543ca26f6b025f44c526599/apps/server/src/project/AgentSessionImporter.ts#L538-L588
