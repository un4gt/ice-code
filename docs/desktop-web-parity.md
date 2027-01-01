# ICE Code Desktop 与 Web 同步审查

2026-12-18 · Windows · 以当前 Rust Desktop 的交互和界面为基准

[拖动查看两端截图](desktop-web-parity/compare.html) · 01–03 审批和运行目标 · 04–06 文件与附件 · 07–23 键盘、队列及工作区 · 24–30 界面、设置及渲染

**最先处理用户意图。** 普通发送有可能额外拒绝审批，停止和追问有跨轮次风险。日常操作里已经重现了文件引用、文件查找、右侧文件树和普通附件的问题。再往后是键位、队列、侧栏、面板和主题。建议在相同环境和权限下，同一个操作有相同的目标、结果、反馈和焦点归属。

## 怎么读这份清单

- **实测**指用当前 Web 工作树构建的页面连接本地 Rust 服务，在独立数据目录和临时 Git 项目里操作。**接口**指直接调用同一测试服务。**源码**指核对实际分支。**待复现**表示依赖时序、设备或真实运行，未观察到最终后果。
- D 为 Desktop 仓库的 `crates/`，R 为同仓的 `crates/server/src/`。W 为 `ice-code-web/apps/web/src/`，C 为 `ice-code-web/packages/client-runtime/src/`，P 为 `ice-code-web/packages/`。行号对应当时工作树。两个仓库的基准提交分别为 `999c690` 和 `46520230`，含各自已有的未提交修改。
- 下表按建议的处理顺序排列。**第一批**可能改变用户的决定或操作目标，**第二批**是已阻断的常用路径。两批都可以先于外观同步处理。

| 顺序 | 要同步的操作 | 最小改动范围 | 完成条件 |
|---|---|---|---|
| 第一批 | 01 发送与审批、02 停止、03 直接追问 | Web 输入区及客户端命令，复用 Rust 已有决策和目标字段 | 不代替用户答复审批，操作 A 不影响接手的 B |
| 第二批 | 04 文件引用、05 查找与浏览、06 普通附件 | Web 文件查询与状态展示，Rust 配置声明及必要的文件读取能力 | 同一项目找到同一文件，能添加允许的附件，失败时不假装正在加载 |
| 第三批 | 键盘、排队、问题、草稿、线程和工作区 | 两端对照动作条件，分清 Web 多出的入口与 Rust 支持范围 | 点击、键盘、提示一致，失败保留输入，状态不串线程 |
| 第四批 | 侧栏、右面板、设置、Usage、主题和图标 | 以同尺寸 Desktop 截图和控件行为为基准 | 同一主题、语言、窗口、数据下，布局和可执行动作一致 |

## 第一批 · 先保证操作不会落到错误目标

### 01　发送消息与审批决定相互独立

**源码确认，实际拒绝的数量和时序待复现。** Desktop 由审批卡按请求 ID 发送「拒绝」或「允许一次」。Web 在存在已展示、未被输入保护暂缓的审批时会优先 Steer。非反馈路径可先逐项拒绝仍在等待的审批，再尝试发消息。如果中途草稿变化、切线程或新审批到达，原审批可能已被拒绝，追问却没有发出。输入中刚到的审批有约 1.5 秒空闲保护，这个问题有触发条件。

- **复测**　让一条普通命令审批先出现，分别设 Queue 和 Steer，再输入追问。重复测试两条审批、上传期间新增审批和切换线程。检查 `runtime-request.respond` 里的请求 ID 和决定。
- **验收**　普通发送不生成拒绝。只有显式答复才改变对应审批。需要等待时说明原因并保留草稿。若保留「拒绝并改发」能力，应作为独立操作展示影响范围。
- **定位**　D `desktop-composer/src/approval.rs:93–117,199–215`、`desktop-composer/src/lib.rs:979–1006`。W `components/chat/ChatComposer.tsx:1256–1276`、`components/chat/composerTypingGuard.ts:1–55`、`components/chat/useComposerSend.ts:1202–1212,1292–1332`。C `state/threadRequests.ts:41–51`。R `rpc/commands.rs:819–858`。

### 02　停止时固定点击瞬间的轮次

**源码确认，误停待复现。** Desktop 捕获线程及 `run.id`，重复点击会被拦截。Web 的停止按钮有运行 ID，但聊天页回调只传线程 ID。当前 Rust 未声明 `threadStop`，Web 运行时会重新取投影，再找最后一个活动轮次。

