# 对外品牌与分发许可

Type: grilling
Status: open
Blocked by: 06

## Question

首阶段对外名称和包名的改动覆盖哪些位置，复制的上游代码与资产又该如何在源码和实际产物中保留许可与来源？

- 确认 `ice` 安装名与帮助输出、桌面窗口及应用标识、服务端和日志显示名、React 标题与可见文案的覆盖范围。识别那些同时是协议字段、存储键或技术标识的名称，确定其兼容边界。
- 对照实际复制和打包的文件，决定 T3 Code MIT 正文、`Copyright (c) 2026 T3 Tools Inc.`、第三方代码与素材许可、Web 的 `third-party-licenses.json` 如何随源码和产物提供。如果复制 Zeron 代码或资产，按对应文件的许可证与第三方通知保留归属。

[T3 Code MIT 正文](../../../refrence/t3code/LICENSE) · [Web 第三方许可证生成说明](../../../refrence/t3code/docs/internals/open-source-licenses.md) · [Zeron 许可证](../../../refrence/zeron/LICENSE) · [Zeron 第三方通知](../../../refrence/zeron/THIRD_PARTY_NOTICES.md)

前置票见 [保留 React 前端的构建与运行边界](06-react-web-boundary.md)。
