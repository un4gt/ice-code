# 项目启停和远端配置写入如何定位到正确的环境

Labels: wayfinder:grilling
Type: grilling
Status: resolved
Blocked by: 09

## Question

环境保存 provider 的默认启停和模型偏好，项目只保存启停差异。core 怎样表达继承、启用和停用？用户选中远端环境后，Session 或 RPC 怎样让目标 server 读写正确的环境配置和项目记录？[server 如何向本地 Session 和远端 RPC 提供 core 的 provider 契约](09-server-core-contract.md)

## Answer

沿用已确认的环境设置和项目启停覆盖。core 用可选布尔值表达项目选择。字段缺省时继承环境，显式的 `true` 或 `false` 优先。没有配置时，Codex、Claude 默认启用，Pi、OpenCode 默认停用。[t3code 默认值与覆盖顺序](../../../refrence/t3code/packages/contracts/src/settings.ts#L1632)

桌面向选中环境的 server 写入。项目开关只改目标项目记录中该 provider 的 `enabled`。还原继承时清除该字段，保留其他 provider 和项目设置。t3code 的设置页收到同一项目多个 checkout 的项目 ID 时，会对这些 ID 应用同一选择。本机 Session 与远端 RPC 复用目标 server 的设置更新操作。[补丁构造与清除](../../../refrence/t3code/apps/web/src/components/settings/ProviderSettingsPanel.logic.ts#L87) · [页面写入](../../../refrence/t3code/apps/web/src/components/settings/ProviderSettingsPanel.tsx#L951) · [服务端合并](../../../refrence/t3code/packages/shared/src/serverSettings.ts#L273)

验收使用两个项目和已安装、有可用模型的 Pi。环境停用 Pi，仅项目 A 启用时，server 应将 Pi 纳入探测，A 能选用它，继承环境的 B 仍停用。清除 A 的覆盖后，两者都继承环境。会话启动与聊天选择器使用同一条 core 启停规则。[探测范围](../../../refrence/t3code/apps/server/src/provider/ProviderInstanceRegistryHydration.ts#L68) · [启动校验](../../../refrence/t3code/apps/server/src/orchestration-v2/ThreadManagementService.ts#L660) · [Ice 现有探测入口](../../../crates/server/src/orchestration.rs#L371)
