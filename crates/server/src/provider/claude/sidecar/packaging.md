# Windows 便携包与可选 Claude sidecar

Windows x64 便携包包含 Ice Desktop、CLI、Server、Web 静态文件、VC++ 运行库和许可文件。在仓库根目录准备好 release 二进制与 `apps/web/dist` 后，用 PowerShell 7 运行打包脚本。脚本按当天日期在 `target/dist` 新建 ZIP，同名旧包会在新包写完后替换。

```powershell
cargo build --locked --release --workspace --bins
./scripts/package-windows.ps1
```

## 在目标环境启用 Claude

Claude 的运行依赖按需单独配置。准备本机 Claude CLI 和 Node ≥ 18.14，将本目录的 `sidecar.mjs`、`sdk.mjs`、`input.mjs`、`package.json`、`package-lock.json` 放在便携包之外的目录中，在该目录执行 `npm ci --omit=dev --omit=optional --ignore-scripts`，再将 Claude 实例的 `sidecar_path` 指向其中的 `sidecar.mjs`。SDK 版本由锁文件确定。

适配器的 `Config` 包含可选字段 `node_path`、`sidecar_path` 和 `claude_path`。后者接受原生 CLI 或 Node 脚本入口。相对覆盖路径以 Ice 进程的启动目录解析。探测和运行使用同一个选定 CLI。Claude 使用进程继承的认证和会话存储环境，例如已有的 `CLAUDE_CONFIG_DIR`。探测仅检查本地认证配置和 SDK 初始化目录，在线可用性由推理请求验证。

共享分派层按实例和工作目录持有 `Claude`，以 `probe` 的结果更新目录，并在释放连接时调用 `shutdown`。每轮持有独立的 SDK Query。首轮生成会话 UUID，SDK 的 `init` 或 `result` 帧确认该 UUID，后续轮以同一 UUID 和 `connect` 的绝对工作目录恢复。首轮在确认前失败时，跨进程恢复可能报告缺少会话记录。

调用方将运行中的追加消息排入下一轮。审批和结构化问答沿用现有 Provider 事件，问答可接收按题目 ID 提交的多选数组。共享层负责桌面多选交互、Ice MCP grant、标题和 side chat 的集成。

使用源码目录的依赖运行真实 SDK 加模拟 CLI 的测试

```powershell
npm ci --prefix crates/server/src/provider/claude/sidecar --omit=dev --omit=optional --ignore-scripts
node --test crates/server/src/provider/claude/fixtures/sidecar.test.mjs
cargo test -j 1 -p ice-code-server --lib provider::claude::tests -- --include-ignored
```
