# ICE Code 提供方提示词与工具说明核对

2027-01-02 对照 [T3 Code 47e3ef859](https://github.com/pingdotgg/t3code/tree/47e3ef85940f2256ab66932f216809082f346f91)。范围包括 ICE 注入模型的运行环境、委派、等待、工具发现、浏览器和可视化指引，以及 MCP 工具和入参的 `description`。各 CLI 和模型服务内部的默认系统提示由提供方维护。

## 子代理与等待

| 提供方 | 指引进入模型的路径 | 怎样委派和等待 |
|---|---|---|
| Codex | 每轮 `additionalContext`，按段拆分 | 同提供方常规任务可用原生 `spawn_agent` 和原生等待工具。跨模型、指定参数、独立工作树或超出原生名额的任务走 ICE 委派。 |
| Claude Code | SDK 预设的 `systemPrompt.append` | 原生 `Agent` 用前台模式。并行审查一起发起，已在后台的原生代理等完成通知。需同时进行其他工作时优先使用 ICE 委派。 |
| Pi | `before_agent_start` 的系统提示区块，旧接口追加到现有提示 | 子代理走 ICE 委派。按 `mcp__ice-code__<工具名>` 调用。启用内置 `tool_search` 时可加载额外工具。 |
| OpenCode v2 | 新建或恢复会话后写入 `instructions/entries/ice-code`，正常关闭时清理 | 当前适配器保留原生子代理审批限制，统一走 ICE 委派。旧版接口返回 404 时继续使用 MCP 初始化说明。 |
| Antigravity | 优先使用声明支持的 `systemPrompt.append`，保留 `ask_question` 引导。否则使用 ACP 文本块 | 原生代理走自己的完成通知。ICE 委派走下述代理工具路径。 |
| 通用 ACP | 仅在协商了 HTTP MCP 且传入 ICE 服务时附加独立文本块 | 使用 ICE 委派。保留用户请求在前，跳过斜杠命令。首次普通请求、模式变化、压缩或失败后的下一次普通请求补发。回放时核对内容摘要后移除附加块。 |

ACP 的代理工具模式直接提供 `orchestrator_capabilities`、`delegate_task` 和 `task_status`。其他工具先用 `tool_search` 查名称和参数，再用 `tool_call` 传入 `name` 和 `arguments`。Pi 的同名搜索工具会加载可直接调用的工具。

**ICE 委派**先查可用模型和选项，再用 `delegate_task`。需要结果时遵循返回的 `next`，把 `childThreadId` 交给 `ice_thread_wait` 的 `threadId`，再用 `taskId` 调用 `task_status`。先处理待答问题和审批。单次等待默认 30 秒、最长 45 秒，超时可继续等待。不要循环查状态、执行 `sleep` 或假定已结束的父回合必然会重启。

**Claude 后台命令**只有需等待结果的 Shell 或 Monitor 才用 `ice_background_wait`。原生子代理、ICE 委派、开发服务器和 PR 都不适用。上游 OpenCode 有后台命令等待指引，ICE 的 OpenCode 适配器尚无这项实现，因此仅向 Claude 回合暴露该工具。

**打开历史**时，ICE 委派直接打开子会话。原生子代理按父会话的驱动分别读取 Codex、Claude、Antigravity 的历史。Pi、OpenCode 和通用 ACP 暂无独立原生子代理历史读取入口，不使用 Codex 历史兜底。

## 工具差异

上游工具箱有 109 个工具，ICE 登记其中 92 个。HTTP 代理额外合成的 `tool_call` 单独核对。登记数包括按项目、调用者及权限过滤的工具。内部键保留 `t3_`，对模型统一展示 `ice_`。

| 核对项 | 调整前 | 调整后 |
|---|---:|---:|
| 声明存在差异的工具数，含参数结构和注解 | 48 | 40 |
| 工具描述差异 | 36 | 26 |
| 参数描述差异，含仅一方存在的字段 | 38 | 21 |

同一工具可能包含多处差异。保留差异主要有以下原因。

| 范围 | ICE 端约束 |
|---|---|
| 委派、等待、发送 | 独立工作树基于目标项目 HEAD。发送返回投递状态和运行 ID。等待中的委派有自己的 `next`。 |
| 项目、会话、附件 | 模型选择字段、重试键和筛选项以 ICE 解码器为准。附件发送没有重试键。跨环境搜索需给出项目。延后提醒需明确时间。 |
| 排队、迁移与工作树 | 队列没有按技能重启的参数。工作树迁移保留 `continuationPrompt`，会话导入只接收 ICE 已实现的消息结构。 |
| 计划任务、环境、主题、MCP 配置 | 不宣称返回 Webhook URL 或支持 `sendMode`、环境改名、侧栏排版、`eager`。修改环境设置需完全访问权限且处于默认交互模式。 |
| PR 与 CI | 链接、监控和指南需 URL 或仓库加编号。保留 GitHub 范围和合并前的提交校验，未加入 `settleThread` 或新制品参数。 |
| HTML、浏览器与工作流 | 本地 HTML 文件及图片读取受权限约束。保留当前对话框、表达式限制和工作流参数。独立工作流入口不在普通回合中开放。 |

未登记的 17 个上游工具包括设备操作 4 项、桌面小组件 3 项、录屏 2 项、反馈 1 项、`message_user`、`user_status_update`、`thread_force_stop`、`captain_thread`、`thread_group`、`thread_delegation_claims` 和 `thread_captain_claim`。这些能力不写进当前指引。

## 如何复查

参考仓位于 `refrence/t3code`。使用其锁定依赖安装 Server 工作区后，在 ICE 仓库根目录执行以下只读核对。

```sh
node scripts/sync-mcp-contracts.mjs --audit
```

逐项检查工具及参数的两份说明、缺少的工具和输入结构差异。审核模式发现差异时仍会打印完整清单。严格校验用 `--list`。直接使用 `--write` 会覆盖注册声明和解码结构，迁移新字段前应先确认对应处理函数、权限与响应已实现。

上游依据包括 `packages/provider-core/src/server/orchestrationInstructions.ts`、`runtimeInstructions.ts`、各提供方适配器及 `apps/server/src/mcp/toolkits`。ICE 的入口为 [公共指引及工具过滤](../crates/server/src/mcp/tools.rs)、[工具声明](../crates/mcp/src/advertised.json)、[输入校验](../crates/mcp/src/arguments.json) 和 [子代理历史](../crates/server/src/orchestration/agent_history.rs)。
