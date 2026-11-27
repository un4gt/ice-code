# Ice Code 的 Claude Agent 接入调研

基线为 2026-11-27 读取的 Rust 工作树，HEAD 为 2573db5915c6a4797040388d7acd4c1cb63ff497，含未提交改动。参考仓库 T3 Code 为 024dba275d9e5ade1b29a0a240c5f8661cdbdb51，Zeron 为 b2ee6d1b9087a0e48d81033f9c77873684436fe8。T3 Code 当前锁定 TypeScript Agent SDK 0.3.321，录制工具的旧回放元数据仍标 0.2.111。协议 fixture 应按实际采集的 SDK 和 CLI 版本注明来源。 [T3 锁文件][t3-lock] · [T3 回放元数据][t3-replay] · [官方 0.3.321 包元数据][sdk-package]

## 选型

| 路径 | 结论与适用边界 | 依据 |
| --- | --- | --- |
| **TypeScript Agent SDK sidecar** | **Phase 2 采用此路径。** Rust 服务拥有进程、Ice 线程与权限策略，每个活动 Claude 会话持有流式 SDK Query，由小型 Node sidecar 承接 Claude SDK 与 CLI 的控制协议。沿用 T3 中有回放覆盖的流式队列、权限回调和恢复选项。交付需要 Node 运行时、固定的 SDK 版本及对应平台的可执行文件。 | [T3 查询创建与流][t3-runner] · [T3 回放处理][t3-replay-driver] · [SDK 子进程架构][sdk-hosting] · [官方安装说明][sdk-quickstart] |
| Rust 直接驱动 Claude CLI | 适合明确要求随用户安装的 Claude CLI 启动、且不能依赖 Node sidecar 的发行形态。公开接口覆盖 print 模式、双向 stream-json、回显和按 ID 恢复。实现 Zeron 同等的审批、探测和中断还需跟踪控制帧与 CLI 版本，包括它实测的 stdio 特殊值。独立适配器可在这些行为通过锁版测试后评估。 | [Claude CLI 参考][cli] · [Zeron 启动参数][z-launch] · [Zeron 控制帧][z-control] · [Anthropic Python SDK 控制协议入口][py-client] |
| Claude Agent ACP | 适合 Ice Code 确定接入多个 ACP agent、已有通用 ACP 客户端时。现在的适配器包是 @agentclientprotocol/claude-agent-acp，内部也是 Agent SDK。核心交互可以标准化，子代理、后台任务、权限模式及模型高级选项以协商能力和适配器版本为准。T3 已为 Claude 的 Agent/Task 和额外 session update 写了专门映射。 | [ACP 适配器 README][acp-adapter] · [ACP 初始化][acp-init] · [ACP 配置项][acp-config] · [T3 Claude ACP 扩展映射][t3-acp] · [Zeron ACP 恢复][z-acp] |

主路径采用公开的 query()、初始化结果、流式输入及权限回调。Node 与 Rust 之间使用 Ice 自己的版本化 stdio NDJSON，stdout 只用于协议帧，stderr 单独限长收集。握手返回协议版本、SDK 版本、实际 CLI 版本及能力。请求与回复按请求 ID 匹配，事件按会话代次和 Ice run 归属，批准请求可在流式读取期间获得回复。当前 Codex connection 的读写取消语义值得沿用，Claude 的编解码与 Codex app-server JSON-RPC 各自由适配器持有。 [SDK Query 接口][sdk-query] · [T3 独立等待批准][t3-approval] · [Ice 连接和读取契约][ice-provider] · [Ice Codex connection][ice-connection]

## 协议与验收

### 探测、模型与启动配置