- **复测**　A 在运行，B 已排队。点击停止后，让 A 在查询返回前结束、B 启动。记录发出的 `run.interrupt.runId`。
- **验收**　只能指向 A。A 已结束则刷新状态，不能改停 B。保留现有防连点及超时重试，后台任务和子任务各自验证。
- **定位**　D `desktop-composer/src/lib.rs:1085–1117`。W `components/ChatView.tsx:1938–1958`、`components/chat/ComposerPrimaryActions.tsx:110–138,169–174`。C `operations/commands.ts:928–950,982–989`。R `launch.rs:229–236`、`rpc/commands.rs:818,1060–1061`。

### 03　给当前轮次补充消息时固定目标

**源码确认，跨轮次投递待复现。** Desktop 会检查模型、驱动、压缩、新上下文及轮次状态，再发 `SteerActive { target_run_id }` 或排队。Web 对显式 Steer 发 `start_immediately` 并附带 `deliveryIntent=steer`，省略目标 ID。Rust 按收到请求时的状态判断。此时空闲会走 Auto，同模型的新轮次可能接收消息，模型不符会排队。显式目标路径已有过期校验。

- **复测**　对 A 点 Steer 后延迟请求，分别让 A 结束、同模型 B 开始、切换模型、进入压缩。对照键盘与鼠标，核对实际收件轮次、队列和消息状态。
- **验收**　明确给 A 的追问只投给 A。过期时说明原因并保留可重发内容。无法追问时按钮、悬浮提示、快捷键和实际投递都应指向相同动作。保留明确选择的 Queue。
- **定位**　D `desktop-composer/src/lib.rs:178–194,997–1006`。W `components/chat/ChatComposer.tsx:1256–1276`、`components/chat/useComposerSend.ts:1392–1396,1542–1563`。C `operations/commands.ts:866–894`。R `rpc/commands.rs:788–802`、`orchestration/delivery.rs:83–159`。

**同样要核对偏好的优先级。** Desktop 主输入和侧聊使用设备偏好。Web 在没有待批干扰时仍可能优先使用运行实例的 `followUp`。实例页有「中断并发送」，也可能在继承全局 Queue 时显示 Steer。Rust 收到 Restart 后会把新消息放到队首、解除队列暂停并中断当前轮次。全局选 Queue 时应看得到生效的实例覆盖和后果。分别验证未设、明确 Steer、明确 Restart 和只改模型列表的情况。仅改模型列表是否意外改变默认行为仍待复现，不能批量重写旧偏好。

定位见 D `desktop-app/src/app/workbench.rs:1875–1883`、`desktop-app/src/app/workbench/right_panel/side_chat.rs:660–667`，W `components/settings/ProviderSettingsPanel.tsx:1326–1357`、`components/chat/ChatComposer.tsx:1259–1276`，R `orchestration/delivery.rs:172–201`。

## 第二批 · 文件与附件

### 04　输入 @ 找不到已存在的文件

**实测和接口对照。** 临时项目中提交了 `demo.cpp` 和 `notes.md`。在新草稿输入 `@demo`，Web 显示没有匹配文件。用同一项目 ID、空线程 ID 和查询词 `demo` 直接调用 `workspace.referenceFiles`，结果为 `["demo.cpp"]`。Desktop 远端已走这个接口，本地也调用相同的引用查找逻辑。

![Web 输入 @demo 没有返回实际存在的文件](desktop-web-parity/web-mention.png)

Web 的文件候选复用 `projects.searchEntries`，ICE Code 客户端允许的方法中只有前述引用查询。应先让引用使用现有接口。按项目和线程选择根目录，丢弃迟到的上次查询，保留其他类型的候选。权限不足、能力缺失和确实没有匹配项应分开显示。

**验收**　根项目和已有 worktree 里各放一个同名文件，快速输入、退格、切线程后选中候选，实际引用必须指向当前工作区。定位见 D `desktop-composer/src/suggestions.rs:467–513`，W `state/queries.ts:307–374`，C `state/projectCommands.ts:147–156`、`rpc/client.ts:33–86,136–139`，R `rpc/commands.rs:46–72`。

### 05　Ctrl+P 与右侧 Files 都打不开项目文件

**实测。** Ctrl+P 输入 `demo`，显示服务不支持。右侧 Files 可点，打开后错误和加载中同时可见，刷新后仍如此。客户端对允许的方法做了限制，浏览器没有发出对应的目录请求。目录列表和读取内容分别用 `listEntries` 与 `readFile`。选择项目时能浏览文件夹，不能据此认定文件树和文件内容也已接通。

