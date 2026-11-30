# server 如何向本地 Session 和远端 RPC 提供 core 的 provider 契约

Labels: wayfinder:grilling
Type: grilling
Status: resolved

## Question

t3code 的桌面设置页、驱动和共享契约如何配合？Ice 的 core、server 和 desktop 怎样承接这些职责？

## Answer

t3code 的 `ServerConfig` 同时携带 `settings` 和 `providers`。设置描述用户在该环境保存的选择，provider 快照描述驱动探测到的状态和模型。设置页按选中的 `environmentId` 读取两者。修改设置交给该环境的 `server.updateSettings`，手动刷新交给 `server.refreshProviders`。订阅先返回当前配置，随后发送设置或 provider 状态的变化。[共享契约](../../../refrence/t3code/packages/contracts/src/server.ts#L710) · [设置页取数](../../../refrence/t3code/apps/web/src/components/settings/ProviderSettingsPanel.tsx#L580) · [设置写入](../../../refrence/t3code/apps/server/src/ws.ts#L2759) · [刷新分派](../../../refrence/t3code/apps/server/src/ws.ts#L2507) · [订阅首帧和后续事件](../../../refrence/t3code/apps/server/src/ws.ts#L3586)

项目启停也有一条两端共用的规则。以环境停用、某个项目启用 Pi 为例，目标 server 会把 Pi 纳入探测。聊天选择器按当前项目判断 Pi 是否可选，server 启动该项目的会话时用同一函数校验。因此另一个继承环境设置的项目仍然停用 Pi。[服务端探测范围](../../../refrence/t3code/apps/server/src/provider/ProviderInstanceRegistryHydration.ts#L68) · [项目启停规则](../../../refrence/t3code/packages/contracts/src/settings.ts#L1658) · [选择器应用规则](../../../refrence/t3code/apps/web/src/providerInstances.ts#L147) · [启动会话](../../../refrence/t3code/apps/server/src/orchestration-v2/ThreadLaunchService.ts#L1364) · [服务端校验](../../../refrence/t3code/apps/server/src/orchestration-v2/ThreadManagementService.ts#L660)

Ice 由 `core` 维护双方共用的设置、快照类型和项目启停规则。`server` 在目标环境保存设置、探测驱动并发布快照，本机 Session 和远端 RPC 复用同一套后端操作。`desktop` 按所选环境读取两类数据，用 core 的规则展示当前项目可选的 provider。后续修改公共行为时，同时核对设置页、聊天选择器和服务端的会话入口。[Ice 的本地与远端入口](../comparison.md#server-的本地与远端入口)