| 项目 | 接入约定 | 可验收行为 |
| --- | --- | --- |
| 可执行文件与认证 | 默认用固定 SDK 版本配套的 native binary。允许显式 `pathToClaudeCodeExecutable`，按实际选中的 CLI 探测和运行。分别记录运行时缺失、版本不兼容、认证缺失、初始化失败和可用状态。CLI 独立探测可用 `--version`、`claude auth status` 的 JSON 与退出码。SDK 发行按 Anthropic 指定的 API key 或支持的云凭据接入，Claude.ai 登录或额度用于第三方产品需 Anthropic 事先批准。 | 缺 Node、缺平台可选依赖、用户覆盖路径失效、无凭据、有效配置得到不同结果。Windows 桌面启动时用含空格和中文的路径验证。认证来源与版本可展示，凭据值留在子进程环境。 [SDK 安装说明][sdk-quickstart] · [SDK 官方包平台依赖][sdk-package] · [CLI auth status][cli-auth] · [SDK 认证条款][sdk-auth] · [Ice Windows 命令发现][ice-command-win] |
| 无 prompt 探测 | 用不产出消息的流调用 `initializationResult()`，或读取 `supportedModels()` 与 `accountInfo()`。探测用 `persistSession: false`，禁用 hooks、普通 MCP 和 IDE 自动接入，设置超时并关闭 Query。管理策略可能约束 `strictMcpConfig`。初始化和认证配置成功仅代表本地握手，在线身份与模型可用性仍由实际推理请求验证。 | 记录 sidecar 无用户帧、无推理请求、无新会话文件，超时及进程提前退出都能完成清理。已配置 SessionStart hook 和 MCP 时，探测不会执行普通会话的启动副作用。 [T3 探测选项][t3-probe-options] · [T3 探测实现][t3-probe] · [Zeron initialize 探测][z-probe] · [SDK Query 接口][sdk-query] |
| 模型目录 | 以实际账户、可执行文件与配置范围的初始化结果为主，保留 SDK 返回的模型标识、显示名、默认值、effort 与 fast 等已声明能力。别名依据实例设置解析。短时缓存按实例、可执行文件版本、配置与网关身份隔离。缓存或静态候选标明来源，认证状态单独判定。 | 两个模型或两个账户的探测缓存互不污染。超时保留带标记的旧目录，模型或 effort 被拒绝时给出该选项的错误。覆盖默认别名、自定义模型 ID、网关目录变化和旧 CLI 缺少模型列表。 [T3 目录解析][t3-models] · [T3 模型选择编译][t3-model-opts] · [Zeron 目录与静态兜底][z-models] · [Claude 模型配置][model-config] · [SDK ModelInfo][sdk-model-info] |
| Query 启动 | 使用有效工作目录 cwd，按已授权根传 additionalDirectories。显式设置模型、effort、权限模式、工具集合和 settingSources。includePartialMessages: true，交互会话启用持久化。需要 Claude Code 指令时使用 systemPrompt 的 claude_code preset 与 append。项目、用户、本地 settings 和 MCP 的加载按实例配置处理。MCP grant 由 Ice 发放，密钥通过进程环境或协议数据传递。 | 检查不同工作根及项目 settings 下的可见工具、扩展目录和最终权限。探测与运行报告同一 CLI 版本。SDK 和 CLI 的可用组合进入测试矩阵，额外启动参数不能绕过已解析的运行策略。 [SDK Options][sdk-options] · [T3 选项与附加目录][t3-options] · [Zeron 命令环境与 MCP][z-command] · [Ice MCP grant 接入][ice-codex-sessions] |

直接 CLI 的参考启动形态是 `claude --print --input-format stream-json --output-format stream-json --verbose --include-partial-messages --replay-user-messages`，配置 `--model`、`--permission-mode` 和新建 `--session-id <UUID>` 或 `--resume <id>`。stdin 每行一个 UTF-8 JSON，输入普通 user 帧或控制帧。Zeron 发出 `type: "control_request"`，在 `request.subtype` 中指定 initialize 或 interrupt，通过 `control_response` 的 `response.request_id` 关联答复。收到 CLI 的 can_use_tool 时，批准和拒绝均通过 `response.subtype: "success"` 返回决定，未知请求返回 error。官方 CLI 文档列出的 `--permission-prompt-tool` 取值是完整 MCP 工具名，Zeron 的 stdio 特殊值及帧形状以所选版本的实际消息为准。 [CLI 旗标表][cli] · [Zeron launch_args][z-launch] · [Zeron initialize][z-probe] · [Zeron 帧编码][z-wire] · [Zeron 审批处理][z-approval]

若选择 ACP，先 initialize 商定协议版本、loadSession、promptCapabilities.image 和 MCP 能力。session/new 接收 cwd 与 MCP 配置，session/load 回放历史，支持 session/resume 的实例可仅恢复连接。session/prompt 收到 session/update 与最终 stopReason，权限以 session/request_permission 的 optionId 或 cancelled 答复，停止使用 session/cancel。模型和模式优先读取该实例实际提供的 configOptions。验收按协商结果禁用缺失能力，并覆盖加载回放、权限取消和无图像能力的实例。 [ACP 初始化][acp-init] · [ACP 会话][acp-session] · [ACP prompt 与取消][acp-prompt] · [ACP 权限][acp-permission] · [ACP 配置项][acp-config]

### 长会话与恢复

