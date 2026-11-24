# ice code 第一阶段决策地图

Labels: wayfinder:map

## Destination

定出第一阶段的实现规格与验收条件。Rust workspace 提供完整的 `ice` 命令树，以及 CLI、Iced 桌面端和 Actix Web 服务端共同使用的 `core` 契约。

交付时验证三条链路：`ice` 启动本地服务并打开保留的 React 前端，`ice serve` 在前台运行服务且不开浏览器，`ice app .` 让已运行的本机 Iced 桌面端打开当前目录。

Web 验收涵盖配对、选择项目目录、选择 Codex 模型、发送和停止消息、刷新及重启后恢复线程。

## Notes

- 产品显示名为 `ice code`，终端命令为 `ice`。CLI、desktop、server 是三个独立程序，`core` 是共享库。运行数据和桌面 IPC 使用 ice 自己的命名空间。
- 以 T3 Code 的可观察行为为复刻基线，借鉴 Zeron 在 Rust 中组织 CLI 和启动器的方式。参考版本为 T3 Code `024dba275d9e5ade1b29a0a240c5f8661cdbdb51` 和 Zeron `b2ee6d1b9087a0e48d81033f9c77873684436fe8`。[T3 Code CLI](../../refrence/t3code/apps/server/src/binCli.ts#L70) · [Zeron CLI](../../refrence/zeron/crates/cli/src/lib.rs#L250)
- 保留 React 页面，统一 CLI、桌面、服务端和 Web 对外显示的品牌名称。分发保留的源代码及资产时保留上游许可证、版权声明和相应第三方通知。[T3 Code 许可证](../../refrence/t3code/LICENSE) · [上游许可通知流程](../../refrence/t3code/docs/internals/open-source-licenses.md)
- 清单内命令及参数的规格仍以原版为准。三条链路之外，依赖尚未实现后端的命令按原版规格留待后续交付。
- 决策票使用 `grilling` 和 `domain-modeling`。用真实的命令输入和进程间交互场景定义验收。

## Decisions so far

<!-- 票解决后添加一条带链接的简述。 -->

- `core::runtime` 统一状态目录、路径解析、运行模式和服务绑定策略。CLI、独立 server 与 Iced 桌面共用这些约定，已在 Windows 与 Linux 验证相同配置派生出一致的 `userdata`。[02 共享运行配置](issues/02-shared-runtime-config.md)
- 首阶段实现和运行验收覆盖 Windows 与 Linux。桌面 IPC 在 Windows 使用命名管道，在 Linux 使用 Unix socket。macOS 的平台实现先占位，有测试环境后补齐。[03 平台验收](issues/03-platform-acceptance.md)
- `ice` 与 `ice serve` 通过共享 Actix 库在前台运行，在同一回环地址提供 React 和 API。Tailscale 和 LAN 暂缓。Windows 与 Linux 的前台启动和退出已验证。[04 服务启动](issues/04-server-launch.md)
- `ice app .` 通过本地 IPC 把当前目录交给已运行的 Iced 窗口。窗口应用工作区状态后返回匹配的回执，Windows 和 Linux 均已验证同一窗口切换目录。[05 桌面激活](issues/05-desktop-activation.md)
- 保留 React 页面。Web 经 Actix 浏览和登记目录，通过真实 Codex app-server 交互。core 提供目录操作与会话类型，server 负责持久状态和订阅。静态页面、Vite 配对和真实 Codex 对话已用 Playwright CLI 验证。[06 React 与 Codex](issues/06-react-web-boundary.md)
- Iced 桌面提供工作台、独立设置与用量窗口。各组件处理自己的消息，通过本地 Rust 接口复用会话服务。工作台用原版 T3 Code Web 和相同会话进行了 Playwright 与原生窗口截图对照。[08 Iced 桌面工作台](issues/08-iced-desktop.md)

## Not yet specified

- Web 与 Iced 同时连接同一个服务实例时的本地连接方式。[08 Iced 桌面工作台](issues/08-iced-desktop.md)

## Out of scope

- 新增原版没有的产品功能、重做页面或提前删减 React 页面。
- 三条主链路之外的后端功能交付，包括完整 provider 会话引擎、远程访问与后台服务、自更新和各管理命令所需的后端。
- 复用或迁移已有 T3 Code 安装、运行时数据和桌面实例。
