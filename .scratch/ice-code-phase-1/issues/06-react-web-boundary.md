# 保留 React 前端的构建与运行边界

Type: grilling
Status: resolved

## 构建与运行

本地 `apps/` 已移除。使用 `ice serve --dev-url http://127.0.0.1:5173` 连接已启动的 Vite，或用 `ice-server --web-dir <产物目录>` 提供已有静态页面。使用 Vite 时，由 Vite 将 API 和 WebSocket 转发给 Actix。[Actix 启动](../../../crates/server/src/launch.rs) · [上游 Vite 代理](../../../refrence/t3code/apps/web/vite.config.ts#L398)

下方验收基于从固定 T3 Code 修订构建的 React 页面，并使用了 ice code 品牌资源。上游 MIT 许可证保存在仓库根目录。[验收所用修订](../06-web-reference.md) · [许可证](../../../LICENSE.t3code)

从干净的固定修订构建 Ice 网页时，在源码副本中依次应用 [终端焦点补丁](../../../scripts/patches/t3code-terminal-focus.patch) 和 [运行中发送与活动摘要补丁](../../../scripts/patches/t3code-follow-up.patch)。在 Windows 上可用 `git apply --ignore-space-change <补丁路径>` 兼容检出的换行符。在副本的 `apps/web` 下运行 `bun run build --outDir <Ice 仓库>/apps/web/dist`，再回到 Ice 仓库运行 `node scripts/sync-web-icons.mjs apps/web/dist`。使用 `--dev-url` 时由应用了相同补丁的源码副本启动 Vite。

## 分层

- `core::workspace` 管理目录解析和浏览，`core::orchestration` 定义项目、线程、模型选择、消息、运行及状态转换。路径使用 `PathBuf`，应用线程 ID 与 Codex 的原生线程 ID 分开保存。
- server 管理单份持久状态、并发运行、订阅和 Codex app-server。React 的 Effect RPC 帧和 V2 投影由 server 转换。写操作以已配对的本地会话为入口，Codex 的运行目录来自已登记的项目。状态保存在 `userdata/workspace.json`，同一个 `userdata` 由一个 server 持锁写入。[共享状态](../../../crates/core/src/orchestration.rs) · [服务端运行](../../../crates/server/src/orchestration.rs) · [React 投影](../../../crates/server/src/rpc/projection.rs)
- Iced 复用 `core` 的目录操作与领域类型，通过进程内的 `server::local::Session` 打开项目和线程，并把快照和订阅转换成 Iced 消息。Web 和 Iced 使用同一套服务实现和持久化格式，每个运行数据目录由一个服务实例持有写锁。[桌面激活](05-desktop-activation.md) · [Iced 桌面工作台](08-iced-desktop.md)

## 实施目标

1. 用已有的 React 构建产物启动 Actix，完成一次性配对，加载配置和侧栏会话快照。
2. 支持目录浏览与项目创建。React 添加本机合法目录后，侧栏收到真实项目记录，刷新后能重新打开。
3. 从 Codex app-server 读取账号可用状态与真实模型列表，支持选模型、创建线程、发送文本、显示流式回复、停止运行和继续会话。保存项目、线程、运行结果及原生会话 ID。
4. 在独立数据目录和临时项目目录中用 Playwright CLI 跑通这条操作链路，核对窗口刷新后的会话内容和实际 Codex 响应。

[目录浏览契约](../../../refrence/t3code/packages/contracts/src/filesystem.ts#L29) · [客户端写操作](../../../refrence/t3code/packages/client-runtime/src/operations/commands.ts#L441) · [快照与订阅契约](../../../refrence/t3code/packages/contracts/src/orchestrationV2.ts#L4085) · [Codex 探测](../../../refrence/t3code/apps/server/src/provider/CodexProvider.ts#L517)

完整的调用路径、字段和测试参照记录在[上游调研](../06-web-reference.md)。

## Codex 运行边界

Codex 使用本机已配置的 CLI，必要时可用 `ICE_CODEX_BIN` 指定可执行文件。server 通过 `account/read` 和 `model/list` 提供登录状态与模型列表。创建线程时记录应用线程 ID 与原生线程 ID，后续请求用 `thread/resume` 继续上下文。每个线程同一时刻运行一轮，支持停止和结束后续发。首阶段权限模式为工作区写入，输入支持文本。附件、审批交互、Git worktree 与原生历史导入需要后续能力。[Codex 适配器](../../../crates/server/src/provider/codex.rs)

HTTP 快照和 WebSocket 订阅都从同一份状态生成。当前订阅在状态变化时发送具有新序号的快照，重连从最新快照恢复。项目、线程和已完成的运行结果在服务重启后可读。[WebSocket 与快照路由](../../../crates/server/src/rpc.rs)

## 验收记录

Windows 使用 Playwright CLI 和独立的临时目录启动 `ice serve --mode web`。通过原 React 页面配对，浏览并选择带空格的目录，从真实 Codex 目录选择 GPT-6.1-Sol，发送消息并看到流式回复。Codex 实际读取了 `proof.txt`，并把同一标记写入项目内的 `observed.txt`。刷新后能续聊并记住标记，停止按钮中断了正在运行的 turn。重启服务、重新配对后，页面加载了原线程，HTTP 快照显示两轮完成与一轮中断。

使用同一 Playwright CLI 验证了 Vite 开发入口的配对、会话权限与 Codex 状态。Windows workspace 的格式、编译、Clippy 和测试通过。Ubuntu WSL 的 workspace 编译和 `core` 测试通过。[续发与重启测试](../../../crates/core/tests/orchestration.rs)

前置票见 [默认启动与 serve 的进程契约](04-server-launch.md)。
