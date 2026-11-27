# Ice Code 接入 Pi Agent 调研

核对日期为 2026-11-27。上游源码以 `earendil-works/pi` 的 `v1.6.1`（`ef4a1cf`）为准。T3 Code 和 Zeron 分别以工作区中的 `024dba27` 和 `b2ee6d1` 为准。Ice Code 的引用指向当前工作树。 [Pi 发布版][pi-release] · [T3 Code 基线][t3-rev] · [Zeron 基线][z-rev]

## 接入路径与版本

**首选 Rust 直接启动用户配置的 `pi --mode rpc`，通过 stdio 驱动。** Iced 继续消费 Ice Code 的会话和活动类型。初版可以每次运行启动一个 Pi 进程，用原生会话文件冷恢复，每个原生会话同时只交给一个写入者。Pi 负责模型调用、凭证、工具和会话落盘。T3 Code 的 Pi driver 和 Zeron 的 Rust `PiHarness` 均采用原生 RPC。 [Pi RPC][pi-rpc] · [T3 启动和绑定][t3-launch] · [Zeron 启动][z-launch]

| 接口 | 适用场景与代价 |
| --- | --- |
| 独立 CLI RPC | 双向长连接，覆盖 Rust 宿主所需的流式事件、扩展应答、模型选择、恢复和停止。Print 模式返回最终文本，JSON 模式流出事件后退出，两者适合一次性任务。 [CLI 集成][pi-cli-integration] · [RPC 协议][pi-rpc] |
| TypeScript SDK | `@earendil-works/pi-coding-agent` 的 `createAgentSession`、`SessionManager`、`AgentSessionRuntime` 适合直接接管模型、工具、资源和会话的 Node.js/Bun 程序。Rust 使用 SDK 需要增加 JS 进程与 IPC。SDK 若要复现 CLI 的 MCP、codemode 和 tool search，需要显式装入相应扩展。`RpcClient` 封装的仍是 CLI 子进程。底层 `pi-agent-core` 与 `pi-ai` 提供 agent loop 与模型 API。 [SDK][pi-sdk] · [包分工][pi-repo] · [RpcClient 示例][pi-rpc-example] |
| ACP | 适合已有通用 ACP 宿主的场景。ACP Registry 中的第三方 `pi-acp@0.0.35` 由 `svkozak/pi-acp` 维护，通过 ACP JSON-RPC 2.0 对接宿主，并启动 Pi RPC 子进程、维护会话映射。源码将 `select/confirm` 转为 ACP 权限选择，取消 `input/editor`，ACP 的 `mcpServers` 仅存入状态。文件与终端委托未接通。该版本源码已有 `agent_thought_chunk`，README 的限制描述在这一点上已滞后。 [ACP Registry][acp-registry] · [桥接源码][acp-spawn] · [会话及 MCP][acp-agent] · [扩展对话][acp-dialogs] · [思考流][acp-thinking] · [桥接限制][acp-limits] |

- npm 当前的 CLI/SDK 包为 `@earendil-works/pi-coding-agent@1.6.1`，2026-11-25 发布。命令 `pi` 指向 `dist/bundle/cli.js`，需要 Node.js `>=22.19.0`。同系列 `@earendil-works/pi-agent-core`、`@earendil-works/pi-ai` 均为 `1.6.1`。`badlogic/pi-mono` 重定向到新仓库。旧 scope 的 `@mariozechner/pi-coding-agent@0.73.1` 已弃用，新 scope 的 `legacy-node20` 标签为 `0.74.2`。可用 Pi 官方安装器或固定 npm 版本。 [Pi 发布版][pi-release] · [CLI npm 元数据][npm-pi] · [core npm][npm-core] · [AI npm][npm-ai] · [旧包弃用][npm-old] · [仓库重定向][pi-redirect] · [安装说明][pi-repo]
- T3 Code 的维护包名已迁移。其随附清单标记 `>=0.84.3` 为 supported、`<0.84.3` 为 broken，推荐 `>=1.0.0`。Zeron 声明 `>=0.85.1`，并有旧 ACK 兼容逻辑。`pi-acp` README 标出的 Pi `>=0.81.0` 是桥接器前置条件。Ice Code 建议以 `1.6.1` 起步，较旧版本另按协议行为验收。 [T3 包名][t3-driver] · [T3 兼容清单][t3-version] · [Zeron 兼容契约][z-protocol] · [ACP 前置条件][acp-prereq]

## 启动、凭证和模型