| Ctrl+P | 右侧 Files |
|---|---|
| ![打开文件时提示服务不支持](desktop-web-parity/web-search.png) | ![Files 错误与加载中并存](desktop-web-parity/web-files.png) |

**验收**　查找可以复用已有路径结果。预览、目录浏览和编辑分别核对读取与写入权限，缺少能力时入口和提示保持一致。错误、空结果、首屏加载互斥。重试确实发起新请求，能打开 `demo.cpp` 后再检验语法高亮。定位见 D `desktop-app/src/app/workbench.rs:2387–2405`、`desktop-panels/src/files.rs`，W `components/files/projectFilesQueryState.ts:60–83,190–244`、`components/files/FileBrowserPanel.tsx:615–646`、`components/files/ProjectFilePicker.tsx:83–101`，C `rpc/client.ts:33–86`，R `rpc.rs:850–860`。

### 06　Web 拦下普通附件，Rust 实际可以上传

**实测和接口对照。** 对同一浏览器会话合成粘贴事件，9 字节的 `notes.txt` 被提示不支持。用同一文件和会话向 `/api/orchestration/attachments` 上传，得到 HTTP 200、附件 ID、`type=file` 和正确字节数。PNG 走独立路径，粘贴后焦点仍在编辑器，能直接输入 `after`。这次没有触发真实 Windows 剪贴板，也未向模型发送附件。

| 粘贴普通文件 | 粘贴图片后继续打字 |
|---|---|
| ![普通文件在上传前被拦截](desktop-web-parity/web-file-paste.png) | ![图片前后的文字和图片附件同时保留](desktop-web-parity/web-image-paste.png) |

Web 根据 `fileAttachments.maxUploadBytes` 决定能否暂存普通文件。当前服务配置未声明这一上限。Desktop 远端上传检查 16 MiB，服务端按实际常量校验。Web 的大段文本自动转附件也依赖该能力，这次 32 KiB 纯文本仍保留在输入框里。

**验收**　Rust 声明真实上限。选文件、拖入、粘贴、删除、失败重试和发送前检查用同一规则。对小文件、上限前后、无权限、PNG、长中文和强制纯文本粘贴分别验证，切线程不抢焦点。

**定位**　D `desktop-client/src/remote/chat.rs:292–337`、`desktop-composer/src/lib.rs:629–668`。W `components/chat/ChatComposer.tsx:842–855,1284–1288`、`components/chat/useComposerAttachmentIntake.ts:206–225,451–525`、`lib/attachmentUploadQueue.ts:135–175`。C `textPaste.ts:1–44`。R `launch.rs:229–236`、`mcp/attachments.rs:251–288`。

## 第三批 · 交互细节与能力边界

### 输入与草稿

| 场景 | 当前差异及证据 | 复测和验收 |
|---|---|---|
| 07　菜单展开时按 Ctrl+Enter | **实测 Web，Desktop 对照源码。** 设为始终 Ctrl+Enter，输入 `/mo` 出现 `/model`。Web 先选中候选，输入清空。Desktop 仅用无修饰 Enter 或 Tab 接受候选，Ctrl+Enter 走发送判断。测试没有配置可用模型，未验证实际发出。 | 对照关闭菜单、有候选、无候选、中文输入法组词四种状态。接受候选只占用无修饰键，组合键保留发送语义。 |
| 08　新草稿按 Ctrl+Enter | **源码。** 默认 Enter 发送时，Desktop 空闲按 Ctrl+Enter 仍为前台发送。Web 的默认新草稿快捷键会后台提交并留在下一份草稿。 | 分别测新草稿、已有空闲线程和运行中线程。默认前台发送不应意外切走，可把额外后台动作留给明确标识的快捷键。 |
| 09　代码块中回车 | **源码。** Web 富文本编辑器会优先缩进换行、结束围栏或退出代码块。Desktop 纯文本使用全局发送规则。 | 代码块内外、列表、多行模式和 Shift+Enter 都需说明操作结果。统一前先保证编辑代码时不会意外发出半成品。 |
| 10　粘贴文件引用 | **实测 Web。** `[src/a.ts](<src/a.ts>)` 保留为普通文本，`[a.ts](src/a.ts)` 在句中和句尾均会变成可操作的文件标签。Desktop 能识别前者。 | 用同名文件、空格和中文路径复测。复制回文本应还原路径，退格能整块删除。普通 HTTPS 链接不应被改成文件。 |
| 11　审批和提问的位置 | **源码。** Desktop 在普通输入框上方单列审批和问题。Web 将审批操作放入时间线，问题通过抽屉和输入区回答。Rust 提供的标准按钮文案为英文，Web 可原样显示。 | 中文界面、向上滚动和多问题时都能找到当前待处理项。显示回答的是哪一个请求，答完恢复原草稿、光标和焦点。按标准决定本地化，保留服务自定义警告。 |

