# Zeron 的三处 provider 实现参考

Labels: wayfinder:grilling
Type: grilling
Status: resolved

## Question

对齐 t3code 的默认流程时，Zeron 的 CLI 发现、已有进程复用和模型探测分别能帮助补哪一处差距？

## Answer

**CLI 入口。** t3code 在 server 侧解析 Claude 的 Windows 启动脚本，探测和会话共用该解析器。Ice 可借鉴 Zeron 读取持久 PATH、识别 npm 入口的代码，补上桌面双击后找不到已安装 CLI 的路径。搜索优先级、CMD 补查及刷新时机以 Ice 的发现票为准。[t3code 入口解析](../../../refrence/t3code/apps/server/src/provider/Drivers/ClaudeExecutable.ts#L44) · [Zeron 的持久 PATH](../../../refrence/zeron/crates/harness/src/windows_process.rs#L178) · [Zeron 的 npm 入口](../../../refrence/zeron/crates/harness/src/claude/mod.rs#L109) · [运行环境如何找到实际使用的 CLI 并报告状态](02-runtime-discovery.md#answer)

**已有进程。** Ice 会为同一线程保留 Codex 连接，也会复用正在运行的 OpenCode 服务。调整 CLI 路径后，验证新会话实际使用的程序与发现结果一致。若已有连接导致新会话仍用旧程序，可在对应驱动参考 Zeron 核对实际程序的做法。[Ice 的 Codex 连接](../../../crates/server/src/orchestration/codex_sessions.rs#L80) · [Ice 的 OpenCode 复用](../../../crates/server/src/provider/native.rs#L127) · [Zeron 的 Codex 复用条件](../../../refrence/zeron/crates/harness/src/codex/mod.rs#L947)

**模型目录。** Zeron 的 Claude 目录合并和 Pi 无会话探测可帮助核对驱动返回的模型。t3code 用 `isCustom` 标记自定义模型，provider 报告检查时间和状态，注册表按驱动和本次探测结果决定哪些旧模型仍可使用。Ice 设置页和聊天选择器读取同一环境的结果。[t3code 模型契约](../../../refrence/t3code/packages/contracts/src/server.ts#L78) · [保留旧模型的条件](../../../refrence/t3code/apps/server/src/provider/ProviderRegistry.ts#L198) · [目录合并](../../../refrence/t3code/apps/server/src/provider/ProviderRegistry.ts#L262) · [Zeron Claude 目录](../../../refrence/zeron/crates/harness/src/claude/catalog.rs#L336) · [Zeron Pi 探测](../../../refrence/zeron/crates/harness/src/pi/mod.rs#L118)