- **实例配置。** 每实例可独立配置 binary、argv、环境覆盖和 agent 目录。默认从有效 `PATH` 找 `pi`，正式运行以项目或工作树作为 cwd。T3 的 `binaryPath`、`launchArgs` 配合实例环境，Zeron 的显式路径和 `PI_EXECUTABLE` 属于宿主。Ice 已有 `ICE_CODEX_BIN`，可以借鉴显式路径优先的约定。Pi 自己读取 `PI_CODING_AGENT_DIR`，默认 `~/.pi/agent`，其中有 `auth.json`、`settings.json`、`models.json` 和用户资源。`PI_CODING_AGENT_SESSION_DIR` 可独立覆盖会话目录，`--session-dir` 优先于它及 `sessionDir` 设置。 [T3 设置][t3-settings] · [T3 实例环境][t3-instance] · [Zeron executable][z-binary] · [Ice 启动配置][ice-init] · [Pi 环境变量][pi-env] · [Pi 配置目录][pi-config] · [Pi CLI][pi-cli]
- **实际启动。** 宿主控制 `--mode rpc` 和会话路径，按 argv 传入附加选项，避免位置参数或重复 flags 改写协议模式及会话语义。常用参数包括成对的 `--provider/--model`、`--thinking`、`--tools/--no-tools`、`-e`、`--no-extensions`、`--offline` 和项目资源信任选项。显式 `-e` 在 `--no-extensions` 下仍加载。Windows 覆盖直接可执行入口和 npm `pi.cmd`，可将标准 shim 解析成 `node.exe` 加实际 JS 入口。现有 Codex Windows 解析可提炼复用。Windows 上 Pi 的 Bash 有 Git Bash 等查找路径，也可给模型暴露 PowerShell 工具。 [T3 argv 校验][t3-args] · [Pi CLI][pi-cli] · [Pi 扩展参数][pi-resources] · [Zeron npm shim][z-shim] · [Ice Windows 解析][ice-command] · [Pi Windows 指南][pi-windows]
- **凭证归 Pi。** 用户在对应 agent 目录和环境里通过 Pi 的 `/login` 或终端 `pi auth login <provider>` 登录，也可提供 `ANTHROPIC_API_KEY`、`OPENAI_API_KEY` 等 provider 环境变量、云身份或 `models.json` 的兼容端点配置。Pi 自行保存、锁定及更新 `auth.json`，支持用 `!command` 解析配置值。`--api-key` 是当前进程的覆盖，要求选定模型。Ice 只传必要的环境和路径，保存探测状态。凭证值、含密钥的 argv、原始模型头字段和 stderr 进入诊断前需约束或脱敏。 [Pi 凭证][pi-auth] · [终端 auth 命令][pi-auth-cli] · [兼容端点][pi-model-config] · [文件凭证实现][pi-auth-storage] · [CLI 模型参数][pi-cli]
- **发现与健康。** 先限时查询 `pi --version`，再用 `--mode rpc --no-session` 发 `get_state`、`get_available_models`，可选 `get_commands` 获取扩展命令、模板和技能。分别记录未安装、启动/协议错误、目录为空和默认模型不可用。目录受凭证、配置、缓存与扩展影响。`pi auth check --provider … --json --no-refresh` 可补充已知 provider 的状态，`ready` 表示本地凭证检查通过。T3 用它解释默认模型不可用，跳过带 `--api-key` 的场景，因为独立检查看不到会话扩展 provider 和运行时覆盖。 [RPC 模型实现][pi-rpc-model] · [RPC 命令发现][pi-rpc-commands] · [可用模型快照][pi-availability] · [auth check][pi-auth-check] · [T3 discovery][t3-discovery] · [T3 auth 定位][t3-auth]
- **探测配置。** T3 用中性 probe cwd 和短命 `--offline` 进程，避免在自动目录刷新时中断 OAuth 凭证轮换，另查禁用扩展和工具时的模型集合。Zeron 用 `--no-session` 发现，逐模型取 thinking levels，依据 binary、`models.json`、`settings.json` 建立缓存上下文。Ice 的后台探测可用中性 cwd、`--offline --no-session`，按需区分禁用扩展/MCP 的轻量目录和受信任工作区里的实际目录。`--offline` 关闭 Pi 的自动网络活动。正式运行按连接的可用快照校验，后台错误应留住上次目录并标记过期。 [T3 探测 cwd][t3-instance] · [T3 短命启动][t3-offline] · [T3 两类目录][t3-discovery] · [Zeron probe][z-probe] · [Zeron 缓存上下文][z-catalog-cache] · [Pi offline][pi-offline]
- **模型身份和能力。** Ice 实例为 Pi，Pi 模型另带子 provider 和 `id`。保留二元组，按目录反查 `provider/id`，两侧都可能含斜杠。`set_model {provider, modelId}` 在当前快照精确匹配。保留沿用 Pi 默认的选择，切模型后再查询 `get_available_thinking_levels`、应用 `set_thinking_level`。用 `reasoning`、`thinkingLevelMap`、`input`、`contextWindow` 投影能力。`xhigh/max` 需按型号支持情况展示。Zeron 切换模型逐个探测，T3 根据模型元数据展示并避开已知会修改用户默认 thinking 的版本。Fast/service tier 是 T3 扩展和模型声明的能力，首版可先不开放。 [Pi 模型结构][pi-model-config] · [RPC 模型命令][pi-rpc-model] · [T3 slug 查找][t3-slug] · [T3 模型切换][t3-select] · [T3 service tier][t3-model-cap] · [T3 设置副作用][t3-probe-versions] · [Zeron thinking 探测][z-catalog]

