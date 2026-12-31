# ICE Code 复测说明 · Codex 自定义推理档位

本轮只验证一个问题。当 Codex 发现的模型和自定义模型 ID 相同时，ICE Code 列出的推理档位能否实际提交。先测 ICE Code 的校验，再单独记录 Codex 能否启动会话。

原报告使用 Linux 上的 `0.7.7-nightly.20261220.21.1`。请用包含此次修复的 **ICE Code 服务端**，记录其构建版本或代码修订号。已发布的 `0.8.0-nightly.20261224.24.1` 尚未包含修复。只更新客户端无法验证本项。

## 先做离线检查

有修复版源码时，在仓库根目录运行下面的回归测试。它使用模拟的模型目录，无需网关或模型额度。

```sh
cargo test --locked -p ice-code-server discovered_model_accepts_the_reasoning_options_shown_by_the_picker
```

确认同名测试实际执行且通过。它检查同一个模型只显示一次，自定义的 `high` 被接受，原有的 `low` 被覆盖，快速模式仍保留。

## 用原测试工具复测

`high` 表示较高的推理强度，与文件权限无关。显式发送 `reasoningEffort` 会经过 ICE Code 的档位校验。`options: []` 则没有指定本轮档位，即使 Codex 自身配置了默认值 `high`，也无法覆盖这个测试场景。

1. 使用独立测试配置和一个已有的空白测试项目。先去掉该模型的自定义条目，调用 `server.refreshProviders`，载荷为 `{}`。记录 `codex` 的状态和原始档位。必须能从 Codex 发现同一模型，且原始档位里没有 `high`，才能复现原来的冲突。若条件不满足，可用离线检查验证。
2. 保留原有的 Codex 启动和网关设置，在 ICE Code 的 `~/.config/ice/config.toml` 中为同一模型配置以下条目。若文件中已有 `[providers.codex]`，沿用原节，只添加或编辑下方的模型条目。若已用 `custom_models = [...]` 内联数组，直接编辑数组内的同名项，避免重复定义。

```toml
[providers.codex]
driver = "codex"
enabled = true

[[providers.codex.custom_models]]
slug = "gpt-6.3-astra"

[[providers.codex.custom_models.capabilities.optionDescriptors]]
id = "reasoningEffort"
type = "select"
label = "Reasoning"
options = [{ id = "high", label = "High", isDefault = true }]
```

3. 再次调用 `server.refreshProviders`，载荷为 `{}`。确认 `codex` 状态为 `ready`，同一模型只有一条记录，`capabilities.optionDescriptors` 中有 `high`。如果模型原本支持快速模式，这个选项应当保留。
4. 使用模拟 Codex 或已获授权的测试额度。将下方的 `projectId` 换为已有项目 ID，调用 `orchestration.launchThread`。先把 `value` 改成 `invalid` 做反例，再用 `high` 做正例。保留 `initialMessage`，这样会触发首轮发送校验。

```json
{
  "projectId": "<测试项目 ID>",
  "title": "Codex reasoning smoke test",
  "workspaceStrategy": { "type": "root" },
  "modelSelection": {
    "instanceId": "codex",
    "model": "gpt-6.3-astra",
    "options": [{ "id": "reasoningEffort", "value": "high" }]
  },
  "initialMessage": { "text": "Reply OK", "attachments": [] }
}
```

5. 记录 RPC 结果和后续运行状态。恢复测试前的自定义配置，再刷新一次，确认原始档位恢复。

## 如何判定结果

| 观测 | 结论 |
| --- | --- |
| `invalid` 被 ICE Code 拒绝，未进入 Codex `thread/start` | 非法档位校验正常 |
| 目录显示 `high`，显式提交仍被 ICE Code 拒绝 | 问题仍可复现，回传脱敏后的选项与错误 |
| 显式 `high` 已进入 `thread/start`，随后因加载 `AGENTS.md` 失败 | ICE Code 校验已通过，Codex 会话启动受阻，尚未验证模型调用 |
| 模拟端收到 `turn/start` 且 `params.effort` 为 `high` | ICE Code 已正确传递档位 |
| 真实运行完成并回复 OK | 本次真实调用通过 |

若再次出现 `app-server socket directory must be a user-owned directory with mode 0700`，请让环境维护方核对 Codex 运行用户、socket 目录归属和权限，以及容器能否运行文件系统沙箱。该错误发生在读取指令的准备阶段，无法据此判断 `AGENTS.md` 是否缺失。保持沙箱开启，必要时换到支持该环境的测试机。FreeHand 的 `AF_UNIX` 限制、Pi 的输出上限和 OpenCode 的免费额度分别记录，无需为本项重跑长任务或切换付费模型。

请回传服务端版本、系统与 Codex 版本、使用模拟端还是真实模型、覆盖前后及恢复后的档位、两次请求各自到达的阶段和脱敏错误。请勿附带密钥、配对链接、Cookie 或完整配置。测试后撤销临时网关密钥。
