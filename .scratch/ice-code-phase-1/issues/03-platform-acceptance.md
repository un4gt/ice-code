# 首阶段的平台验收边界

Type: grilling
Status: resolved

## 平台范围

首阶段在 Windows 和 Linux 上实现并验收三条主链路。两个平台的 CLI 与桌面端共用同一套激活请求和回执。

| 平台 | 桌面 IPC | 首阶段范围 |
| --- | --- | --- |
| Windows | 命名管道 | 首批实现，在 Windows 上运行并验收三条主链路。 |
| Linux | Unix domain socket | 首批实现，在 Linux 上运行并验收三条主链路。 |
| macOS | 平台分支占位 | 调用占位接口时返回平台未支持错误。有测试环境后补齐平台实现与验收。 |

Windows 和 Linux 的桌面 IPC 传输沿用上游的平台选择。Linux 的 Unix socket 分支限定在 Linux，macOS 单独保留占位。[上游桌面控制地址](../../../refrence/t3code/packages/shared/src/desktopAppControl.ts)

## 传输验证

CLI 与桌面端可以共用 `core::desktop_ipc` 的绑定、接收和连接接口。macOS 的占位分支返回 `io::ErrorKind::Unsupported`。端点命名和 Linux socket 文件清理由 05 的调用方负责。[共享传输](../../../crates/core/src/desktop_ipc.rs) · [05 桌面激活](05-desktop-activation.md)

`cargo test -p t3coder-core --test desktop_ipc` 覆盖重复绑定、连续接入两条连接和双向读写。Windows 本机测试通过。Linux 目标的测试二进制已在 Ubuntu 24.04 WSL 运行通过。[传输测试](../../../crates/core/tests/desktop_ipc.rs)

## Windows 和 Linux 的验收场景

- `ice` 启动本地服务，在就绪后用系统默认浏览器打开 React 页面。
- `ice serve --mode web` 在前台启动服务，打印实际监听地址和配对信息，由用户手动打开浏览器。`Ctrl+C` 结束前台服务并释放监听端口。
- `ice app .` 把当前目录送到已运行的 Iced 桌面端，窗口打开该目录，CLI 收到对应回执。

04 按这两个平台验收浏览器启动与前台退出，并在启动契约中确定 `--bootstrap-fd` 等可选参数的支持范围与错误反馈。05 落地各平台的桌面 IPC、端点生命周期和回执。[04 服务启动](04-server-launch.md) · [05 桌面激活](05-desktop-activation.md) · [上游启动参数](../../../refrence/t3code/apps/server/src/cli/config.ts#L229)
