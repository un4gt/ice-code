# 实例配置变更时已有会话和常驻进程如何继续

Labels: wayfinder:grilling
Type: grilling
Status: resolved
Resolution: out-of-scope

## Answer

本票讨论的跨配置切换、恢复和迁移已随多 profile 移出本轮。[当前规划](../map.md#destination)

## Comments

<details>
<summary>此前的讨论记录（已归档）</summary>

### 当时的问题

先决问题见[四种驱动分别如何兑现实例的启动配置](03-driver-profiles.md)。已有进程的复用条件参见[Zeron 的三处 provider 实现参考](08-zeron-runtime.md)。

若配置文件在同一路径被修改，或实例启动参数在回合中途被保存，server 编排层应何时使空闲进程和目录缓存失效？区分已在运行的回合、下一轮创建的新进程以及用原 native session ID 恢复历史的情况。说明哪些结果要进入 core 的线程状态或实例快照，使本地与远端调用者都能得知配置何时生效、恢复为何失败。

对两个 Codex 实例验证探测、普通回合、恢复、标题与 side chat 对应的实例来源。对 OpenCode 验证同一可执行路径、不同 profile 下的长驻服务。改名和删除后的历史绑定遵循[多个 provider 实例怎样共用配置契约并保留既有标识](01-instance-contract.md)。本票还需确定实例停用、删除或项目覆盖改变时，已开始的回合如何收尾，下一次尝试继续时如何报告结果。

OpenCode 2.4.2 的数据库还保存原生会话。用一个已有 Ice 私有库中带历史会话的默认实例，检查调整配置来源或数据库位置后，恢复操作怎样继续定位该线程的原库。分别核对旧线程恢复与新线程落库，以及普通 OpenCode CLI 能看到哪些会话。当前进程复用比较程序路径，需同时核对会影响启动的配置和数据库来源。[OpenCode 的启动配置](03-driver-profiles.md#opencode-的启动配置) · [Ice 的复用判断](../../../crates/server/src/provider/native.rs#L127)

现有约束包括[Codex 的连接复用](../../../crates/server/src/orchestration/codex_sessions.rs#L71)、[side chat 的父线程检查](../../../crates/server/src/orchestration/side_chat.rs#L152)和[OpenCode 的进程复用条件](../../../crates/server/src/provider/native.rs#L120)。

</details>
