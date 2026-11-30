# 运行环境如何找到实际使用的 CLI 并报告状态

Labels: wayfinder:grilling
Type: grilling
Status: resolved
Blocked by: 08

## Question

从桌面双击或从终端启动 Ice，目标 server 怎样找到运行环境中安装的 CLI，并让版本检查、模型探测和会话使用同一份安装？以 Codex 在 Windows 的启动差异和 Claude 目前默认取 SDK 随包程序为验收依据。[四个默认驱动如何启动](../comparison.md#四个默认驱动如何启动) · [Zeron 的三处 provider 实现参考](08-zeron-runtime.md)

## Comments

### Zeron 怎样找本机 CLI

在参考修订 `b2ee6d1b`，Codex、Claude、Pi 先验证传给驱动的显式路径，再分别检查 `CODEX_EXECUTABLE`、`CLAUDE_CODE_EXECUTABLE`、`PI_EXECUTABLE`。选中的覆盖路径无效时返回错误。OpenCode 的本地模式也支持显式路径和 `OPENCODE_EXECUTABLE`，但环境变量指向的文件不存在时会继续自动查找。配置了 `base_url` 时它可直接连接已有服务。[Codex](../../../refrence/zeron/crates/harness/src/codex/mod.rs#L298) · [Claude](../../../refrence/zeron/crates/harness/src/claude/mod.rs#L549) · [Pi](../../../refrence/zeron/crates/harness/src/pi/mod.rs#L94) · [OpenCode 环境变量](../../../refrence/zeron/crates/harness/src/opencode/mod.rs#L233) · [OpenCode 已有服务](../../../refrence/zeron/crates/harness/src/opencode/mod.rs#L473)

Windows 自动查找会收集进程继承的 `PATH`、重新从注册表读取的机器与用户 `Path`、驱动常见安装位置，以及 npm、fnm、Volta、pnpm、Scoop 等目录。查注册表时先取机器条目，再取用户条目，并展开 `%变量%`。它根据 `PATHEXT` 识别可启动的 `.com`、`.exe`、`.bat` 和 `.cmd`。Unix 使用登录 shell 的 PATH 快照。若 Windows 上的自定义目录只在 PowerShell profile 里临时加入，又落在已知安装目录之外，从资源管理器启动的 Zeron 仍可能找不到它。[候选收集顺序](../../../refrence/zeron/crates/harness/src/executable.rs#L814) · [Windows 注册表读取](../../../refrence/zeron/crates/harness/src/windows_process.rs#L178) · [常见安装目录](../../../refrence/zeron/crates/harness/src/executable.rs#L565) · [扩展名规则](../../../refrence/zeron/crates/harness/src/executable.rs#L682) · [Unix 登录 shell](../../../refrence/zeron/crates/harness/src/shell_env.rs#L76)

同一 CLI 的多个候选去重后，Zeron 用 `--version` 比较，优先选可解析的最高版本。同版本或版本全未知时保留先遇到的候选。识别到标准 npm 启动脚本时，Windows 启动层可以直接运行对应的 Node 脚本或原生程序。自动发现 Claude 的 npm 入口时，还会优先采用包中已有的原生 `claude.exe`。Ice 已定按生效的 PATH 顺序选取第一个可启动入口，版本用于展示和兼容诊断。[版本选择](../../../refrence/zeron/crates/harness/src/executable.rs#L169) · [Windows 启动层](../../../refrence/zeron/crates/harness/src/process/windows/command.rs#L136) · [Claude 原生入口](../../../refrence/zeron/crates/harness/src/claude/mod.rs#L117) · [Ice 已定规则](#answer)

### Windows 双击与终端启动的验收依据

t3code 桌面并行读取加载和跳过 PowerShell profile 的两份环境，各自先试 `pwsh.exe`，失败再试 `powershell.exe`。它依次合并 profile 的 PATH、已知 CLI 目录、跳过 profile 的 PATH 和继承的 PATH。Ice 的 CMD AutoRun 补查和候选优先级来自本项目已确认的双击场景。[t3code 的 shell 列表](../../../refrence/t3code/apps/desktop/src/shell/DesktopShellEnvironment.ts#L136) · [环境读取](../../../refrence/t3code/apps/desktop/src/shell/DesktopShellEnvironment.ts#L389) · [PATH 合并](../../../refrence/t3code/apps/desktop/src/shell/DesktopShellEnvironment.ts#L425)

用户曾测到双击启动时找不到 Codex，从 pwsh 运行 exe 时可用，另测 `dist` 打包版也可用。本次只读核对时，本机 npm 全局目录同时列在当前进程和用户级 PATH 中。目录里有 `codex.cmd` 和 `codex.ps1`，原生 `codex.exe` 位于 npm 的 Windows 平台包深处。当前发行 ZIP 的 `ice-desktop.exe` 与本地 `desktop-release` 构建按 SHA-256 匹配。包内随附的 Node 和 Claude 属于 Claude sidecar，包里没有 Codex CLI。Ice 当前的 Windows Codex 查找器会补注册表路径，也会尝试加载 PowerShell profile，并能将标准 npm 入口还原到原生程序。[Ice Windows 查找](../../../crates/server/src/provider/codex/command/windows.rs#L74) · [PowerShell 查找](../../../crates/server/src/provider/codex/command/windows.rs#L211) · [npm 入口还原](../../../crates/server/src/provider/codex/command/windows/npm.rs#L43) · [发行资源布局](../../../crates/server/src/provider/claude/sidecar/packaging.md#L5)

回归时固定同一个 Ice exe、同一实例配置和一份已安装的 Codex，分别从资源管理器、PowerShell 和 CMD 启动。核对发现来源、入口、最终运行的程序，以及 app-server 握手结果。若终端有意将另一份 CLI 放在有效 PATH 首位，则按该环境的顺序核对。历史失败时的二进制和命中记录尚未确认，以上现象作为验收依据。

### Windows 命令提示符与 PowerShell

已确认四个驱动共用目标 server 的查找逻辑，借鉴 Zeron 收集 Windows 持久路径、常见安装目录和可启动文件的做法。由终端启动 Ice 时，CMD、PowerShell 或其他启动器传给 Ice 进程的有效 `PATH` 和 `PATHEXT` 都可直接使用。

- **从 CMD 启动 Ice。** 在已有命令提示符里用 `set PATH=…` 或开发者初始化脚本加入的目录，会随新启动的 Ice 进程继承。另从资源管理器双击的进程只能看到自己继承的环境和可重新取得的配置。本机对照关闭了 CMD AutoRun，只给子进程 `System32` 时，按 PATH 查询 `codex.cmd` 未命中。加入本机 npm 目录后，同一查询命中。该对照只验证入口查找。[Windows 子进程环境](https://learn.microsoft.com/en-us/windows/win32/procthread/environment-variables)
- **从桌面补足 shell 配置。** PowerShell 可以通过 profile 添加目录。CMD 可以在启动时执行机器级或用户级 `Command Processor\AutoRun` 命令，从而改变它自己的 PATH。现有 Ice 的 Codex 后备探测会加载 PowerShell profile，交互终端也能启动 CMD，但终端选择器不会把 CMD 初始化后的环境回传给 provider。应单独验收「只有 PowerShell profile 加了目录」和「只有 CMD AutoRun 加了目录」。[Microsoft 的 CMD 启动说明](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/cmd) · [Ice 的 PowerShell 探测](../../../crates/server/src/provider/codex/command/windows.rs#L211) · [Ice 交互终端](../../../crates/server/src/terminal/process.rs#L291)
- **启动已找到的文件。** npm 的 `codex.cmd` 属于 CLI 入口。Zeron 对可识别的 npm shim 直接启动对应的原生程序或 Node 脚本，其余受支持的批处理交给系统 `cmd.exe /d /c`。`/d` 在这次启动中跳过 AutoRun。Ice 可复用 Codex 和 Pi 已有的 npm 入口处理，让探测和会话使用同一个解析结果。[Zeron 的启动分派](../../../refrence/zeron/crates/harness/src/process/windows/command.rs#L134) · [Zeron 的 CMD 参数](../../../refrence/zeron/crates/harness/src/process/windows/command.rs#L306) · [Ice Codex](../../../crates/server/src/provider/codex/command/windows/npm.rs#L43) · [Ice Pi](../../../crates/server/src/provider/pi/launch.rs#L215)

## Answer

**四个驱动都支持在目标环境发现 CLI。** 内嵌服务与独立 `ice-server` 共用 `server::provider` 的路径查找。环境或项目启用驱动后，由该驱动解释自己支持的入口。查找按以下顺序进行。

1. 验证实例指定的程序路径，其次检查驱动已有的显式环境变量覆盖。选中的显式路径失效时，返回该路径及原因。自动发现按实例生效的 `PATH` 顺序取第一个可启动入口，Windows 同时使用有效 `PATHEXT` 中受支持的扩展名。版本用于展示和兼容检查。
2. Windows 依次补查注册表中的机器和用户 `Path`，展开其中的环境变量，再查 npm、fnm、Volta、pnpm、Scoop 等已知安装目录。Unix 可从目标用户的登录 shell 补取 PATH，并检查实际存在的 Volta、pnpm 或 nvm 等用户安装目录。[Windows 持久路径](../../../refrence/zeron/crates/harness/src/windows_process.rs#L178) · [用户安装目录](../../../refrence/zeron/crates/harness/src/executable.rs#L565) · [Unix 登录 shell](../../../refrence/zeron/crates/harness/src/shell_env.rs#L76)
3. Windows 常规来源全部未命中时，自动限时读取 **PowerShell 7 → Windows PowerShell → CMD** 初始化后的路径。两种 PowerShell 各自读取 profile，CMD 允许执行 AutoRun。多个 shell 找到不同安装时，按这个固定顺序选取，同一 shell 内仍遵循它的 PATH 顺序。一个 shell 缺失、出错或超时就继续下一个，server 负责回收超时的子进程。同一目标环境、同一轮且初始化输入相同的探测，每种 shell 至多初始化一次，四个驱动共享结果。从 CMD、PowerShell、Git Bash 等终端启动时，server 实际继承的 Windows PATH 已在第一步参与查找。[Ice 现有 PowerShell 顺序](../../../crates/server/src/provider/codex/command/windows.rs#L179) · [CMD AutoRun](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/cmd)

**把发现的入口用于实际启动。** server 保留命中路径、同一安装中还原出的原生程序或 Node 脚本，以及启动所需的有效 PATH 和实例环境。驱动的版本检查、模型探测和新会话都使用这份结果，包括脚本依赖的 Node 路径。驱动支持的批处理入口需要 CMD 执行时，使用 `cmd.exe /d /c` 跳过重复的 AutoRun。

| 驱动 | server 中的接入点 |
| --- | --- |
| Codex | 复用 Windows 的 npm 入口还原，将同一程序交给 `app-server` 探测与会话连接。[npm 入口还原](../../../crates/server/src/provider/codex/command/windows/npm.rs#L43) |
| Claude | server 在目标环境发现 Claude，解析支持的 npm 或 WinGet 入口，将真实 CLI 的绝对路径交给 sidecar 的 `claude_path`。SDK 探测和会话均使用 `pathToClaudeCodeExecutable`。目标环境只有 Node、SDK 和 SDK 随附程序时，环境 CLI 记为未发现。[Rust 到 sidecar](../../../crates/server/src/provider/claude.rs#L498) · [当前 SDK 默认入口](../../../crates/server/src/provider/claude/sidecar/sdk.mjs#L43) · [SDK 启动参数](../../../crates/server/src/provider/claude/sidecar/sdk.mjs#L128) |
| Pi | 沿用实例配置中的 PATH 和现有 npm 脚本、Node 解析，将同一入口用于版本检查、无会话探测和 RPC 会话。[Pi 启动](../../../crates/server/src/provider/pi/launch.rs#L33) · [Windows 入口解析](../../../crates/server/src/provider/pi/launch.rs#L170) |
| OpenCode | 由目标 server 启动本地 CLI，把同一实际入口交给版本检查与 `serve`。[当前启动链](../../../crates/server/src/provider/opencode/instance.rs#L100) |

**何时重查。** 新会话启动前，按目标环境的有效 PATH 顺序复核入口及其启动目标。修改 provider 的程序路径后使旧结果失效。打开设置页读取并订阅最近快照。手动刷新时按完整顺序重读持久 PATH，为仍需 shell 补查的驱动重新获取初始化结果。[现有目录刷新节流](../../../crates/server/src/orchestration.rs#L359)

**core 定义共享快照。** 桌面要看到目标环境实际选用的 CLI 路径、安装状态、版本、检查时间、模型和本次错误。server 在诊断里保留命中来源和失败原因，经本地 Session 与远端 RPC 发布同一份结果。例如远端已有 Claude，但 sidecar 缺 Node，能据此报告缺少的依赖。当前 `ProviderCatalog::failed` 仅从 `NotFound` 推断 CLI 安装状态。[t3code 状态字段](../../../refrence/t3code/packages/contracts/src/server.ts#L265) · [Ice 当前错误投影](../../../crates/server/src/provider/registry.rs#L173) · [server 如何向本地 Session 和远端 RPC 提供 core 的 provider 契约](09-server-core-contract.md)

### 验收场景

1. 同一份 Ice exe 分别从资源管理器、PowerShell 和 CMD 启动。从 CMD 临时把安装 B 放到 PATH 首位，由这个 CMD 启动的 Ice 应报告并运行 B。另从资源管理器双击时，按它自己的环境发现。
2. 启用四个驱动，让四个 CLI 只出现在 CMD AutoRun 加入的含空格目录，双击启动后核对四个驱动共享一次 CMD 初始化，版本检查和会话均使用命中的入口。再让 PowerShell 7 返回另一份 Codex，应选中该份 Codex。让它超时而 Windows PowerShell 能找到 Codex 时，应选中 Windows PowerShell 的入口。
3. 先命中路径 B，在有效 PATH 中位于 B 前面的目录安装 A，并保留 B。新会话应改用 A。另测仅修改 shell 初始化配置后手动刷新、修复实例的显式路径后再次启动，两者均应取得新结果。
4. 桌面有 Claude、远端只有 SDK 时，远端快照应报告缺 Claude CLI。远端安装后刷新，核对快照与会话使用同一远端路径和版本。保留该 CLI 再移走所需 Node 或 SDK，应报告具体缺失依赖。本地 Session 与 RPC 对相同情形给出相同诊断。