- **进程内多轮。** 给 Query 提供可持续产出 SDKUserMessage 的异步输入，或使用已验证的 streamInput()。常规输入等前一轮的 result 后再发送，输入流在两轮之间保持打开。Ice 为 prompt 分配消息 ID，映射到 provider prompt UUID。写入队列、CLI 回显、run 完成分别记状态，避免把已写入当成已执行。SDK 支持的实时 steer 独立宣告，后续输入可沿用现有排队。验收同一 native session 连续两轮、保留历史、每轮恰好一次终态，重复 UI 请求只提交一次。 [流式输入与 result][sdk-input] · [T3 Prompt Queue][t3-queue] · [T3 回显归属][t3-echo] · [Ice 幂等测试][ice-recover-test]
- **跨进程恢复。** 把 Ice thread ID、run ID、provider instance、native session UUID 分开。新会话可按 T3 用预分配 UUID 设置 sessionId，收到 system/init 或 result 后确认并记录实际 ID。早于第一帧的中断可能只留下预分配值，恢复要识别未确认或找不到 transcript。恢复用确切的 resume ID，按原实例的配置目录和工作环境解析。新版 CLI 会跨工作目录查找 transcript，继续沿用实际 worktree 的 cwd 可保住工具和配置语义。验收重启 Ice、空闲回收及关闭后重开，第二次 prompt 仍读取前轮上下文。删除会话文件或切换配置目录时给出明确错误，保留原绑定和用户恢复选择。 [T3 sessionId 与 resume][t3-identity] · [T3 从 init 认领 ID][t3-init-id] · [官方会话存储与恢复][sdk-sessions] · [Ice Thread 和 Run][ice-core-session]
- **生命周期。** resume 依赖可访问的持久 transcript，常规 chat 使用 persistSession 默认值 true。允许空闲回收并用 native ID 恢复。绑定以实例、配置与有效工作目录为范围，配置变化需先验证是否安全复用。复用热 Query 时，在下一条 prompt 提交前重新绑定 Ice 的当轮 MCP grant，可验证 `setMcpServers()` 与 grant initialize，无法重绑时先关闭并按原 ID 恢复。对特定消息回退的 resumeSessionAt 和 forkSession 需要独立验证包含工具调用的边界。当前 run 投影收到 TurnFinished 就返回，后台 task 完成、compact_boundary 和自动唤醒各按来源归属。验收正在运行时排队两条、两轮之间收到后台帧、恢复遇到旧进程迟到帧。每条输出只记到所属 run。 [SDK 会话选项][sdk-options] · [T3 MCP 重新注册][t3-mcp] · [Ice grant initialize][ice-codex-sessions] · [T3 中断恢复游标][t3-resume-cursor] · [T3 后台唤醒回放][t3-bg] · [Zeron 后台任务与 result 归一化][z-events] · [Ice TurnFinished][ice-run-tail]

### 流式输出

SDK 回调带来的批准与 SDKMessage 流并行。Rust 侧优先复用 TextDelta、TextCompleted、Activity、ActivityDelta、Usage、ApprovalRequested、Questions 和 TurnFinished。边界上的 frame ID 和消息 ID 是不同概念。T3 检查 prompt UUID、结果的 origin 以及 parent_tool_use_id。Zeron 在 Normalizer 中分开处理根会话、子代理和任务通知。 [SDK 流式输出][sdk-output] · [Ice ProviderEvent][ice-event] · [T3 回显与 turn 归属][t3-echo] · [Zeron Normalizer][z-events]

| SDK 帧或状况 | 投影规则与验收 |
| --- | --- |
| system/init、compact_boundary、task_* | init 确认 session ID、能力和可见模型信息。compact_boundary 作为上下文状态或活动。task_started、task_progress、task_notification 以 task ID、tool use ID 和父会话归属。普通后台命令保留为工具活动，子代理完成更新对应子代理。验收这些帧插入结束和下一次输入之间时，根 run 状态不被改写。 [SDK Message 定义][sdk-system] · [SDK 流式输出][sdk-output] · [Zeron 任务归一化][z-events] · [T3 后台回放][t3-bg] |
| stream_event 与 assistant | content_block_delta 的 text_delta 用于即时文本，按消息与 block 位置累积，assistant 的完整块用同一 item ID 收口。缺 partial 时仍展示完整文本。工具参数的 input_json_delta 先累积，完整调用与 tool_result 按 tool_use_id 关联。可展示已提供的 thinking 摘要。子代理完整消息按 parent_tool_use_id 分流，partial 子代理输出只在实际能力支持时接纳。验收重复完整帧和多块多轮时无重复文字，工具活动有开始和结束，缺 stream_event 时仍有答案。 [SDK partial 与工具参数][sdk-output] · [T3 assistant 文本与结果][t3-assistant] · [Zeron Normalizer][z-events] · [Ice 事件投影][ice-run-project] |
| user / result / EOF | 识别 prompt 回显和 user 中的 tool_result。result 的 subtype、is_error、errors 与停止状态共同决定终态，最终文本用于缺完整 assistant 文本时的补全。按每轮 usage 对齐 Ice 计量语义，避免将累计值再累加。EOF 前没有终态或已接受的停止时按异常退出处理。已结算的结果优先于迟到的停止或退出事件。验收 success 携带 is_error、预算上限、API 错误、取消与 result 竞态、EOF 前 stderr 诊断，每个 run 只结算一次。 [SDK Result 结构][sdk-result] · [Anthropic Python SDK 错误分类][py-error] · [Zeron result 映射][z-result] · [Ice usage 投影][ice-usage] |