## 会话、运行和事件

- **恢复标识。** `get_state` 返回 `sessionId` 和持久化会话的 `sessionFile`。保存文件绝对路径和 Pi ID，绑定 Ice 的 provider 实例与 cwd。用 `pi --mode rpc --session <file>` 冷恢复并核对返回身份。在现有连接可用 `switch_session {sessionPath}` 或 `new_session`，处理 `cancelled` 后重新读取 state。扩展也能切换会话，T3 在结束时采纳新路径，Zeron 在确认状态时更新索引。 [Pi CLI 会话选项][pi-cli] · [RPC state/switch][pi-rpc-state] · [Pi switch 实现][pi-switch] · [T3 恢复][t3-resume] · [T3 路径采纳][t3-adopt] · [Zeron 会话校验][z-resume]
- **文件与 cwd。** Pi 的 JSONL 会话树按 `id/parentId` 和活动叶子重建上下文。保持由 Pi 管理原生历史，`get_messages` 读会话消息，`get_entries` 和 `get_tree` 读条目、树与叶子。恢复时会话头的 cwd 可能改变实际工作目录，工作树交接需显式 fork 或提示另开会话，目录消失时非交互模式会报错。Pi 可延后到首条 assistant 消息才写文件。Zeron 仅在证明自己的空会话尚未落盘时用 `--session-id` 重建，其余缺文件分支带可见的丢上下文提示。Ice 要显式处理删除、损坏与延迟落盘。`--no-session` 用于探测或不持久化运行。 [Pi 会话语义][pi-sessions] · [会话格式][pi-session-format] · [读树命令][pi-rpc-tree] · [T3 cwd 检查][t3-launch] · [T3 handoff][t3-handoff] · [Zeron 空会话契约][z-protocol] · [Zeron 缺文件分支][z-session-store]
- **传输。** Pi 定义自己的 UTF-8 JSONL 帧。stdin 发 `{id,type,…}`，stdout 返回 `{id,type:"response",command,success,data/error}` 或无 command ID 的会话事件。按 LF 分帧，兼容 CRLF，保留字符串内 U+2028/U+2029。单 writer、持续读 stdout、并发排空 stderr，响应按唯一字符串 ID 关联，事件保留 stdout 顺序。限制帧大小，处理杂讯与未知事件，退出时结清挂起请求。等待命令时要持续投递对话和先到的事件，避免因不同队列颠倒 `get_state` 响应与之前的事件。 [Pi RPC 协议][pi-rpc] · [Pi 输入分派][pi-rpc-input] · [T3 有界分帧][t3-frame] · [Zeron transport][z-transport]
- **受理和结束。** 在发 `prompt` 前登记宿主 turn 及事件归属。成功 ACK 的 `disposition` 为 `started`、`queued` 或 `handled`。普通运行在 `agent_settled` 后依据最终 assistant `stopReason`、重试结果和 `aborted` 结算。`turn_end` 是一个助手步骤，`agent_end` 后可能自动重试、压缩或继续队列。命令和被扩展消费的输入可能只有 ACK。T3、Zeron 用有期限且按序的 `get_state` 判断 `isStreaming`、`isCompacting` 和 `pendingMessageCount`，兼容 handled/no-op 与扩展启动的工作。Steer 用 `prompt` 的 `streamingBehavior:"steer"` 或 `steer`，后续输入用 `follow_up`。已入队的输入可结合后续 user `message_start` 按提交顺序确认消费，重复文本分别记录。 [Pi prompt/队列命令][pi-commands] · [Pi 事件][pi-events] · [Pi preflight][pi-rpc-prompt] · [T3 settled 处理][t3-settle] · [T3 handled 处理][t3-handled] · [Zeron 有序确认][z-protocol]
- **文本、工具和用量。** 以宿主 turn、assistant 序号和 `contentIndex` 分配稳定 item ID。累积 `text_delta/thinking_delta`，在 `message_end` 用完整 block 校准，避免重复显示。以 `toolCallId` 归并 `tool_execution_start/update/end`。`partialResult` 有时是全量快照，结果可含图片、details 和错误。Pi `1.6.1` 的 `edit` 使用 `edits[]`，结果可给 `details.diff/patch`，旧参考实现有按顶层 `oldText/newText` 生成差异的分支。单消息 usage、整会话 `get_session_stats` 和上下文占用分开投影，处理缓存读写、消息去重和压缩后的缺值。可展示 `extension_error` 而在最终状态判定本轮成败。 [Pi 事件][pi-events] · [Pi edit schema][pi-edit] · [Pi 统计命令][pi-rpc-stats] · [T3 文本归并][t3-events] · [T3 工具快照][t3-output] · [Zeron 归一化][z-events] · [Ice 用量类型][ice-usage]
- **附件。** `prompt`、`steer`、`follow_up` 可携带 base64 `images` 和 MIME。按模型能力和体积上限内联。其他附件可把宿主可读路径放入消息，实际读取交给 Pi 工具。RPC 模式拒绝 CLI 启动参数中的 `@file`。 [Pi 命令参考][pi-commands] · [Pi RPC 启动][pi-rpc] · [T3 附件][t3-attachments] · [Zeron 附件][z-attachments]

