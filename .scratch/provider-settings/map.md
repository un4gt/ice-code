# Ice Code 的 provider 设置与模型管理

Labels: wayfinder:map
Status: resolved

## Destination

对齐 `refrence/t3code` 中 Codex、Claude、Pi 和 OpenCode 的默认流程。用户选择本机或远端环境，查看或启停 provider。目标 server 为已启用的 provider 查找 CLI 并报告状态和模型，用户可以在桌面选模型、开始会话。

## Notes

- 环境保存 provider 的常规设置和模型偏好，项目可单独启停某个 provider。远端的配置由远端 server 读写。既有 provider ID 和历史对话沿用现有格式。
- 功能和逻辑以仓内 t3code `024dba27` 为准。设置页按选中的环境读取设置与 provider 快照，运行环境的 server 处理写入、探测和状态推送。Ice 的实现缺口及源码出处记在对照表里。[t3code 设置页](../../refrence/t3code/apps/web/src/components/settings/ProviderSettingsPanel.tsx#L580) · [共享契约](../../refrence/t3code/packages/contracts/src/server.ts#L710) · [实现对照](comparison.md)
- 用户实测 Ice 时，双击曾找不到 Codex，从 pwsh 启动能找到，另测 `dist` 版可用。此问题作为 CLI 定位修复的回归场景。Zeron `b2ee6d1b` 提供查找路径和识别入口的实现参考。[运行环境如何找到实际使用的 CLI 并报告状态](issues/02-runtime-discovery.md)
- 本轮范围与默认行为已确定。[项目术语](../../GLOSSARY.md)

### core 与 server 如何协作

`core` 定义环境设置、驱动快照和项目启停规则。`server` 在目标环境发现和启动 CLI、保存设置并发布快照。`desktop` 通过本机 Session 或远端 RPC 读取所选环境的数据。桌面列出项目可选的 provider、server 校验会话能否启动时，两端调用同一条启停规则。[t3code 项目启停规则](../../refrence/t3code/packages/contracts/src/settings.ts#L1658) · [既有分层约定](../ice-code-phase-1/issues/06-react-web-boundary.md#分层) · [server 的本地与远端入口](comparison.md#server-的本地与远端入口)

## Decisions so far

- [运行环境如何找到实际使用的 CLI 并报告状态](issues/02-runtime-discovery.md)确定了四个驱动的查找顺序、Windows 的限时 shell 补查、启动前复核与手动刷新。桌面展示目标环境的实际路径和版本。
- [项目启停和远端配置写入如何定位到正确的环境](issues/04-environment-project.md)确定了覆盖优先级、还原继承和所选环境的读写。
- [provider 模型目录和环境偏好如何共同决定可选模型](issues/05-instance-models.md)确定了目录与收藏、排序、隐藏项及旧设备偏好的组合方式。
- [Iced 如何展示 provider 设置、模型和运行状态](issues/07-desktop-provider-editor.md)采用 t3code 的列表、选中项详情、项目覆盖开关和模型操作。
- [Zeron 的三处 provider 实现参考](issues/08-zeron-runtime.md)记录了 CLI 入口识别、已有进程的复用条件，以及驱动如何取得模型。后两项按 t3code 对应驱动的行为核对。
- [server 如何向本地 Session 和远端 RPC 提供 core 的 provider 契约](issues/09-server-core-contract.md)已按 t3code 的配置读取、刷新、订阅与会话启动调用确定分工。

## Not yet specified

当前没有需要用户确认的产品决策。各 CLI 版本返回的模型能力随运行时验收核对。

## Out of scope

- 同一驱动的多 profile 管理。相关票已关闭并保留讨论记录。[多个 provider 实例怎样共用配置契约并保留既有标识](issues/01-instance-contract.md) · [四种驱动分别如何兑现实例的启动配置](issues/03-driver-profiles.md) · [实例配置变更时已有会话和常驻进程如何继续](issues/06-session-lifecycle.md)
- Antigravity 等新增驱动、连接已有 OpenCode 服务，以及安装和更新运行环境里的 provider。已有 ACP 入口属于兼容面。
- 新的账号系统、登录管理或用量产品改造。

## 实现与验证

| 票 | 已接入的路径 | 验证 |
| --- | --- | --- |
| 02 | 四个驱动在目标 server 查找 CLI。探测与会话使用解析后的入口，RPC 返回实际路径、版本和诊断。Windows 补查顺序为 PowerShell 7、Windows PowerShell、CMD。 | 两个独立运行的 server 分别报告 Claude 可用和缺失。Codex 从远端 RPC 返回实际版本 `0.170.0`。自动测试覆盖 PATH 优先级、CMD 快照跨驱动复用和手动刷新失效。 |
| 04 | core 维护启停规则与项目覆盖。server 的本地 Session 和远端 RPC 分别通过同一后端更新，桌面按所选环境读写。 | Pi 的项目测试覆盖环境停用、仅项目 A 启用，以及还原继承。双 server 测试核对设置只写入目标环境。 |
| 05 | 设置页与聊天选择器共用 provider ID、模型 slug 和环境偏好。隐藏和排序作用于可选目录，历史线程保留模型引用。 | 双 server 验证收藏、隐藏和自定义模型的环境隔离。Iced 客户端保存自定义 Claude 模型后，从服务器订阅读回新目录。 |
| 07 | Iced 在设置页显示所选环境的目录、实际 CLI、版本和项目开关。远端工作台复用现有模型选择器、输入框和消息视图，项目浏览、首轮、续聊和中断发给配对的 server。 | Iced 客户端通过真实 WebSocket 打开目标项目，使用自定义模型首发和续聊，并从线程订阅收到了两轮回复。测试使用模拟 Claude CLI，没有消耗线上推理额度。 |

资源管理器双击与手改用户 AutoRun/profile 的组合，仍需在出现过问题的实际桌面环境中复测。远端文本聊天已验证，本地终端、附件和文件操作沿用各自的工作台能力。

Windows 工作区通过格式、编译、Clippy 与 102 项测试。另行运行的 Iced 真实配对与续聊测试通过，WSL Ubuntu 24.04 上的 server 编译检查通过。Windows 发行 ZIP 从 227,758,555 字节缩至 76,169,170 字节。解压后以包内 Node 和 SDK 跑过三项 sidecar 测试，并验证了桌面程序版本入口。[发行方法](../../crates/server/src/provider/claude/sidecar/packaging.md)

[core 契约](../../crates/core/src/provider.rs) · [server 发现](../../crates/server/src/provider/discovery.rs) · [RPC 投影](../../crates/server/src/rpc/projection.rs) · [Iced 远端工作台](../../crates/desktop/src/app/workbench/remote.rs) · [远端客户端与测试](../../crates/desktop/src/app/settings/providers/remote.rs)
