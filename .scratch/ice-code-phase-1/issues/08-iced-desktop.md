# Iced 桌面工作台

Status: resolved

## 启动

在 Windows 或 Linux 上，从终端启动桌面并打开当前目录。`ice` 从自己的可执行文件所在目录启动 `ice-desktop`。

```powershell
ice desktop .
```

从仓库直接运行桌面包可以用 `cargo run -p ice-desktop -- .`。开发时可以用 `cargo build -p t3coder -p ice-desktop` 把两个可执行文件构建到同一目录，再用 `cargo run -p t3coder -- desktop .` 验证 CLI 入口。

桌面运行时，可以从另一个工作目录把该目录交给同一窗口。

```powershell
ice app .
```

桌面进程加载 `server::local::Session`，通过 Rust 类型调用项目与会话服务。Actix 和桌面使用同一份持久化格式。每个 `userdata` 同时由一个服务实例持有写锁。并行运行 Web 和桌面时，可以给其中一个进程传入独立的 `--base-dir`。[应用入口](../../../crates/desktop/src/app.rs) · [本地服务接口](../../../crates/server/src/local.rs)

## 组件和消息

- `app` 处理 IPC 和服务连接，`windows` 在 `iced::daemon` 中管理工作台、Settings 和 Usage 的窗口 ID。Settings、Usage 各自保留一个原生窗口，重复打开聚焦已有窗口，关闭子窗后工作台继续运行。各组件通过 `Element::map` 与 `Task::map` 收发自己的消息。[原生窗口](../../../crates/desktop/src/app/windows.rs) · [Iced Daemon](https://docs.rs/iced/0.14.0/iced/daemon/index.html) · [Iced Task::map](https://docs.rs/iced/0.14.0/iced/struct.Task.html#method.map)
- `workbench` 管理当前项目和线程，分别委托侧栏、目录选择器、输入框、消息流和详情栏处理交互。例如，发送按钮和发送回执由 `composer::Message` 表达。输入框处理提交、错误和草稿，工作台接收已发送的线程 ID 并切换会话。[工作台](../../../crates/desktop/src/app/workbench.rs) · [输入框](../../../crates/desktop/src/app/workbench/composer.rs) · [Iced Markdown 示例](https://github.com/iced-rs/iced/blob/0.14.0/examples/markdown/src/main.rs) · [COSMIC Files](https://github.com/pop-os/cosmic-files/blob/master/src/tab.rs)
- `settings` 管理主题、项目排序与分组、Working 分组、发送按键和会话显示偏好。设置保存在 `userdata/desktop-settings.json`。Keybindings 显示已接通的桌面快捷键，Providers 显示本机 Codex 状态。`usage` 按模型或时段统计 Codex app-server 已记录的 token。[设置](../../../crates/desktop/src/app/settings.rs) · [用量](../../../crates/desktop/src/app/usage.rs)

## 同场景截图对照

从 `refrence/t3code` 的 `024dba275d9e` 构建并运行原版 Web 和 Node 服务，在独立数据目录中用 Playwright 配对、添加三个临时 Git 项目、创建会话并收取真实 Codex 回复。原版使用 Ember 主题。仅把该测试数据中的项目和会话投影转为 Iced 验收数据。工作台均以 1440×860 的内容区域截图，设置均以 1000×720 截图。用量截图取自独立 Iced 窗口中的实际 Codex 发送测试。

| 区域 | 对照结果 |
| --- | --- |
| 左侧栏 | 两端宽度为 256。Iced 以项目、线程标题、时间和运行状态显示条目，提供搜索、上一步和下一步、项目分组及 Working 分组。 |
| 顶栏与会话 | Iced 使用项目和线程面包屑。打开详情时，会话区保持 736 的最大宽度并向左避让。两张工作台图使用相同的消息和 Markdown 清单。 |
| 输入区 | 原版在该场景从 x=380 开始，宽 736。Iced 对齐同一区域，并支持模型选择、Enter 发送、Shift+Enter 换行、停止及按线程保留的会话内草稿。 |
| 右侧详情 | 两端在 x=1148 显示 280 宽的卡片。Iced 读取实际 Git 分支、改动文件与增删行数，并提供打开目录、复制路径和打开 VS Code 的入口。 |
| 实用工具 | 设置和用量由独立 Iced 窗口承载。对比图中的原版设置来自 Web 路由。 |

这次对照仍有差距，包括原版的附件、语音、内置终端、Git 提交与项目脚本，以及设置中更多的通知与确认选项。用量窗口覆盖已上报的 token，费用和限额仍待接入。

[截图对照](../desktop-visual/comparison.html) · [原版工作台](../desktop-visual/t3-workbench.png) · [Iced 工作台](../desktop-visual/ice-workbench.png) · [原版设置](../desktop-visual/t3-settings.png) · [Iced 设置](../desktop-visual/ice-settings.png) · [Iced 用量](../desktop-visual/ice-usage.png)

## 验收

Windows 和 Ubuntu 24.04 WSL 均实测了 `ice desktop .` 启动同目录的桌面程序、`ice app .` 在同一实例内切换目录，以及关闭主窗口后启动命令正常退出。Windows 使用命名管道，WSL 使用 Unix socket。Windows 最终构建复验了带空格的目录经命名管道交给工作台并写入项目列表。验收使用独立的数据目录。

Ubuntu WSL 的 Xvfb 实测了三个独立 Iced 窗口、重复点击复用 Settings、独立关闭设置和用量、主窗口关闭时一并退出。在 1280×720 的显示器上，工作台和设置的内容高度为 640 逻辑像素，工作台底栏可以操作。Windows 的窗口自动化未能连接，多窗口交互验收在 WSL 完成。

WSL 同时验证了目录浏览、Codex 模型选择、续聊、停止以及重启后恢复会话和设置。关闭设置后，按 Enter 原样提交打开设置前的草稿，收到真实 Codex 回复并在用量窗口看到上报的 token。

Windows 与 Ubuntu WSL 的 workspace 测试均通过。Windows 的 Clippy 严格检查通过，Ubuntu WSL 的 Clippy 报告一条已有的 Web RPC 布尔表达式警告。桌面持有写锁时，使用同一数据目录启动 Web 服务会返回占用错误。[Web RPC](../../../crates/server/src/rpc.rs#L112)

前置票包括 [05 桌面激活](05-desktop-activation.md)与 [06 React 与 Codex](06-react-web-boundary.md)。