## 权限、提问、扩展与 MCP

- **默认权限。** Pi 使用启动账户的系统权限，cwd 决定资源和路径查找。项目资源信任决定是否加载项目 `.pi` 配置、扩展、技能等资源。RPC 下默认 ask 且尚无决定时跳过受保护资源。`--approve/--no-approve` 是启动信任选项。逐工具审批由扩展在 `tool_call` 等待客户端响应并可返回 `{block:true,reason}`。系统级隔离需另有进程权限或容器边界，Pi 也未内建 Plan Mode。 [Pi 安全与信任][pi-security] · [上游 tool_call 示例][pi-permission-example] · [Pi README][pi-repo]
- **可兑现的权限模式。** T3 即使没有 MCP grant 也注入权限 hook。Supervised 允许列出的只读调用，其余执行前确认。Auto-accept edits 额外允许 `edit/write`，Full access 跳过 hook。T3 内部 `auto` 映射到 `approval-required`，只对外公布三档。Zeron 把通用 `confirm` 当成 Yes/No 提问。Ice 初版可按实际能力展示，加载并验证宿主控制的 hook 后再提供受监督模式。把明确来自宿主审批扩展的请求送到授权 UI，其他 `confirm` 可提供普通确认。 [T3 注入][t3-launch] · [T3 审批 hook][t3-hook] · [T3 模式转换][t3-offline] · [T3 能力声明][t3-modes] · [Zeron 对话][z-ui] · [Ice 权限菜单][ice-permissions]
- **可用的扩展交互。** `select`、`confirm`、`input`、`editor` 会等待同 ID 的 `extension_ui_response`，分别返回选项/输入字符串 `value`、布尔 `confirmed`，或 `cancelled:true`。保留空串与取消的区别，按连接及 turn 归属只答一次，timeout/停止/断连时清除 UI。通用协议提供单选、文本和多行编辑。多题、多选和保密输入依赖扩展约定。T3 有针对 `ask_user_question` 形状的专门转换。`notify/setStatus/setWidget/setTitle/set_editor_text` 为通知，客户端可投影其中需要的类型。TUI 自定义控件在 RPC 下退化。 [Pi 对话协议][pi-ui] · [Pi 对话实现][pi-dialog-impl] · [T3 UI 映射][t3-ui] · [T3 特定提问转换][t3-ask-special] · [T3 UI 答复][t3-ui-answer] · [Zeron 选项及取消][z-ui]
- **等待对话的边界。** `v1.6.1` 初次 `bindExtensions` 完成后才接上 stdin 读循环。`session_start` 等待对话时可能卡住启动，宿主写回复也无法被消费。T3 发现遇到部分此类失败会按条件加 `--no-approve` 重试。运行中要允许前置扩展在 prompt ACK 前及切换会话时提问。无人值守路径对可应答的对话返回取消，或按其启动策略禁用相关扩展。 [Pi 绑定顺序][pi-rpc-bind] · [Pi stdin loop][pi-rpc-input] · [T3 启动回退][t3-discovery] · [T3 前置对话][t3-before-ack] · [Zeron 派发][z-query]
- **当前 Pi 已有 MCP。** `1.6.1` 内建扩展读用户和受信任项目的 `mcp.json`，支持 stdio 和 streamable HTTP。扩展可用 `pi.registerMcpServer` 按会话注册，同名文件配置优先。用户扩展也可通过注册 `/mcp` 接管原生支持。T3 保留自己的 HTTP bridge 作凭证所有者，Zeron 通过 `--extension` 注入临时 bridge。若 Ice 开放自己的 tools，可单独接入现有按 run 的本地 MCP grant，验收会话及撤销归属、同名覆盖和替代扩展。 [Pi MCP 配置][pi-mcp] · [注册与覆盖][pi-mcp-registration] · [T3 grant 注入][t3-offline] · [T3 bridge 决策][t3-hook] · [Zeron bridge][z-mcp] · [Ice MCP grant][ice-mcp]

## 停止与清理