**键盘基准**　两端都有 Enter、仅多行需要 Ctrl、始终需要 Ctrl 三种发送偏好。运行中默认动作和反向动作应由当前偏好共同决定。常规 Enter 发送时反向为 Ctrl+Enter，要求 Ctrl 发送时反向为 Ctrl+Shift+Enter。需特别检查与队列快捷键冲突。组合输入确认键不应提交消息。

**定位**　D `desktop-client/src/preferences.rs:166–198`、`desktop-composer/src/view.rs:276–296,383–417`、`desktop-client/src/file_mention.rs:77–129`。W `composer-logic.ts:79–103`、`components/chat/composerCommandKey.ts:223–299`、`components/ComposerPromptEditorTiptap.tsx:1335–1369`、`components/chat/TimelinePendingApprovalRow.tsx:43–104`、`components/chat/ComposerPendingApprovalActions.tsx:49–80`。P `shared/src/keybindings.ts:94–111`、`shared/src/composerInlineTokens.ts:35–65,152–163`。R `rpc/projection.rs:326–347`。

### 12　区分新追问、已排队的消息和队列管理

**2027-01-01 更新**　以下是 12 月 18 日的巡检记录。Rust 服务端现已支持编辑、取消、启动指定消息和恢复队列，Desktop 已提供对应入口。新版 `queue.resume` 需带 `expectedRunId`，详见[投递规则与验收](message-delivery.md)。独立 Web 客户端需另行验证。

Desktop 输入区将用户队列显示为编号和摘要，过滤系统消息。这个位置没有逐条提升按钮。Web 多了可操作的队列行。以下是 Web 和 Rust 的适配问题，不能把整组按钮当成 Desktop 已具备的能力。

| 操作 | 当前行为 | 验收 |
|---|---|---|
| 新消息排队 | 两端都有 `queue_after_active`，普通追问另见 03。 | A 运行，先排 B，再排 C。界面顺序、重连后的顺序和实际执行顺序相同。 |
| 已排队消息转 Steer | **源码与接口。** Rust 识别 `queued-message.promote-to-steer`。Web 对普通 running 要求有效 attempt、运行中的 provider turn 和会话能力。Rust 返回 `activeAttemptId=null`、空 `providerTurns` 和 `providerSessions`。Web 在 starting 或压缩时另有放行逻辑，而 Rust 要求目标仍在 running、同模型且消息可合并。 | 服务提供真实的逐项可用条件或补齐所需字段。不同模型、新上下文、停止中和目标过期时均不得误投。按钮与快捷键判断一致。 |
| 编辑、取消、立即启动指定消息、恢复队列 | **接口。** 直接提交 `queued-run.edit`、`queued-run.cancel`、`queued-run.start`、`queue.resume` 都得到 `unknown variant`。Web 客户端允许列表也未包含这些命令。未对运行中 UI 逐项点击。 | 先让界面、菜单和快捷键共同尊重服务能力。操作不支持时不得清空草稿、隐藏真实队列行或假报成功。 |

定位见 D `desktop-composer/src/view.rs:108–128`，W `components/chat/QueuedRunsControl.tsx:123–152,177–197,306–322`，C `state/threadWorkflows.ts:113–130,153–222`、`operations/commands.ts:1147–1220`、`rpc/client.ts:88–112`，R `rpc/projection.rs:400–417,701–707`、`rpc/commands.rs:809–818,1041–1068`、`orchestration/delivery.rs:237–275`。

### 13　子任务、侧聊与主对话隔离