### 权限、批准与结构化提问

- **按实际约束映射模式。** Ice Supervised 对应 SDK default 并把需批准的动作送入用户回调，额外用 ask 规则或 hook 保持产品承诺。AutoAcceptEdits 仅在验证编辑范围及工作区内外行为后对应 acceptEdits。Auto 取决于该账户和模型的能力。FullAccess 才可请求 bypassPermissions 并显式设置 allowDangerouslySkipPermissions。Plan 作为独立交互模式，审批后切换的权限仍由 Ice 所选策略决定。权限模式、沙箱能力与 Job Object 进程回收是独立约束。原生 Windows 和 WSL 的 Claude Code 沙箱能力以官方安装表为准。 [Ice 权限选项][ice-permissions] · [SDK 权限模式与优先级][sdk-permissions] · [SDK Options][sdk-options] · [Claude Windows 安装矩阵][claude-setup] · [Microsoft Job Objects][win-job]
- **明确回调边界。** hooks、deny/ask 规则、权限模式及 allow 规则会先于 canUseTool 决策。禁止项放到适当的规则或 hook，待询动作通过明确的 ask/确认设置。只有确实应自动放行的工具才预放行。Sidecar 将工具名、参数、toolUseID 和请求关联标识交给 Rust，Ice 用当前 run 内的 UUID 投影批准卡。批准返回 allow 和原始 updatedInput，拒绝返回 deny 和原因。每项响应只结算一次，abort、关闭、迟到或重复批准要清掉对应 waiter。 [SDK 权限评估顺序][sdk-permissions] · [SDK 用户输入与 tool result][sdk-user-input] · [T3 批准等待与清理][t3-approval] · [Ice 批准与问答事件][ice-run-tail]
- **问答和计划。** AskUserQuestion 映射到现有 Questions 与 answer_questions()，展现选项、自由输入和多选。SDK 返回 updatedInput 时保留 questions，answers 以原问题文本作为键。ExitPlanMode 单独呈现批准，成功后切到 Ice 选定的模式，记录版本支持的机制。需要 onUserDialog 或 MCP elicitation 时按声明能力接线，同一次交互只创建一张卡。验收两个并行请求正确关联、命令批准与拒绝、问题多选/取消、计划接受/拒绝、等待批准时停止。拒绝后工具不执行，取消后 UI 不留下悬挂卡。 [SDK AskUserQuestion 响应][sdk-answers] · [T3 用户对话和 elicitation][t3-dialog] · [Zeron 控制请求及问答][z-approval] · [Zeron ExitPlanMode 响应][z-plan] · [Ice RunControl][ice-controls]

### 图片输入

在同一 SDKUserMessage 的 message.content 数组发送 text 和 image，图片 source 使用 type: base64、media_type 和纯 Base64 data。首轮和后续轮走同一编码路径。Zeron 直接 CLI 的用户帧已用相同结构，且其 steer 帧也可带图。Ice 已将原始文件放进附件目录并保留 AttachmentKind，FileInput 只带 path 和 image，桌面 stage 的 MIME 当前为 None。基于文件内容确认支持的 MIME，使用原图，预览图仅供 UI。沿用桌面导入每条消息 8 个文件与单文件 16 MiB 的限制，SDK 发送前还须控制 Base64 膨胀后的总帧和服务端请求大小。 [SDK 图片输入示例][sdk-image] · [Zeron 图像帧][z-image] · [Ice 附件 staging][ice-attachments] · [Ice file_inputs][ice-fileinput] · [Claude Vision 限制][vision]

验收 PNG、JPEG、GIF、WebP 中受支持样例的 MIME 与原始字节、纯图和带文字的多图、续轮图片、Unicode/空格路径。损坏图片、扩展名与实际内容不符、普通文件和超过总上限要得到相应行为。保留普通文件已有的引用语义，格式不可用时给出明确提示。录制的协议样本使用无敏感内容的小图。 [SDK 图片块][sdk-image] · [Zeron MIME 约定][z-image] · [Ice 附件类型][ice-attachment-type] · [Claude Vision 限制][vision]

### 停止与进程回收

