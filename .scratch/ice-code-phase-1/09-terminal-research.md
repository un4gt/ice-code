# Terminal 接入调研

## 当前实现

Ice Desktop 用 Alacritty Terminal 0.26 维护 VT 网格，由自定义 Iced Widget 消费输入和绘制状态。`cosmic-text 0.15` 按变化的行排版，Widget 通过 `fill_raw` 绘制文本，用 `fill_quad` 绘制背景、选区和光标。Workbench 的终端抽屉可以通过顶部按钮或 `Ctrl+J` 打开，支持拖动分隔线、创建和切换标签页。窗口关闭和显式关闭标签页会回收对应 Shell，收起抽屉会保留会话。[Iced Widget](../../crates/desktop/src/app/workbench/terminal/viewport.rs) · [绘制](../../crates/desktop/src/app/workbench/terminal/paint.rs)

桌面和 Web 使用同一套 Rust PTY 管理逻辑，根据线程和终端 ID 保存会话。终端打开时以项目目录为启动目录。每个会话保留最多 512 KiB 可回放输出，历史保存在当前进程内。Windows 优先尝试 PowerShell，Linux 优先使用 `$SHELL`。启动 Ice 之前可通过 `ICE_TERMINAL_SHELL` 指定其他 Shell，例如 `cmd.exe`。[PTY 管理](../../crates/server/src/terminal.rs) · [Shell 选择](../../crates/server/src/terminal/process.rs)

Web 沿用上游 React 和 Ghostty。用下列命令将首次聚焦修复应用到固定修订 `024dba275d9e5ade1b29a0a240c5f8661cdbdb51` 的源码副本，再从该副本构建 Web。构建产物中的 WASM 与上游许可证随页面提供。[焦点修复](../../scripts/patches/t3code-terminal-focus.patch) · [Web 构建与启动](./issues/06-react-web-boundary.md)

```text
git -C "<T3 Code 源码副本>" apply "<Ice 仓库>/scripts/patches/t3code-terminal-focus.patch"
cargo run -p t3coder-server --bin ice-server -- --web-dir "<React 构建产物>" .
```

参考仓库基线为 `refrence/t3code` 的 `024dba275d9e5ade1b29a0a240c5f8661cdbdb51`。建议 Windows 和 Linux 先共用 Rust PTY 服务，Iced 桌面使用 `rio-vt`，Web 复用这版 T3 Code 已有的 Ghostty WASM 抽屉。`rio-vt` 的 WASM 内核已能构建，浏览器渲染器可以后续独立选型。

## T3 Code 的入口和生命周期