- **已有保护**　Desktop 和 Web 都过滤系统队列。Rust 投影测试覆盖了子任务状态、自动完成标记与队列过滤。继续保留主代理结束后子任务状态只在子任务内更新的行为。不能仅凭队列过滤测试推断聊天正文、侧栏预览与通知全部通过。
- **能力差异**　直接探测 `subagent.stop`、`thread.stop`、`thread.merge_back`、`checkpoint.rollback` 均返回 `unknown variant`。Web 对应用管理的子任务另有按子线程中断的回退路径。普通按某轮 fork 被 Rust 拒绝，明确接受的是 `sideChat=true` 且来源为 `latest_stable` 的侧聊路径。
- **验收**　主线程结束后分别让子任务成功、失败、取消。父对话不新增自动回复、不恢复运行、不冒出待处理队列。展开子任务能看到实际状态。刷新后重放旧 `ice-task-completion:` 历史，保留真实用户追问及之后的回复。停止子任务不得误停父线程或兄弟任务。
- **定位**　D `desktop-app/src/app/workbench/interaction_tests.rs:2075–2214`。C `operations/commands.ts:897–950,1101–1145`、`state/threadWorkflows.ts:153–169`。R `rpc/projection.rs:207–235,571,1078–1146`、`rpc/commands.rs:475–489`。

### 14–17　线程、分支与侧聊

| 操作 | 差异与证据 | 验收 |
|---|---|---|
| 14　从旧线程新建 | **源码。** Desktop 常驻项目内新建入口，显示项目当前分支，动作只带项目 ID。Web 在存在历史分支时才生成此项，会把线程的分支、worktree 和环境模式传进草稿。Rust 的 `launchThread` 在本次接口探测中拒绝非 root 策略。最终首发目录待验证。 | 项目在 main、旧线程在 feature，另测分支未知的线程。从侧栏和标题菜单新建，文案和实际首发的目录、分支一致。不能承诺自动切到历史分支。 |
| 15　分支不一致时继续 | **源码及现有测试。** Desktop 本地详情有切换动作。Web 可查分支、订阅和刷新，有恢复提示。当前 ICE Code Web 允许的方法只覆盖这些读取能力及线程元数据更新，不能用改记录迁移工作树。 | 让代理在当前目录切换分支，再发送消息。显示当前 checkout 与线程记录的差别。同一路径只更新分支，过期预期值或跨目录更新应明确报错，草稿还在。没有写权限时不承诺能恢复。 |
| 16　标记未读后反向操作 | **源码。** Desktop 在同一菜单切换已读和未读。Web 共享菜单有标未读，配置就绪时直接提交且关闭自动报错，存在只读时看似生效的风险。 | 在非当前线程标未读，不打开即可改回已读，刷新后状态一致。只读连接说明限制。若复用 `thread.visit`，注意同时更新访问时间，且空的访问时间不一定代表手动未读。 |
| 17　侧聊首发与删除 | **源码。** Desktop 本地先激活右侧标签再发送。Web 等待线程同步、权限同步和首条消息成功后才显示标签。显式删除空侧聊时，开启确认的 Web 也会询问，Desktop 会区分是否使用过。 | 用 `/side` 或 `/btw` 加正文，模拟慢响应、失败和切回主对话。等待可见，失败能重试，主输入不丢失。关闭标签和显式删除分别验证，清理空会话由服务端 `onlyIfUnused` 再核对。 |

**定位**

- 14–15　D `desktop-panels/src/sidebar/menu.rs:191–215`、`desktop-panels/src/details/repository.rs:458–509`。W `components/threadActionMenu.logic.ts:144–160`、`components/Sidebar.tsx:2764–2784`、`hooks/useThreadActionMenu.ts:216–229`、`components/chat/useComposerSend.ts:1448–1458`。R `rpc/vcs.rs:45–98`、`rpc/commands.rs:317–343,434–465,718–736`、`rpc/tests.rs:206–249`。
- 16　D `desktop-panels/src/sidebar/menu.rs:311–319`。W `hooks/useThreadActions.ts:231–247`、`components/threadActionMenu.logic.ts:128–141,311–323`。R `rpc/commands.rs:712–717,909–941`。
- 17　D `desktop-app/src/app/workbench/right_panel.rs:652–683`、`desktop-app/src/app/workbench/right_panel/side_chat.rs:344–361,599–618`。W `components/chat/useSideChat.ts:59–124`、`components/chat/SideThreadPane.tsx:82–121,147–184`。R `rpc/commands.rs:475–489,550–565`。

