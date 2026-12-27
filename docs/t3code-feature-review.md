# Ice Code 与 T3 Code 功能对照

2026-12-26 · 以 Windows Desktop、WSL 和桌面宽度的 Web 为主

**建议先让 [Ice 和 Codex 能轮流使用同一条会话](agent-session-import.md#native-round-trip)**。目前导入后能在 Ice 续聊，导出的 Codex 副本也能独立使用。直接切回原生会话仍可能遇到写入冲突，回到 Ice 时还会漏掉外部新增消息。解决这两项后，再做清单里的多模型并行。WSL 和远端右面板的真实休眠复测仍单列跟踪。

可直接查看[会话功能手动验收清单](session-manual-acceptance.md)、[版本建议与待办清单](#roadmap)、[接口实测记录](#rpc-checks)和[尚缺的交互](#missing-features)。版本号用于讨论，尚未确定发版范围。

## 对照范围

- **T3 Code** 以 [12 月 23 日上游源码 `6269920a`](https://github.com/pingdotgg/t3code/tree/6269920a6c4a39b465dea305b9f86a0a43d6a526) 和同版用户文档为准。本地 `refrence/t3code` 停在 12 月 2 日的 `43dc7ddc9`。另对照 `3d5ef443` 的[外部历史导入](agent-session-import.md#项目批量导入)和 `79b27ad6` 的[跨机器交接](agent-session-import.md#在另一台机器上继续)。同一原生会话往返是 Ice 的互通需求。
- **Ice** 初查基于 `fa65d3f` 加本地模型校验修改，附件、队列和停止复测基于 `b79d66e` 加本地修改。**Web** 为独立仓库 `ice-code-web` 的 `3ae840d1` 加当前工作树。下文的 Web 路径均相对于这个独立仓库。结果不代表某个已发布安装包内的 Web 版本。
- **实测**使用新编译的 Ice Server、独立数据目录、临时项目和模拟 Codex，通过本机 HTTP 和 WebSocket 操作。没有调用真实模型。**源码**指查过实现和入口。**待复现**指需要额外时序或实际设备才能断定。没有运行 T3 GUI，也没有据此判断两端的像素、帧率或启动时间。
- “未见入口”限于这次检查的用户操作路径。服务端、MCP 工具、桌面本机、桌面远端、Web 分别核对。一个工具能完成某件事，不代表用户在所有界面上都能直接完成。

## 一、可以先补齐的日常操作

| 优先顺序 | T3 Code 的操作 | Ice 现状与证据 | 最小验收 |
|---|---|---|---|
| 1 · Web 普通附件 | [附件与大段粘贴][composer]支持普通文件，发送前检查大小和上传状态。 | **本地修复并复测**。此前 HTTP 能接收文件，但 Web 读不到上限，因而阻止发送。现在[环境声明](../crates/server/src/launch.rs#L235)和[上传校验](../crates/server/src/mcp/attachments.rs#L251)共用同一个限制。 | 选择、拖放、粘贴、超限拦截、只读权限提示和队列接口已通过，详见[复测结果](#rpc-checks)。 |
| 2 · Desktop 队列 | [排队消息][queue]可编辑、移除、立即发送。Alt+↑ 可编辑最后一条，编辑时保留原草稿和附件。 | **本地修复并复测**。[队列卡片](../crates/desktop-composer/src/view.rs#L134)支持编辑、移除和立即发送。[编辑状态](../crates/desktop-composer/src/queue.rs)按对话保存。Alt+↑ 编辑最后一条用户消息，Esc 恢复原稿。[远端操作](../crates/desktop-client/src/remote/chat.rs#L458)只上传新增附件。 | 压缩期间编辑 A、删除 B，保留正在输入的 C。压缩结束只投递修改后的 A 一次。若 A 已发出，提示状态变化并保留编辑内容。 |
| 3 · WSL 和远端右面板 | [终端][terminal]在目标环境运行。[文件、变更][diff]跟随会话所在目录。 | **实测**。Windows 连 Ubuntu 时，终端、文件与只读 Diff 使用目标环境路径。[远端连接](../crates/desktop-client/src/remote/terminal.rs)按权限观察或操作。 | 复核真实休眠和切换环境后的显示。远端 PR 和侧聊仍受限。 |
| 4 · 文件保存冲突 | [文件编辑][diff]支持自动保存，外部修改发生时可在两份内容之间选择。 | **实测**。[编辑器](../crates/desktop-panels/src/files/editing.rs)保留草稿和磁盘内容，可复制、重载或确认覆盖。保存时再次[核对版本](../crates/workspace/src/files/save.rs)，遇到第三次修改会更新对照。 | 继续使用手动保存。自动保存单独评估。 |
| 5 · 看懂 Agent 改了什么 | [Diff][diff]可选某轮、未提交、分支差异、单个提交，也可跨文件查找。 | **实测**。[Diff 面板](../crates/desktop-panels/src/diff/review.rs)按会话记录、提交哈希或当前工作区分别读取。可搜文件路径和差异正文。 | 预览有上限，搜索仅覆盖已加载的差异。未采集、无变化和截断分别提示。 |

<a id="rpc-checks"></a>

### 本轮实测记录

| 输入 | 结果 |
|---|---|
| 配对后读取环境描述、`server.getConfig` 与配置订阅，再向 `/api/orchestration/attachments` 上传普通文件 | 三处环境描述中的 `capabilities.fileAttachments.maxUploadBytes` 对应同一上限。9 字节文本上传后可用于队列编辑。16 MiB 上传返回 HTTP 200，多 1 字节返回 413。 |
| 保持模拟第一轮运行，发 `queue_after_active`，再发 `queued-run.edit` 和 `queued-run.cancel` | 投影按顺序显示运行中、已排队、改后的正文及附件、队列项消失。第一轮结束后本次观察到的 `turn/start` 总数为 1。没有模拟压缩事件。 |
| 相同项目分别以 `root` 和 `worktree` 启动会话 | 前者成功。后者在启动策略校验处被拒，提示选择项目本地目录。此次未测试 Git 工作树的实际创建。 |
| `thread.fork` 传 `sideChat=false` 和 `latest_stable` | RPC 明确拒绝普通分叉，只支持从最新稳定点创建侧聊。本机 Desktop 另有直接调用路径。 |

**2026-12-24 附件复测**使用 Windows 本机调试版 Server（`b79d66e` 加本地附件修改）、12 月 19 日的本地 Web 构建、桌面宽度 Chromium 和模拟 Codex。未验证 WSL 和远端环境。

- 有操作权限时，通过文件选择、拖放和粘贴各加入一份文本文件。三份文件都出现在同一条消息中，模拟端只启动一轮。超限文件在上传前就显示大小提示。
- 只有 `orchestration:read` 时可以保留文字和附件草稿。发送按钮禁用，悬停提示 “This connection cannot change threads.”。按回车没有发起上传，直接请求上传接口返回 HTTP 403。

Web 可复核 `apps/web/src/components/chat/useComposerSend.ts:164–180`、`composerAttachmentFiles.ts:198–230`、`useQueuedRunEdit.ts:110`，以及 `packages/client-runtime/src/rpc/client.ts:35–117`。Ice 的[共享附件限制](../crates/core/src/client.rs#L14)仍为每条 8 个、单个普通文件 16 MiB。图片另有格式和大小约束。

**2026-12-24 队列、停止与审批复测**使用 Windows 本机调试版、独立数据目录和模拟 Codex。Desktop 使用 iced 虚拟键盘和鼠标事件。远端协议通过本机 HTTP、WebSocket 验证，尚未在真实 WSL 和跨设备连接上复测。

| 操作 | 观察结果 |
|---|---|
| 在有附件的草稿上按 Alt+↑，编辑最后一条，按 Esc。再次编辑并模拟保存失败，然后重试保存并切换对话。 | [输入框回归](../crates/desktop-composer/src/skill_text/tests.rs#L146)验证取消后原稿和文件恢复，保存失败后编辑内容可继续修改。切走后收到成功回执，原稿恢复到原对话。 |
| 压缩期间给排队消息添加文件，删除磁盘上的源文件，再改正文并保留已存附件。撤销另一条消息，连续上报两次压缩完成。 | [投递回归](../crates/server/src/orchestration/delivery.rs#L970)中模拟端只收到一次修改后的正文，记录保留原附件。已撤销的消息没有发出，主动选择排队的消息继续等待。 |
| 通过 HTTP 上传文件，经 WebSocket 保存、复用附件 ID、移除附件、撤销消息。撤销后重放保存。 | 二次编辑无需重新上传。迟到的保存被拒绝，消息没有重新出现。首轮结束后，模拟端总共只收到一次 `turn/start`。 |
| [Desktop 远端客户端](../crates/desktop-app/src/app/workbench/remote.rs#L425)通过本机分享链接连接临时服务。只读端尝试撤销，有操作权限的客户端保存文本文件、删除本地原件，读取投影后再添加 PNG。 | 只读撤销被拒绝。第二次编辑后文本文件的 ID 和元数据未变，新增图片类型正确。有权限的客户端可以移除该消息。 |
| A 已完成，B 正等待命令审批。请求停止 A，排队追问，先尝试发给 A，再指定 B。最后明确停止 B。 | 停止 A 未打断 B，指定 A 的投递被拒绝。指定 B 后仅一次 `turn/steer`，原审批 ID 仍为待处理，模拟端没有收到审批答复。明确停止 B 后仅一次 `turn/interrupt`。 |
| 环境默认选择“中断并重发”，有待审批请求，客户端按默认策略发送追问。 | [服务端回归](../crates/server/src/orchestration/delivery.rs#L901)复现了默认偏好触发中断。修复后通过 WebSocket 写入并读回 `followUp=restart`，发送 `deliveryIntent=auto`，追问排队，审批仍然保留。显式指定轮次的中断操作仍然有效。 |

**Web 浏览器复测**由独立的 `ice-code-web` 工作区使用 Chromium 和模拟服务执行，8 项集成测试和 243 项关联回归通过。浏览器测试检查发出的命令，上表的本机服务测试另行检查服务端收到命令后的行为。对应的 6 个 Rust 包共 211 项通过，13 项按原配置跳过。

- 在输入框粘贴文件后按 Alt+↑，修改最后一条排队消息，保存后移除另一条。原输入和附件仍在。保存期间切换对话不会抢走新对话的焦点，切换轮次不会把原定发给 A 的消息投递给 B。
- 点击停止时已有替代轮次，浏览器仍发送原轮次 ID。审批期间输入追问，默认只发出 `message.dispatch`。点击拒绝后才出现 `runtime-request.respond`。偏好为排队或中断重发时，普通追问都进入队列。
- 可复核 `apps/web/src/components/ChatView.browser.test.tsx` 和 `apps/web/src/components/chat/useQueuedRunEdit.browser.test.tsx`。

**Web 上传队列单独复测**　`apps/web/src/lib/attachmentUploadQueue.test.ts` 原先仍模拟旧上传 RPC，导致 20 项中的 18 项失败。Web 工作区将测试改为模拟现用 HTTP 直传，保留原有 20 项行为覆盖，新增 7 项 HTTP 错误与重试用例。此次只修改测试文件，生产上传逻辑未变。

- 单独复跑上传队列 **27/27 通过**，覆盖请求参数、认证、文件内容、服务端返回的附件 ID、过期重传、撤权、取消后迟到的响应、草稿恢复及跨环境隔离。
- Web 工作区另报关联回归 **370/370 通过**（不含上传队列），Chromium 聊天集成 **8/8 通过**。独立测试使用模拟 HTTP 响应，真实服务的上传和权限验证见上方附件复测。

## 二、已有基础，仍值得打磨

| 场景 | 目前做到哪一步 | 建议与验收 |
|---|---|---|
| 输入代码与长文本 | [T3 输入框][composer]可开启实时 Markdown，代码围栏内回车保留缩进，粘贴 32 KiB 以上文本可转为附件。Ice Desktop 已有[输入法组合保护和发送快捷键](../crates/desktop-composer/src/view.rs#L448)、[文件标签粘贴](../crates/desktop-composer/src/skill_text.rs#L273)，回车主要由全局发送偏好决定。 | 优先防止代码写到一半被发送。验证拼音选词、代码围栏内换行、列表缩进、强制纯文本粘贴和撤销。长日志转附件前确认目标环境支持普通附件。 |
| 停止与审批 | 此前 Web 在缺少 `threadStop` 时会重查运行项，可能误停下一轮。普通追问也可能触发拒绝审批。Desktop 的[停止按钮](../crates/desktop-composer/src/primary_action.rs#L121)和[无障碍入口](../crates/desktop-app/src/app/workbench/accessible.rs)现在携带当前运行 ID，[服务端](../crates/server/src/orchestration.rs#L1110)再次核对。 | 停止只作用于点击时显示的那一轮。发送追问不代替用户答复审批。切换轮次、排队、定向投递与停止的结果见[复测记录](#rpc-checks)。 |
| 会话分叉与隔离工作树 | [Desktop](../crates/desktop-app/src/app/workbench/checkout.rs)、Web 和[远端接口](../crates/server/src/rpc/commands.rs)已支持按轮分叉和独立工作树。准备失败时不会把任务发到原目录。 | 对照 [T3 工作树与并行任务][threads]，下一步让多个模型分别使用独立会话和工作树，单路失败不影响其他任务。 |
| 长对话换模型 | Ice [交接历史](../crates/server/src/orchestration/transfer.rs#L324)按 64,000 字节预算优先放最近一轮、首轮，再补中间记录。T3 的[跨模型交接][handoff]会结合目标窗口和新消息占用。 | 保留当前优先顺序，按目标模型可用空间给新指令、附件和输出预留余量。切小窗口时说明省略了多少历史。窗口大小来自估算时明确标注。 |
| 诊断与失败恢复 | Ice 有[日志级别和路径](logging.md)、[故障阶段](../crates/core/src/provider/failure.rs#L22)和[未发出消息重试](../crates/desktop-client/src/remote/chat.rs#L427)。Web 的命令白名单未列出 `message.retry-unsent`。T3 有[按环境查看诊断][diagnostics]和[发起排查][triage]。 | 在当前环境看最近失败、运行 ID、提供方、最后成功阶段及脱敏错误。区分模型校验、创建会话、沙箱、模型调用、额度与输出上限。只给明确未投递的消息提供安全重试。 |
| Usage 与额度 | Ice 已有[多环境来源](../crates/desktop-usage/src/sources.rs#L204)、[费用和 Token 两项指标](../crates/ui/src/usage.rs#L49)、[Provider 额度刷新](../crates/desktop-settings/src/providers/quota.rs#L17)。T3 另有 [Limits 页面][usage]。 | 可加按环境、Provider 和通用 MCP 来源看的额度视图，显示数据时间、失败来源、重试和重置时间。未知额度保留未知，重叠来源不直接相加。维持 Ice 现有无账号设计。 |
| 项目与 Git 操作 | Ice 可[提交和推送](../crates/desktop-panels/src/details/repository.rs#L370)，能处理 PR，也有[项目目录发现](../crates/server/src/local/project_folders.rs#L13)。T3 的 [Git 操作][git]和[项目动作][project]把工作树准备、常用脚本和 PR 流程放在工作台内。 | 优先补“查看本次提交范围 → 提交 → 推送 → 建 PR”的可选步骤。每一步显示目标仓库、分支和结果，失败后从失败步骤重试。保留单独提交的入口。 |
| 侧栏组织 | Ice 有置顶、进行中、稍后、已处理、归档，以及[按项目排列](../crates/desktop-panels/src/sidebar/list.rs#L355)。T3 还提供[手动任务组][groups]，组可折叠，组头汇总待处理状态。 | 同一需求横跨 Desktop、Server、Web 时，可以把不同项目的线程放在一组，收起仍看得到待审批。先做手动分组，再考虑批量操作和短时撤销。 |
| 工作流 | Ice [执行器](../crates/server/src/workflows/actions.rs#L62)已有查看运行、问题、恢复、取消等操作，也有定时任务设置。T3 的 [Workflows 实验功能][workflows]有定义编辑器、运行进度和问题收件箱。 | 先做只读运行列表和“正在等我”的问题入口，点击定位到对应线程，再考虑编辑器。单条定时任务继续保留简洁入口。 |

<a id="missing-features"></a>

## 三、还没找到同等完整入口的功能

以下以 Ice Desktop 为主。部分 Ice Web 组件已经存在，能否用还要看服务器能力和权限。顺序按日常收益和依赖关系排列。

| 功能 | T3 Code 里的具体操作 | Ice 建议从哪里开始 |
|---|---|---|
| 回答 Agent 问题时附图 | [每个问题独立保存附件][question]，可只贴图回答允许自定义输入的问题。 | Ice 的[问题面板](../crates/desktop-composer/src/questions.rs#L82)当前保存文字和选项。优先复用上传通道，切题时保留各自附件，不能污染主输入框。 |
| 从这里编辑 | T3 [回到指定消息之前][rewind]，恢复文字、提及和附件。支持的 Provider 可回退对话，独占工作树且有检查点时才可同时恢复文件。 | Ice 默认在新会话中编辑。支持原生回退的内置 Codex 分页会话可在二次确认后回退当前会话。两种方式都保留文件，等待用户手动发送。 |
| 新建临时会话、同题多模型 | [无项目草稿和并行启动][threads]支持临时目录转项目，也能一次选多个模型，分别创建线程与工作树。 | [MCP 已有临时目录路径](../crates/server/src/mcp/threads.rs#L576)。可先开放临时会话。并行发送应依赖工作树隔离，显示将启动的任务数和可能产生的用量，逐个报告启动结果。 |
| 可交互的内置浏览器 | [浏览器面板][browser]可访问开发服务、点选元素、区域标注、录屏，且用户可以从 Agent 手里接管操作。 | Ice 有[内联 HTML 与预览](../crates/server/src/mcp/preview.rs#L13)和[外部浏览器打开](../crates/desktop-app/src/app/workbench.rs#L1786)。先考虑开发服务列表、预览和标注，后续再评估远端传输、隔离、内存与控制权。 |
| 窗口快照、语音输入和朗读 | [SnapShots][snap]可把窗口和可选的辅助功能文本送入草稿。[语音输入][voice]、朗读是独立能力。 | 优先“截取指定窗口 → 预览 → 确认添加”。用户主动决定是否包含界面文本，不自动发送。语音按需求另评估。 |
| 单线程访客分享 | [T3 访客链接][guest]限制在一条线程，访客消息需由主人确认，属于实验功能。 | Ice 已有[环境范围授权](../crates/server/src/sharing/gateway.rs#L166)。若要做访客模式，要在服务端约束线程、附件、实时事件和撤销，不能只在侧栏隐藏其他项目。 |

<a id="roadmap"></a>

## 四、版本建议与待办清单

按上文的验收条件勾选。高、中、低表示现有功能的打磨优先级，★ 标出优先考虑的五项新交互。服务端已支持但客户端仍未接通的项目保持未勾选。

### 0.8.1 候选 · 消息发送与审批

- [x] **高 · Web 普通附件发送**　2026-12-24，Windows 本机调试版通过环境声明、选取、拖放、粘贴、超限拦截、只读提示和服务端权限检查，见[复测记录](#rpc-checks)。
- [x] **高 · Desktop 消息队列**　2026-12-24，Windows 本机通过编辑、移除、Alt+↑、草稿与附件恢复、压缩后单次投递和远端协议复测。
- [x] **高 · 停止与审批**　2026-12-24，Windows 本机服务和 Web 浏览器回归均验证停止目标不会改到下一轮。Web 覆盖 `running` 和 `waiting` 两种状态，分别测试可附反馈和不可附反馈的审批。默认追问只发消息，不会拒绝审批或重启轮次，手动拒绝仍可用。
- [x] **Web 上传队列测试**　2026-12-24，原 18 项失败已消除，[独立复测 27/27 通过](#rpc-checks)。

### 0.8.2 候选 · WSL、远端与文件

- [x] **高 · WSL 和远端右面板**　终端和只读 Diff 跟随当前环境与会话目录。通过独立服务验证观察、操作权限、重连和关闭。已核对 PR 与侧聊接口。
- [ ] **设备复测**　在 Windows 与 WSL 分别打开终端，输出不同标记，切换环境后确认目录与历史保持独立。让机器实际休眠再唤醒，检查旧输出、输入焦点、首条命令的执行次数和关闭过的标签页。
- [x] **中 · 文件编辑**　宽面板并排对照，窄面板上下对照。普通保存不会覆盖冲突，确认写入时仍需匹配对照版本。重载失败保留草稿。
- [x] **中 · Git Diff**　按轮次和单个提交查看改动，支持在当前范围内跨文件搜索。输入内容后按 Enter 切到下一个匹配文件。

**Windows 终端复制 · 12 月 25 日本地源码**　[终端视口](../crates/desktop-terminal/src/viewport.rs#L310)获得焦点后，有选区时 Ctrl+C 复制并取消选中，未选中文字时将 Ctrl+C 交给终端程序。保留 Ctrl+Shift+C 和 Ctrl+Insert。键盘事件测试使用模拟剪贴板，覆盖中文跨行文本、单击空选区和复制后再次中断。已安装的 0.8.0 nightly 仍需使用后两种复制快捷键。

**验证范围**　Windows 本机回环使用真实 PTY 和 WebSocket。另在 Windows 和 Ubuntu-24.04 同时启动独立临时服务，用相同项目、会话和终端 ID，依次连接 Ubuntu、Windows、Ubuntu、Windows。两边分别恢复了各自的进程 ID、目录与输出，未出现对方的标记。还验证了根提交与工作区差异、目录边界和三次文件版本变化。协议测试没有操作日常使用的 Ice，也未覆盖跨机器网络、真实桌面切换或整机休眠。

**权限**　[终端](../crates/desktop-app/src/app/workbench/terminal_connection/remote.rs)用 `terminal.observe` 观察已有终端，具备操作权限时用 `terminal.attach`，写入和调整尺寸复用同一连接。重连只请求快照与后续输出。Git 查询要求 `filesystem:read`。PR 的评审指南有读写接口，完整 PR 面板还需要列表、评论和检查状态。侧聊可通过 `orchestration:operate` 发起 `thread.fork`，Desktop 的侧聊生命周期和提升操作仍依赖本地 Session，远端继续禁用这两个入口。

**差异来源**　[轮次投影](../crates/server/src/rpc/projection.rs)的 `iceDiffTurnCount` 对应本地轮次序号，排队和继承历史不参与编号。请求单轮时核对返回的 `iceRunId`。Git 列表提供当前 HEAD 可达的最近 100 次提交，单个提交按第一父提交比较，根提交与空树比较。跨文件预览最多 500 个文件、合计约 1 MiB 补丁文本。正常浏览本地工作区仍按选择加载单文件补丁。

**回归记录**　2026-12-24，8 个相关 Rust 包共 230 项通过、13 项按原配置忽略。工作区编译和格式检查通过，Clippy 保留 `crates/server/src/local.rs` 原有的参数数量告警。独立 Web 工作区 259 项定向回归和 3 项 Chromium 整页联测通过，覆盖终端权限与重连、文件冲突、跨文件查找，以及旧会话不在侧栏快照时从聊天页打开首轮 Diff。Web 浏览器测试使用模拟环境，和上述跨系统协议测试分开执行。

<a id="references-and-stash"></a>

### 0.8.3 候选 · 引用与草稿

- [x] **★ 引用回复**　选中同一条[助手回复][composer]中的文字后点击「引用」，可在输入框上方添加评论。点击草稿的「引用」或已发消息里的引用卡片可跳回原消息。按消息 ID、选区前后文和 UTF-16 位置定位，原文已变化时仍可查看当时的选段。
- [x] **★ 代码批注**　在 [Files][line-review] 选中文字，点工具栏的批注按钮，保留整行和未保存的编辑。在 Diff 中拖选行，点搜索框旁的行号按钮。统一和分栏布局、工作区、单轮和单提交都可批注。每条批注可以单独评论或移除，最后一起发送。
- [x] **★ 终端引用**　[选中终端输出][terminal-selection]后点击工具栏的引用按钮。文字、终端标识、标签和行号在引用时保存，后续输出或滚动不会改变已选内容。
- [x] **★ Prompt Stash**　聊天输入框获得焦点时按 Ctrl+S [暂存草稿][stash]。空输入框有一份时直接恢复，多份时显示列表。点归档图标也可选择或删除。当前有输入时取回另一份，会把当前草稿换进暂存。文件编辑器仍用 Ctrl+S 保存。

**Desktop 暂存范围**　[暂存列表](../crates/desktop-composer/src/stash.rs)保存在当前工作区内存中，每个环境的主聊天最多 20 份，同环境可跨对话取回。侧聊独立。草稿包含文字、提及、附件、引用及评论。同一对话还会恢复模型选项，跨对话沿用目标对话的模型和权限。编辑排队消息期间先保存或取消编辑。关闭应用后暂存清空，磁盘文件附件仍依赖原路径。

**跨端消息**　[引用格式](../crates/core/src/prompt_context.rs)使用 `t3-citation` 携带助手选段，`t3-context` 与 `message.context.records` 关联代码和终端快照。[服务端](../crates/server/src/rpc/commands.rs)在首发、后续消息和队列编辑中保存快照，[历史和队列](../crates/server/src/rpc/projection.rs)返回原始记录。发送给模型时展开为可读文字，不重新读取文件或终端。选区与评论都属于发给模型的内容，请在发送前检查敏感信息。

**回归记录**　2026-12-25，9 个相关 Rust 包分组复测合计 273 项通过、14 项按原配置忽略。Iced 无窗口测试覆盖重复文字的选区位置、引用卡片点击、统一和分栏 Diff 拖选、带附件的草稿暂存和恢复。本机通过真实分享连接编辑排队消息，验证文件、图片、代码批注和终端快照一起保留。Windows ConPTY 启动曾耗时 3.64 秒并超过测试时限，保持原门槛单独复测及重跑整个 Server 库均通过。工作区编译、格式检查通过，Clippy 仍有 `server/src/local.rs:90` 既有的参数数量提示。

**Web**　独立工作区报告 424 项关联测试和 7 项 Chromium 集成测试通过，覆盖 `initialMessage.context`、`message.dispatch.context` 和 `queued-run.edit.context`。暂存保存在当前浏览器，按环境隔离，不跨设备同步。浏览器测试使用模拟服务。本轮未调用真实模型，未在已安装的 Desktop 与 WSL 上完成交互式联测。

### 0.8.4 候选 · 历史编辑与并行任务

**12 月 25 日迁移记录**　对照 T3 Code `43dc7ddc9` 的 `useTimelineRewind`、`ThreadForkService` 和 `ThreadLaunchService`。已完成的助手回复可[分叉](../crates/server/src/orchestration/transfer.rs)，保留选定轮，排除后续消息和排队任务。默认沿用源会话目录，两边可见同一批文件修改。内置 Codex 有精确轮次标识时使用原生分叉，其他情况使用有长度限制的上下文交接。侧聊仍从最近稳定轮创建。

**工作树**　[Desktop 选择器](../crates/desktop-app/src/app/workbench/checkout.rs)用于分叉和新对话。可填写起始分支、标签或提交，新分支留空时自动命名。Web 分叉时使用源目录的 `HEAD`，新对话可选基准分支。会话历史与文件版本分别选择，工作树不复制未提交修改，也不恢复所选回复当时的文件。服务端[先准备目录再启动会话](../crates/server/src/orchestration/checkout.rs)，失败时保留草稿，回收未被采用的工作树。

**远端**　环境分别声明 `threadFork` 和 `worktreeLaunch`。普通分叉要求 `orchestration:operate`，新建工作树额外要求 `source-control:write`。使用客户端生成的目标 ID 等待侧栏同步，离开源会话后不自动跳转。超过 5 秒未收到目标时提示从侧栏打开。

| 建议顺序 | 验收要点 |
|---|---|
| 1. 从指定回复分叉 | 本机、WSL 和 Web 都保留选定轮，排除后续消息。Web 的 `useTimelineRewind.ts` 会预先生成目标线程 ID，服务端创建、侧栏投影与客户端跳转要指向同一线程。核对[能力声明](../crates/server/src/rpc/projection/active.rs#L110)，保持侧聊可用。 |
| 2. 选择独立工作树 | 复用[工作树准备和失败清理](../crates/server/src/mcp/worktrees.rs#L99)。在新目录完成准备后才发消息。模拟创建失败，确认原目录没有收到任务或文件改动。 |
| 3. 分叉后编辑 | 从用户消息开始编辑时，只继承它之前的历史。编辑第一条消息时，分叉历史为空。恢复原文、附件、提及和引用到草稿，等待用户发送，原对话保持不变。 |
| 4. 同题多模型 | 每个模型单独创建线程和工作树。某一路启动失败时，其他任务可以继续，重试只作用于失败的那一路。 |

- [x] **普通分叉与独立工作树**　Desktop、本地服务、远端协议和独立 Web 工作区已接通。工作树准备失败时不会在原目录执行。
- [x] **外部会话与原生续聊**　按环境、项目和工作树选择外部会话，导入后绑定原生标识，已绑定记录直接打开。已完成的回复可继续使用按轮分叉。各驱动的存储边界与验收情况见[会话迁移](agent-session-import.md)。
- [x] **单条会话导出**　[Markdown](agent-session-import.md#session-export) 可离线阅读。[Codex 独立副本](agent-session-import.md#从-ice-导出-codex-独立副本)使用新原生 ID，双方后续消息各自保存。
- [x] **跨环境迁移可见问答（实验性）**　选择另一个在线环境的项目，创建可独立继续的对话，保留源端。文件、附件和原生会话身份不随消息发送。详见[与 T3 Code 跨机器交接的区别](agent-session-import.md#在另一台机器上继续)。
- [x] **跨环境迁移的恢复与导航**　支持预检目标模型、等待指定轮次、重连后核对已有副本、恢复待办、保留置顶与排序，以及双向跳转。Windows、WSL2 与远端 Linux 已完成[六个方向的服务端验证](agent-session-import.md#2026-12-26-三环境验证)。
- [x] **★ Edit from here**　悬停已发送的用户消息，点铅笔。默认在新会话中编辑。符合条件时可选择回退当前会话，文件不回退。
- [x] **同一条 Codex 会话往返**　Desktop 和 Server 已接入[显式交接](agent-session-import.md#native-round-trip)。用原 ID 在 CLI 追加消息，退出 CLI 后点「同步并返回 Ice」。Windows [隔离实测](agent-session-import.md#native-round-trip-test)已覆盖从任一端开始、写入冲突、重启、去重和外部回退。安装版交互、WSL 和远端同 ID 往返待点验。
- [x] **本机跨会话协作**　参照 T3 CLI 的 `thread list / show / start / send`，通过[Ice CLI](thread-cli.md)操作同一环境的运行中服务。Windows 隔离联测已覆盖忙时排队、并发等待、审批阻塞、超时保留任务和独立工作树。安装版 Desktop 与 Linux 待点验。
- [ ] **多模型并行**　同一提示词分别启动独立线程和工作树，发送前说明任务数与用量影响，分别展示各自结果。

**回归记录**　2026-12-25，6 个相关 Rust 包共 218 项通过、13 项按原配置忽略。通过[本机分享连接和临时 Git 仓库](../crates/desktop-app/src/app/workbench/remote.rs#L547)验证普通分叉、权限、目标 ID、继承轮次和文件隔离。[服务端回归](../crates/server/src/rpc/tests.rs#L721)覆盖无效起点、创建失败回收和目标冲突。Iced 无窗口测试覆盖延迟跳转、切走后保留草稿，以及输入框动画首尾帧零像素偏差。工作区编译和格式检查通过，Clippy 保留 `server/src/local.rs` 的既有参数数量提示。

**Web**　独立工作区报告 11 项定向测试通过。扩展回归 273 项通过、14 项失败，均可用修改前代码复现，涉及既有命令、运行时订阅及 Linear 侧栏。类型、lint、格式和国际化检查通过。浏览器使用模拟 RPC，本轮未在已安装客户端、实际 WSL 或跨设备环境调用真实模型验证分叉。

#### 从这里编辑 · 2026-12-25

对照 T3 Code 的 `TimelineUserMessageRow`、`useTimelineRewind`、`rewindToMessage` 和 `CodexThreadRevert.ts`。入口位于用户消息旁。会话正在执行任务、消息还在队列中、侧聊、系统投递和轮内追加消息均不提供编辑入口。两种方式都会先准备附件，恢复失败时不创建分叉、不回退。成功后把文字、文件提及、会话链接、引用快照和附件放回输入框，不自动发送。

- **在新会话中编辑**　`thread.fork` 的 `sourcePoint` 使用 `{type: "before_run", runId}`。服务端根据真实轮次 ID 定位，只继承目标轮之前的历史。编辑第一轮时历史为空。源会话和已有草稿保留。可沿用原目录或选择独立工作树。准备期间切走，草稿仍归新会话，不抢当前焦点。
- **回退当前会话**　只对内置 Codex 同一原生会话内可核对的连续轮次开放。要求没有待发消息，Desktop 输入框已有草稿时需先暂存。服务端先读取原生会话，确认 `historyMode` 为 `paginated`。再次确认后，服务端保留原会话 ID，恢复加载 Codex 会话，逐页检查原生轮次，再调用 [`thread/revert`](../crates/providers/codex/src/revert.rs)。收到原会话的成功响应才[截断 Ice 历史](../crates/server/src/orchestration/rollback.rs)。选中消息及其后的历史都会移除，工作区文件和其他会话保持原样。
- **远端**　需要 `orchestration:operate`。新会话编辑检查 `threadFork` 和 `editFromHere`，独立工作树另需 `source-control:write`。原地回退检查 `conversationRollback`、候选轮次和 `thread.rollback.check` 的 `available`。确认时 `thread.rollback` 携带原先选中的 `beforeRunId` 和 `expectedLastRunId`。末轮变化后旧请求失效。未启用工作区文件回退。

**回归结果**　10 个相关 Rust 包共 298 项通过，16 项按原配置忽略。覆盖铅笔点击、草稿与焦点、远端原件缺失、二次确认、末轮变化及并发写入。格式检查与工作区编译通过。Clippy 保留 `server/src/local.rs` 参数数量和 `providers/codex/src/slash.rs` 测试模块位置两处既有提示。独立 Web 工作区报告 11 条 Chromium 回归、135 条关联单测和 2 条协议测试通过。

**验证范围**　使用隔离的 Codex CLI 0.177.3 app-server、本地模拟模型响应和临时 Ice 数据库验证两轮回退、旧请求失效、文件保留及重开后的历史。立即重开临时数据库时曾出现一次目录锁占用，后续两次完整验证通过。尚未在已安装的 Desktop、真实 WSL 和跨设备 Web 环境完成联测。

### 待定版本 · 继续打磨

- [ ] **中 · 上下文交接**　结合目标模型窗口和本次输入调整历史预算，说明省略范围和估算依据。
- [ ] **中 · Usage**　按环境、Provider 和通用 MCP 来源展示额度、更新时间、重置时间及失败来源。
- [ ] **中 · 输入框**　完善 Markdown、代码块换行和缩进、大段粘贴转附件，复测中文输入法与撤销。
- [ ] **Desktop 字体管理**　统一[默认中文字体](../crates/ui/src/typography.rs)、字重和缺字回退顺序，避免同一段文字因本机安装的字体不同而换字形。
  - **Windows 隔离实测（2026-12-27）**　本机 Noto Sans SC 可变字体在 `fontdb` 中登记为 100。指定该字体并请求 400 时，`cosmic-text 0.15` 选中了微软雅黑 UI。登记常用字重并将 Noto 设为汉字首选回退后，9 次测试中正文、混排和代码注释均命中 Noto。仅加载内置字体与 Noto 时，Emoji 和「𠮷」缺字。
  - **候选方案**　保留 iced 和 `cosmic-text`，沿用 Geist、Geist Mono 和 Lucide，评估随包提供许可明确、版本固定的 Noto Sans SC。由 Ice 管理默认字体和字重，保留系统缺字回退与用户指定的终端字体。核查 iced 初始化和两个 SVG 渲染后端的重复扫描，单独跟踪 `mstmc.ttf` 解析警告。
  - **验收**　在 Windows 和 Linux 的 wgpu、tiny-skia 下核对界面、对话、输入框和代码注释实际命中的字体及字重。复测 Emoji、生僻字、其他语种、终端 Nerd Font 图标和 SVG 文字，记录字体扫描次数、启动耗时、内存与安装包体积变化。
- [ ] **中 · 诊断日志**　按环境查看实时日志和近期失败，区分失败阶段与能否安全重试。可复用[模型校验与沙箱复测场景](model-capability-retest.md)。
- [ ] **低 · Workflows**　提供运行列表、进度、待回答问题和定义管理入口。
- [ ] **项目与 Git 操作**　整合项目脚本、提交、推送和创建 PR，支持从失败步骤继续。

### 待定版本 · 其余新交互

- [ ] **问题附件**　回答 Agent 的问题时可以粘贴图片或附文件，各题的草稿相互独立。
- [ ] **临时对话**　无项目也能开始，之后可以原地转成项目。
- [ ] **自定义线程分组**　跨项目组织、折叠和批量管理线程，显示组内待处理状态。
- [ ] **内置浏览器**　预览开发服务，支持点选元素、标注、录屏与控制权交接。
- [ ] **窗口快照**　捕获指定窗口，预览并确认后加入草稿，可选择是否包含辅助功能文本。
- [ ] **语音交互**　分别评估语音输入、音频消息和回复朗读。
- [ ] **单线程访客分享**　限定可见范围，主人确认消息后才执行，并支持立即撤销访问。

### 跨端验收与范围

在 Windows 本机、WSL 和桌面宽度 Web 上复测各端支持的操作。重点检查误发、丢草稿、串轮次和误答审批。休眠恢复后核对数据来源，分别验证断连和权限不足时的反馈。验收通过后在对应项旁记录验证版本和覆盖的环境。

现阶段保留 Ice 的本机主题、多环境视图和无账号设计。T3 的移动端、托管连接和账号体系未列为本轮目标。Provider 方面，Ice 的[内置驱动和通用 ACP](../crates/core/src/provider.rs#L157)与 T3 的[专用驱动名单][providers]不同。通过 ACP 能启动某个 Agent 时，仍要逐项验证模型、推理档位、权限、上下文、用量和恢复能力，再决定是否值得新增专用驱动。

[composer]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/docs/user/composer.md
[queue]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/apps/web/src/components/chat/QueuedRunsControl.tsx#L198
[terminal]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/docs/user/terminal.md
[diff]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/docs/user/diffs.md
[threads]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/docs/user/thread-sidebar.md
[handoff]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/docs/user/portable-handoffs.md
[diagnostics]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/docs/user/diagnostics.md
[triage]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/apps/web/src/hooks/useStartTriage.ts#L35
[usage]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/docs/user/usage.md
[git]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/apps/web/src/components/GitActionsControl.tsx#L1248
[project]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/docs/user/t3-json.md
[groups]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/apps/web/src/components/sidebar/SidebarThreadGroup.tsx#L246
[workflows]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/docs/user/workflows.md
[line-review]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/apps/web/src/components/files/FilePreviewPanel.tsx#L1341
[terminal-selection]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/apps/web/src/components/ThreadTerminalDrawer.tsx#L891
[stash]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/apps/web/src/components/chat/useComposerStash.ts#L98
[question]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/docs/user/question-attachments.md
[rewind]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/apps/web/src/components/chat/useTimelineRewind.ts#L93
[browser]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/apps/web/src/components/preview/PreviewView.tsx#L840
[snap]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/docs/user/snap-shot.md
[voice]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/docs/user/voice-input.md
[guest]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/docs/user/guest-links.md
[providers]: https://github.com/pingdotgg/t3code/blob/6269920a6c4a39b465dea305b9f86a0a43d6a526/README.md
