# 四种驱动分别如何兑现实例的启动配置

Labels: wayfinder:grilling
Type: grilling
Status: resolved
Resolution: out-of-scope

## Answer

多 profile 已移出本轮。四个驱动沿用目标运行环境的默认配置。CLI 自动发现由运行时发现票继续推进。[当前规划](../map.md#destination)

## Comments

<details>
<summary>此前的讨论记录（已归档）</summary>

### 当时的问题

先决问题见[多个 provider 实例怎样共用配置契约并保留既有标识](01-instance-contract.md)、[运行环境如何找到实际使用的 CLI 并报告状态](02-runtime-discovery.md)。

为四个驱动选择能在其实际协议上验证的设置。Codex 用独立 home 与逐项覆盖，Claude 需要把目标主机上的设置文件送到 SDK，Pi 复用原有的 RPC 启动配置，OpenCode 在所选环境中运行本地 `serve`。各驱动怎样区分目标环境的默认值、用户显式指定的值以及 Ice 管理的运行参数？

如何使带空格的路径、参数顺序、实例环境变量及项目相对文件在目标主机上获得一致解释？定义哪些字段适用于探测、主会话、恢复和其他调用。为每个驱动给出一个能观测到配置生效的验收场景，区分明确拒绝和静默忽略。

Codex 0.170.0 的真实握手与 `config/read` 对照、0.172.0 的官方源码和 Claude 2.1.327 的参数声明见[本机 CLI 核验](03-driver-profiles.md#本机-cli-核验)。

### 当时的讨论

### 默认实例与可选启动配置

驱动在目标环境可用时，用户可直接用内建实例选模型、开始会话。需要第二套时，在对应驱动下点 **「添加配置」**，保存后即多出一个可选实例。服务器从环境中读取已有实例，连到已经保存多套配置的环境时直接显示这些实例。各实例未填写的覆盖项沿用目标环境的默认配置。CLI 自动发现负责定位每个实例实际使用的程序。[运行环境如何找到实际使用的 CLI 并报告状态](02-runtime-discovery.md) · [实例身份和旧配置](01-instance-contract.md#answer)

t3code 先读取已保存的实例，再为提供默认实例的驱动补入只有 `driver` 的条目。Codex 和 Claude 的自定义主目录与额外参数均可留空。Codex 会采用环境已有的 `CODEX_HOME`，Claude 沿用目标环境传入的配置目录。需要另一套配置时，可新增同驱动实例。Ice 的 `with_builtins` 已能在空配置中补齐四个内建实例。[t3code 默认实例](../../../refrence/t3code/apps/server/src/provider/ProviderInstanceRegistryHydration.ts#L55) · [Codex 默认主目录](../../../refrence/t3code/apps/server/src/provider/Drivers/CodexDriver.ts#L193) · [Claude 启动环境](../../../refrence/t3code/apps/server/src/provider/Drivers/ClaudeHome.ts#L39) · [t3code 新增实例说明](../../../refrence/t3code/docs/user/install.md#L241) · [Ice 注册表](../../../crates/server/src/provider/registry.rs#L127)

验收默认实例时，在目标环境现有配置中放一个可观测的值，检查模型探测与会话实际读到的结果。Claude 是一处具体差距，t3code 的能力探测读取 `user`、`project`、`local`，Ice 当前传入 `settingSources: []`。OpenCode 目前另设 `XDG_CONFIG_HOME` 并移除 `OPENCODE_CONFIG` 与 `OPENCODE_CONFIG_DIR`。两者的默认配置来源都需通过驱动验证。Codex 的默认实例不需要传入命名 profile。[t3code Claude 探测](../../../refrence/t3code/apps/server/src/provider/ClaudeProvider.ts#L235) · [Ice Claude SDK](../../../crates/server/src/provider/claude/sidecar/sdk.mjs#L129) · [Ice OpenCode 启动环境](../../../crates/server/src/provider/opencode/process.rs#L100)

单实例时收起的模型按钮沿用原有简洁显示。同一驱动有多套配置时，设置页和展开的选择器显示实例名称，**收起后仍显示「实例名 · 模型名」**，例如「评审配置 · Sonnet」。实例重名时，在名称旁加能区分它们的短 ID，收起后也保留。同一个模型经不同实例选择时，发送与恢复仍按 core 的完整 `(instance_id, model)` 绑定。t3code 收起按钮使用模型短名和条件式缩写角标，Ice 的文字标识需经窄窗口原型验证。[core 的模型选择](../../../crates/core/src/orchestration.rs#L26) · [t3code 实例角标条件](../../../refrence/t3code/packages/client-runtime/src/state/providerInstanceDisplay.ts#L67) · [t3code 收起的选择器](../../../refrence/t3code/apps/web/src/components/chat/ProviderModelPicker.tsx#L418) · [Iced 的实例编辑和模型管理怎样呈现作用域与状态](07-desktop-provider-editor.md)

### 共享字段与实际启动

core 定义每个驱动可编辑的可选字段、参数顺序和缺省语义。desktop 通过当前环境的 Session 或 RPC 提交路径引用、参数与实例 ID。目标 server 合并既有配置，在该环境解释路径，按该次调用的项目目录构造进程环境与参数。带空格的路径是一个值，设置文件的内容留在目标环境。有序参数在启动时保持各自的 argv 边界。读写旧的 Pi 字段和 OpenCode 的 `command` 时沿用已有含义。[实例字段边界](01-instance-contract.md#answer) · [server 的本地与远端入口](../comparison.md#server-的本地与远端入口)

版本检查使用该实例的程序和环境，只向子命令传它支持的参数。模型探测、新会话、恢复与辅助调用按实例 ID 取同一份启动配置，涉及项目文件时使用本次工作目录。配置引用、实际程序或有效环境改变后，server 重新判断进程能否复用。快照携带可展示的来源与诊断，完整环境、配置内容和进程句柄留在 server。[运行环境的查找与刷新](02-runtime-discovery.md#answer) · [进程复用与目录来源](08-zeron-runtime.md#answer)

### Codex 的启动配置

Codex 首轮提供两个可分别留空的覆盖项。实例可以指定目标环境中的 **`CODEX_HOME`**，也可以按顺序配置多个 **`-c key=value`**。留空时沿用目标环境原有的 Codex home 和配置。server 在该实例的 Codex 子进程中设置 home，把每一项作为一对独立的参数传给 `app-server`，保留值中的空格、引号和 TOML 类型。用户无需创建或选择命名 profile。独立 app-server 在已核验版本中拒绝 `--profile/-p`，导入既有 `<name>.config.toml` 整层配置留在本轮范围外。[Codex CLI 核验](03-driver-profiles.md#本机-cli-核验) · [t3code 的 app-server 参数](../../../refrence/t3code/apps/server/src/provider/codexLaunchArgs.ts#L16)

core 声明可选的目录与有序覆盖项。desktop 按实例提交，目标 server 负责解析路径、构造参数并将同一实例的配置用于模型探测与会话。验收用同一份 Codex 程序建立两个实例。默认实例继承环境，第二个实例指向路径含空格的独立 home，在该 home 的基础配置中设置可辨认的 `model`，另以 `-c` 指定 `model_reasoning_effort="medium"`。分别从启动的 app-server 调用 `config/read`，应读到各自 home 的基础值，第二个实例的 effort 来源应为 `sessionFlags`。恢复和辅助调用按原实例取配置，覆盖范围见[实例配置变更时已有会话和常驻进程如何继续](06-session-lifecycle.md)。

### Claude 的启动配置

实例可以分别指定 `CLAUDE_CONFIG_DIR` 和一个 **`--settings` 文件路径**。表单接受路径，文件中的 JSON 由目标 server 或其 sidecar 读取。绝对路径属于目标主机，`~` 展开为该主机运行用户的主目录，其余路径相对于本次线程实际使用的项目目录或 worktree。桌面保存原始路径引用，所以同一实例中的 `.claude/review.json` 可以在两个 worktree 中读到不同的文件。内联 JSON 输入不在首轮范围内。[t3code 的路径规则](../../../refrence/t3code/docs/user/providers-claude.md#L43) · [t3code 的设置读取](../../../refrence/t3code/apps/server/src/orchestration-v2/Adapters/ClaudeAdapterV2.ts#L2564)

各字段留空时使用环境已有的 Claude 配置。server 将已发现的 CLI、实例配置目录和工作目录送入 sidecar，SDK 的模型探测、会话与恢复共享一套设置加载规则。用户、项目与本地设置按 Claude 的规则加载，再叠加显式文件。SDK 接收有效设置时保留 Ice 已经管理的权限、工具和 MCP 行为。文件缺失、不可读或内容无效时，反馈目标路径和原因。CLI 的安装状态仍取自程序发现。当前环境级探测会把 Ice 的 userdata 作为工作目录，接入项目相对文件时必须取得真实项目上下文。[现有探测工作目录](../../../crates/server/src/orchestration.rs#L395) · [Claude 探测握手](../../../crates/server/src/provider/claude/sidecar/sdk.mjs#L109) · [探测与会话共用的 SDK 入口](../../../crates/server/src/provider/claude/sidecar/sdk.mjs#L118)

验收时让两个远端 worktree 的同名设置文件分别给一个无敏感内容的测试环境变量赋值 A、B。核对模型探测和会话交给 SDK 的有效设置分别含 A、B，并在 Claude 会话的测试子进程中读回对应值。再移走其中一个文件，该 worktree 应报告自己的路径错误，另一个仍可加载。另测指定目录和文件均留空时，目标环境原有的设置能生效。

### Pi 的启动配置

实例编辑器开放现有的 **`agent_dir`、`env`、`launch_args`**，CLI 路径 `binary_path` 仍可选。server 复用驱动已有的 `Config` 和参数校验，按原顺序传递参数，每个值作为独立 argv 元素传入。目录字段设定 `PI_CODING_AGENT_DIR`，其他实例环境变量按键覆盖继承值。目录留空时沿用环境。RPC 模式与会话目录由 Ice 指定，目录探测沿用无会话分支。远端表单沿用变量名、已设置状态以及显式替换或清除的约定。[Pi 的配置和启动](../../../crates/server/src/provider/pi/launch.rs#L14) · [目录与参数校验](../../../crates/server/src/provider/pi/launch.rs#L78) · [实例编辑契约](01-instance-contract.md#answer)

验收用两份能在原生 Pi 中列出不同测试模型的 agent 目录。交替刷新两个实例，核对 `get_available_models` 报出的模型，并在对应会话用 `get_state` 核对当前模型。用含空格的参数值验证 argv 边界，再在额外参数中指定 `--mode`，应看到现有校验返回的错误。[Pi 模型目录](../../../crates/server/src/provider/pi/catalog.rs#L48) · [Pi 会话状态](../../../crates/server/src/provider/pi/session.rs#L31)

### OpenCode 的启动配置

首轮使用**实例所属环境的本地 CLI**。桌面连接远端 Ice 时，由远端 `ice-server` 发现并启动远端的 `opencode`。实例可指定程序路径，留空时走自动发现。版本检查、`serve`、目录探测和会话都使用选中的安装，Ice 按实例管理子进程和线程绑定。通过 URL 连接已经运行的 OpenCode 服务不在本轮范围内。[当前实例数据目录](../../../crates/server/src/provider/opencode.rs#L44) · [启动本地服务](../../../crates/server/src/provider/opencode/instance.rs#L100) · [按工作目录读取模型](../../../crates/server/src/provider/opencode/instance.rs#L150)

OpenCode 2.4.2 的 `OPENCODE_CONFIG_DIR` 指定全局配置目录，`OPENCODE_CONFIG` 指定额外的配置文件。原生顺序允许项目配置覆盖先前的同名字段。Ice 当前将 `XDG_CONFIG_HOME` 改到实例目录，又从子进程环境中移除这两个变量。验收用同一份本地 CLI 和两个实例，在没有同名项目覆盖的工作目录为各自配置指定不同的可用默认模型。分别从 `/api/config` 核对来源路径，从 `/api/model/default` 核对生效值。原生加载器可能跳过缺失文件，即使进程已就绪也需核对来源。[Ice 的进程环境](../../../crates/server/src/provider/opencode/process.rs#L96) · [OpenCode 2.4.2 的环境变量入口](https://github.com/anomalyco/opencode/blob/v2.4.2/packages/cli/src/server-process.ts#L122-L134) · [原生加载顺序](https://github.com/anomalyco/opencode/blob/v2.4.2/packages/core/src/config.ts#L382-L405) · [配置来源接口](https://github.com/anomalyco/opencode/blob/v2.4.2/packages/protocol/src/groups/config.ts#L7-L20) · [默认模型接口](https://github.com/anomalyco/opencode/blob/v2.4.2/packages/protocol/src/groups/model.ts#L33-L44)

**默认实例还涉及数据库选择。** OpenCode 2.4.2 将本地保存的 provider 凭据放在 SQLite 的 `credential` 表，会话也使用 OpenCode 数据库。Ice 目前为每个实例指定独立的 `OPENCODE_DB` 和 XDG 数据根。即使读取同一份 `opencode.json`，普通 CLI 依赖原生库中已有凭据时，Ice 的独立库仍可能无法使用相同模型。通过子进程环境提供的凭据走另一条路径。该选择影响普通 CLI 能看到哪些新会话，以及旧 Ice 会话应从哪个库恢复。需在确定默认实例的存储行为后，分别验收新安装和已有 Ice 历史，恢复衔接见[实例配置变更时已有会话和常驻进程如何继续](06-session-lifecycle.md)。[Ice 现有数据库位置](../../../crates/server/src/provider/opencode/process.rs#L100) · [原生数据库选择](https://github.com/anomalyco/opencode/blob/v2.4.2/packages/cli/src/database-path.ts#L4-L12) · [原生凭据存储](https://github.com/anomalyco/opencode/blob/v2.4.2/packages/core/src/credential.ts#L88-L115) · [环境凭据来源](https://github.com/anomalyco/opencode/blob/v2.4.2/packages/core/src/integration.ts#L389-L402)

### 本机 CLI 核验

- Codex CLI **0.170.0** 的顶层 `--profile/-p` 表示叠加 `$CODEX_HOME/<name>.config.toml`。`--settings` 未被该版本接受。实际启动 `codex --profile wayfinder app-server` 和 `codex -p wayfinder app-server` 都在 `initialize` 前以退出码 1 结束。单看带 `--help` 的命令会得出相反结论。
- 隔离的 `CODEX_HOME` 使用基础模型值 `wayfinder-base`、effort `low`，命名配置写入 `wayfinder-profile`、`high`。默认 `config/read` 返回基础值。向 `app-server` 传 `-c 'model="wayfinder-cli"' --config 'model_reasoning_effort="medium"'` 后得到 `wayfinder-cli`、`medium`，两项来源均为 `sessionFlags`。此正对照验证了逐项覆盖。
- 官方源码确认，截图版本 `0.172.0` 和 2026-11-28 核对的 `main` 也会在启动独立 app-server 前拒绝原生命名 profile。app-server 接收逐项配置覆盖，Ice 的首轮范围与验收已记录在启动配置票。[Codex 的启动配置](#codex-的启动配置) · [0.172.0 的子命令校验](https://github.com/openai/codex/blob/3d86e43b075adeba2193ec5c22ac92f55afd82e6/codex-rs/cli/src/main.rs#L2028-L2056) · [app-server 的启动入口](https://github.com/openai/codex/blob/3d86e43b075adeba2193ec5c22ac92f55afd82e6/codex-rs/cli/src/main.rs#L1372-L1383) · [main 的子命令校验](https://github.com/openai/codex/blob/065e18b04021008e2e7d504db8dc50275f589f73/codex-rs/cli/src/main.rs#L2021-L2049)
- Claude Code **2.1.327** 的帮助列出 `--settings <file-or-json>`、`--setting-sources <sources>`（`user,project,local`）。`-p` 在 Claude 上表示 `--print`。本轮 Claude 核验覆盖 CLI 参数声明；通过 SDK 将指定设置送入探测和真实会话属于后续验收。

</details>
