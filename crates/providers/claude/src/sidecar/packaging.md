# Windows 便携包与可选 Claude sidecar

Windows x64 便携包包含 ICE Code Desktop、CLI、Server、Web 静态文件、VC++ 运行库和许可文件。在仓库根目录准备好 release 二进制与 `apps/web/dist` 后，用 PowerShell 7 运行打包脚本。脚本按当天日期在 `target/dist` 新建 ZIP，同名旧包会在新包写完后替换。

```powershell
cargo build --locked --release --workspace --bins
./scripts/package-windows.ps1
```

## 在目标环境启用 Claude

在目标环境准备 Claude CLI、Node.js ≥ 18.14 和 npm，然后在 Settings → Providers 开启 Claude。ICE Code 内置桥接脚本和 npm 锁文件。首次安装通过 `npm ci` 安装锁定的 SDK，无须从 GitHub 下载脚本。已开启的实例可在 Status 行点 **Install runtime**，失败后可点 **Retry**。

运行文件位于当前环境的 `userdata/providers/claude/`，安装日志保存在该目录的 `install.log` 和 `npm-logs/`。连接远端时，更新运行 ice-server 的机器。只更新本机 Desktop 不会更新远端的脚本。

- 新安装的依赖放在 `sdk-<清单摘要>/`。升级时若旧目录的两份清单及 SDK 版本都匹配，直接复用已有依赖。
- 每个版本的脚本放在依赖目录内的 `bridge-<脚本摘要>/`。升级后首次探测或连接时会核对文件并按需写入。不同构建可共用 SDK，旧会话继续使用原来的脚本。目录只读或安装锁被占用时，当前进程使用临时副本。
- 修改 SDK 依赖时需同步更新 `package.json`、`package-lock.json` 及 Rust 和 JavaScript 中的 SDK 版本。只改脚本时无需更新下载地址或手写校验值。

离线部署可预先将本目录的五个运行文件复制到自选目录，在有网络的同平台环境执行 `npm ci --omit=dev --omit=optional --ignore-scripts`，将该目录连同 `node_modules` 部署到目标机器，并用 `sidecar_path` 指定其中的 `sidecar.mjs`。

适配器的 `Config` 包含可选字段 `node_path`、`sidecar_path` 和 `claude_path`。后者接受原生 CLI 或 Node 脚本入口。相对覆盖路径以 ICE Code 进程的启动目录解析。探测和运行使用同一个选定 CLI。Claude 使用进程继承的认证和会话存储环境，例如已有的 `CLAUDE_CONFIG_DIR`。探测仅检查本地认证配置和 SDK 初始化目录，在线可用性由推理请求验证。

共享分派层按实例和工作目录持有 `Claude`，以 `probe` 的结果更新目录，并在释放连接时调用 `shutdown`。首轮生成会话 UUID，SDK 的 `init` 或 `result` 帧确认该 UUID。通常后续轮以同一 UUID 和 `connect` 的绝对工作目录恢复。首轮在确认前失败时，跨进程恢复可能报告缺少会话记录。

会话明确指定思考级别时，桥接层会同时设置 SDK 的 `effort` 和本次查询的 `settings.env.CLAUDE_CODE_EFFORT_LEVEL`。这样即使个人配置或实例的 `--settings` 文件中指定了 `max`，会话仍可选择 `high`。清空选择后，新查询沿用 Claude 自身的配置。原配置文件保持不变。

运行中可选择插入追问（Steer），也可将已排队的消息立即发送。桥接层将文字和附件以 `priority: "now"` 写入同一个 Claude 查询。Claude 可能先结束上一段输出，再处理追问，ICE Code 将这两段归入同一轮。更换权限或切换计划模式时，消息排入新一轮。

写入成功只表示已提交。只有 Claude 报告对应 UUID 已开始处理或在响应中回显该 UUID，ICE Code 才标记为已接收。未确认的消息可在本轮结束后恢复到草稿，重发前请核对对话。手动指定 `sidecar_path` 的离线部署需要同步更新桥接脚本。

审批和结构化问答沿用现有 Provider 事件，问答可接收按题目 ID 提交的多选数组。共享层负责桌面多选交互、ICE Code MCP grant、标题和 side chat 的集成。

## 后台命令

当 Claude 报告仍有后台 Shell 或 Monitor 任务时，ICE Code 结束当前对话轮次并保留 SDK 的[流式输入](https://code.claude.com/docs/en/agent-sdk/streaming-vs-single-mode)。同一线程的下一条消息在模型、权限和 MCP 等配置兼容时复用原进程。归档或删除对话、停用提供方或退出服务时释放连接。切换启动配置可能结束原有命令。

最后一个任务离开列表后，桥接层最多再等 30 秒，让 Claude 有机会开始处理通知。收到真正的后台回复时，服务端核对会话归属并在原对话中创建独立轮次，沿用原轮次的审批设置。ICE Code 不发送额外提示词。空确认不会触发续接。等待窗口只约束回复开始前的间隔，运行中的命令和已经开始的回复不受这个窗口限制。

Claude Code 负责执行[后台命令时限](https://code.claude.com/docs/en/tools-reference#time-limit-for-background-commands)。在 ICE Code 中，Bash 和 PowerShell 明确以 `run_in_background: true` 启动且未传入 `timeout` 时，桥接层通过 SDK 的 `PreToolUse` 回调补上 `timeout: 7200000`（两小时）。此参数需要 Claude Code 2.1.285 或更新版本。

- 单次调用已指定的 `timeout` 原样保留，实际时限受 Claude 的上限约束。审批规则保持不变。
- 前台命令仍使用原来的时限。前台超时后由 Claude 自动转入后台的命令沿用 Claude 自己的规则，通常从转入时再计 30 分钟。
- 若需允许单次调用指定超过两小时的时限，可在实例环境中提高 `BASH_MAX_TIMEOUT_MS`。它也会影响前台命令的上限，在新的 CLI 进程中生效。
- ICE Code 不修改已运行命令的截止时间，也不会在命令退出后自动重启它。

## 验证

以下测试使用临时目录并发安装依赖、探测模拟 CLI，再直接对安装生成的脚本执行完整 Node 测试。CI 的 Windows 和 Linux 测试任务都调用这一入口。

```powershell
cargo test --locked -p ice-provider-claude --lib concurrent_install_then_probe_with_fixture_cli -- --ignored
```

使用源码目录的依赖运行真实 SDK 加模拟 CLI 的测试

```powershell
npm ci --prefix crates/providers/claude/src/sidecar --omit=dev --omit=optional --ignore-scripts
node --test crates/providers/claude/src/fixtures/sidecar.test.mjs
cargo test -j 1 -p ice-provider-claude --lib tests -- --include-ignored
```
