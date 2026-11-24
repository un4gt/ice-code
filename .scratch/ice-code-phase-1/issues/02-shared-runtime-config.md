# core 的共享运行配置与状态目录

Type: grilling
Status: resolved

## Question

CLI、桌面端与服务端应从 `core` 共用哪些配置与数据类型，又该在哪里读取输入、解析路径、初始化进程和访问文件系统？

- 区分终端当前目录、启动参数 `cwd`（provider 会话的工作目录）、`app` 的项目路径、存放程序数据的 `base-dir` 与其 `userdata` 子目录。明确缺省值、相对路径、`~` 和带空格的路径。
- 明确 flag、环境变量、桌面引导参数、默认值的优先级，以及 ice 自己的默认数据目录与环境变量名。对原版的 `T3CODE_HOME`、`VITE_DEV_SERVER_URL`、`T3CODE_LOG_WS_EVENTS`、`T3CODE_LAN` 逐项决定映射，确保不同程序解析出一致的 ice 状态路径。
- 定义共享的运行模式、绑定选项和校验错误，以及 CLI 解析对象如何转换成这些类型。讨论将 clap、Iced、Actix Web 分别留在使用它们的 crate，`core/src/lib.rs` 暴露共享配置与协议入口。

[当前 core](../../../crates/core/src/lib.rs) · [上游配置解析](../../../refrence/t3code/apps/server/src/cli/config.ts#L265) · [Zeron 启动调度](../../../refrence/zeron/crates/cli/src/lib.rs#L250)

## 模块与职责

- `core::runtime` 持有共享运行配置，统一解析运行目录与相对路径，定义运行模式、首选监听地址、候补地址和校验错误。`core::desktop_ipc` 提供平台传输。
- CLI 与独立 server 入口解析各自的 Clap 参数。`server::launch` 使用共享配置启动 Actix，负责创建工作与状态目录、绑定套接字并处理端口占用。
- 桌面入口解析启动参数并校验显式工作区。Iced 应用状态持有 `RuntimePaths` 和可选的初始工作区。端点命名、打开请求与回执在 05 约定。[05 桌面激活](05-desktop-activation.md)

参数优先级和端口选择以 T3 Code 的行为和测试为参照。[上游优先级测试](../../../refrence/t3code/apps/server/src/cli/config.test.ts#L492) · [上游端口测试](../../../refrence/t3code/apps/server/src/cli/config.test.ts#L897)

## 共享运行契约

### 共享配置

- `core::runtime::RuntimePaths` 统一解析数据目录。直接启动按 `--base-dir`、`ICE_HOME`、`~/.ice` 的顺序取值，`userdata` 从选定目录派生。桌面引导配置接入后，引导提供的数据目录排在 `ICE_HOME` 之后、默认值之前。
- 以发起进程的工作目录为基准解析相对路径，展开开头的 `~`，跨进程传递绝对路径。Rust 进程内部用 `PathBuf`，保留包含空格的路径。`RuntimePaths` 允许解析尚未创建的数据目录，server 在启动时创建运行状态所需的目录。
- 启动服务的 `cwd` 和 `ice app` 的项目路径独立取值，分别缺省为发起进程的工作目录。04 已对齐上游的启动行为，服务会创建缺失的 `cwd`。打开桌面项目以目录已存在为验收条件。[上游启动配置](../../../refrence/t3code/apps/server/src/cli/config.ts#L265) · [上游打开项目](../../../refrence/t3code/apps/web/src/hooks/useOpenLocalWorkspace.ts#L29)

其余配置的建议映射如下。显式 flag 优先于同一字段的环境变量。

| 选项 | ice 环境变量 | 建议 |
| --- | --- | --- |
| `--dev-url` | `VITE_DEV_SERVER_URL` | 开发服务器接入由 06 处理。 |
| `--log-websocket-events` | `ICE_LOG_WS_EVENTS` | 04 已实现，默认关闭。 |
| `--lan` | `ICE_LAN` | LAN 支持暂缓。现阶段 `--host` 接受回环地址。 |

`web` 和 `desktop` 描述服务端运行模式，缺省为 `web`。`RuntimeBinding` 校验回环地址并提供首选与候补地址。默认端口为 3774，只有省略端口的 web 模式才会尝试候补地址。服务在首选端口占用时执行该回退策略。[共享运行配置](../../../crates/core/src/runtime.rs) · [04 服务启动](04-server-launch.md)

### 桌面接入

桌面 `main.rs` 解析自己的启动参数，把 `RuntimePaths` 和可选的初始项目目录传入 Iced 应用状态。传了项目路径时显示该目录，省略时尝试恢复已有会话。server 与 desktop 分别依赖 `core`。

用 `ice desktop .` 启动桌面并显示当前工作区。在仓库中可以直接运行 `cargo run -p ice-desktop -- .`。[桌面启动](08-iced-desktop.md#启动)

`ice app .` 在调用侧解析项目目录。已启动的桌面端通过本地 IPC 收到打开请求后，把它转换成 Iced 的应用消息。数据目录约定由本票确定，IPC 地址、请求与回执交由[本地桌面激活的请求与回执](05-desktop-activation.md)。IPC 实现还取决于[首阶段的平台验收边界](03-platform-acceptance.md)。

## 验收

Windows 本机与 Ubuntu 24.04 WSL 均从不同工作目录启动了 CLI、独立 server 和 Iced。三个入口使用相同的带空格 `--base-dir` 时派生了同一个 `userdata`。实际验证了 `--base-dir` 优先于 `ICE_HOME`、`ICE_HOME` 回退、指定目录和空状态窗口，以及拒绝文件与缺失的工作区。Linux 窗口在 Xvfb 下验证。共享绑定规则的测试在 Windows 和 Linux 均通过。[绑定测试](../../../crates/core/tests/runtime_binding.rs)

### Provider 边界

先区分驱动类型、配置实例和运行会话。例如 Codex 是驱动类型，`codex-work` 可以是一个配置实例，一次运行会话属于服务端。桌面需要的是服务端发来的实例描述和状态。

Codex 适配器及执行接口位于 `server::provider`。桌面端与 CLI 消费服务端协议中的 provider 数据，实际需要共享的实例标识和描述类型再引入 `core`。上游 T3 Code 区分驱动类型和实例，Zeron 将执行接口放在 harness crate。[当前 Provider 接口](../../../crates/server/src/provider.rs) · [T3 Code provider 实例](../../../refrence/t3code/packages/contracts/src/providerInstance.ts#L73) · [Zeron Harness trait](../../../refrence/zeron/crates/harness/src/lib.rs#L300)

[已实现的共享路径解析](../../../crates/core/src/runtime.rs) · [桌面入口](../../../crates/desktop/src/main.rs)
