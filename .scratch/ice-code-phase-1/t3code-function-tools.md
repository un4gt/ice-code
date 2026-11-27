# T3 Code 注入 Agent 的 MCP 工具

基于 `refrence/t3code` 的 `024dba275d9e5ade1b29a0a240c5f8661cdbdb51` 进行源码核对。Codex app-server 使用 T3 Code 自带的 HTTP MCP 服务。委派的注册名为 `delegate_task`，关联工具有 `orchestrator_capabilities`、`task_status`、`task_cancel`。线程工具包括 `t3_thread_launch`、`t3_thread_send`、`t3_thread_read` 和 `t3_thread_wait`。

## Codex app-server 的注入路径

1. `ProviderSessionManager.prepareMcpSession` 在准备 Provider 线程时签发或复用 MCP 凭据，按 T3 线程 ID 保存配置。凭据绑定环境、T3 线程、Provider 实例和 MCP 会话，配置里带 `endpoint` 与 `authorizationHeader`。 [prepareMcpSession](../../refrence/t3code/apps/server/src/orchestration-v2/ProviderSessionManager.ts#L586) · [McpSessionRegistry.issue](../../refrence/t3code/apps/server/src/mcp/McpSessionRegistry.ts#L121)
2. `CodexAdapterV2` 读取该配置，构造 `codexThreadRuntimeParams`，随 `thread/start`、`thread/resume`、`thread/fork` 发送给 app-server。Fork 查的是目标 T3 线程的凭据。两个 MCP server 名共用 URL 与 Bearer header，工具超时为 65 分钟。 [MCP 配置](../../refrence/t3code/apps/server/src/orchestration-v2/Adapters/CodexAdapterV2.ts#L1624) · [start](../../refrence/t3code/apps/server/src/orchestration-v2/Adapters/CodexAdapterV2.ts#L8150) · [resume](../../refrence/t3code/apps/server/src/orchestration-v2/Adapters/CodexAdapterV2.ts#L8194) · [fork](../../refrence/t3code/apps/server/src/orchestration-v2/Adapters/CodexAdapterV2.ts#L9256)

| Codex 配置键 | 工具范围 |
| --- | --- |
| `mcp_servers.t3-code` | 通用入口，`disabled_tools` 为 `t3_thread_wait`、`delegate_task`。 |
| `mcp_servers.t3-code-direct` | `enabled_tools` 只有 `t3_thread_wait`、`delegate_task`，`omit_tools_from` 为 `["code_mode", "deferred"]`。 |

拆成两项注册是为了让 Codex 直接发起需要等待的调用。Provider 事件里可见 `t3-code-direct.delegate_task` 和 `t3-code-direct.t3_thread_wait`。展示层统一识别普通和 direct 前缀。 [两项注册](../../refrence/t3code/apps/server/src/orchestration-v2/Adapters/CodexAdapterV2.ts#L1662) · [工具名解析](../../refrence/t3code/packages/shared/src/t3McpToolPresentation.ts#L457)

每次发 `turn/start` 时，适配器还可在 `additionalContext` 附上 T3 编排说明，包含何时委派、如何读取线程和如何处理 `next`。这段文字指导模型使用注册的 MCP 工具。 [追加上下文](../../refrence/t3code/apps/server/src/orchestration-v2/Adapters/CodexAdapterV2.ts#L915) · [buildCodexAdditionalContext](../../refrence/t3code/apps/server/src/provider/CodexDeveloperInstructions.ts#L41) · [编排说明](../../refrence/t3code/packages/provider-core/src/server/orchestrationInstructions.ts#L4)

## 服务端注册与调用权限

- `/mcp` 使用 HTTP MCP。认证中间件先按 Bearer 查 Provider 凭据，再尝试外部 MCP 客户端认证，把获得的 `McpInvocationScope` 传给工具。 `toolkits/*/tools.ts` 声明输入、输出和错误 schema，`handlers.ts` 声明访问检查和实际调用。 `toolkitRegistration` 统一注册并生成面向模型的精简输入 schema。 [HTTP 认证](../../refrence/t3code/apps/server/src/mcp/McpHttpServer.ts#L303) · [注册入口](../../refrence/t3code/apps/server/src/mcp/McpHttpServer.ts#L1248) · [HTTP transport](../../refrence/t3code/apps/server/src/mcp/McpHttpServer.ts#L1372)
- 委派、读取委派状态与取消需要线程会话。它们在外部 OAuth 客户端的列表中隐藏，实际调用也校验线程凭据。线程查询有面向外部客户端的注册项。修改状态须经过写入权限检查，目标线程的运行和交互模式受调用方上限约束。 [可见性注解](../../refrence/t3code/apps/server/src/mcp/toolkits/orchestrator/tools.ts#L89) · [委派 handler](../../refrence/t3code/apps/server/src/mcp/toolkits/orchestrator/handlers.ts#L23) · [写入检查](../../refrence/t3code/apps/server/src/mcp/McpToolAccess.ts#L121) · [模式检查](../../refrence/t3code/apps/server/src/mcp/McpToolAccess.ts#L204)
- `McpHttpServer` 在 `tools/list` 读取 `t3-tool-exposure: deferred` 时，会先列 `orchestrator_capabilities`、`delegate_task`、`task_status`、`tool_search`，再追加搜索加载项。普通列表隐藏 `tool_search`，并适用各工具的可见性条件。Codex 的双 server 配置另在客户端过滤具体工具。 [列表中间件](../../refrence/t3code/apps/server/src/mcp/McpHttpServer.ts#L1412) · [初始工具集](../../refrence/t3code/apps/server/src/mcp/McpToolExposure.ts#L4) · [请求头名称](../../refrence/t3code/packages/provider-core/src/server/mcpSession.ts#L8)
- `t3_background_wait` 依赖 Provider 的 `background-wait` 能力。环境链接工具受 Linked Environments 设置控制，预览和设备操作各自检查 `preview`、`device`，部分 PR 工具依赖项目的代码托管服务。 [可见性与能力](../../refrence/t3code/apps/server/src/mcp/McpInvocationContext.ts#L197) · [预览能力](../../refrence/t3code/apps/server/src/mcp/toolkits/preview/handlers.ts#L63) · [设备能力](../../refrence/t3code/apps/server/src/mcp/toolkits/device/handlers.ts#L87) · [PR 可见性](../../refrence/t3code/apps/server/src/mcp/toolkits/pullRequests/tools.ts#L655)

## 委派与顶层线程创建

| 工具 | 主要输入 | 返回与行为 | 源码 |
| --- | --- | --- | --- |
| `orchestrator_capabilities` | `search?`、`environmentId?` | 父线程继承的 Provider、模型和模式，支持的 Provider 实例、模型及选项、可否运行子任务与能力标志。 | [输入 schema](../../refrence/t3code/packages/contracts/src/orchestratorMcp.ts#L644) · [输出 schema](../../refrence/t3code/packages/contracts/src/orchestratorMcp.ts#L703) · [capabilities](../../refrence/t3code/apps/server/src/mcp/toolkits/orchestrator/handlers.ts#L16) |
| `delegate_task` | `task`，可选 `title`、`role`、`target`、`isolation`、`mode`、`timeoutMs`、`clientRequestId`、`runtimeMode`、`interactionMode`。 | `taskId`、`childThreadId` 或 `remoteChild`、`childRunId`、`status`、`workState`、`summary`、待处理问题/审批、`waitTimedOut` 与可能的 `next`。 | [输入 schema](../../refrence/t3code/packages/contracts/src/orchestratorMcp.ts#L171) · [输出 schema](../../refrence/t3code/packages/contracts/src/orchestratorMcp.ts#L217) · [delegateTask](../../refrence/t3code/apps/server/src/mcp/toolkits/orchestrator/handlers.ts#L23) |
| `task_status` | `taskId` | 与 `delegate_task` 同型。读取可交付的终态结果时记录确认。 | [输入 schema](../../refrence/t3code/packages/contracts/src/orchestratorMcp.ts#L260) · [taskStatus](../../refrence/t3code/apps/server/src/mcp/toolkits/orchestrator/handlers.ts#L30) · [确认交付](../../refrence/t3code/apps/server/src/mcp/OrchestratorMcpService.ts#L2034) |
| `task_cancel` | `taskId`，可选 `reason`、`clientRequestId` | `{taskId, status}`，状态可为 `cancel_requested` 或任务终态。 | [输入与输出 schema](../../refrence/t3code/packages/contracts/src/orchestratorMcp.ts#L265) · [cancelTask](../../refrence/t3code/apps/server/src/mcp/toolkits/orchestrator/handlers.ts#L37) |
| `create_threads` | `threads`（1–20 个），每项可含 `prompt`、`title`、`target` 和运行模式，可选 `clientRequestId`。 | 一组顶层线程的 `threadId`、`runId`、`status`、模型和链接。 | [输入 schema](../../refrence/t3code/packages/contracts/src/orchestratorMcp.ts#L278) · [输出 schema](../../refrence/t3code/packages/contracts/src/orchestratorMcp.ts#L304) · [createThreads](../../refrence/t3code/apps/server/src/mcp/toolkits/orchestrator/handlers.ts#L147) |

本地 `delegate_task` 由 `OrchestratorMcpService.delegateTask` 找到父 run，解析目标 Provider/model 与模式，向 `ThreadManagementService.dispatch` 提交 `delegated_task.request`。子线程只收到工具给出的任务及可选角色指令。默认沿用父 checkout，`isolation: "worktree"` 从父 checkout 的提交建立独立工作区。任务、子线程、子 run 各有自己的 ID。 [选择目标与工作区](../../refrence/t3code/apps/server/src/mcp/OrchestratorMcpService.ts#L2869) · [创建任务](../../refrence/t3code/apps/server/src/mcp/OrchestratorMcpService.ts#L2949) · [任务文本](../../refrence/t3code/apps/server/src/mcp/delegatedTaskModes.ts#L91) · [参数契约](../../refrence/t3code/packages/contracts/src/orchestratorMcp.ts#L171)

默认 `async` 返回句柄并安排父线程在任务终止后唤醒。`wait` 默认 30 秒、最长 45 秒，遇问题或审批可提前返回。超时后子任务继续运行。若结果带 `next`，父线程可等待完成通知。若 `workState` 为 `waiting_for_children`，子线程仍有下游工作。 [等待与唤醒](../../refrence/t3code/apps/server/src/mcp/OrchestratorMcpService.ts#L2071) · [调用返回分支](../../refrence/t3code/apps/server/src/mcp/OrchestratorMcpService.ts#L3006) · [任务结果](../../refrence/t3code/packages/contracts/src/orchestratorMcp.ts#L217)

任务状态按发起线程查找 `origin: "app_owned"` 的任务。`target.environmentId` 指向已链接的环境时走 `RemoteDelegation`，父线程保留任务记录，返回由 `remoteChild` 标识的远端线程。Codex 原生 `spawn_agent` 等调用由适配器投影成 `provider_native`，有各自的运行生命周期。 [任务作用域](../../refrence/t3code/apps/server/src/mcp/OrchestratorMcpService.ts#L1838) · [远端委派](../../refrence/t3code/apps/server/src/mcp/OrchestratorMcpService.ts#L2852) · [Provider 原生子 Agent](../../refrence/t3code/apps/server/src/orchestration-v2/Adapters/CodexAdapterV2.ts#L3503)

## `t3_thread_*` 工具

| 工具 | 主要输入 | 返回与行为 | 源码 |
| --- | --- | --- | --- |
| `t3_thread_launch` | `title`，可选 `projectId` 或 `scratch`、`message`、`workspaceStrategy`、`modelSelection`、`attachments`、`outputSchema`、模式及重试键。 | `threadId`、`projectId`、`modelSelection`、`runId`、`status` 和链接。未带消息或附件时可创建空线程。 | [schema](../../refrence/t3code/apps/server/src/mcp/toolkits/project/tools.ts#L130) · [launchThread](../../refrence/t3code/apps/server/src/mcp/toolkits/project/handlers.ts#L435) |
| `t3_thread_list` | 项目范围、状态、标题、结算或暂缓状态、`includeSubagents`、`cursor`、`limit`。 | `threads`、`total`、`nextCursor`、`currentThreadId` 和项目范围。 | [输入 schema](../../refrence/t3code/packages/contracts/src/orchestratorMcp.ts#L360) · [输出 schema](../../refrence/t3code/packages/contracts/src/orchestratorMcp.ts#L436) · [listThreads](../../refrence/t3code/apps/server/src/mcp/toolkits/orchestrator/handlers.ts#L154) |
| `t3_thread_read` | `threadId`，可选视图 `messages`/`activity`、位置游标、`limit`、`runLimit`、`maxCharsPerItem`，或用 `itemId` 与 `textOffset` 读长文本。 | `thread`、`recentRuns`、`items`、`nextPosition`、`hasMore` 及可选 `earlierPosition`。 | [输入 schema](../../refrence/t3code/packages/contracts/src/orchestratorMcp.ts#L446) · [输出 schema](../../refrence/t3code/packages/contracts/src/orchestratorMcp.ts#L542) · [readThread](../../refrence/t3code/apps/server/src/mcp/toolkits/orchestrator/handlers.ts#L161) |
| `t3_thread_search` | `query`、`projectId?`、`environmentId?`、`limit?`。 | `matches` 带线程和项目 ID、命中来源、标题、可选摘要或链接。搜索活跃线程，跳过子 Agent。 | [schema](../../refrence/t3code/apps/server/src/mcp/toolkits/thread/tools.ts#L194) · [ThreadSearch](../../refrence/t3code/apps/server/src/mcp/toolkits/thread/handlers.ts#L144) |
| `t3_thread_send` | `threadId`、`message`，可选 `mode`（`auto`/`queue`/`steer`/`restart`）、`freshContext`、`outputSchema`、`clientRequestId`。 | `messageId`、`runId`、`status`、`delivery`（`started`/`queued`/`steered`/`restarted`）等。 | [输入与输出 schema](../../refrence/t3code/packages/contracts/src/orchestratorMcp.ts#L553) · [sendToThread](../../refrence/t3code/apps/server/src/mcp/toolkits/orchestrator/handlers.ts#L177) · [消息分发](../../refrence/t3code/apps/server/src/mcp/OrchestratorMcpService.ts#L3669) |
| `t3_thread_send_attachments` | `attachments`（已上传的 1–8 项）、`threadId?`、`message?`。 | `threadId`、`messageId`、`runId`、`status`。 | [schema](../../refrence/t3code/apps/server/src/mcp/toolkits/attachment/tools.ts#L50) · [发送附件](../../refrence/t3code/apps/server/src/mcp/toolkits/attachment/handlers.ts#L88) |
| `t3_thread_wait` | `threadId`，可选 `runId`、`timeoutMs`、`untilDelegatedWorkSettled`、`untilOutput`。 | `runId`、`status`、`timedOut`，按情况附 `next`、`resultRun`、`output`。 | [输入与输出 schema](../../refrence/t3code/packages/contracts/src/orchestratorMcp.ts#L585) · [waitForThread](../../refrence/t3code/apps/server/src/mcp/toolkits/orchestrator/handlers.ts#L195) · [等待实现](../../refrence/t3code/apps/server/src/mcp/OrchestratorMcpService.ts#L3724) |
| `t3_thread_interrupt` | `threadId`，可选 `runId`、`reason`、`stop`、`clientRequestId`。 | `{threadId, runId, status}`。`stop: true` 按线程的 Stop 语义处理当前运行、队列和委派任务。 | [输入与输出 schema](../../refrence/t3code/packages/contracts/src/orchestratorMcp.ts#L618) · [interruptThread](../../refrence/t3code/apps/server/src/mcp/toolkits/orchestrator/handlers.ts#L232) |
| `t3_thread_update` | `action: "rename"` 加 `title`，或 `action: "regenerate_title"`。可选 `threadId`、`clientRequestId`。 | `threadId`、`title`、`sequence`、`titleRegeneration` 等元数据。 | [输入与输出 schema](../../refrence/t3code/packages/contracts/src/threadMetadataMcp.ts#L46) · [ThreadMetadataMcpService.update](../../refrence/t3code/apps/server/src/mcp/toolkits/orchestrator/handlers.ts#L168) |
| `t3_thread_configure` | `threadId?`、`modelSelection?`，省略后者时读取。 | `modelSelection`、`runtimeMode`、`interactionMode`、`threadId`，或写入的 `{sequence}`。 | [schema](../../refrence/t3code/apps/server/src/mcp/toolkits/thread/tools.ts#L155) · [读取或设置模型](../../refrence/t3code/apps/server/src/mcp/toolkits/thread/handlers.ts#L218) |
| `t3_thread_organize` | `action` 支持 pin、snooze、settle、archive 及其反向操作和 `mark_unread`。可选 `threadId`，暂缓需 `snoozedUntil`。 | 编排回执，或 `{settlesWhenTurnEnds: true}`。 | [schema](../../refrence/t3code/apps/server/src/mcp/toolkits/thread/tools.ts#L33) · [线程整理](../../refrence/t3code/apps/server/src/mcp/toolkits/thread/handlers.ts#L403) |
| `t3_thread_transfer` | `action` 为 `fork`、`merge_back` 或 `status`，可选 `threadId`、`sourcePoint`、`targetThreadId`、`title`。 | `{sequence, targetThreadId}` 或迁移记录 `transfers`。 | [schema](../../refrence/t3code/apps/server/src/mcp/toolkits/thread/tools.ts#L167) · [上下文迁移](../../refrence/t3code/apps/server/src/mcp/toolkits/thread/handlers.ts#L161) |

带 `OrchestratorMcpEnvironmentTarget` 类型的工具可用 `environmentId` 选已链接环境。授权层先核对本端调用方，再将请求转发给目标环境。 [环境路由](../../refrence/t3code/apps/server/src/mcp/McpToolAccess.ts#L428) · [环境参数](../../refrence/t3code/packages/contracts/src/orchestratorMcp.ts#L339)

`t3_thread_launch` 经 `ThreadMessageIntake.launchThread` 创建线程并处理首条消息，WebSocket 首发也调用它。`t3_thread_send`、`t3_thread_wait` 和 `t3_thread_interrupt` 经 `OrchestratorMcpService` 调用共享的 `ThreadManagementService`。这些流程归到服务端的线程编排层，MCP 负责暴露模型可调用的 schema。 [MCP 首发](../../refrence/t3code/apps/server/src/mcp/toolkits/project/handlers.ts#L435) · [WebSocket 首发](../../refrence/t3code/apps/server/src/ws.ts#L2220) · [等待实现](../../refrence/t3code/apps/server/src/mcp/OrchestratorMcpService.ts#L3724) · [中断实现](../../refrence/t3code/apps/server/src/mcp/OrchestratorMcpService.ts#L3784)

`t3_thread_send` 的 `outputSchema` 约束结构化结果，目标线程用 `t3_submit_output({json})` 写入，由 `t3_thread_wait` 读回 `output`。`untilDelegatedWorkSettled: true` 还可等目标线程的后台与委派活动结算，并返回 `resultRun`。 [发送及等待契约](../../refrence/t3code/packages/contracts/src/orchestratorMcp.ts#L553) · [结构化输出工具](../../refrence/t3code/apps/server/src/mcp/toolkits/thread/tools.ts#L244) · [submitRunOutput](../../refrence/t3code/apps/server/src/mcp/toolkits/thread/handlers.ts#L286)

## 线程工具的配套操作

- `t3_queue` 读取或修改排队中的消息，支持列表、详情、编辑、取消、重排以及将一条排队消息提前作为活动 run 的 steering。 [参数与返回](../../refrence/t3code/apps/server/src/mcp/toolkits/thread/tools.ts#L84) · [队列 handler](../../refrence/t3code/apps/server/src/mcp/toolkits/thread/handlers.ts#L312)
- `t3_pending_request` 列出待回答的问题、查看答案选项或提交 `answers`。审批由获授权的用户处理，委派结果的 `pendingApproval` 提供其标识。 [参数与返回](../../refrence/t3code/apps/server/src/mcp/toolkits/thread/tools.ts#L129) · [问题 handler](../../refrence/t3code/apps/server/src/mcp/toolkits/thread/handlers.ts#L248)
- `t3_background_wait` 标记调用线程内指定的后台任务是否在等待中，具体字段为 `taskIds` 和 `waiting`。 `t3_workflow_stop` 停止指定线程的工作流。 [后台等待](../../refrence/t3code/apps/server/src/mcp/toolkits/orchestrator/handlers.ts#L65) · [工作流停止](../../refrence/t3code/apps/server/src/mcp/toolkits/orchestrator/handlers.ts#L44)

## MCP 工具注册清单

按当前 checkout 的 `McpHttpServer.layerTools` 和 `layerToolSearch` 计入 93 个工具，包括手动注册的 `preview_snapshot`、`device_screenshot`、`html_preview`。本表记录注册项，调用能力按凭据和设置判断。 [toolkit 层](../../refrence/t3code/apps/server/src/mcp/McpHttpServer.ts#L1382) · [图片工具注册](../../refrence/t3code/apps/server/src/mcp/McpHttpServer.ts#L1276) · [工具搜索](../../refrence/t3code/apps/server/src/mcp/McpHttpServer.ts#L1434)

| 工具集 | 注册名 | 定义和 handler |
| --- | --- | --- |
| 编排 | `orchestrator_capabilities`、`delegate_task`、`task_status`、`task_cancel`、`t3_workflow_stop`、`t3_background_wait`、`schedule_task`、`list_scheduled_tasks`、`delete_scheduled_task`、`request_secret`、`create_threads`、`t3_thread_list`、`t3_thread_read`、`t3_thread_update`、`t3_thread_send`、`t3_thread_wait`、`t3_thread_interrupt`、`t3_environment_links`、`t3_environment_link`、`t3_environment_unlink` | [tools](../../refrence/t3code/apps/server/src/mcp/toolkits/orchestrator/tools.ts#L365) · [handlers](../../refrence/t3code/apps/server/src/mcp/toolkits/orchestrator/handlers.ts#L15) |
| 线程控制 | `t3_thread_organize`、`t3_queue`、`t3_pending_request`、`t3_thread_configure`、`t3_thread_transfer`、`t3_thread_search`、`run_scheduled_task_now`、`t3_submit_output` | [tools](../../refrence/t3code/apps/server/src/mcp/toolkits/thread/tools.ts#L257) · [handlers](../../refrence/t3code/apps/server/src/mcp/toolkits/thread/handlers.ts#L114) |
| 项目和线程创建 | `t3_project_list`、`t3_project_read`、`t3_project_create`、`t3_project_update`、`t3_project_delete`、`t3_project_clone`、`t3_thread_launch` | [tools](../../refrence/t3code/apps/server/src/mcp/toolkits/project/tools.ts#L193) · [handlers](../../refrence/t3code/apps/server/src/mcp/toolkits/project/handlers.ts#L48) |
| 附件 | `t3_attachment_prepare_upload`、`t3_attachment_discard`、`t3_thread_send_attachments` | [tools](../../refrence/t3code/apps/server/src/mcp/toolkits/attachment/tools.ts#L72) · [handlers](../../refrence/t3code/apps/server/src/mcp/toolkits/attachment/handlers.ts#L39) |
| 环境 | `t3_environment_read`、`t3_environment_preferences_update` | [tools](../../refrence/t3code/apps/server/src/mcp/toolkits/environment/tools.ts#L70) · [handlers](../../refrence/t3code/apps/server/src/mcp/toolkits/environment/handlers.ts#L1) |
| 工作树 | `t3_worktree_handoff`、`t3_worktree_status`、`t3_worktree_list` | [tools](../../refrence/t3code/apps/server/src/mcp/toolkits/worktree/tools.ts#L87) · [handlers](../../refrence/t3code/apps/server/src/mcp/toolkits/worktree/handlers.ts#L1) |
| 向用户发消息 | `send_to_user` | [tools](../../refrence/t3code/apps/server/src/mcp/toolkits/message/tools.ts#L40) · [handlers](../../refrence/t3code/apps/server/src/mcp/toolkits/message/handlers.ts#L1) |
| 主题 | `t3_theme_read`、`t3_theme_set` | [tools](../../refrence/t3code/apps/server/src/mcp/toolkits/theme/tools.ts#L71) · [handlers](../../refrence/t3code/apps/server/src/mcp/toolkits/theme/handlers.ts#L1) |
| 浏览器预览 | `preview_status`、`preview_open`、`preview_dialog`、`preview_navigate`、`preview_resize`、`preview_set_appearance`、`preview_snapshot`、`preview_act`、`preview_evaluate`、`preview_wait_for`、`preview_recording_start`、`preview_recording_stop` | [tools](../../refrence/t3code/apps/server/src/mcp/toolkits/preview/tools.ts#L233) · [handlers](../../refrence/t3code/apps/server/src/mcp/toolkits/preview/handlers.ts#L1) |
| 预览面板 | `t3_preview_list`、`t3_preview_close` | [tools](../../refrence/t3code/apps/server/src/mcp/toolkits/previewControls/tools.ts#L51) · [handlers](../../refrence/t3code/apps/server/src/mcp/toolkits/previewControls/handlers.ts#L1) |
| HTML | `html_preview`、`html_render` | [tools](../../refrence/t3code/apps/server/src/mcp/toolkits/html/tools.ts#L120) · [handlers](../../refrence/t3code/apps/server/src/mcp/toolkits/html/handlers.ts#L1) |
| 设备 | `device_list`、`device_open`、`device_screenshot`、`device_close` | [tools](../../refrence/t3code/apps/server/src/mcp/toolkits/device/tools.ts#L107) · [handlers](../../refrence/t3code/apps/server/src/mcp/toolkits/device/handlers.ts#L1) |
| PR 与 CI | `link_pull_request`、`link_pull_requests`、`unlink_pull_request`、`unlink_pull_requests`、`list_thread_pull_requests`、`watch_pull_request`、`unwatch_pull_request`、`write_pull_request_guides`、`read_pull_request_guide`、`pull_request_read`、`pull_request_list`、`pull_request_create`、`pull_request_update`、`pull_request_respond`、`pull_request_review`、`pull_request_merge`、`ci_logs`、`ci_rerun` | [tools](../../refrence/t3code/apps/server/src/mcp/toolkits/pullRequests/tools.ts#L880) · [handlers](../../refrence/t3code/apps/server/src/mcp/toolkits/pullRequests/handlers.ts#L1) |
| Issue | `list_issues`、`read_issue`、`create_issue`、`comment_on_issue`、`set_issue_state`、`link_issue`、`unlink_issue`、`list_thread_issues` | [tools](../../refrence/t3code/apps/server/src/mcp/toolkits/issues/tools.ts#L381) · [handlers](../../refrence/t3code/apps/server/src/mcp/toolkits/issues/handlers.ts#L1) |
| 工具搜索 | `tool_search` | [tools](../../refrence/t3code/apps/server/src/mcp/toolkits/toolSearch/tools.ts#L23) · [handlers](../../refrence/t3code/apps/server/src/mcp/toolkits/toolSearch/handlers.ts#L1) |

## Ice Code 实现状态

工具名以此表的 Ice Code 注册名为准。上文中的 `t3_` 名称对应参考版本。`已实测` 表示本机 Codex 以 `gpt-6.2-sol` 和 `high` 发起调用，且服务端记录了成功结果。部分实现项注明了已验证的调用和与参考实现的差异。

Codex 在 `thread/start`、`thread/resume` 和 `thread/fork` 收到线程的 HTTP MCP 配置。`ice-code-direct` 暴露 `delegate_task` 和 `ice_thread_wait`，普通入口保存其余工具。调用通过本机回环地址和 run 凭据鉴权。 [Codex 适配器](../../crates/server/src/provider/codex.rs) · [MCP 服务](../../crates/server/src/mcp.rs) · [模型实测](../../crates/server/src/orchestration/mcp_tests.rs)

本机工作区回归通过 42 项。四组独立的 Codex 6.2 Sol High 实测通过，覆盖 23 个不同的工具，包括恢复线程、从稳定运行分叉、分叉中调用工具和一次性私密引用。用例使用临时项目、用户数据目录和模拟输入。Windows Computer Use 原生管道不可用，Iced 界面交互待测。 [服务端用例](../../crates/server/src/mcp/tests.rs) · [模型用例](../../crates/server/src/orchestration/mcp_tests.rs)

| 工具集 | Ice Code 注册名 | 状态 | 验证及差异 |
| --- | --- | --- | --- |
| 编排 | `orchestrator_capabilities` | 部分实现 | Codex 6.2 Sol High 实测 查找 `gpt-6.2-sol` 及模型选项。 本机 Codex。跨环境、跨 Provider 能力待接入。 |
| 编排 | `delegate_task` | 部分实现 | Codex 6.2 Sol High 实测 本机同步委派。 已接通本机 shared、worktree、等待与唤醒。远端委派待接入。 |
| 编排 | `task_status` | 部分实现 | Codex 6.2 Sol High 实测 读取终态和任务摘要。 已接通本机结果确认。远端结果和交付迁移记录待接入。 |
| 编排 | `task_cancel` | 部分实现 | 已接通本机取消与子任务停止。远端取消待接入。 |
| 编排 | `ice_workflow_stop` | 依赖 Provider 能力 | 注册与能力拒绝已接入。实际停止依赖 Claude workflow 适配器。 |
| 编排 | `ice_background_wait` | 依赖 Provider 能力 | 按 Provider 的 background-wait 能力暴露。本机 Codex 未提供该能力。 |
| 编排 | `schedule_task` | 部分实现 | Codex 6.2 Sol High 实测保存禁用的间隔任务和签名 webhook 配置。签名密钥单独存储，`secretRef` 仅消费一次。本机支持间隔、固定时刻和单次任务。Webhook 交付、验签和去重依赖接收服务。 |
| 编排 | `list_scheduled_tasks` | 完成，已实测 | Codex 6.2 Sol High 实测 列出已保存任务。 |
| 编排 | `delete_scheduled_task` | 完成，已实测 | Codex 6.2 Sol High 实测 删除已保存任务。 |
| 编排 | `request_secret` | 完成，已实测 | Codex 6.2 Sol High 实测打开私密输入卡片，测试用户提交后取得一次性引用，再将引用交给 `schedule_task`。本机测试覆盖直接保存、多个字段分别写入用户专属文件、超时关闭和防止重复消费。Iced 提供隐藏输入、打开设置页面和拒绝操作。 |
| 编排 | `create_threads` | 完成，已实测 | Codex 6.2 Sol High 实测 创建顶层空线程。 |
| 编排 | `ice_environment_links` | 待实现 | 待接入 Linked Environments 的凭据、状态及访问范围。 |
| 编排 | `ice_environment_link` | 待实现 | 待接入用户授权和对端配对。 |
| 编排 | `ice_environment_unlink` | 待实现 | 待接入对端授权撤销。 |
| 线程 | `ice_thread_launch` | 部分实现 | Codex 6.2 Sol High 实测 创建空线程和从本地 `main` 创建工作树。 已接通本机 Scratch、根目录、工作树、附件和输出约束。多仓库工作树和远端启动待接入。 |
| 线程 | `ice_thread_list` | 完成，已实测 | Codex 6.2 Sol High 实测 调用线程所在项目的列表。 |
| 线程 | `ice_thread_read` | 完成，已实测 | Codex 6.2 Sol High 实测 消息视图。 |
| 线程 | `ice_thread_search` | 完成，已实测 | Codex 6.2 Sol High 实测 按标题搜索。 |
| 线程 | `ice_thread_send` | 完成，已实测 | Codex 6.2 Sol High 实测 启动带 JSON Schema 的消息。 queue、steer、restart 和取消后的重试待实测。 |
| 线程 | `ice_thread_send_attachments` | 完成，已测试 | 本地测试覆盖将已上传文件附到排队消息。 |
| 线程 | `ice_thread_wait` | 部分实现 | Codex 6.2 Sol High 实测 空线程及 `untilOutput` 读回 JSON。 本机运行、JSON 输出、队列和委派结算。Provider 后台活动和远端等待待接入。 |
| 线程 | `ice_thread_interrupt` | 完成，待测试 |  |
| 线程 | `ice_thread_update` | 完成，已实测 | Codex 6.2 Sol High 实测改名。重新生成返回 `titleRegeneration`，随后由本机标题生成器写回。相同重试键返回原回执。重新生成的 MCP 调用待实测。 |
| 线程 | `ice_thread_configure` | 完成，已实测 | Codex 6.2 Sol High 实测 读取当前模型和思考级别。 写入分支待实测。 |
| 线程 | `ice_thread_organize` | 完成，已实测 | Codex 6.2 Sol High 实测 置顶。 其余整理操作待实测。 |
| 线程 | `ice_thread_transfer` | 部分实现 | Codex 6.2 Sol High 实测从上一次稳定运行创建原生分叉，并在分叉线程中调用工具。已接通便携上下文合并。历史 checkpoint 与上游迁移详情待接入。 |
| 线程 | `ice_queue` | 完成，已测试 | 本地测试覆盖编辑、读取、取消排队消息。 |
| 线程 | `ice_pending_request` | 完成，待测试 |  |
| 线程 | `ice_submit_output` | 完成，已实测 | Codex 6.2 Sol High 实测 子线程按 Schema 提交 JSON。 |
| 线程 | `run_scheduled_task_now` | 完成，待测试 |  |
| 项目 | `ice_project_list` | 完成，已实测 | Codex 6.2 Sol High 实测 项目列表。 |
| 项目 | `ice_project_read` | 完成，已实测 | Codex 6.2 Sol High 实测 按 ID 读取项目。 |
| 项目 | `ice_project_create` | 部分实现 | 本地测试覆盖登记临时目录、发现直属和包目录下的 Git 仓库。支持 `t3.json` 的 `ignoreRepositories` 和 JSON 格式的 `.code-workspace` 目录名称。新建 Git 项目包含 README、图标和初始提交。JSONC 工作区文件仍待对齐。 |
| 项目 | `ice_project_update` | 部分实现 | 本地测试覆盖改名与置顶。更新根目录时重新发现 Git 目录，读取和列表也会刷新。自动拉取、跟踪目录和图标在客户端的完整联动待接入。 |
| 项目 | `ice_project_delete` | 完成，已测试 | 本地测试覆盖删除项目记录并保留目录。 |
| 项目 | `ice_project_clone` | 部分实现 | 支持 remoteUrl 以及 GitHub、GitLab 的仓库路径。其它托管服务和协议自动选择待对齐。 |
| 附件 | `ice_attachment_prepare_upload` | 完成，已测试 | 本地测试覆盖校验上传长度并保存文件。 |
| 附件 | `ice_attachment_discard` | 完成，待测试 |  |
| 环境 | `ice_environment_read` | 完成，待测试 |  |
| 环境 | `ice_environment_preferences_update` | 部分实现 | 本地测试覆盖保存工作树偏好。 偏好已持久化，部分运行行为已接通。其余行为联动待核对。 |
| 工作树 | `ice_worktree_handoff` | 部分实现 | 已接通单仓库切换、继续提示和用户配置的设置脚本。多仓库工作树待接入。 |
| 工作树 | `ice_worktree_status` | 完成，已实测 | Codex 6.2 Sol High 实测 读取当前项目工作树状态。 |
| 工作树 | `ice_worktree_list` | 完成，已实测 | Codex 6.2 Sol High 实测 列出临时 Git 仓库分支。 |
| 向用户发消息 | `send_to_user` | 完成，待测试 |  |
| 主题 | `ice_theme_read` | 部分实现 | 本地测试覆盖读取发布的主题。 读本机发布主题。背景图索引和完整主题指南待接入。 |
| 主题 | `ice_theme_set` | 部分实现 | 本地测试覆盖发布颜色主题。 已接通 Web 主题配置与 Iced 色板。Iced 覆盖的色彩角色和背景图仍有差异。 |
| PR | `link_pull_request` | 完成，待测试 |  |
| PR | `link_pull_requests` | 完成，已测试 | 本地测试覆盖批量关联及无效 URL。 |
| PR | `unlink_pull_request` | 完成，已测试 | 本地测试覆盖移除本地关联。 |
| PR | `unlink_pull_requests` | 完成，待测试 |  |
| PR | `list_thread_pull_requests` | 完成，已测试 | 本地测试覆盖列出关联记录。 |
| PR | `watch_pull_request` | 部分实现 | GitHub 状态轮询及本机唤醒已接通。上游监测规则和真实仓库待联调。 |
| PR | `unwatch_pull_request` | 部分实现 | GitHub 本机监听停止已接通。实际轮询链路待测。 |
| PR | `write_pull_request_guides` | 部分实现 | 原生设置中启用后，可为本机有 checkout 的 GitHub PR 批量启动后台指南，同一 head 的运行可复用。本机测试覆盖禁用状态、无效目标、精确 checkout、差异和清理。多托管平台、评审历史与堆栈输入，以及真实 PR 仍待验证。 |
| PR | `read_pull_request_guide` | 部分实现 | GitHub 路径返回已存指南、运行状态、当前 head 与过期标志。真实 PR 和其他托管平台待接入或验证。 |
| PR | `pull_request_read` | 部分实现 | GitHub 数据及分节读取已接通。原始补丁和部分摘要字段待对齐。 |
| PR | `pull_request_list` | 部分实现 | GitHub 列表与筛选已接通。评审结论和检查摘要待接入。 |
| PR | `pull_request_create` | 部分实现 | GitHub 普通 PR 和关联已接通。其它托管服务待接入。 |
| PR | `pull_request_update` | 部分实现 | GitHub 元数据、标签、评审人和 draft 已接通。真实仓库待联调。 |
| PR | `pull_request_respond` | 部分实现 | GitHub 评论和评审线程操作已接通。真实仓库待联调。 |
| PR | `pull_request_review` | 部分实现 | GitHub 评审和行内评论已接通。真实仓库待联调。 |
| PR | `pull_request_merge` | 部分实现 | GitHub 合并与 SHA 校验已接通。原子堆栈合并待接入。 |
| Issue | `list_issues` | 部分实现 | GitHub Issues 列表和搜索已接通。其它 tracker 待接入。 |
| Issue | `read_issue` | 部分实现 | GitHub issue、评论和状态已接通。关联 PR 查询与其它 tracker 待接入。 |
| Issue | `create_issue` | 部分实现 | GitHub 创建已接通。其它 tracker 和真实仓库待联调。 |
| Issue | `comment_on_issue` | 部分实现 | GitHub 评论已接通。其它 tracker 和真实仓库待联调。 |
| Issue | `set_issue_state` | 部分实现 | GitHub 状态更新已接通。其它 tracker 和真实仓库待联调。 |
| Issue | `link_issue` | 部分实现 | GitHub 链接记录已接通。客户端展示待接入。 |
| Issue | `unlink_issue` | 部分实现 | GitHub 链接记录可移除。客户端展示待接入。 |
| Issue | `list_thread_issues` | 部分实现 | GitHub 链接记录可读取。客户端展示待接入。 |
| 工具搜索 | `tool_search` | 完成，已测试 | 本地测试覆盖延迟列表、同一凭据加载和 SSE 通知。 |
| 浏览器预览 | `preview_status`、`preview_open`、`preview_dialog`、`preview_navigate`、`preview_resize`、`preview_set_appearance`、`preview_snapshot`、`preview_act`、`preview_evaluate`、`preview_wait_for`、`preview_recording_start`、`preview_recording_stop` |  |  |
| 预览面板 | `ice_preview_list`、`ice_preview_close` |  |  |
| HTML | `html_preview`、`html_render` |  |  |
| 设备 | `device_list`、`device_open`、`device_screenshot`、`device_close` |  |  |
| CI | `ci_logs`、`ci_rerun` |  |  |

## 上游测试

- Codex 启动请求中的两个 MCP 配置、工具筛选和凭据字段。 [CodexAdapterV2.test.ts](../../refrence/t3code/apps/server/src/orchestration-v2/Adapters/CodexAdapterV2.test.ts#L2698)
- 委派后读取持久化终态摘要及上下文交付。 [OrchestratorMcpToolkit.integration.test.ts](../../refrence/t3code/apps/server/src/mcp/OrchestratorMcpToolkit.integration.test.ts#L365)
- Provider 与 OAuth 客户端认证，以及延迟列表加载。 [认证测试](../../refrence/t3code/apps/server/src/mcp/McpHttpServer.test.ts#L1216) · [工具搜索测试](../../refrence/t3code/apps/server/src/mcp/McpHttpServer.test.ts#L1989)