- 聊天标题栏的按钮和 `terminal.toggle` 路由到同一抽屉动作，Windows 和 Linux 默认是 `Ctrl+J`。Electron 和普通浏览器加载同一套 React 终端组件。viewport 用 `GhosttyTerminalSurface` 提供 Canvas 2D 渲染、键盘、IME、滚动和选择。 [按钮](../../refrence/t3code/apps/web/src/components/chat/PanelLayoutControls.tsx#L97) · [快捷键](../../refrence/t3code/packages/shared/src/keybindings.ts#L66) · [Electron 入口](../../refrence/t3code/apps/desktop/src/window/DesktopWindow.ts#L450) · [Web 终端结构](../../refrence/t3code/apps/web/src/terminal/ghostty/README.md)
- 环境服务器的 `TerminalManager` 按 `threadId + terminalId` 持有 `node-pty`，Windows 走 ConPTY。打开抽屉优先接回该线程已有终端，需要时再创建。运行中的同 ID 复用进程并可 resize。显式打开时，启动目录、工作树或会话环境变更会终止旧进程并重建。启动目录是当前 worktree 或项目根目录。 [PTY 适配](../../refrence/t3code/apps/server/src/terminal/NodePtyAdapter.ts#L257) · [打开抽屉](../../refrence/t3code/apps/web/src/components/chat/useChatTerminalActions.ts#L141) · [启动目录](../../refrence/t3code/apps/web/src/components/terminal/useThreadTerminalActions.ts#L55) · [会话打开](../../refrence/t3code/apps/server/src/terminal/Manager.ts#L3282)
- 收起抽屉或断开浏览器可释放 viewport 与订阅，Shell 由服务器继续持有。切换线程时，少量后台抽屉可以继续接收输出并暂停绘制。显式关闭 tab 会发送 `terminal.close` 并要求删除历史。自然退出先交付排队输出，再通知退出状态。线程归档或删除会清理关联终端，服务正常关闭会终止并回收仍运行的 PTY。 [抽屉挂载](../../refrence/t3code/apps/web/src/components/chat/ChatTerminalDrawers.tsx#L41) · [关闭 tab](../../refrence/t3code/apps/web/src/components/terminal/useThreadTerminalActions.ts#L119) · [进程退出](../../refrence/t3code/apps/server/src/terminal/Manager.ts#L2574) · [线程清理](../../refrence/t3code/apps/server/src/orchestration-v2/ResourceCleanupService.ts#L67) · [服务关闭](../../refrence/t3code/apps/server/src/terminal/Manager.ts#L3249)
- `attach` 先发带序号的快照，再交付实时输出。网络重连能接回同一服务器进程中的 PTY。服务器重启后可以启动新 Shell 并回放磁盘输出，历史上限为 5,000 行和 8 MiB，常规 Web attach 请求最多 512 KiB。回放时抑制终端查询应答，多个活动 viewer 共享网格尺寸并由一个 viewer 回复查询。 [attach 与重连](../../refrence/t3code/apps/server/src/terminal/Manager.ts#L3434) · [输出与快照](../../refrence/t3code/apps/server/src/terminal/Manager.ts#L3515) · [网格与应答](../../refrence/t3code/apps/server/src/terminal/Manager.ts#L2069) · [历史文档](../../refrence/t3code/docs/user/terminal.md#L25)

## Shell 配置

T3 Code 读取运行服务器的宿主环境变量 `T3CODE_TERMINAL_SHELL`。值是可执行名或完整路径。配置作用于新建集成终端，浏览器连接其他设备时使用对方环境的配置。该版本的文档与设置契约提供的是环境变量入口，可选的 Shell profile UI 属于 ice code 的扩展。 [用户文档](../../refrence/t3code/docs/user/terminal.md#L3) · [选择实现](../../refrence/t3code/apps/server/src/terminal/Manager.ts#L593)

| 平台 | 上游候选和参数 |
| --- | --- |
| Windows | 显式配置 → `pwsh.exe` → 系统目录的 Windows PowerShell → `powershell.exe` → `ComSpec` → 系统目录的 `cmd.exe` → PATH 上的 `cmd.exe`。PowerShell 传 `-NoLogo -NoExit -Command` 并初始化 UTF‑8，`cmd.exe` 用空参数。Windows Git Bash 可配置 `bash.exe`，使用 `--login -i`。 [候选与参数](../../refrence/t3code/apps/server/src/terminal/Manager.ts#L593) · [顺序测试](../../refrence/t3code/apps/server/src/terminal/Manager.test.ts#L2425) |
| Linux | 显式配置 → `SHELL`，未设置时尝试 PATH 上的 `bash`，再从 `/bin/zsh`、`/bin/bash`、`/bin/sh` 和 PATH 候选回退。POSIX 先检查可执行性，`zsh` 带 `-o nopromptsp`。候选不存在可回退，其他启动失败返回错误。 [发现与回退](../../refrence/t3code/apps/server/src/terminal/Manager.ts#L681) · [可执行文件测试](../../refrence/t3code/apps/server/src/terminal/Manager.test.ts#L2305) |

ice code 可以按 Environment 保存默认 profile。Windows 提供 `Auto`、`PowerShell 7`、`Windows PowerShell`、`Command Prompt`，Linux 提供 `Auto` 和宿主已有的 Shell。由服务端解析可执行文件和参数、验证 `cwd`，两端展示同一宿主的可用项。`Auto` 可以沿用上述回退顺序，显式选择失败时显示对应错误。会话已运行时保留其原 Shell。

## 引擎和 Iced 集成

| 方案 | 可复用的能力与接入成本 |
| --- | --- |
| **`rio-vt 0.5.32`** | MIT。可以用 `Processor::advance` 驱动 `Crosswords`，读取网格、样式、光标、选择、滚动区和 damage。发布清单默认启用 `pty`，使用 `default-features = false` 可单独引入 VT 层。桌面使用自身 Iced renderer。 [发布清单](https://docs.rs/crate/rio-vt/0.5.32/source/Cargo.toml) · [网格示例](https://docs.rs/crate/rio-vt/0.5.32/source/examples/quickstart.rs) · [事件接口](https://docs.rs/crate/rio-vt/0.5.32/source/src/event/mod.rs) |
| **`alacritty_terminal 0.26`** | Apache-2.0。`Term` 提供 renderable content、模式和 PTY 应答事件。可以接外部字节流并自建控件，也可参考 `iced_term` 的 Iced 布局和输入处理。 [网格接口](https://docs.rs/alacritty_terminal/0.26.0/alacritty_terminal/term/struct.Term.html) · [事件](https://docs.rs/alacritty_terminal/0.26.0/alacritty_terminal/event/enum.Event.html) |
| **`iced_term 0.8`** | MIT。依赖 Iced 0.14，已有主题、键鼠、选区和 resize。它的公开构造会创建并持有 Alacritty 的本地 PTY。接入共用会话服务时，需要适配它的 Backend 和输入输出，适合做桌面交互的实现参考。 [版本清单](https://docs.rs/crate/iced_term/0.8.0/source/Cargo.toml.orig) · [Backend 构造](https://docs.rs/crate/iced_term/0.8.0/source/src/backend.rs) |
| **`vt100 0.18`** | MIT。`Parser::process` 和 `Screen::cell` 适合轻量 ANSI 网格与测试。完整交互需要补键鼠编码、选区和渲染。 [Parser](https://docs.rs/vt100/0.18.1/vt100/struct.Parser.html) · [Screen](https://docs.rs/vt100/0.18.1/vt100/struct.Screen.html) |
| **`ghostty-vt 0.9`** | Rust 封装为 Apache-2.0，底层 Ghostty 为 MIT。有机会让两端使用同一类 VT 内核。该封装的 Linux 与默认 Windows MSVC 构建涉及 Zig，Windows MSVC 的预编译路径需要 lld，仍须核对 Web 所用的 Ghostty 修订。 [Rust 封装](https://docs.rs/ghostty-vt/0.9.0%2Bghostty-vt.1.0.1) · [构建矩阵](https://docs.rs/crate/ghostty-vt-sys/0.9.0%2Bghostty-vt.1.0.1/source/README.md) · [Web 的 Ghostty 版本](../../refrence/t3code/native/libghostty-vt/VERSION) |

`portable-pty 0.9` 可作为共用进程层。它提供 Unix PTY、Windows ConPTY、读写、resize 和等待。服务需独立处理读端和控制操作，退出时继续接收尾部输出并回收句柄。Windows 的关闭顺序尤其需要带输出压力的用例验证。 [portable-pty API](https://docs.rs/portable-pty/0.9.0/portable_pty/trait.MasterPty.html) · [Microsoft ConPTY](https://learn.microsoft.com/en-us/windows/console/closepseudoconsole)

桌面已有截图对应的 `PANEL_BOTTOM` 占位。可以把它接到 `workbench::terminal::Message`，用 shadcn-iced 的 `resizable`、`tabs`、按钮与菜单做底部抽屉。Iced Canvas 可以画网格，交互控件还要接焦点、快捷键、剪贴板、IME、等宽字体与 CJK 宽字符。生产视图宜按 damage 更新有变化的行，按实际字体与 DPI 计算行列并发送 resize。支持箭头、Ctrl+C、bracketed paste、备用屏幕和终端查询应答是可用性的验收项。 [现有按钮](../../crates/desktop/src/app/workbench.rs#L570) · [shadcn-iced 分隔栏](https://docs.rs/shadcn-iced/0.3.1/shadcn_iced/resizable/index.html) · [Iced Canvas](https://docs.rs/iced/0.14.0/iced/widget/canvas/trait.Program.html) · [Iced IME API](https://docs.rs/iced_core/0.14.0/iced_core/struct.Shell.html#method.request_input_method)

## 共用 service 和 Web 接线

`core` 定义会话键、尺寸、配置和事件。`server` 持有 PTY、初始化目录、限额内的输出和进程状态。Iced 通过现有 `local::Session` 入口读写，React 通过 Actix 的 WebSocket 入口读写。当前 Iced 进程和 `ice serve` 分别创建编排服务，userdata 有独占锁。如果要让两端同时附着同一 PTY，需要先由一个运行中的服务持有该环境，另一端连接该服务。 [本地入口](../../crates/server/src/local.rs#L31) · [服务启动](../../crates/server/src/launch.rs#L66) · [独占锁](../../crates/server/src/orchestration.rs#L104)

```mermaid
flowchart LR
    Shell["Windows / Linux Shell"] <-->|PTY| Manager["Rust Terminal 会话服务"]
    Manager <-->|"本地 Session"| Desktop["Iced + rio-vt"]
    Manager <-->|"Actix /ws"| Web["React + Ghostty WASM"]
```

- Web 对齐参考前端的 `terminal.open/attach/observe/write/resize/clear/close` 和 `subscribeTerminalMetadata`。现有 cookie 配对会话要提供与终端权限相符的 `terminal:read`、`terminal:operate`，并在服务端校验 RPC。只读观察与可操作 attach 各自沿用上游协议。 [上游 RPC](../../refrence/t3code/packages/contracts/src/rpc.ts#L537) · [权限映射](../../refrence/t3code/apps/server/src/auth/RpcAuthorization.ts#L211) · [ice cookie scopes](../../crates/server/src/auth.rs#L18) · [ice WebSocket](../../crates/server/src/rpc.rs#L136)
- 服务内部保存有序 PTY 字节，适配现有 Web 文本事件时跨 chunk 保留 UTF‑8 解码状态，按上游规则处理输入的 `binary` 和 `reply`。attach 以快照序号为界交付后续输出，两端共用关闭、退出和重新打开的会话状态转换。 [输入与输出契约](../../refrence/t3code/packages/contracts/src/terminal.ts#L193) · [上游输出协议](../../refrence/t3code/apps/server/src/terminal/OutputProtocol.ts#L240)
- 当前 Web 可继续用 `ice-server --web-dir` 提供构建产物，或用 `--dev-url` 连接已有 Vite。需随前端产物带上 Ghostty 的 WASM 和应答 trampoline，并保留 T3 Code 与 Ghostty 的许可证。以后换成 Rio WASM 时，沿用相同 RPC，替换浏览器的 VT 适配、输入与渲染层。 [Web 入口](./issues/06-react-web-boundary.md) · [WASM 导入](../../refrence/t3code/apps/web/src/terminal/ghostty/runtime.ts#L1) · [T3 Code 许可](../../LICENSE.t3code) · [Ghostty 许可](../../refrence/t3code/native/libghostty-vt/LICENSE)

## 验证与实施顺序

1. **PTY 服务与配置**。先完成 open、attach、输入输出、resize、close、自然退出和服务关闭，验收 Windows 的三种 Shell 与 Linux 默认 Shell。在临时工作区分别验证指定目录、隐藏与重开、尾部输出、异常退出和关闭后的进程回收。
2. **桌面与 Web 接线**。上述接口定型后可并行。Iced 验收按钮和 `Ctrl+J`、焦点、CJK/IME、复制粘贴和全屏 TUI。Web 用已配对会话和同源 WASM 验证操作、只读观察、断线恢复和终端关闭。两个入口都验收收起后返回同一活跃会话。
3. **对齐上游增强功能**。基础链路稳定后补多 tab、分屏、历史持久化与项目脚本。若验证 Web 上的 Rio 替换，再测试浏览器桥接、画面和现有终端交互的兼容性。

本轮在临时 crate 实测了 Windows 的 `cmd.exe`、`powershell.exe`、`pwsh.exe` 和 Ubuntu 的 `/bin/sh`，都能经 `portable-pty` 输入、回显、resize 和正常退出。Windows 上用现有 Iced 和 shadcn-iced 版本构造了 Canvas 视图，验证了 Rio 的拆包 UTF‑8、ANSI、查询应答、备用屏幕和 resize。

`rio-vt 0.5.32` 关闭默认 features 后通过 `cargo build --release --target wasm32-unknown-unknown`，生成的模块由 Node 的 `WebAssembly.Module` 验证并可见探针导出。构建产物带有 JS 宿主导入，包括 WASM 下用到的时钟接口。浏览器替换时需要生成宿主桥接，并验收 Canvas 渲染与真实 Web 交互。 [Rio 的 WASM 时钟](https://docs.rs/crate/rio-vt/0.5.32/source/src/time.rs) · [Rio/Iced 探针](/D:/temp/ice-terminal-research-024dba27/rio-iced-probe/src/main.rs) · [WASM 探针](/D:/temp/ice-terminal-research-024dba27/rio-wasm-probe/src/lib.rs) · [PTY 探针](/D:/temp/ice-terminal-research-024dba27/pty-probe/src/main.rs)