**补充到 10 的跨端引用验收**　Desktop 复制线程会生成 `ice-thread://v1/<环境>/<线程>`。Web 解析器识别托管地址和 `t3-thread`，没有处理该协议。用模拟环境和线程 ID 将纯文本、Markdown 两种形式粘贴到 Web，均保留原文，没有生成线程标签。应兼容原链接并保留环境 ID，未连接时保留原文和连接提示，绝不能跳到另一台机器的同名线程。还要用两端已连接的真实线程复测粘贴、侧栏查找和打开链接。见 D `core/src/environment.rs:26–69`、`desktop-panels/src/sidebar/menu.rs:368–377`，P `shared/src/threadLinks.ts:7–31,158–179`，W `components/composerInlineTokenPaste.ts:28–45,67–96`。

### 18–23　导航与工作区

| 操作 | 差异与证据 | 复测和验收 |
|---|---|---|
| 18　侧栏查正文 | **源码。** Desktop 匹配项目名、目录末段、标题、消息。Web 正文搜索默认要求至少三字符，含中日韩文字的双字符词例外。仅输入 `DB` 会跳过正文查询。Rust 支持 2 至 200 字符。标题也命中时 Web 还可能省略正文片段。 | 仅正文包含 DB、数据、数据库，另测仅目录名命中、标题和正文同时命中。结果保留片段，点击跳到正确消息。 |
| 19　选中行的操作 | **源码。** Desktop 空闲选中行可常驻稍后、完成等操作。Web 卡片依赖悬停、操作焦点或菜单，移出后恢复状态，分组也有紧凑行和卡片之分。 | 选中后移出指针，再用 Tab 导航。常用操作可发现、可反向操作。运行和待批时仍能看清状态，长项目名不挤掉按钮。 |
| 20　默认快捷键 | **实测 Web。** Ctrl+Shift+F 聚焦项目内容搜索框，Desktop 绑定侧栏搜索。Ctrl+Alt+E 在 Web 未改变右栏宽度，Desktop 绑定展开。**源码。** Ctrl+O 分别为 Desktop 打开目录与 Web 打开首选编辑器。Ctrl+数字在 Web 受桌面宿主条件限制。 | 终端失焦、模型菜单关闭时逐键核对。浏览器保留的组合键提供可见菜单和替代键。帮助、设置、工具提示和真实执行使用相同绑定。 |
| 21　按轮次看改动 | **源码和测试。** Desktop 从回复的变更摘要定位 run。Web 依赖检查点生成轮次摘要，当前 Rust 投影中的检查点列表为空，按轮查询缺少范围。Rust 的按轮和全线程差异测试都通过。当前 Git 预览是独立路径。 | 两轮分别改 A、B，再留一份未提交改动。分别从消息卡和右栏看第一轮，只应显示 A。按本地轮次建立映射，排队和继承历史不能错位。能看差异不等于能回滚。 |
| 22　已有右侧终端时按 Ctrl+J | **源码。** Desktop 将同组终端移到底部，再按隐藏。Web 底部抽屉排除右侧已占用的会话，空抽屉且可写、没有别的可复用会话时会新开。 | 记录终端 ID、输出与进程数。移动停靠位置时保留会话，只有新建动作才增加进程。隐藏、关闭、切线程和只读连接分别验证。 |
| 23　右侧工具入口 | **实测 Web，Desktop 对照源码。** 两边都有 B/T/F/D/P/L/M/S 八项。Desktop 将 Browser、Linked items、Device 设为不可选。Web 在测试环境可点 Device 并进入设置向导，Files 可点却报错。没有继续启用设备。 | 同一能力的可用状态应一致。无权限、服务不支持、尚未配置和未选线程分别给出对应原因。空白右栏与已打开标签的快捷键分开验证。 |

[查看 Web 右侧工具入口](desktop-web-parity/web-surface.png)

**定位**

- 18–19　D `desktop-panels/src/sidebar/list.rs:116–166`、`desktop-panels/src/sidebar/thread_row.rs:733–758,816–950`。W `components/Sidebar.tsx:1199–1207,1373–1424`、`components/sidebar/SidebarThreadRow.tsx:1262–1315,1652–1726`。P `shared/src/paletteSearch.ts:463–490`。C `state/threadSearch.ts:132–159`。R `rpc/queries.rs:318–333`。
- 20　D `desktop-client/src/keybindings.rs:13–103,155–175`。P `shared/src/keybindings.ts:57–151`。W `components/chat/OpenInPickerShortcut.ts:23–42`。
- 21　D `desktop-transcript/src/transcript/cards.rs:636–682`。W `components/DiffPanel.tsx:406–472`。C `state/threadCheckpoints.ts:42–56`。R `rpc/projection.rs:701–706`、`rpc/queries.rs:63–126`、`rpc/tests.rs:362–379`。
- 22–23　D `desktop-terminal/src/lib.rs:186–211,259–298`、`desktop-app/src/app/workbench/right_panel.rs:1463–1483`。W `components/chat/useChatTerminalActions.ts:147–176`。R `rpc/terminal.rs:40–52`。

