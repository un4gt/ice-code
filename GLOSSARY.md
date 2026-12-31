# ICE Code 的 provider

## 术语

**运行环境**

实际运行 provider 的本机或远端环境。环境管理自己的 provider 设置和模型偏好，多个桌面端可以连接同一环境。

**Provider 驱动**

ICE Code 与一种 agent 交互的方式。Codex、Claude、Pi 和 OpenCode 各自对应一种驱动。

**Provider 标识**

运行环境用来识别某个 provider 的稳定标识。模型选择和已有对话通过它引用对应的 provider。

**模型选择**

一个 provider 标识及其提供的模型。同名模型出现在不同 provider 中时，代表不同的选择。

**项目启用覆盖**

项目对环境中的某个 provider 指定的启用或停用状态。清除覆盖后，项目重新继承环境设置。
