# CLI 命令树与参数兼容边界

Type: grilling
Status: open

## Question

如何定义 `ice` 的 CLI 兼容契约，明确用户能输入哪些命令、如何判定合法参数，以及待接入后端的命令会怎样结束？

- 保留的子命令为 `help`、`serve`、`app`、`pair`、`auth`、`environment`、`browser`、`project`、`thread`、`up`、`status`、`service`、`update`、`install`、`uninstall`、`theme`、`trace`、`doctor`。基于上游逐条确定下级命令、参数及帮助，补齐需要独立保留的规格。
- `ice desktop` 启动本机的 Iced 桌面端，接受可选的项目目录和 `--base-dir`。[桌面启动](08-iced-desktop.md#启动)
- 启动参数为可选位置参数 `cwd` 和 `--mode <web|desktop>`、`--port`、`--host`、`--base-dir`、`--dev-url`、`--no-browser`、`--bootstrap-fd`、`--auto-bootstrap-project-from-cwd`、`--log-websocket-events`（别名 `--log-ws-events`）、`--tailscale-serve`、`--tailscale-serve-port`、`--lan`。逐命令确认适用范围。上游 `serve` 没有 `--auto-bootstrap-project-from-cwd`。
- 全局选项为 `--help/-h`、`--version/-v`、`--wizard`、`--completions <bash|zsh|fish|powershell|sh|pwsh>`、`--log-level <all|trace|debug|info|warn|warning|error|fatal|none>`。需决定如何保留 wizard、补全以及日志级别别名的实际行为。
- 用 `ice`、`ice .`、`ice ./new-directory`、`ice <未知单词>`、`ice serve .`、`ice app .` 验证命令和路径的歧义如何处理。为清单内暂不可执行的操作确定可说明原因的错误与退出状态。

[上游注册表](../../../refrence/t3code/apps/server/src/binCli.ts#L70) · [上游启动参数](../../../refrence/t3code/apps/server/src/cli/config.ts#L229) · [上游默认命令与 serve](../../../refrence/t3code/apps/server/src/cli/server.ts#L53) · [当前 Rust 解析器](../../../crates/cli/src/cli.rs)

## 命令原型

`ice --help` 的输出草案。

```text
DESCRIPTION
  Run ice code in this terminal and open it in your browser.
  To use it from your other devices, run `ice up`.

USAGE
  ice [flags] [<cwd>]
  ice <subcommand> [flags] [arguments]

ARGUMENTS
  <cwd>   Working directory for provider sessions (default: current directory).

FLAGS
  --mode <web|desktop>                 Runtime mode. Desktop keeps loopback defaults unless overridden.
  --port <integer>                     Port for the HTTP/WebSocket server.
  --host <address>                     Host or interface to bind (e.g. 127.0.0.1, 0.0.0.0, or a tailnet IP).
  --base-dir <directory>               ice code data directory. Runtime state lives under userdata.
  --dev-url <url>                      Development web URL to proxy or redirect to.
  --no-browser                         Disable automatic browser opening.
  --bootstrap-fd <integer>             Read one-time bootstrap secrets from the given file descriptor.
  --auto-bootstrap-project-from-cwd    Create a project for the working directory on startup when missing.
  --log-websocket-events, --log-ws-events
                                       Log outbound WebSocket events on the server.
  --tailscale-serve                    Expose this backend over HTTPS on the tailnet using Tailscale Serve.
  --tailscale-serve-port <integer>     HTTPS port when Tailscale Serve is enabled.
  --lan                                Accept connections from the local network and tailnet.

GLOBAL FLAGS
  --help, -h                                            Show command help.
  --version, -v                                         Show version information.
  --wizard                                              Start wizard mode for a command.
  --completions <bash|zsh|fish|powershell|sh|pwsh>      Print a shell completion script.
  --log-level <all|trace|debug|info|warn|warning|error|fatal|none>
                                                        Set the minimum log level.

SUBCOMMANDS
  help           Show command help.
  serve          Run ice code in this terminal without opening a browser.
  desktop        Start the ice code desktop app.
  app            Open a project in the running ice code desktop app.
  pair           Mint a pairing token for a running ice code server and print it as a QR code.
  auth           Manage local authentication for headless deployments.
  environment    Link other ice code environments so agents here can work there.
  browser        Manage the headless browser on this host.
  project        Manage projects.
  thread         Start, message, and read threads on the running server.
  up             Set up remote access and the ice code background service.
  status         Show service setup and remote access settings.
  service        Manage the ice code background service.
  update         Download a newer version of ice and switch to it, including the background service if installed.
  install        Install this version as the `ice` command.
  uninstall      Remove ice, its background service, launcher, and downloaded versions. Keep projects and threads.
  theme          Inspect and set environment-wide theme defaults.
  trace          Inspect the local server trace file.
  doctor         Inspect and repair the ice code data directory. Pause and restart the background service as needed.
```

首阶段的调用格式和行为如下。

| 调用格式 | 示例 | 行为 |
| --- | --- | --- |
| `ice [flags] [<cwd>]` | `ice .` | 用指定目录启动本地服务，就绪后打开浏览器。`--no-browser` 跳过打开浏览器。 |
| `ice serve [flags] [<cwd>]` | `ice serve --port 3773 .` | 前台运行服务，不打开浏览器。接受相同启动参数，但不提供 `--auto-bootstrap-project-from-cwd`。 |
| `ice desktop [--base-dir <directory>] [<workspace>]` | `ice desktop .` | 启动同目录的 `ice-desktop` 并打开指定工作区。省略工作区时由桌面恢复已有会话。 |
| `ice app [--base-dir <directory>] [<path>]` | `ice app .` | 将解析后的目录发送给已运行的 Iced 桌面端。省略 `<path>` 时使用当前目录。 |

启动命令省略 `<cwd>` 时使用当前目录。遇到单段参数时先匹配子命令，其次匹配同名的现有目录。显式路径如 `./my-project` 按路径处理，无法匹配的单词报未知命令。

环境变量名、默认数据目录与配置优先级由 [core 的共享运行配置与状态目录](02-shared-runtime-config.md) 定义。
