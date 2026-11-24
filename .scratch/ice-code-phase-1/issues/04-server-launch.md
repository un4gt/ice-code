# 默认启动与 serve 的进程契约

Type: grilling
Status: resolved

## 启动契约

`ice`、`ice serve` 和独立的 `ice-server` 都调用 `crates/server` 的 Actix 库入口。CLI 调用时服务在同一个前台进程里运行，Actix 负责接收 `Ctrl+C` 并关闭监听。监听及信号处理已启动后，终端才打印实际监听地址和 `pairingUrl`。[Actix 启动入口](../../../crates/server/src/launch.rs)

- `ice` 缺省使用 web 模式，在就绪后把配对 URL 交给系统默认浏览器。`serve`、`--no-browser` 和 desktop 模式由用户手动打开打印的 URL。Windows 和 Linux 使用系统浏览器启动器，macOS 的自动打开分支返回未支持错误。
- 服务只绑定本机回环地址，缺省 `127.0.0.1`。`--port 0` 由系统分配端口。CLI 在 web 模式省略端口时优先使用 3774，占用时改用系统分配的端口。显式非零端口、desktop 模式的默认端口和独立 `ice-server` 的默认端口在占用时直接报错。
- 运行数据目录按 `--base-dir`、`ICE_HOME`、`~/.ice` 的顺序选择，并派生 `userdata`。启动时解析并创建缺失的工作目录。服务默认查找 `apps/web/dist`。本地 `apps/` 已移除，使用 `--dev-url` 连接前端开发服务，或用独立的 `ice-server --web-dir` 提供已有静态产物。[共享路径](../../../crates/core/src/runtime.rs)
- `--log-websocket-events`、`--log-ws-events` 或 `ICE_LOG_WS_EVENTS` 可开启 WebSocket 出站帧日志，由 `--log-level` 控制是否输出。
- `--lan`、`--tailscale-serve` 和 `--tailscale-serve-port` 暂缓。`--bootstrap-fd` 和 `--auto-bootstrap-project-from-cwd` 也在显式使用时报告当前能力未支持，并返回非零退出码。[06 React 前端](06-react-web-boundary.md)

## 验收

Windows 本机与 Ubuntu 24.04 WSL 均通过 `ice serve --mode web`、`ice --no-browser` 和独立 `ice-server` 的启动检查。验证了同端口 React 页面、一次性配对、WebSocket、端口占用处理、`Ctrl+C` 后释放监听和暂缓参数的错误码。另在 WSL 使用浏览器启动器替身确认默认命令传递实际配对 URL，以及三种无浏览器启动方式跳过该调用。

[上游默认命令与 serve](../../../refrence/t3code/apps/server/src/cli/server.ts#L19) · [当前 server](../../../crates/server/src/main.rs)

前置票见 [CLI 命令树与参数兼容边界](01-cli-contract.md)、[core 的共享运行配置与状态目录](02-shared-runtime-config.md)和[首阶段的平台验收边界](03-platform-acceptance.md)。
