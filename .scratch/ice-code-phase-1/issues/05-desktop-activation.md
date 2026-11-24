# 本地桌面激活的请求与回执

Type: grilling
Status: resolved

## 激活契约

`ice app [--base-dir <directory>] [path]` 将现有目录交给 Iced 桌面。省略 `path` 或传入 `.` 时取 CLI 的当前目录。相对路径和 `~` 都在 CLI 进程内解析。桌面收到绝对路径后检查目录是否存在，再把打开操作交给 Iced 的更新函数。[CLI 入口](../../../crates/cli/src/cli.rs) · [桌面请求处理](../../../crates/desktop/src/activation.rs)

- `core::desktop_activation` 定义版本为 `1` 的请求和回执。每个连接收发一行 JSON，帧上限为 64 KiB。请求含 `version`、UUID `requestId`、`type`（`open-workspace`）、`workspaceRoot` 和 `platform`。CLI 校验回执的版本和请求 ID，Iced 更新工作区状态后才返回成功。项目和线程 ID 由后续项目与会话功能定义。[共享协议](../../../crates/core/src/desktop_activation.rs) · [Iced 更新函数](../../../crates/desktop/src/app.rs)
- CLI 和桌面沿用 02 的 `--base-dir`、`ICE_HOME` 和 `~/.ice` 优先级，以规范化后的 `userdata` 路径派生本地端点。Windows 使用 `ice-app-` 命名管道，Linux 使用 `/tmp/ice-<uid>` 私有目录下的 Unix socket。同一数据目录对应一个激活监听器。Linux 正常退出时删除本实例的 socket，异常退出后由下次启动持锁清理遗留 socket。macOS 调用返回平台未支持错误。[端点管理](../../../crates/core/src/desktop_activation/endpoint.rs) · [Linux 生命周期](../../../crates/core/src/desktop_activation/endpoint/linux.rs)
- 桌面启动时绑定端点，Iced 在窗口打开后处理排队的连接。CLI 短暂重试尚不可达的端点，桌面未运行时返回可读错误和非零退出码。一次调用最多等待 17 秒。连续请求按接收顺序处理，重复打开同一目录只更新同一个工作区状态。[超时与取消](../../../crates/desktop/src/activation.rs)

## 验收

Windows 本机和 Ubuntu 24.04 WSL（Xvfb）均启动了真实的 Iced 窗口。从目录 B 执行 `ice app .` 后，原窗口从 A 切换到 B，CLI 收到回执并退出成功。也验证了省略路径、带空格的目录、`--base-dir` 优先于 `ICE_HOME`、拒绝文件和缺失目录、拒绝第二个同配置桌面实例，以及退出后重新启动并接收请求。

Linux 另外验证了读请求超时后的继续服务、无回执的 CLI 超时、异常退出遗留 socket 的恢复，以及正常关闭时的 socket 清理。Windows workspace 的格式、编译、Clippy 和测试通过，Linux 的 `core` 测试和 Clippy 通过。匹配回执和有界读取由协议测试覆盖。[协议测试](../../../crates/core/tests/desktop_activation.rs)

[上游 CLI handler](../../../refrence/t3code/apps/server/src/cli/app.ts#L200) · [上游请求与回执](../../../refrence/t3code/packages/contracts/src/desktopAppActivation.ts#L10) · [上游打开项目与线程](../../../refrence/t3code/apps/web/src/hooks/useOpenLocalWorkspace.ts#L29) · [当前 desktop](../../../crates/desktop/src/main.rs)

前置票见 [core 的共享运行配置与状态目录](02-shared-runtime-config.md)和[首阶段的平台验收边界](03-platform-acceptance.md)。