- **停止 turn。** 标记宿主取消，收尾挂起对话，按序发 `clear_queue`、`abort`。`abort` 等 session idle 后响应，队列仍有输入时它们可能继续。接着处理在途事件，按 `agent_settled` 或有依据的 idle 状态只结算一次。独立的 `bash` RPC 有 `abort_bash`。T3 压缩/重启分支会尽量采集会话状态并终止进程，Zeron 也有有界的 interrupt grace。启动、短命令、停止分别设超时，普通模型运行可暂时无输出。 [Pi abort/clear_queue][pi-commands] · [Pi abort_bash][pi-rpc-stats] · [T3 stop][t3-stop] · [Zeron interrupt][z-interrupt] · [Zeron 生命周期契约][z-protocol]
- **关闭进程。** `v1.6.1` 的 stdin EOF 和 SIGTERM/SIGHUP 都触发 runtime dispose。先关 stdin 并继续读管道，等待退出，超时则强制终止并 wait。应同时观察子进程退出，后代可能持有管道而迟迟不 EOF。若 ACK 超时且提示可能已被提交，先收敛进程与会话状态，再由客户端重试，避免重复运行。 [Pi shutdown][pi-rpc-shutdown] · [Pi teardown][pi-rpc-teardown] · [Pi 子进程管道][pi-child-io] · [Zeron 退出观测][z-query] · [Ice Codex close][ice-close]
- **Windows。** 沿用后台启动的 `CREATE_NO_WINDOW`，让实际 Pi、launcher 和后代归属同一 Windows Job Object，在子进程执行前建立归属，配合 `KILL_ON_JOB_CLOSE`，超时可强制终止 Job。Ice 当前 Codex helper 是 spawn 后 attach、Rust Drop 时调用 `TerminateJobObject`。需覆盖 attach 前启动间隙及宿主异常退出。Zeron 用挂起启动及 Job/句柄约束，恢复主线程前已确定归属。 [Ice Windows command][ice-command] · [Ice Job Object][ice-job] · [Zeron 进程创建][z-win-job] · [Zeron Job 限制][z-win-limit] · [Zeron shim][z-shim]
- **Linux。** 建立独立进程组，正常让 Pi 清理工具进程，超时用有界 TERM/KILL 和 wait。Pi 的 Bash 可创建独立组，杀 Pi 的进程组未必触达这些后代。T3 可借 AgentScope 的 systemd scope 收拢 detached 后代，Zeron 在 leader 活着时记录后代并补做终止。Ice 可提炼现有 Unix 进程组 helper，补充后代所有权并避免向已回收后可能复用的 PID/PGID 发信号。脱离进程组、Pi 崩溃和宿主异常退出的清理保证取决于选用的机制，必须实测。 [Pi shell spawn 与 abort][pi-shell] · [Pi 清理跟踪后代][pi-rpc-teardown] · [T3 AgentScope][t3-scope] · [T3 信号生命周期][t3-signals] · [Zeron 所有权][z-owned] · [Ice Unix helper][ice-unix]

## Ice Code 接口缺口与实现拆分

| 可单独实现的模块 | 当前缺口和接线 |
| --- | --- |
| `provider/pi/launch.rs`、`catalog.rs` | 目前只有一个 `watch::Sender<ProviderCatalog>` 和 Codex binary，`refresh_catalog/validate_model` 限定 Codex。按实例持有配置、探测和健康快照。Iced 的 `Session::providers`、选择器、权限菜单和 Web 投影同步接多实例目录，按实际能力呈现。 [Ice catalog][ice-catalog] · [Ice refresh][ice-refresh] · [Ice validate][ice-validate] · [Ice Iced 数据入口][ice-desktop-provider] · [Ice Web 投影][ice-projection] |
| `provider/pi/rpc.rs` 与共享进程所有权 | Codex 连接可参考读写、挂起请求和回收，Pi 需要自己的 JSONL 帧、事件顺序和 UI 响应。可共享命令解析、I/O 限额和进程所有权。 [Ice Codex 连接][ice-connection] · [Pi RPC 协议][pi-rpc] · [Zeron transport][z-transport] |
| `provider/pi.rs`、`session.rs` | `Provider` 已能 open/start/steer/interrupt/answer，`Orchestration::run` 已接受 `dyn Provider`。外层 `execute` 硬调 `run_codex`，`Job.model` 只留字符串，idle pool 与恢复是 Codex 专属。按实例分派并保留 `ModelSelection.instance_id`，令 Pi 恢复带 cwd 和经验证的原生引用，在原生会话变化时写回。现有 `Thread.native_id` 可作入口，绑定实例和工作区后再送到对应 provider。 [Ice Provider][ice-provider] · [Ice Job][ice-catalog] · [Ice execute][ice-execute] · [Ice Codex session][ice-codex-open] · [Ice 持久化点][ice-run] · [Ice 线程模型][ice-native-id] |
| `provider/pi/events.rs` | 复用 `ProviderEvent`、`Activity` 和现有 Iced transcript，映射稳定内容 ID、工具、用量和唯一终态。通用 run 当前引用 Codex activity 的输出上限，取消文字也是 Codex 专用。`Activity` 当前只有文本 `detail`，可先显示工具级差异摘要。工作区累计差异沿用本地 Git 数据。 [Ice ProviderEvent][ice-events] · [Ice run 事件循环][ice-run-events] · [Ice 活动结构][ice-activity] · [Pi 事件格式][pi-events] |
| `provider/pi/ui.rs` 与可选宿主扩展 | 复用 pending approval/question 的 ID 映射和答复入口。当前 `start_turn` 返回才进入事件消费，且挂起请求归属已运行的 turn。需在初始提交、转向和生命周期命令等待中保持对话可应答。Iced 当前过滤空白答案。Pi 要区分提交空串和取消，需要保留用户明确提交的空串，并新增明确的取消映射。多行 editor 和预填值也要有对应控件。审批 hook 与 MCP bridge 可分开验收。 [Ice 开始运行][ice-run] · [Ice 回应和结算][ice-run-events] · [Ice 提问 UI][ice-questions] · [Pi 扩展 UI][pi-ui] · [T3 前置对话][t3-before-ack] |

