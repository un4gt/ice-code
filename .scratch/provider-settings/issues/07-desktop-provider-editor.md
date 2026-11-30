# Iced 如何展示 provider 设置、模型和运行状态

Labels: wayfinder:prototype
Type: prototype
Status: resolved
Blocked by: 04, 05

## Question

参照 t3code 截图，用现有 Iced 双栏页面呈现环境与项目选择、四个默认 provider、启停、实际 CLI 路径与版本、刷新及模型管理。用户如何看清正在操作的环境，以及项目是否继承了环境设置？[项目启停和远端配置写入如何定位到正确的环境](04-environment-project.md) · [provider 模型目录和环境偏好如何共同决定可选模型](05-instance-models.md)

## Answer

以用户给出的第一张截图和仓内 t3code 的设置页作为界面依据。Ice 沿用现有双栏布局。左栏列出当前环境的四个默认 provider，右栏显示选中项的状态、启停、CLI 路径、版本和模型。环境和项目范围取自当前选择。处在项目范围时，开关显示项目的有效值，已有覆盖可还原继承。模型偏好保存在选中的环境。[t3code 列表和详情](../../../refrence/t3code/apps/web/src/components/settings/ProviderSettingsPanel.tsx#L1114) · [开关取值](../../../refrence/t3code/apps/web/src/components/settings/ProviderInstanceCard.tsx#L813) · [还原继承](../../../refrence/t3code/apps/web/src/components/settings/ProviderInstanceCard.tsx#L1230) · [模型面板](../../../refrence/t3code/apps/web/src/components/settings/ProviderInstanceCard.tsx#L1496) · [Ice 双栏入口](../../../crates/desktop/src/app/settings/providers.rs#L297)

Ice 实现后按实际操作验收。选择已安装 Claude 的远端环境，刷新并查看它的路径、状态和模型，再在聊天中选择一个模型。切换到缺少 Claude 的环境，详情应随环境变化。项目启停和模型收藏分别使用对应工单的验收场景。
