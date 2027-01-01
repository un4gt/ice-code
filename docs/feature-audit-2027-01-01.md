# ICE Code 功能巡检 · 2027-01-01

本轮检查主仓库的 Desktop、Server 和内置提供方。基线为 `8e83645` 加巡检时的本地变更，结论适用于这份工作区。独立 Web、Mobile、已发布安装包未做全量验收。范围参考[功能对照](t3code-feature-review.md)、[桌面端与 Web 差异](desktop-web-parity.md)和[会话验收手册](session-manual-acceptance.md)。

3 个子代理分别检查 A、B、C 三个范围，每个范围 5 组，每组 3 项。共 15 组、45 项。数量按功能统计，同一原因可能影响多项功能。

| 检查范围 | 有问题 | 可能有问题 | 没问题 | 需要人工操作 |
|---|---:|---:|---:|---:|
| [A 桌面交互](#a-桌面交互) | 3 | 2 | 9 | 1 |
| [B 消息与提供方](#b-消息与提供方) | 2 | 1 | 11 | 1 |
| [C 环境与会话](#c-环境与会话) | 3 | 2 | 4 | 6 |
| **合计** | **8** | **5** | **24** | **8** |

本表已纳入同日 Claude 托管脚本复核。初查直接执行了旧安装目录里的脚本，漏看了宿主启动时加载内嵌脚本的步骤。根据启动路径和复测结果，更新了 B1.2、B2.1、B3.2、B3.3 的证据和结论。

**有问题**表示已有复现结果，或源码能确定触发条件与错误路径。**可能有问题**表示还需确认边界、时序或产品预期。**没问题**表示在列出的检查范围内未发现异常。**需要人工操作**表示关键结论依赖真机、外部服务或已安装的应用。表中最后一列是复测步骤，未标明实测的步骤均为建议验收方式。

## 修复进度与后续顺序

上表和各分项保留巡检时的结论。8 项已确认问题中，4 项已修复并复测，4 项待处理。

| 已修复 | 验证范围 | 本地提交 |
|---|---|---|
| [A3.2 历史输入](#a3-输入与草稿) | 撤销和重做同步恢复正文与引用 | `bdc24e9` |
| [C3.2 原地回退（实验性）](#c3-分叉回退与导出) | 模拟 Codex 回执丢失、存储失败和重启恢复 | `0b1e8fb` |
| [C4.3 远端保存](#c4-分页同步与文件) | 本机回环验证增量保存、大替换和冲突时保留草稿 | `19e12d1`、`4fc8e6c` |
| [C5.3 并发日志](#c5-用量与维护) | Windows 多进程共写时单文件不超过 8 MiB | `bae8208` |

1. 优先核对服务端的两处差异。B2.1 手动压缩的各个入口应执行相同的队列检查，B5.2 远端能力标记应与提供方实际行为一致。
2. 修复选区与定位。A2.2 忽略迟到的 Diff 响应时应保留当前选区，A5.2 引用重复文字后应跳回选中的位置。
3. 继续按表中步骤核实 5 项疑点和 8 项人工验收。

## 验证记录

**整理提交时复测**　Windows 上执行 `cargo test --locked --workspace --no-fail-fast -j 3 -- --test-threads=3`，571 项通过，0 项失败，36 项默认忽略。格式检查、全工作区编译检查、全目标 Clippy（`-D warnings`）均通过。Claude 桥接脚本配合模拟 CLI 另跑 18 项，全部通过。

**前期巡检与专项实验**

- 在 Windows 隔离数据目录执行 `cargo test --locked --workspace --no-fail-fast -j 3`。初查 557 项通过，加入问答输入和 Claude 升级回归测试后复测 559 项通过，0 项失败。36 项默认忽略，其中 9 项 Claude 测试已另行执行并通过。其余 27 项未单独执行，包括依赖真实提供方、Chromium、SSH、系统通知和图形环境的用例。
- Node 24.19.0 使用 SDK 0.3.321 和模拟 CLI 运行 [Claude 桥接测试](../crates/providers/claude/src/fixtures/sidecar.test.mjs)。工作区脚本通过 18/18，直接加载 `e6229bed` 历史脚本仅通过 7/18。原宿主会在临时目录运行内嵌脚本，旧路径用于定位 SDK。这 11 项失败不能用来推断默认启动的表现。
- 复测时，[全新安装](../crates/providers/claude/src/setup.rs#L191)与[复用已有 SDK](../crates/providers/claude/src/setup.rs#L98)生成的脚本分别通过 18/18，Claude Rust 测试含默认忽略项全部 20 项通过。测试未调用真实模型。[显式指定的脚本](../crates/providers/claude/src/lib.rs#L917)由部署方维护。详见[安装和验证方法](../crates/providers/claude/src/sidecar/packaging.md)。
- 独立日志实验使用工作区的日志实现。两个进程先同时打开同一组件的当天日志，各写 20 条 256 KiB 负载。两次实测单文件分别达到 10,489,040 和 10,489,062 字节，均超过 8,388,608 字节限制，见 C5.3。
- 远端文件实验使用临时工作区、仅监听本机的分享服务和 Desktop 的 `Remote` 客户端。三次请求都使用当前文件版本，按 4 KiB、300 KiB、4 KiB 顺序调用 `workspace.saveFile`，结果见 C4.3。

## Codex 追加消息如何判读

Codex 支持在当前轮次追加指令。队列中的消息也能转为追加。[请求](../crates/providers/codex/src/lib.rs#L552)携带目标轮次和客户端消息 ID。[服务端](../crates/server/src/orchestration/delivery.rs#L491)在提交成功后才从队列中移除该项。[桌面消息卡片](../crates/desktop-transcript/src/transcript/cards.rs#L114)优先显示回执状态。

| 界面文字 | 含义 |
|---|---|
| 立即引导 / `Steer` | 追加消息标记，记录中没有回执字段时使用。 |
| 已提交 · 尚未确认纳入会话 / `Submitted · inclusion unconfirmed` | 提交请求已成功，尚未收到匹配的纳入回执。 |
| 已纳入会话 / `Added to conversation` | 收到了[匹配该消息 ID 的原生事件](../crates/providers/codex/src/lib.rs#L892)。这只能证明消息已纳入对话，任务执行结果要看后续输出。 |

复测时在一个活动轮次内连续追加两条，核对各自状态和顺序。等待回执时避免重复提交。收到回执后若界面没有变化，对比当前卡片与重新打开后的状态，同时检查网络重试提示和工作中标志。

## A 桌面交互

### A1 文件与编辑器

| 功能 | 结论 | 证据与边界 | 复测步骤和预期 |
|---|---|---|---|
| A1.1 打开文件与跳行 | 没问题 | [同文件重定位](../crates/desktop-panels/src/files.rs#L239)与[字素列号转换](../crates/desktop-panels/src/files/editing.rs#L117)均有处理。 | 依次点击 `notes.txt:1537:3`、`notes.txt#L11C3`，两次都应看见目标行及第 3 列光标。 |
| A1.2 连续编辑焦点 | 没问题 | 状态提示位于[独立头部](../crates/desktop-panels/src/files.rs#L1055)。[焦点回归测试](../crates/desktop-panels/src/files.rs#L1430)通过。 | 只点一次编辑区，输入 `ab`、保存、继续输入 `c`，应得到 `abc`。 |
| A1.3 本地保存及外部冲突 | 没问题 | [保存前复核磁盘版本](../crates/workspace/src/files/save.rs#L35)，[重载失败保留编辑](../crates/desktop-panels/src/files.rs#L1942)。 | 外部改写后发起覆盖，再制造一次外部改动。确认能看见最新版本，重载失败不丢草稿。 |

### A2 Diff 与终端

| 功能 | 结论 | 证据与边界 | 复测步骤和预期 |
|---|---|---|---|
| A2.1 Diff 范围与搜索 | 没问题 | [切换范围](../crates/desktop-panels/src/diff/review.rs#L142)和[匹配循环](../crates/desktop-panels/src/diff/review.rs#L747)覆盖路径及补丁正文。 | 切换提交、轮次，用中文、不同大小写的英文和文件名搜索，检查下一处匹配可回到首项。 |
| A2.2 文件与 Diff 行批注 | 有问题 | [Diff 更新](../crates/desktop-panels/src/diff/review.rs#L122)在[检查请求编号](../crates/desktop-panels/src/diff/review.rs#L187)前清空行选区和锚点。普通文件另有[反向选择测试](../crates/desktop-panels/src/files.rs#L1547)。 | 延迟 A 的响应，切到 B，B 返回后选行，再放行 A。此时 B 的选区会丢失，应仍可生成 B 的批注。 |
| A2.3 终端复制、引用和重开 | 没问题 | [选中文字快照](../crates/desktop-terminal/src/grid.rs#L221)和[视图身份检查](../crates/desktop-terminal/src/lib.rs#L729)避免取到别的输出。 | 复制两行并加入草稿，继续产生输出后关闭再打开，引用应保持原文。 |

### A3 输入与草稿

| 功能 | 结论 | 证据与边界 | 复测步骤和预期 |
|---|---|---|---|
| A3.1 换行与中文输入法 | 需要人工操作 | [按键处理](../crates/desktop-composer/src/view.rs#L574)区分输入法预编辑及发送偏好。[模拟测试](../crates/desktop-composer/src/preedit/tests.rs#L9)覆盖候选框位置。 | Windows 中文输入法下用 Enter 选词，确认不误发。用 Shift+Enter 换行，切换发送快捷键再测一次。 |
| A3.2 历史输入、撤销与重做 | 有问题 | [调取历史](../crates/desktop-composer/src/lib.rs#L816)会替换独立引用，[撤销快照](../crates/desktop-composer/src/skill_text/history.rs#L24)不包含它们。[发送](../crates/desktop-composer/src/lib.rs#L1237)仍会合成这些引用。 | 从空框按 ↑ 调出含批注的历史，再按 Ctrl+Z，文字撤销后旧引用可能被带入下一条消息。用两条引用不同的历史逐次撤销、重做，文字和引用应同步。 |
| A3.3 暂存草稿与附件 | 可能有问题 | [交换草稿](../crates/desktop-composer/src/stash.rs#L72)时取走 `fresh_context`，仅同一会话恢复时回填。该值影响[下一次发送](../crates/desktop-composer/src/lib.rs#L1393)。 | 在 A 暂存附件草稿，在有历史的 B 执行 `/clear` 后恢复 A。对比 B 为空和已有输入时的上下文重置状态，明确重置应跟随会话还是草稿。 |

**A3.2 后续修复**　上表保留巡检基线。聊天输入框用 ↑、↓ 切换历史时，[撤销记录](../crates/desktop-composer/src/skill_text/history.rs)同时保存正文和引用卡片。Ctrl+Z 撤回空输入框时清空历史引用，Ctrl+Y 或 Ctrl+Shift+Z 恢复相应引用。普通文字编辑保留当前卡片。[回归用例](../crates/desktop-composer/src/skill_text/tests.rs)在代码批注和终端引用之间切换，撤回后检查下一条待发送消息的内容。

### A4 对话与媒体

| 功能 | 结论 | 证据与边界 | 复测步骤和预期 |
|---|---|---|---|
| A4.1 长消息折叠与虚拟滚动 | 没问题 | [折叠判定](../crates/desktop-transcript/src/transcript/cards/prompt_body.rs#L315)和[滚动窗口测试](../crates/desktop-transcript/src/transcript/windowing.rs#L372)覆盖宽度变化和未挂载轮次定位。 | 滚动长对话，展开再收起，改变窗口宽度，跳转首尾，确认内容和定位稳定。 |
| A4.2 代码、表格与公式复制 | 没问题 | [代码原文复制](../crates/desktop-transcript/src/transcript/prose.rs#L981)与[表格导出](../crates/desktop-transcript/src/transcript/table/export.rs#L213)覆盖空单元格、转义和公式。 | 复制有中文、竖线、绝对值公式、空格和空列的表格，核对 Markdown 与 CSV。折行代码应复制原文。 |
| A4.3 图库、HTML 与链接 | 可能有问题 | [裸链接规则](../crates/desktop-transcript/src/transcript/prose.rs#L170)对中文全角括号等先分段，可能截断合法路径。[图库](../crates/desktop-transcript/src/gallery.rs#L140)和 [HTML](../crates/desktop-transcript/src/html_render.rs#L483)需区分来源。 | 对比裸链接和显式 Markdown 链接复制得到的 `https://example.org/图（旧）.html`，检查是否只保留到“图”。另测打开原图与 HTML。 |

### A5 侧栏、引用与设置

| 功能 | 结论 | 证据与边界 | 复测步骤和预期 |
|---|---|---|---|
| A5.1 侧栏滚动与会话拖放 | 没问题 | [拖放区域](../crates/desktop-panels/src/sidebar/thread_row.rs#L471)与[交互测试](../crates/desktop-app/src/app/workbench/interaction_tests.rs#L6375)覆盖取消、重复拖放和保留草稿。 | 滚动后把同一会话拖入已有文字的输入框两次，仅出现一份引用。拖出取消时不切换会话。 |
| A5.2 引用回复与原文定位 | 有问题 | [匹配算法](../crates/desktop-transcript/src/transcript/selection/geometry.rs#L127)只枚举非重叠的 `match_indices`，[回跳高亮](../crates/desktop-transcript/src/transcript/selection.rs#L318)依赖该结果。 | 在“哈哈哈”中选后两个字引用，点击回跳会定位前两个。应仅高亮第 2、3 个字。 |
| A5.3 主题、关于与许可证 | 没问题 | [许可证返回](../crates/desktop-settings/src/panels.rs#L573)和[远端跟随本机主题测试](../crates/desktop-app/src/app/workbench/interaction_tests.rs#L5470)覆盖这两条路径。 | 切换外观，打开远端，再从关于进入许可证并点击返回，应回到关于，主题不变。 |

## B 消息与提供方

### B1 发送与队列

| 功能 | 结论 | 证据与边界 | 复测步骤和预期 |
|---|---|---|---|
| B1.1 发送、编辑与移除排队项 | 没问题 | [队列交互](../crates/desktop-composer/src/queue.rs#L135)与[服务端约束](../crates/server/src/orchestration/delivery.rs#L284)核对附件、目标及发送状态。 | 连发带附件的消息，修改第二项、移除第三项。确认顺序和附件正确，发送中的项不可再改。 |
| B1.2 立即发送与 Steering | 没问题 | Codex 的追加与回执见上。Claude 的[追加测试](../crates/providers/claude/src/fixtures/sidecar.test.mjs#L127)在新装和升级的托管脚本上均通过。 | 在活动轮次追加两次。应保持同一轮，按各自消息 ID 核对回执，不出现重复发送。 |
| B1.3 停止当前轮与暂停队列 | 没问题 | [中断前记录暂停](../crates/server/src/orchestration.rs#L1178)，[自动推进](../crates/server/src/orchestration/delivery.rs#L541)检查暂停状态。手动停止回归测试通过。 | 排队两条后停止当前轮。确认两条继续等待，手动发送其中一条不会放行另一条。 |

### B2 上下文与交互

| 功能 | 结论 | 证据与边界 | 复测步骤和预期 |
|---|---|---|---|
| B2.1 占用显示与手动压缩 | 有问题 | Claude 托管脚本的 [`iceContextUsage` 测试](../crates/providers/claude/src/fixtures/sidecar.test.mjs#L286)已通过。手动压缩仍有独立路径差异，[普通发送](../crates/server/src/orchestration/delivery.rs#L77)会检查队列，[启动已编辑项](../crates/server/src/orchestration/delivery.rs#L564)没有同样检查。 | 在暂停的两项队列中把第二项改成无附件的 `/compact`，点立即发送。该入口也应拒绝越过第一项进行压缩。 |
| B2.2 压缩中排队与恢复 | 没问题 | [标记目标轮次](../crates/server/src/orchestration/delivery.rs#L209)和[完成处理](../crates/server/src/orchestration.rs#L1795)覆盖最后一次压缩和暂停状态。 | 压缩中追加两条，重复发送完成事件，确认仅当前轮次收到且各一次。拒收时消息应保留。 |
| B2.3 审批和用户问题 | 没问题 | [审批身份检查](../crates/server/src/orchestration.rs#L1213)与[问题映射](../crates/server/src/orchestration/delivery.rs#L660)区分所属任务。 | 同时产生主任务、子任务审批和问题，批准其中一项，其他项应保留。答题不应修改输入框草稿。 |

### B3 重试与后台任务

| 功能 | 结论 | 证据与边界 | 复测步骤和预期 |
|---|---|---|---|
| B3.1 Codex 断流、重试和结束 | 没问题 | [重试事件](../crates/providers/codex/src/retry.rs#L5)读取 `willRetry`，[恢复判据](../crates/server/src/orchestration/retry.rs#L62)区分旧工具完成和新输出。实际重连由 Codex app-server 执行。 | 回放重试、旧工具完成、新输出、终态失败。提示应只归属该轮，旧工具结束不能提前清除重试。 |
| B3.2 Claude 后台时限、保活与清理 | 没问题 | [当前脚本](../crates/providers/claude/src/sidecar/sidecar.mjs#L133)给明确后台且未指定时限的命令补两小时。[后台唤醒与跨轮 PID 测试](../crates/providers/claude/src/fixtures/sidecar.test.mjs#L401)及停止回收模拟测试均通过。 | 在隔离目录启动一个短时后台任务，跨轮核对 PID 和完成通知，再验证显式时限及归档、退出时的清理。 |
| B3.3 子代理结果回到主任务 | 可能有问题 | Claude 的[四项并行任务测试](../crates/providers/claude/src/fixtures/sidecar.test.mjs#L362)在新装和升级的托管脚本上均通过。仍需验证 [Codex 主任务待审批时的通知处理](../crates/server/src/orchestration/delegation.rs#L99)。 | 让唯一子任务在主任务等待审批时完成，批准后核对是否自动收到一次结果。 |

### B4 内置提供方

| 功能 | 结论 | 证据与边界 | 复测步骤和预期 |
|---|---|---|---|
| B4.1 OpenCode v2 发现与模型 | 没问题 | [版本及运行目录](../crates/providers/opencode/src/instance.rs#L326)和[模型目录](../crates/providers/opencode/src/instance.rs#L179)有校验。模拟协议测试通过。 | 用已启用和禁用模型检查列表，核对默认值、Fast 及思考级别，空目录重试后重新读取。 |
| B4.2 Antigravity 提问与工具 | 需要人工操作 | [提示词追加](../crates/providers/antigravity/src/lib.rs#L410)与 [ACP 会话初始化](../crates/providers/acp/src/lib.rs#L499)按能力接入。[模拟测试](../crates/providers/antigravity/src/tests.rs#L392)覆盖表单和迟到事件。 | 在支持 `systemPrompt.append` 的环境请求多选确认，检查新建和恢复时是否调用 `ask_question`，收到答案后能否继续。 |
| B4.3 Pi 权限 | 没问题 | [工具策略](../crates/providers/pi/src/lib.rs#L261)与[权限测试](../crates/providers/pi/src/tests.rs#L146)区分工具来源和授权范围。 | 分别选择监督、自动接受编辑、完全访问。检查内置编辑和命令审批，受限模式缺少权限钩子时应拒绝运行。 |

### B5 通用能力与等待状态

| 功能 | 结论 | 证据与边界 | 复测步骤和预期 |
|---|---|---|---|
| B5.1 通用 ACP 命令、模型及思考级别 | 没问题 | [早到的命令更新](../crates/providers/acp/src/lib.rs#L239)和[当前模型选项](../crates/providers/acp/src/session.rs#L203)均有处理。 | 先发命令更新再返回会话，核对两个菜单。切换模型后只应显示当前模型支持的选项。 |
| B5.2 远端能力与模型选项 | 有问题 | [远端投影](../crates/server/src/rpc/projection/active.rs#L131)将命令、变更审批和结构化问题标记绑定 Codex。[Pi](../crates/providers/pi/src/ui.rs#L79) 和 [Claude](../crates/providers/claude/src/lib.rs#L350) 也有相关事件。 | 让 Pi 在监督模式触发编辑审批，对比实际事件和 `providerSessions[].capabilities`。另测排队后取消模型 Fast 支持，检查[恢复发送](../crates/server/src/orchestration/delivery.rs#L530)时是否复核选项。 |
| B5.3 长等待与恢复提示 | 没问题 | [静默阈值](../crates/server/src/orchestration/progress.rs#L10)为普通等待 120 秒、工具 300 秒。[恢复路径](../crates/server/src/orchestration.rs#L1954)同步状态。 | 模拟长等待、审批、回复恢复，检查不重复警告、不擅自重发，恢复后远端提示消失。 |

## C 环境与会话

### C1 环境与分享

| 功能 | 结论 | 证据与边界 | 复测步骤和预期 |
|---|---|---|---|
| C1.1 Windows、WSL 和远端切换 | 需要人工操作 | [环境导航](../crates/desktop-app/src/app/environments.rs#L345)及[同名环境测试](../crates/desktop-app/src/app/workbench/interaction_tests.rs#L1252)按环境身份区分会话。 | 三个环境分别留不同草稿，打开不同文件，连续快速切换。迟到的响应不应覆盖当前环境的数据。 |
| C1.2 远端自动恢复和 SSH 重连 | 需要人工操作 | [重连退避](../crates/desktop-settings/src/providers/connections.rs#L221)和[端口重建](../crates/desktop-client/src/remote/ssh.rs#L97)已有实现。[本地测试](../crates/desktop-app/src/app/workbench/remote/tests.rs#L1047)覆盖恢复与撤销。 | 用专用测试环境重启 Desktop、换服务端口、断网再恢复，确认可重新连接。撤销授权后应停止自动连接。 |
| C1.3 分享范围、有效期、二维码 | 需要人工操作 | [环境范围](../crates/server/src/sharing/gateway.rs#L218)、[配对链接和设备授权期限](../crates/server/src/auth.rs#L258)分别处理。[回环地址](../crates/desktop-settings/src/sharing/pairing.rs#L126)隐藏二维码。 | 手机扫码进入单环境只读分享，核对复制地址、可见范围和权限。分别检查未配对链接过期、已配对授权到期及手动撤销。 |

### C2 导入与迁移

| 功能 | 结论 | 证据与边界 | 复测步骤和预期 |
|---|---|---|---|
| C2.1 历史导入去重 | 可能有问题 | [去重判断](../crates/server/src/agent_sessions.rs#L368)依赖当前实例和原生 ID。[重置或切换](../crates/server/src/orchestration/transfer.rs#L34)可能解除绑定，旧历史还在。 | 重复导入同一候选，再重置上下文并重扫。记录是否允许再次导入，确认解绑后是否应继续标记已导入。 |
| C2.2 原生交接和回流 | 需要人工操作 | [交接状态与回流](../crates/server/src/orchestration/native_handoff.rs#L130)和[重启禁写测试](../crates/server/src/orchestration/delivery.rs#L1502)覆盖交接期间的发送限制。 | 在测试会话交接给真实 Codex 后新增两轮，重启 ICE Code 再回流两次。只应追加两轮，随后可以正常发送。 |
| C2.3 跨环境迁移（实验性） | 没问题 | [目标复核](../crates/server/src/agent_sessions/migration.rs#L215)和[迁移测试](../crates/server/src/agent_sessions/tests.rs#L198)覆盖并发重试、响应丢失和保留源历史。 | 迁移有上下文重置记录的会话，丢弃首次回包后重试。目标仅一个副本，不沿用源目录、原生 ID，源会话保留。 |

### C3 分叉、回退与导出

| 功能 | 结论 | 证据与边界 | 复测步骤和预期 |
|---|---|---|---|
| C3.1 分叉与独立工作树 | 没问题 | [分叉构造](../crates/server/src/orchestration/transfer.rs#L282)及[独立工作树测试](../crates/desktop-app/src/app/workbench/remote/tests.rs#L472)覆盖轮次边界与未提交文件。 | 在指定轮次分叉，主目录和新工作树分别编辑同一文件。核对继承范围和文件隔离。 |
| C3.2 从这里编辑与原地回退 | 有问题 | [原生回退成功后](../crates/server/src/orchestration/rollback.rs#L140)解除占用，随后[保存失败](../crates/server/src/orchestration.rs#L2019)会保留 ICE Code 旧历史。虽提示用户先别发送，却没有[持续禁写状态](../crates/core/src/orchestration.rs#L834)。 | 仅在隔离测试中让原生回退成功、`save_live` 失败一次。存储恢复后应先对齐两端历史，再允许发送。不要在真实会话制造写入故障。 |
| C3.3 Markdown 与原生副本导出 | 需要人工操作 | [可见历史筛选](../crates/core/src/orchestration/export.rs#L61)和[新原生 ID 校验](../crates/server/src/orchestration/codex_export.rs#L56)已有实现。[远端测试](../crates/desktop-app/src/app/workbench/remote/tests.rs#L394)对照 Markdown 内容。 | 分别续聊原件和导出的原生副本，确认互不影响。核对 Markdown 未带入未完成的输出。 |

**C3.2 后续修复 · 原地回退（实验性）**　上表保留巡检时的基线。默认的分叉编辑保持不变。原地回退只改会话历史，工作区文件保持不变。

- [执行前](../crates/server/src/orchestration/rollback.rs)核对 Codex 轮次，在 SQLite 中保留完整 ICE 历史，记录原生会话 ID、用户确认的目标和末轮，以及回退前后两组有序轮次 ID 的摘要。记录失败时不发送回退请求。
- [核对与恢复](../crates/server/src/orchestration/rollback/recovery.rs)只读取 Codex 历史。原历史未变时清除标记并保留对话。历史恰好回到目标时，将截断后的历史与清除标记放在同一个事务中。结果不明、出现外部轮次或存储失败时，仅该会话保持只读。服务端下次启动会自动核对，不重发回退请求。
- 如果服务端重启后发现 Codex 已回退，同一事务会额外保留一份标题带有 `Before revert` 的 ICE 会话，包含原消息和附件引用。副本使用可移植上下文，未绑定原生会话。Codex 0.177.3 没有恢复已移除轮次到原 ID 的接口。正常完成的回退仍不可撤销。
- [隔离回归](../crates/server/src/orchestration/rollback/tests.rs)使用临时数据库和模拟 Codex 进程，涵盖丢失回执、拒绝、外部历史变化、SQLite 写入失败与重启恢复。不要在真实会话中制造故障。

### C4 分页、同步与文件

| 功能 | 结论 | 证据与边界 | 复测步骤和预期 |
|---|---|---|---|
| C4.1 会话列表与历史分页 | 可能有问题 | [历史游标](../crates/server/src/rpc/history.rs#L196)会校验锚点。疑点在 [MCP 列表](../crates/server/src/mcp/threads.rs#L297)按更新时间排序后使用数值偏移，翻页期间可能重复或漏项。 | 将 A、B、C 按每页两条读取。拿到 A、B 后更新 C 使其置顶，再用旧偏移请求下一页，核对跨页 ID。 |
| C4.2 归档、删除与跨端同步 | 没问题 | [增量更新](../crates/desktop-client/src/remote/delta.rs#L110)与[删除回归测试](../crates/desktop-app/src/app/workbench/remote/tests.rs#L53)处理归档迁移、过期响应和重复事件。 | 两端打开同一会话，依次归档、恢复、删除。刷新后迟到的详情不应重新显示删除项。 |
| C4.3 远端文件读写与附件 | 有问题 | [编辑上限](../crates/workspace/src/files.rs#L13)为 1 MiB。[远端保存](../crates/desktop-panels/src/files/editing.rs#L391)使用[一条 JSON 消息](../crates/desktop-client/src/remote.rs#L556)，超过 [256 KiB](../crates/server/src/rpc.rs#L16) 会触发[接收限制](../crates/server/src/rpc.rs#L474)。问题定位到文本保存，未据此判定附件上传失败。 | 本地回环实测先保存 4 KiB 成功，保存 300 KiB 报 `Remote connection closed`，磁盘保留原 4 KiB 内容，再次请求保存 4 KiB 成功。修复后需覆盖转义导致 JSON 增大的情况，并核对失败时草稿仍在。 |

**C4.3 后续复测**　保留表内巡检时的基线和统计。远端文本保存已改为带版本的局部替换，超限请求通过有大小限制的 HTTP 入口提交。[回环测试](../crates/desktop-panels/src/files/remote_tests.rs)已覆盖小修改、大替换、只读拒绝和外部修改后的本地草稿，详见[文件编辑器实现进展](editor-buffer-research.md#实现进展)。

### C5 用量与维护

| 功能 | 结论 | 证据与边界 | 复测步骤和预期 |
|---|---|---|---|
| C5.1 Usage 环境汇总与过滤 | 没问题 | [环境去重](../crates/desktop-app/src/app/environments.rs#L130)、[汇总逻辑](../crates/desktop-usage/src/data.rs#L156)和[跨日测试](../crates/desktop-usage/src/tests.rs#L155)覆盖环境与提供方交集。 | 先在 All 核对总量，再依次选本机、WSL、远端及提供方，确认跨日会话不重复计数。 |
| C5.2 检查更新、下载与重启 | 需要人工操作 | [检查与下载状态](../crates/desktop-updater/src/lib.rs#L159)和[推迟安装测试](../crates/desktop-updater/src/backend/tests.rs#L118)覆盖任务进行中与失败重试。 | 在测试安装中断网后重试，下载完成后启动任务并选稍后，检查重启确认框位置，任务结束后更新并核对版本。 |
| C5.3 SSH 日志去重与轮换 | 有问题 | [连续相同错误去重](../crates/desktop-settings/src/providers/connections.rs#L211)已有处理。巡检时各进程分别记录剩余额度，多个进程共写时可超出单文件上限。修复与复测见下文。 | 按验证记录并发写同一日志，检查轮换后每个文件均不超过 8 MiB。另连续制造相同 SSH 失败，检查首条警告与恢复汇总。 |

**C5.3 后续修复 · 并发日志轮换**　[写入器](../crates/core/src/logging/file.rs)按数据目录和组件加跨进程文件锁。每次持锁后重新打开 UTC 当天的日志，核对实际长度，必要时先归档再写入。写完关闭文件，避免其他进程轮换后继续追加到旧归档。仅在创建新日志时扫描归档，每个组件最多保留 8 份日志，含当前文件。

- Windows 隔离目录按原条件复测，两个进程各写 20 条 256 KiB 负载。一次实测生成 8,129,127 和 2,359,935 字节两个文件，合计 10,489,062 字节。
- 另用进程 ID 和序号逐条核对。2 进程各写 20 条、8 进程各写 24 条 256 KiB 负载，各跑 3 轮。再用 8 进程各写 300 条 4 KiB 负载。7 轮共 3,096 条，正文完整，无遗漏或重复，单文件均未超过 8,388,608 字节。
- 以上结论适用于共同使用新版写入器的进程。升级时不截断已有超限日志。本轮未重新验证 SSH 断连去重。