| 层次 | 协议及可测试验收 |
| --- | --- |
| 当前轮停止 | 流式 Query 的 interrupt() 用于先请求中断，支持 interrupt_receipt_v1 时可以识别待处理消息。拒绝或取消该轮未决的批准及问题，继续读流直到当前轮终态或绝对超时。保留已收到的部分回复，保证被取消的 prompt 不在下一轮被重新执行。验收启动握手中停止、未确认 prompt、流式输出中停止、工具执行中和批准等待中停止、重复点击及终态竞态。 [SDK interrupt][sdk-query] · [T3 停止后重启回放][t3-interrupt-restart] · [Zeron interrupt 帧][z-interrupt] · [Ice 停止分支][ice-run-stop] |
| 运行时退出 | 服务关闭、归档、空闲回收、握手失败或中断超时关闭输入队列并 close()/abort，Rust 持有子进程句柄并等待退出。持续读取 stdout、stderr，诊断保留有限尾部与退出码。宽限超时终止整棵树，再 wait 直接子进程并回收读写任务；启动失败与取消途中使用同一保障。验收故意堵满 stderr、断开消费者、SDK 卡死、正常 result 后 MCP 仍存活，均能在限定时段完成退出。 [SDK close][sdk-query] · [T3 等待已启动 CLI 退出][t3-await-exit] · [Zeron 运行清理][z-run-cleanup] · [Rust Child][rust-child] |
| Windows 原生 | 用由 Rust 持有且不可继承的 Job Object 覆盖 Node sidecar、CLI 与后代。为崩溃退出设置 JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE，在可执行用户代码前完成 Job 归属，覆盖现有 spawn 后再 attach 的窗口。可在现有 ProcessTree 基础上验证创建时挂载。脚本入口优先解析为可执行文件或 Node + 脚本路径。验收普通退出、Ice 进程被终止、CLI 立即派生 MCP、Job 分配失败及受宿主 Job 限制时，所持进程全部退出或返回可诊断错误。 [Ice ProcessTree][ice-process-tree] · [Zeron Windows 创建时挂载][z-process-win] · [Microsoft Job Objects][win-job] · [Claude 安装选项][claude-setup] |
| Linux | Rust 持有独立进程组或可用的专用 cgroup/scope。发送 SIGTERM，再按总截止时间 SIGKILL，最后 wait。使用 SDK 自定义 spawn 时确保 CLI 新建的组仍在宿主可回收范围。用 cgroup/scope 覆盖主动 setsid 的后代。带 PID 与启动时间验证的后代追踪可作降级，须考虑两次采样之间已脱离父进程的情况。父进程崩溃路径可参考 T3 pipe EOF watcher。验收同组孙进程、setsid 后代、父进程异常退出、PID 复用和两条并发会话的隔离。 [Zeron process_group 和 shutdown][z-process-linux] · [T3 process group watcher][t3-process-group] · [T3 后代 PID 与启动时间][t3-descendants] · [T3 独立 scope][t3-scope] |

## 当前 Rust 服务的接入缺口

| 边界 | 可直接复用与需要补齐的部分 | 证据 |
| --- | --- | --- |
| Provider 与连接 | Provider: Send 已统一 open_thread、start_turn、steer_turn、interrupt_turn、审批/问答和 next_event。provider.rs 目前只注册 Codex，进程连接、关闭和目录探测仍在具体实现。Job 只带模型名，execute 固定 run_codex。需要从已解析的 ModelSelection.instance_id 分派，在连接时带上 cwd、配置和运行策略，统一启动与释放的责任。 | [Provider trait][ice-provider] · [Orchestration 字段与 Job][ice-controls] · [execute][ice-execute] · [run_codex 与连接][ice-codex-sessions] |
| 目录与入口 | 单个 watch<ProviderCatalog>、单一 30 秒探测缓存、Codex 专用 validate_model，RPC 返回硬编码的 Codex 行。Iced picker 和设置每次消费一份目录，MCP target 拒绝非 Codex driver。需要同一按实例索引的目录驱动会话建立、设置、模型选项和 MCP 目标解析，保留存量 codex 实例标识。 | [refresh_catalog][ice-catalog] · [模型与选项校验][ice-validation] · [Local Session::providers][ice-local] · [RPC provider 投影][ice-rpc] · [Iced picker][ice-picker] · [Iced 设置][ice-settings] · [MCP target][ice-mcp-target] |
| 持久会话与租约 | Thread.native_id 和 Run 的 provider ID 可承接恢复，现有恢复与去重测试可复用。Rust 在 start_turn 前持久化 native_id，Resume 只含 thread_id。需处理 Claude 初始 ID 确认、实例绑定与配置变更。idle_codex 内的 detach、MCP 重新授权和 reattach 是 Codex 实现细节。Claude 走自身 Query 的 MCP 配置，优先复用 Ice 的 grant 生命周期和绝对超时。 | [Thread/Run][ice-core-session] · [原生 ID 持久化][ice-run-open] · [恢复测试][ice-recover-test] · [Codex 空闲复用][ice-codex-sessions] · [T3 setMcpServers][t3-mcp] |
| 输出、输入与进程 | 通用 run 循环已能投影 delta、活动、批准、问答、用量与终态。当前停止错误使用 Codex 文案，局部活动字节上限来自 Codex 模块，next_event 等待按帧重置超时。需要 provider 中立的终态和总截止时间，附件 MIME 可复用 staging 的数据路径。Windows Job 回收目前依赖 Drop 中 TerminateJobObject，普通 Linux Codex command 只管理直接 child。 | [run 开始与停止][ice-run-stop] · [run 投影][ice-run-project] · [附件形态][ice-fileinput] · [Codex 连接关闭][ice-close] · [Codex 普通命令][ice-command] · [ProcessTree][ice-process-tree] |
| 编排扩展 | Title、side chat 和 MCP target 依赖 Codex 语义。首批 Claude 对话需要普通 run、批准、问答与停止。标题生成、只读 side chat、native fork 与后台子代理通过明确的 provider 能力分别接入。特别是只读 side chat 的工作区约束需要单独验证。 | [标题模块][ice-title] · [side chat 固定策略][ice-side-chat] · [MCP target][ice-mcp-target] · [T3 SDK fork][t3-fork] · [T3 后台任务回放][t3-bg] |

