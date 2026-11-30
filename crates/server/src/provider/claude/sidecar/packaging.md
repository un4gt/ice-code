# Claude sidecar 发行和接线

在目标平台上将 `sidecar.mjs`、`sdk.mjs`、`input.mjs`、`package.json` 和 `package-lock.json` 放进安装资源目录，再从该目录执行 `npm ci --omit=dev --omit=optional --ignore-scripts`。安装时保留 `node_modules` 的目录结构。SDK 固定为 `0.3.321`。目标 server 从运行环境查找 Claude CLI，并把实际入口交给 SDK。

Windows 桌面程序使用仓库的发行 profile 构建。

```powershell
cargo build --profile desktop-release -p ice-desktop
```

将 `target/desktop-release/ice-desktop.exe` 与下面的资源一起打包。Node 和 SDK 随包提供，Claude CLI 取自目标环境已有的安装。

Windows 发行目录示例

```text
ice-desktop.exe
resources/
  claude/
    node.exe
    sidecar.mjs
    sdk.mjs
    input.mjs
    package.json
    package-lock.json
    node_modules/
      @anthropic-ai/
        claude-agent-sdk/
```

同一布局适用于 `ice-server`。Unix 的 Node 文件名为 `node`。如果发行包从 PATH 使用 Node，运行环境须已有 Node ≥ 18.14。工作树调试构建也可在源码的 sidecar 目录安装依赖后直接使用该目录。

适配器的 `Config` 包含可选字段 `node_path`、`sidecar_path` 和 `claude_path`。后者接受原生 CLI 或 Node 脚本入口。相对覆盖路径以 Ice 进程的启动目录解析。探测和运行使用同一个选定 CLI。Claude 使用进程继承的认证和会话存储环境，例如已有的 `CLAUDE_CONFIG_DIR`。探测仅检查本地认证配置和 SDK 初始化目录，在线可用性由推理请求验证。

共享分派层按实例和工作目录持有 `Claude`，以 `probe` 的结果更新目录，并在释放连接时调用 `shutdown`。每轮持有独立的 SDK Query。首轮生成会话 UUID，SDK 的 `init` 或 `result` 帧确认该 UUID，后续轮以同一 UUID 和 `connect` 的绝对工作目录恢复。首轮在确认前失败时，跨进程恢复可能报告缺少会话记录。

调用方将运行中的追加消息排入下一轮。审批和结构化问答沿用现有 Provider 事件，问答可接收按题目 ID 提交的多选数组。共享层负责桌面多选交互、Ice MCP grant、标题和 side chat 的集成。

使用源码目录的依赖运行真实 SDK 加模拟 CLI 的测试

```powershell
npm ci --prefix crates/server/src/provider/claude/sidecar --omit=dev --omit=optional --ignore-scripts
node --test crates/server/src/provider/claude/fixtures/sidecar.test.mjs
cargo test -j 1 -p t3coder-server --lib provider::claude::tests -- --include-ignored
```