## 第四批 · 同一窗口中的 UI 和样式

[打开交互对照页](desktop-web-parity/compare.html) · 在本地浏览器中打开，拖动分界线或切换单端视图。Desktop 为仓库现有 Tiny-Skia 截图场景，Web 为新构建的 Chromium 页面。两端均为英文，1440 × 900。下列尺寸和取色来自截图，不能直接当成所有缩放级别的固定样式值。

| 场景 | Desktop 基准 | Web 当前工作树 |
|---|---|---|
| 浅色、无项目 | [![Desktop 空项目](desktop-web-parity/desktop-empty.png)](desktop-web-parity/desktop-empty.png) | [![Web 空项目](desktop-web-parity/web-empty.png)](desktop-web-parity/web-empty.png) |
| ICE Code 深色、外观设置 | [![Desktop 外观](desktop-web-parity/desktop-appearance.png)](desktop-web-parity/desktop-appearance.png) | [![Web 外观](desktop-web-parity/web-appearance.png)](desktop-web-parity/web-appearance.png) |

| 范围 | Desktop 基准 | Web 当前表现与验收重点 |
|---|---|---|
| 24　侧栏和空项目页 | 侧栏约 208 px，顶栏搜索图标，Projects 行放添加项目与新建，底部设置和 Usage。中央小图标、短标题和紧凑按钮。 | 侧栏约 256 px，独立搜索行，底部多 Pull requests。中央标题、副标题和按钮明显更大。统一可用宽度、控件顺序、图标尺寸、命中区域和空态，不改原 ICE Code 应用图标。 |
| 25　色彩与字号 | 空项目主画布像素 (625, 70) 为 `#F7FAFC`，深色外观面板空白处 (680, 77) 为 `#111921`，使用青色强调。 | 两处分别为 `#FCFCFC` 和 `#000000`，强调偏蓝。同名主题应逐项对齐画布、侧栏、卡片、描边、选中、悬停、禁用、焦点环及正文行高。避免直接从抗锯齿文字边缘取色。 |
| 26　设置框与导航 | 约 1280 × 836，左侧导航约 212 px，列表密度较高。 | 约 1280 × 820，导航约 240 px。相同可视高度展示的项目数不同。搜索、键盘导航、标题和关闭按钮一起验收。 |
| 27　外观选择 | 浅色、深色、系统的紧凑分段按钮。六套主题各显示两张小界面预览，创建和添加在下方。 | 系统、浅色、深色三张大卡片。六套主题名称一致，预览为明暗色球，操作在标题右侧。统一点击范围、选中态与顺序，保留现有自定义主题。 |
| 28　设置入口与能力 | 场景中可见 SnapShots、Browser、Devices、Scheduled tasks、Languages、Source control & issues、Worktrees。Maintenance 有桌面日志级别入口。 | 本次 Web 环境没有展示这些独立导航项。逐项区分环境开关、权限、入口合并和宿主专属功能。共用设置要能在同一位置找到。不要让浏览器假装能修改本机渲染器或本机日志文件。 |
| 29　Usage 首次打开 | 默认 30 天 Cost，可切 Tokens。旧的 limits 偏好会按 Cost 读取。 | 默认 30 天 Limits，本环境第一屏显示没有额度。切 Tokens 和 Cost 能看到空统计。选 Tokens 后关闭重开保留选择，这次共观察到 1 次 `server.getUsageSummary`。建议对齐首次落点，保留有效偏好，只按已有环境能力展示额度，不引入账号。 |
| 30　消息代码与图表 | 消息代码和右侧文件预览都有语法高亮路径。消息按围栏语言和可见性异步处理，超限可回退。Desktop 用 merman。 | Web 代码块使用 Shiki，图表保留 Pele。按相同正文验证 C++、cpp、hpp、流式结束、复制、换行、深浅色、错误提示和长代码。图表用相同样例核对字号、边距、缩放与错误反馈，维持现有引擎分工，不引入 ELK。 |