## 后续开发 worktree 的边界

| Worktree | 负责模块与交接 |
| --- | --- |
| **共享 provider 与编排** | 收口 crates/server/src/provider.rs、orchestration.rs 和 provider 目录/实例解析，保留既有 Provider trait 与投影。最小共识包含实例/driver ID、探测快照与模型能力、会话建立与释放、可确认的 native session ID、run/消息/请求 ID 归属和终态。Job 保存解析后的实例与 workspace，恢复校验原绑定，旧数据中的 codex 值兼容。共享层只统一调用方拥有的逻辑。 [Provider trait][ice-provider] · [Job 与目录][ice-controls] · [通用 run][ice-run-open] · [旧数据回归][ice-recover-test] |
| **Claude 适配器与 sidecar** | 建议 crate 内使用 provider/claude.rs 和同名子目录收纳选项/探测、会话、事件与权限映射。Sidecar 限定在本适配器模块的包与发布边界。入口对齐上游共识，复用已有 FileInput、ProviderEvent 和 RunControl，只有缺少 session 确认、能力或取消语义时才扩公共接口。交付同一协议的 fixtures 及带锁版信息的实机结果。 [Ice Provider][ice-provider] · [T3 Query runner][t3-runner] · [T3 双向回放校验][t3-replay-driver] · [Zeron Claude 启动][z-launch] |
| **进程宿主** | 把现有 connection 持有 child、ProcessTree、隐藏窗口及路径解析中确实共用的部分放在 server 私有模块。不同 provider 自己组成启动参数及 wire，宿主接收可执行文件、args、cwd、env 与退出诊断，拥有 close/wait/kill 的状态。先用无凭据进程树夹具验证 Windows/Linux，再由 Claude adapter 使用。 [Ice command][ice-command] · [Ice ProcessTree][ice-process-tree] · [Ice connection][ice-connection] · [Zeron 进程归属][z-process-linux] |
| **Iced 和 RPC 消费** | 消费共享目录及能力，按 thread.model.instance_id 取目录，用已存在的 composer、上传、批准卡与流式投影交互。负责模型/模式选择、不可用原因和对应能力开关，复用原有提交、排队和停止入口。RPC provider 列表投影和 MCP target 接口与共享 worktree 约定，避免在两条分支同时改变 schema。 [Iced picker][ice-picker] · [Iced 设置][ice-settings] · [RPC provider 投影][ice-rpc] · [MCP target][ice-mcp-target] |

接口验收从已有入口提交 prompt，依次观察实例选择、持久 native ID、图片、文本和工具事件、批准或结构化答复、停止与重新启动。离线 fixture 覆盖异常帧、重复事件、EOF、配置与会话变化，真实 smoke 覆盖官方 SDK/CLI 配套版本及一个外部 CLI 覆盖版本。Codex 既有模型选择与旧会话恢复用现有编排测试回归。 [Ice 恢复回归][ice-recover-test] · [Ice 实机 MCP 测试入口][ice-mcp-tests] · [T3 SDK replay 测试][t3-replay-driver] · [Zeron CLI 测试][z-claude-test]

## 证据缺口