## 验收建议

1. **协议 fixture。** 分片 UTF-8、CRLF、U+2028/U+2029、脏行、超大帧、乱序 ACK、早到事件或对话，以及取消正在等待的读取后能继续读。子进程退出时 pending 请求全部结束，stderr 洪泛时 stdout 仍前进。 [Pi framing][pi-rpc] · [Zeron transport fixture][z-transport-test]
2. **运行 fixture。** 快速完成、无事件的 handled、steer 消费顺序和重复文本、暂时静默、retry/compaction 后恢复、最终错误、迟到或重复 `agent_settled`。验证只产生一个终态，文本和 thinking 可校准，工具快照无重复，`edit.edits[]` 与未知工具可消费，用量不重复计数。 [Pi 事件][pi-events] · [Pi edit schema][pi-edit] · [T3 归并][t3-events] · [Zeron 原生 fixture][z-live]
3. **发现和认证。** 用隔离 agent 目录和 mock provider 覆盖缺 binary、版本不匹配、无凭证、同名模型、含斜杠的 ID、扩展 provider、切模型后等级变化及刷新失败。核对后台探测前后的默认设置和凭证状态，只投影需要的模型与健康字段。 [Pi 模型配置][pi-model-config] · [T3 auth][t3-auth] · [T3 版本副作用][t3-probe-versions] · [Zeron 模型 fixture][z-model-test]
4. **会话往返。** 两轮之间结束 Pi 和 Ice Code，重启时校验原生 ID、cwd 和上一轮上下文。覆盖新/空/缺失/损坏文件、扩展切换、worktree 路径不同、取消后冷恢复和同一会话并发。 [Pi 会话行为][pi-sessions] · [T3 路径采纳][t3-adopt] · [Zeron 原生 fixture][z-live]
5. **交互和权限。** 用受控扩展覆盖四种对话、空串、拒绝、关闭、timeout、重复答复、启动阻塞和无人值守。验证受保护的工具获准前未执行。若接 Ice MCP，再验收 grant 失效、连接重启和同名配置覆盖。 [Pi 对话协议][pi-ui] · [Pi 权限示例][pi-permission-example] · [Zeron timeout fixture][z-ui-test] · [Pi MCP 覆盖语义][pi-mcp-registration] · [Ice grant][ice-mcp]
6. **Windows/Linux 真机。** fake child 和真实 Pi 均覆盖正常关闭、卡住的 `abort`、Pi/宿主异常退出、launcher 先退出和管道被继承。Windows 覆盖直接入口、npm shim、带空格或非 ASCII 的路径、Git Bash、PowerShell。Linux 覆盖工具后代单独成组。确认直接子进程已 wait、相关后代消失、其他进程未被影响。可参考 Zeron 在隔离目录运行真实 Pi 和本地 mock provider 的方式，并复查 Codex 既有入口。 [Zeron live fixture][z-live] · [Zeron Windows Job][z-win-job] · [Zeron Linux 清理][z-owned] · [Pi Windows 支持][pi-windows]

## 尚需实测

- 当前环境的 `PATH` 未检出 Pi。本次核对源码、tag 和 npm 元数据。`1.6.1` 的 OAuth 过期/并发刷新、扩展或兼容端点目录、真实模型断流，以及 Windows/Linux 的工具进程回收均待运行验收。 [Pi 发布版][pi-release] · [Pi 凭证与目录][pi-auth] · [Pi shell 清理][pi-shell]
- 首发兼容范围、已 ACK 但会话文件尚未写入、前置扩展对话、手工压缩或 startup 卡住时的取消、强制终止后的 detached 后代是优先验证项。 [T3 stop][t3-stop] · [Zeron 兼容契约][z-protocol] · [Pi 绑定顺序][pi-rpc-bind] · [Pi teardown][pi-rpc-teardown]
- 若引入 Ice 工具审批扩展和 MCP 注册，仍需验证装载失败、同名覆盖、凭证重新授权与重启时的表现。ACP 桥的对话降级和 thought 转译已按源码核对，各 ACP 客户端呈现待实测。 [T3 审批 hook][t3-hook] · [Pi MCP 注册][pi-mcp-registration] · [ACP 对话源码][acp-dialogs] · [ACP thought 源码][acp-thinking]

