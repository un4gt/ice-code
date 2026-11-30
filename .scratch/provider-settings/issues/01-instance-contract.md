# 多个 provider 实例怎样共用配置契约并保留既有标识

Labels: wayfinder:grilling
Type: grilling
Status: resolved
Resolution: out-of-scope

## Answer

同一驱动新增、编辑和区分多套配置已移出本轮。现有 provider ID 和历史记录沿用原有方式。[当前规划](../map.md#destination)

## Comments

<details>
<summary>此前的讨论记录（已归档）</summary>

### 当时的问题

四种驱动的实例需要哪些共同字段和按驱动区分的字段，才能让同一环境同时保存并区分「Codex 工作」和「Codex 个人」？以既有 `[providers.<id>]`、`ModelSelection` 和配置更新入口为起点，列明哪些字段属于 core 的实例变更请求、哪些属于可订阅的目录、哪些仅由 server 在启动进程时读取。既有调用方的接入方式见[server 如何向本地 Session 和远端 RPC 提供 core 的 provider 契约](09-server-core-contract.md)。

用默认 `codex`、自定义 `codex-work`、旧 `claude`/`claudeAgent` 别名和已有 ACP 记录核对创建、改显示名、删除和旧数据读取。约定实例 ID 的稳定性，以及多个客户端分别改名和改启动配置时如何保留彼此的字段、未知配置项和已省略的敏感值。

分工建议与现有依据见[实现对照与模块建议](../comparison.md)。

### 当时的讨论

核对删除行为时，参考项目的服务端直接移除实例键，创建时只检查当前表是否重名。历史线程保存原实例 ID。Ice 现有注册表会补回四个内建 ID，已有本地接口提供配置和启停。这些行为是讨论删除和同名重建的依据。[参考项目删除实例](../../../refrence/t3code/apps/server/src/serverSettings.ts#L192) · [创建时查重](../../../refrence/t3code/apps/server/src/serverSettings.ts#L240) · [线程保存实例 ID](../../../refrence/t3code/apps/server/src/orchestration-v2/ProjectionStore.ts#L2532) · [Ice 内建实例](../../../crates/server/src/provider/registry.rs#L114) · [Ice 本地接口](../../../crates/server/src/local.rs#L213)

### 当时的决定

**实例身份。** 在所选环境创建实例时，用户选择驱动、填写显示名，按需指定启动设置，由目标 server 分配固定 ID。驱动与 ID 在实例存续期间固定，显示名可改、可重名。列表遇到重名时显示能区分实例的短 ID，线程和模型选择始终保存完整 ID。同一环境内继续使用现有的 `ModelSelection { instance_id, model }`。四个内建实例支持停用和重新启用。自建实例可以删除，即使已有历史对话。历史保留原 ID，同名重建获得新 ID，旧对话继续指向已删除的实例。[现有模型选择](../../../crates/core/src/orchestration.rs#L26) · [已有原生会话的实例绑定](../../../crates/core/src/orchestration.rs#L464)

| 数据 | core 的共享契约 | server 和 desktop 怎样使用 |
| --- | --- | --- |
| 实例与编辑表单 | 实例描述包含 ID、驱动、显示名和环境级启停。编辑请求包含本次改动的字段，profile 按驱动声明可编辑项。 | server 提供所选实例的表单并处理创建或变更。desktop 可编辑指定的 CLI 路径。Codex、Claude、Pi、OpenCode 的具体启动参数由[四种驱动分别如何兑现实例的启动配置](03-driver-profiles.md)细化。 |
| 目录快照 | 设置页和选择器共享实例身份、实际解析的 CLI 路径、版本、模型、能力与诊断。这些是只读结果。 | server 在目标环境探测并发布快照，desktop 用完整 ID 关联编辑表单与目录。运行时实现见[Zeron 的三处 provider 实现参考](08-zeron-runtime.md)。 |
| 自定义环境变量 | 编辑表单只返回变量名和已设置状态。按键省略表示保留，显式替换或清除才改变该值。普通路径字段正常回显。 | 替换的新值通过变更请求提交到目标 server。已保存的变量原值、继承的进程环境以及进程句柄留在运行环境。目录订阅和冲突反馈都只传展示所需的信息。 |

**并发保存。** server 依据表单打开时的状态，在最新配置上核对本次实际修改的字段。不同字段的修改可以分别成功。只要一个字段冲突，这一次保存就整笔暂缓，server 返回冲突字段，desktop 保留全份草稿供用户选择。同一操作中的其他字段也要等重新提交后才生效。现有 `ConfigFile::update_section` 已支持持锁读取最新值和一次落盘。逐字段冲突检测、遮盖值的编辑依据及 RPC 表达留到服务端接入时落实。[已有配置更新入口](../../../crates/core/src/config.rs#L38) · [server 如何向本地 Session 和远端 RPC 提供 core 的 provider 契约](09-server-core-contract.md)

**旧配置。** 既有 `[providers.<id>]` 的键原样作为实例 ID，包括手写的 `codex-work` 和已有 ACP 实例。`claudeAgent`、`acpRegistry` 在 `driver` 字段上沿用已有别名，实例键与显示名分别保留。表单只编辑驱动已声明的字段，server 在保存时保留未提交的设置、未知键和已遮盖的值。[驱动别名](../../../crates/server/src/provider/registry.rs#L11) · [保留驱动选项的用例](../../../crates/server/src/provider/registry.rs#L283)

### 验收场景

1. 在同一环境新建两个都叫「工作」的 Codex 实例并分别开始对话。选择器能用短 ID 区分它们。改名后检查旧对话仍持有原完整 ID。删除其中一个再同名重建，另一个实例及两段历史的绑定都应保持正确。
2. 读取含旧 Claude 驱动别名、已有 ACP 实例、自定义环境变量和未知配置项的配置。仅修改显示名后重读，实例键和原有选项均保留。远端表单和订阅返回的内容也要核对，变量原值只在目标环境使用。随后分别验证显式替换和清除。
3. 两台桌面打开同一实例。先分别改名称和 CLI 路径，两次保存都应生效。再让一台先改路径，另一台在旧表单里同时改名称和路径。后一次应只指出路径冲突，磁盘仍保留先前的名称和已保存的路径，表单中的两项草稿均可继续编辑。

</details>
