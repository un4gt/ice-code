# 诊断日志

## Desktop

打开「设置 → 维护 → 诊断」，或在设置中搜索「日志级别」。选择「桌面端日志级别」后，本机 Desktop 进程及其内嵌的本地服务立即使用新级别。独立运行的 Server 和远端环境各自管理日志。同一区域的「桌面端日志」可以直接打开日志文件夹。

| 级别 | 使用场景 |
| --- | --- |
| 关闭 | 停止记录新事件，保留已有文件 |
| 错误 | 只看启动失败、数据保存失败等错误 |
| 警告 | 同时查看后台任务失败、RPC 失败等可恢复问题 |
| 信息（默认） | 查看进程启动和退出、实际渲染后端、Windows 挂起和恢复、Provider 执行结果 |
| 调试 | 排查工作区加载、后台任务排队和执行耗时、RPC 和 MCP 调用 |
| 跟踪 | 进一步查看任务入队和缓存访问等细节 |

复现问题前可临时切到「调试」。记下问题发生的本地时间和时区，保留发生前后的日志，排查后切回「信息」。日志时间和文件日期均为 UTC。跨 UTC 零点时需一起查看相邻两份文件。

选择保存在 `~/.config/ice/config.toml` 的 `[desktop].log_level`，可用值为 `off`、`error`、`warn`、`info`、`debug`、`trace`。恢复默认设置会重置为 `info`。

同一页的「桌面端内存诊断」默认关闭。开启后，搜索桌面日志中的 `desktop memory sample` 可以查看进程、界面和缓存计数。详见[内存采样与休眠复测](desktop-memory-diagnostics.md)。

## 启动参数和环境变量

进程依次优先使用 `--log-level`、有效的 `RUST_LOG`、桌面端保存的级别或默认值。启动参数和环境变量只覆盖本次进程。存在覆盖时，设置界面会标明来源，仍可保存下次无覆盖启动时的级别。无效的过滤表达式会在标准错误中提示并回退。

在 PowerShell 中可以单独调试服务，或仅提高指定模块的级别。

```powershell
ice-server --log-level debug
```

```powershell
$env:RUST_LOG = 'warn,ice_code_server::rpc=debug,ice_desktop_platform=trace'
ice-desktop
Remove-Item Env:RUST_LOG
```

`ice serve` 使用 Server 日志，`ice desktop` 将显式级别传给新启动的 Desktop，`ice app` 使用 CLI 日志。WebSocket 出站帧大小还需要显式开启 `--log-websocket-events` 或 `ICE_LOG_WS_EVENTS`，并允许该模块的 `info` 事件。

## 文件和隐私

- 数据根目录按 `--base-dir`、`ICE_HOME`、`~/.ice` 的优先顺序确定。文件位于 `userdata/logs/<组件>/<组件>.YYYY-MM-DD.log`，组件为 `desktop`、`server` 或 `cli`。
- 使用 `tracing-appender` 按 UTC 日轮转。每个组件最多保留 8 份匹配文件，启动和轮转时清理。单个文件大小随事件量变化。请勿在该目录存放同前缀、同后缀的其他文件。
- 文件由后台线程写入，队列上限为 1024 条。队列满时丢弃新事件，退出时向标准错误报告丢弃数量。强制终止进程可能丢失末尾事件。日志文件初始化失败时回退到标准错误。
- 文件只接收应用模块事件。新增事件使用固定操作名、内部运行 ID、计数、耗时和错误分类，避免输出请求正文、命令内容、文件路径、密钥、配对链接或原始异常文本。异步操作使用 `#[tracing::instrument(skip_all, ...)]` 显式选择字段。
- 通过 `RUST_LOG` 显式开启的第三方库诊断可能在标准错误中包含敏感信息。分享前请检查输出。