[pi-release]: https://github.com/earendil-works/pi/releases/tag/v1.6.1
[pi-repo]: https://github.com/earendil-works/pi/tree/v1.6.1#readme
[pi-redirect]: https://api.github.com/repos/badlogic/pi-mono
[npm-pi]: https://registry.npmjs.org/@earendil-works%2fpi-coding-agent
[npm-core]: https://registry.npmjs.org/@earendil-works%2fpi-agent-core/1.6.1
[npm-ai]: https://registry.npmjs.org/@earendil-works%2fpi-ai/1.6.1
[npm-old]: https://registry.npmjs.org/@mariozechner%2fpi-coding-agent/latest
[pi-cli-integration]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/docs/cli-integration.md
[pi-cli]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/docs/cli.md#L55-L109
[pi-resources]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/docs/cli.md#L188-L219
[pi-offline]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/docs/cli.md#L239-L250
[pi-env]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/docs/environment-variables.md#L75-L103
[pi-config]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/docs/configuration.md
[pi-windows]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/docs/windows.md
[pi-auth]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/docs/providers.md
[pi-auth-cli]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/docs/cli.md#L305-L339
[pi-auth-check]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/src/cli/auth-check.ts#L22-L72
[pi-auth-storage]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/src/core/auth-storage.ts#L443-L495
[pi-model-config]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/docs/models-configuration.md#L9-L87
[pi-availability]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/src/core/model-runtime.ts#L334-L370
[pi-rpc]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/docs/rpc.md#L1-L89
[pi-rpc-example]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/examples/rpc-client.ts#L15-L35
[pi-rpc-model]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/src/modes/rpc/rpc-mode.ts#L466-L531
[pi-rpc-commands]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/src/modes/rpc/rpc-mode.ts#L689-L719
[pi-rpc-prompt]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/src/modes/rpc/rpc-mode.ts#L400-L454
[pi-rpc-state]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/docs/rpc-commands.md#get_state
[pi-rpc-tree]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/src/modes/rpc/rpc-mode.ts#L621-L682
[pi-rpc-stats]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/src/modes/rpc/rpc-mode.ts#L579-L614
[pi-rpc-bind]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/src/modes/rpc/rpc-mode.ts#L324-L399
[pi-rpc-input]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/src/modes/rpc/rpc-mode.ts#L759-L833
[pi-rpc-shutdown]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/docs/rpc.md#L91-L97
[pi-rpc-teardown]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/src/modes/rpc/rpc-mode.ts#L729-L747
[pi-commands]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/docs/rpc-commands.md
[pi-events]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/docs/json.md#L31-L196
[pi-edit]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/src/core/tools/edit.ts#L29-L72
[pi-ui]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/docs/rpc-extension-ui.md
[pi-dialog-impl]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/src/modes/rpc/rpc-mode.ts#L95-L155
[pi-sdk]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/docs/sdk.md
[pi-sessions]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/docs/sessions.md#L5-L68
[pi-session-format]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/docs/session-format.md#L1-L35
[pi-switch]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/src/core/agent-session-runtime.ts#L215-L238
[pi-security]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/docs/security.md#L1-L82
[pi-permission-example]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/examples/extensions/permission-gate.ts#L13-L30
[pi-mcp]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/docs/mcp.md#L30-L82
[pi-mcp-registration]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/docs/mcp.md#L252-L274
[pi-child-io]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/src/utils/child-process.ts#L38-L49
[pi-shell]: https://github.com/earendil-works/pi/blob/v1.6.1/packages/coding-agent/src/core/tools/bash.ts#L129-L195
[acp-registry]: https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json
[acp-prereq]: https://github.com/svkozak/pi-acp/blob/v0.0.35/README.md#L36-L46
[acp-limits]: https://github.com/svkozak/pi-acp/blob/v0.0.35/README.md#L194-L204
[acp-spawn]: https://github.com/svkozak/pi-acp/blob/v0.0.35/src/pi-rpc/process.ts#L154-L171
[acp-agent]: https://github.com/svkozak/pi-acp/blob/v0.0.35/src/acp/agent.ts#L180-L291
[acp-dialogs]: https://github.com/svkozak/pi-acp/blob/v0.0.35/src/acp/session.ts#L977-L1072
[acp-thinking]: https://github.com/svkozak/pi-acp/blob/v0.0.35/src/acp/session.ts#L648-L665
[t3-rev]: https://github.com/pingdotgg/t3code/commit/024dba275d9e5ade1b29a0a240c5f8661cdbdb51
[t3-driver]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/driver.ts:44
[t3-instance]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/driver.ts:77
[t3-version]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/provider/model-manifest.json:105
[t3-settings]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/settings.ts:11
[t3-launch]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/adapter.ts:495
[t3-args]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/mcpInjection.ts:103
[t3-offline]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/mcpInjection.ts:249
[t3-discovery]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/status.ts:188
[t3-auth]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/status.ts:354
[t3-probe-versions]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/status.ts:538
[t3-slug]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/rpc.ts:61
[t3-select]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/adapter.ts:3230
[t3-model-cap]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/modelCapabilities.ts:67
[t3-resume]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/adapter.ts:3082
[t3-adopt]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/adapter.ts:2189
[t3-handoff]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/adapter.ts:3049
[t3-frame]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/rpc.ts:114
[t3-settle]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/adapter.ts:2564
[t3-handled]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/adapter.ts:2665
[t3-events]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/adapter.ts:2329
[t3-output]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/adapter.ts:1356
[t3-attachments]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/adapter.ts:3322
[t3-hook]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/mcpExtensionSource.ts:343
[t3-modes]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/status.ts:59
[t3-ui]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/adapter.ts:1804
[t3-ask-special]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/adapter.ts:4445
[t3-ui-answer]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/adapter.ts:4507
[t3-before-ack]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/adapter.ts:3506
[t3-stop]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/adapter.ts:3666
[t3-scope]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/shared/src/AgentScope.ts:92
[t3-signals]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/rpc.ts:192
[z-rev]: https://github.com/zeronsh/zeron/commit/b2ee6d1b9087a0e48d81033f9c77873684436fe8
[z-protocol]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/pi/PROTOCOL.md:1
[z-launch]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/pi/mod.rs:143
[z-binary]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/pi/mod.rs:94
[z-probe]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/pi/mod.rs:118
[z-catalog]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/pi/catalog.rs:16
[z-catalog-cache]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/pi/mod.rs:329
[z-resume]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/pi/mod.rs:715
[z-session-store]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/pi/sessions.rs:93
[z-transport]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/pi/rpc.rs:52
[z-transport-test]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/pi/rpc.rs:242
[z-events]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/pi/normalize.rs:30
[z-attachments]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/pi/mod.rs:1160
[z-ui]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/pi/ui.rs:16
[z-ui-test]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/pi/ui.rs:119
[z-query]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/pi/mod.rs:220
[z-mcp]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/pi/mcp.rs:45
[z-interrupt]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/pi/mod.rs:865
[z-shim]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/process/windows/command.rs:212
[z-win-job]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/process/windows/mod.rs:220
[z-win-limit]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/windows_process.rs:136
[z-owned]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/process/owned.rs:55
[z-live]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/tests/pi_live.rs:49
[z-model-test]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/tests/pi_rpc.rs:332
[ice-provider]: E:/RUST_WORKSPACE/t3coder/crates/server/src/provider.rs:16
[ice-events]: E:/RUST_WORKSPACE/t3coder/crates/server/src/provider.rs:95
[ice-init]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration.rs:204
[ice-catalog]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration.rs:65
[ice-refresh]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration.rs:326
[ice-validate]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration.rs:397
[ice-execute]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration.rs:683
[ice-run]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration.rs:759
[ice-run-events]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration.rs:820
[ice-native-id]: E:/RUST_WORKSPACE/t3coder/crates/core/src/orchestration.rs:135
[ice-usage]: E:/RUST_WORKSPACE/t3coder/crates/core/src/orchestration.rs:238
[ice-activity]: E:/RUST_WORKSPACE/t3coder/crates/core/src/orchestration/conversation.rs:42
[ice-codex-open]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration/codex_sessions.rs:38
[ice-connection]: E:/RUST_WORKSPACE/t3coder/crates/server/src/provider/codex/connection.rs:79
[ice-close]: E:/RUST_WORKSPACE/t3coder/crates/server/src/provider/codex/connection.rs:285
[ice-command]: E:/RUST_WORKSPACE/t3coder/crates/server/src/provider/codex/command/windows.rs:75
[ice-job]: E:/RUST_WORKSPACE/t3coder/crates/server/src/provider/codex/process_tree.rs:17
[ice-unix]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration/title/codex/unix.rs:7
[ice-mcp]: E:/RUST_WORKSPACE/t3coder/crates/server/src/mcp.rs:98
[ice-projection]: E:/RUST_WORKSPACE/t3coder/crates/server/src/rpc/projection.rs:8
[ice-desktop-provider]: E:/RUST_WORKSPACE/t3coder/crates/desktop/src/app/backend.rs:95
[ice-permissions]: E:/RUST_WORKSPACE/t3coder/crates/desktop/src/app/workbench/composer/model_picker/permissions.rs:85
[ice-questions]: E:/RUST_WORKSPACE/t3coder/crates/desktop/src/app/workbench/composer/questions.rs:100
