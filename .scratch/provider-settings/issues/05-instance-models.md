# provider 模型目录和环境偏好如何共同决定可选模型

Labels: wayfinder:grilling
Type: grilling
Status: resolved

## Question

按 t3code 对应驱动的规则形成模型目录。设置页可管理自定义模型、收藏、排序与显隐，聊天选择器读取当前环境和项目的有效结果。两处怎样沿用相同的 provider 标识、模型 slug 和能力？[t3code 模型字段](../../../refrence/t3code/packages/contracts/src/server.ts#L78) · [模型管理面板](../../../refrence/t3code/apps/web/src/components/settings/ProviderModelsSection.tsx#L105)

## Answer

设置页和聊天用 provider 标识与模型 slug 引用同一项。目标环境的 server 提供驱动目录，并保存自定义模型、收藏、隐藏项和顺序。设置页可看到已隐藏的内置模型以便还原。聊天选择器过滤这些隐藏项，再应用该 provider 的排序。项目启停决定这个 provider 在当前项目能否使用。[设置页分组](../../../refrence/t3code/apps/web/src/components/settings/ProviderModelsSection.tsx#L77) · [偏好写入](../../../refrence/t3code/apps/web/src/components/settings/ProviderSettingsPanel.tsx#L1477) · [选择器过滤与排序](../../../refrence/t3code/apps/web/src/modelSelection.ts#L134)

旧设备收藏沿用 t3code 的回退语义。环境尚未保存该项偏好时才取设备旧值，环境已保存的空列表也生效。模型刷新由对应驱动的注册表合并规则决定哪些旧条目可用，已有对话继续引用保存的模型选择。[旧偏好读取与迁移](../../../refrence/t3code/packages/shared/src/serverSettings.ts#L687) · [目录合并](../../../refrence/t3code/apps/server/src/provider/ProviderRegistry.ts#L262) · [Ice 现有收藏](../../../crates/desktop/src/app/settings.rs#L664)

验收用默认 Claude provider。在设置页隐藏一个内置模型、收藏另一个，再添加一个自定义模型，在同环境的聊天选择器核对结果。恢复隐藏项后，它应重新出现。[Ice 工作台模型选择](../../../crates/desktop/src/app/workbench/composer/model_picker.rs#L126)