- 本次证据来自源码、公开协议及发行包元数据。Windows/Linux 打包安装、实际 CLI/SDK 版本识别、付费模型和认证能力需在选定的实例实机补证。独立验证默认配套 CLI 和显式路径覆盖，尤其是 Windows 图形程序的启动环境、官方可选依赖和 BYO 凭据路径。 [SDK 官方包][sdk-package] · [官方安装说明][sdk-quickstart] · [认证文档][sdk-auth] · [Ice Windows 解析][ice-command-win]
- 长 Query 在断点附近的表现仍需用 Ice 的生命周期重放。优先采集第一条用户帧送达前后中断、持久恢复时的 prompt 回显和后台任务交叉、MCP grant 更新后的首轮、图片与批准同时出现的样本。T3 fixture 的录制版本与当前依赖不同，Zeron 各控制帧注释对应各自的 CLI 实测版本。 [T3 录制版本][t3-replay] · [T3 依赖锁][t3-lock] · [T3 stop/restart fixture][t3-interrupt-restart] · [Zeron 控制帧版本][z-wire]
- 进程树保证需在系统级夹具验证。Windows 关注挂载时机、服务异常退出和宿主 Job，Linux 关注 setsid 后代、scope 不可用和异常退出。原生权限模式、工作区外访问和 WSL 运行的权限投影也需独立观察。 [当前 Job 实现][ice-process-tree] · [Zeron Windows 和 Unix 实现][z-process-win] · [T3 后代回收][t3-descendants] · [Claude Windows 平台说明][claude-setup] · [SDK 权限评估][sdk-permissions]

[cli]: https://code.claude.com/docs/en/cli-reference#cli-flags
[cli-auth]: https://code.claude.com/docs/en/cli-reference#cli-commands
[claude-setup]: https://code.claude.com/docs/en/setup#set-up-on-windows
[model-config]: https://code.claude.com/docs/en/model-config
[sdk-package]: https://registry.npmjs.org/@anthropic-ai%2fclaude-agent-sdk/0.3.321
[sdk-quickstart]: https://code.claude.com/docs/en/agent-sdk/quickstart
[sdk-hosting]: https://code.claude.com/docs/en/agent-sdk/hosting#the-subprocess-model
[sdk-auth]: https://code.claude.com/docs/en/agent-sdk/authentication
[sdk-options]: https://code.claude.com/docs/en/agent-sdk/typescript#options
[sdk-query]: https://code.claude.com/docs/en/agent-sdk/typescript#query-object
[sdk-model-info]: https://code.claude.com/docs/en/agent-sdk/typescript#modelinfo
[sdk-system]: https://code.claude.com/docs/en/agent-sdk/typescript#sdksystemmessage
[sdk-result]: https://code.claude.com/docs/en/agent-sdk/typescript#sdkresultmessage
[sdk-input]: https://code.claude.com/docs/en/agent-sdk/streaming-vs-single-mode
[sdk-image]: https://code.claude.com/docs/en/agent-sdk/streaming-vs-single-mode#send-a-follow-up-with-an-image
[sdk-output]: https://code.claude.com/docs/en/agent-sdk/streaming-output
[sdk-sessions]: https://code.claude.com/docs/en/agent-sdk/sessions#resume-by-id
[sdk-permissions]: https://code.claude.com/docs/en/agent-sdk/permissions#how-permissions-are-evaluated
[sdk-user-input]: https://code.claude.com/docs/en/agent-sdk/user-input
[sdk-answers]: https://code.claude.com/docs/en/agent-sdk/user-input#handle-clarifying-questions
[vision]: https://platform.claude.com/docs/en/build-with-claude/vision
[py-client]: https://github.com/anthropics/claude-agent-sdk-python/blob/6c1b03f920981a5e93efae884a31fadbfabb9418/src/claude_agent_sdk/_internal/client.py#L88-L148
[py-error]: https://github.com/anthropics/claude-agent-sdk-python/blob/6c1b03f920981a5e93efae884a31fadbfabb9418/src/claude_agent_sdk/_internal/query.py#L90
[acp-adapter]: https://github.com/agentclientprotocol/claude-agent-acp
[acp-init]: https://agentclientprotocol.com/protocol/v1/initialization
[acp-session]: https://agentclientprotocol.com/protocol/v1/session-setup
[acp-prompt]: https://agentclientprotocol.com/protocol/v1/prompt-turn
[acp-permission]: https://agentclientprotocol.com/protocol/v1/tool-calls
[acp-config]: https://agentclientprotocol.com/protocol/v1/session-config-options
[win-job]: https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects
[rust-child]: https://doc.rust-lang.org/std/process/struct.Child.html