**定位**　W `components/ui/sidebar.tsx:31–35`、`components/usage/usagePagePreferences.ts:6–21`、`components/chat/MarkdownCodeBlock.tsx:331–357`、`components/chat/MermaidDiagram.tsx:17–29`。D `desktop-settings/src/panels.rs:379`、`ui/src/usage.rs:7–55`、`desktop-transcript/src/transcript/code.rs:43–75`、`desktop-syntax/src/builtin.rs:25–28`、`desktop-panels/src/files.rs:66–85`、`desktop-transcript/Cargo.toml:19`。

### 尺寸和默认值如何对齐

- **侧栏**　Desktop 根据窗口宽度的 14.5% 和界面缩放限制宽度。Web 首开 256 CSS px，支持拖动和记忆。建议首开对齐 Desktop，保留手动调整。见 D `desktop-panels/src/sidebar.rs:46–49,321–330`、W `components/threadSidebarWidth.ts:1–29`。
- **聊天宽度**　Desktop 正文和输入可独立设字体、字号，默认均为 14。舒适档新草稿上限为输入字号 × 48，对话为正文字号 × 52，默认约 672 与 728 个逻辑单位。宽档为各自字号 × 68。Web 输入和消息共用 46rem 或 72rem，根字号 16 时为 736 或 1152 CSS px。用同一段中英文、长路径和代码对照实际换行与可见列数。触屏输入保留防自动缩放。见 D `desktop-client/src/typography.rs:18–40`、`desktop-app/src/app/workbench.rs:2583–2607`，W `index.css:131–134,2345–2353`。
- **输入框**　Desktop 为实底、外阴影和聚焦描边。Web 默认玻璃不透明度为 80%，深色带内高光。比较空闲、聚焦、审批横幅、附图、运行中有稿和停止中六种状态。优先保证光标和焦点清楚、主按钮位置稳定、图标与执行结果一致。见 D `desktop-composer/src/view.rs:300–345`、`desktop-composer/src/primary_action.rs:87–163`，W `components/chat/ComposerSurface.tsx:15–43`。
- **排序和时间**　Desktop 支持最近活动和按名称排序，默认 24 小时。Web 可按更新、创建、手动排序，时间默认随地区。初始行为和用户已明确选择的偏好要分开处理。见 D `desktop-client/src/preferences.rs:42–62,264–268`，P `contracts/src/settings.ts:67–89,559–575`。

## 复测范围与结果

| 已完成 | 结果 | 尚不能证明的部分 |
|---|---|---|
| 本地 Rust 服务及当前 Web 工作树重建，独立浏览器会话 | 使用新构建页面。无模型登录，临时 Git 项目，本地服务和数据与日常工作区分离。测试文件、快捷键、右栏、外观、Usage。 | 未在真实账号、生产环境或已安装 Nightly 上操作。没有启动真实模型轮次。 |
| Desktop 现有截图场景 | 生成七张，选取可同尺寸比较的浅色空项目和深色外观设置。截图后的聊天内容和模拟连接状态不参与比较。 | 未验证 DX12 休眠恢复、触控、不同 DPI、远程网络延迟和各渲染后端的像素差异。 |
| `cargo test --locked -p ice-code-server --lib rpc::` | 13 通过，包括分支更新、队列过滤、子任务投影、按轮 diff 与 Usage 摘要。 | 不能代替浏览器中实际对话的端到端验收。 |
| `cargo test --locked -p ice-desktop-composer -p ice-desktop-syntax --lib` | 输入区 17 通过，语法 2 通过，联网获取语法包的 1 项按仓库设置忽略。 | 语法测试通过不能保证特定旧版本的聊天气泡中已显示高亮。 |

**下一轮验收顺序**　先用可控的两轮对话验证 01–03，覆盖审批、延迟和轮次交接。接着复用同一 Git 项目验证 04–06。再测菜单、侧聊、文件、终端和切线程。最后用同一数据、相同窗口、100% 与 150% 缩放及中英文复核日夜主题。建议对每个动作记录目标线程与轮次、实际请求、可见状态、失败后草稿与焦点，附上对应版本和复现步骤。

**仍需单独复现**　真实长会话、带多行指令和回传结果的消息排版、Windows 原生 Ctrl+V、主线程结束后的跨端通知，以及休眠后 Usage 一直加载。后者需对照休眠前后数据与日志。本次空数据重开结果不能证明增量查询正确，也不能解释历史故障。