[t3-lock]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/pnpm-lock.yaml:2838
[t3-replay]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.testkit.ts:2791
[t3-replay-driver]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.testkit.ts:527
[t3-probe-options]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/provider/ClaudeProvider.ts:271
[t3-probe]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/provider/ClaudeProvider.ts:488
[t3-models]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/provider/ClaudeModelCatalog.ts
[t3-model-opts]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/claudeModelOptions.ts:32
[t3-acp]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-acp-registry/src/server/claudeAcp.ts:34
[t3-runner]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts:1689
[t3-options]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts:2425
[t3-identity]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts:2369
[t3-init-id]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts:2054
[t3-queue]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts:1844
[t3-resume-cursor]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts:1373
[t3-echo]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts:4776
[t3-approval]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts:12835
[t3-dialog]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts:12864
[t3-assistant]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts:2770
[t3-mcp]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts:1718
[t3-await-exit]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts:1755
[t3-process-group]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts:419
[t3-descendants]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts:1527
[t3-scope]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts:1599
[t3-fork]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts:2073
[t3-bg]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/orchestration-v2/testkit/fixtures/claude_background_wake_before_queued_prompt/claude_transcript.ndjson
[t3-interrupt-restart]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/orchestration-v2/testkit/fixtures/turn_interrupt_restart/claude_output.ts:73

[z-launch]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/claude/mod.rs:570
[z-command]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/claude/mod.rs:636
[z-probe]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/claude/mod.rs:806
[z-models]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/claude/mod.rs:1087
[z-run-cleanup]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/claude/mod.rs:2281
[z-approval]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/claude/mod.rs:2421
[z-wire]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/claude/wire.rs:597
[z-control]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/claude/wire.rs:665
[z-plan]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/claude/wire.rs:697
[z-image]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/claude/wire.rs:520
[z-interrupt]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/claude/wire.rs:643
[z-events]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/claude/normalize.rs:1017
[z-result]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/claude/normalize.rs:1587
[z-process-win]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/process/windows/mod.rs:1
[z-process-linux]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/process/owned.rs:64
[z-acp]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/src/acp/mod.rs:5143
[z-claude-test]: E:/RUST_WORKSPACE/t3coder/refrence/zeron/crates/harness/tests/claude.rs

[ice-provider]: E:/RUST_WORKSPACE/t3coder/crates/server/src/provider.rs:12
[ice-event]: E:/RUST_WORKSPACE/t3coder/crates/server/src/provider.rs:95
[ice-controls]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration.rs:65
[ice-core-session]: E:/RUST_WORKSPACE/t3coder/crates/core/src/orchestration.rs:135
[ice-catalog]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration.rs:326
[ice-validation]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration.rs:397
[ice-execute]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration.rs:683
[ice-run-open]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration.rs:759
[ice-run-stop]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration.rs:820
[ice-run-project]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration.rs:881
[ice-usage]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration.rs:922
[ice-run-tail]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration.rs:949
[ice-fileinput]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration.rs:1049
[ice-codex-sessions]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration/codex_sessions.rs:38
[ice-connection]: E:/RUST_WORKSPACE/t3coder/crates/server/src/provider/codex/connection.rs:79
[ice-close]: E:/RUST_WORKSPACE/t3coder/crates/server/src/provider/codex/connection.rs:285
[ice-command]: E:/RUST_WORKSPACE/t3coder/crates/server/src/provider/codex/command.rs:8
[ice-command-win]: E:/RUST_WORKSPACE/t3coder/crates/server/src/provider/codex/command/windows.rs:75
[ice-process-tree]: E:/RUST_WORKSPACE/t3coder/crates/server/src/provider/codex/process_tree.rs:17
[ice-local]: E:/RUST_WORKSPACE/t3coder/crates/server/src/local.rs:92
[ice-rpc]: E:/RUST_WORKSPACE/t3coder/crates/server/src/rpc/projection.rs:8
[ice-mcp-target]: E:/RUST_WORKSPACE/t3coder/crates/server/src/mcp/orchestrator.rs:293
[ice-title]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration/title.rs:11
[ice-side-chat]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration/side_chat.rs:24
[ice-picker]: E:/RUST_WORKSPACE/t3coder/crates/desktop/src/app/workbench/composer/model_picker.rs:49
[ice-permissions]: E:/RUST_WORKSPACE/t3coder/crates/desktop/src/app/workbench/composer/model_picker/permissions.rs:35
[ice-settings]: E:/RUST_WORKSPACE/t3coder/crates/desktop/src/app/settings.rs:389
[ice-attachments]: E:/RUST_WORKSPACE/t3coder/crates/server/src/local/attachments.rs:14
[ice-attachment-type]: E:/RUST_WORKSPACE/t3coder/crates/core/src/orchestration/conversation.rs:4
[ice-recover-test]: E:/RUST_WORKSPACE/t3coder/crates/core/tests/orchestration.rs:29
[ice-mcp-tests]: E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration/mcp_tests.rs:3
