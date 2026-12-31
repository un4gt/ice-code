# 用 ICE Code CLI 和其他会话协作

在目标项目所在的环境里运行 `ice thread`。运行中的 ICE Code Desktop 或 `ice serve` 和 CLI 都需要支持这组命令，并使用同一个系统用户及数据目录。目录按 `--base-dir`、`ICE_HOME`、`~/.ice` 的顺序选取。

## 找到会话，再发送

以下 PowerShell 示例先查项目，再用上一步返回的 ICE Code 会话 ID 核对消息。请勿填入底层 Codex 或其他提供方的原生会话 ID。

```powershell
ice thread list --project 'E:\IceCode\ice-code-mobile'
$threadId = Read-Host '输入目标 ICE Code 会话 ID'
ice thread show $threadId --messages 3
```

确认目标和发送内容后再执行下一条命令。

```powershell
ice thread send $threadId '请汇报当前进度和遇到的阻塞。' --wait --timeout 120 --json
```

- `list` 默认查当前目录所属的项目。也可传项目 ID、目录或项目下的子目录。目录匹配最深的已登记项目或工作树，出现歧义时用项目 ID。列表按最近更新排序，隐去归档会话、侧聊和委派的子代理。
- `show` 默认读最近 10 条消息。`--messages 0` 只看状态，最多可读 1000 条。正文过大时减少条数。
- `send` 沿用目标会话的模型和权限。会话忙时排到后续轮次，不打断正在进行的工作。省略 `--wait` 时，成功仅代表已收到或已入队。
- `start` 在已登记的项目下新建会话。例如 `ice thread start . '请梳理当前项目结构' --title '结构梳理'`。默认使用项目配置，未指定权限时采用监督模式。`--provider` 与 `--model` 需要一起使用。更多选项见 `ice thread start --help`。
- 消息参数为 `-` 时从标准输入读取 UTF-8 文本。四条命令都支持 `--json`。需要结构化结果时，给 `start` 或 `send` 加上 `--output-schema schema.json --wait --json`，提供方提交的结果在 `output` 中。

## 等待和恢复

`--wait` 跟踪本次发送返回的 `runId` 及其重启后的续轮。另一位用户的下一条回复不会覆盖本次结果。指定 `--timeout` 后，从服务端确认接收开始计算等待秒数。超时或退出 CLI 都会保留原任务。

| 等待结果 | 退出码 | 操作 |
|---|---:|---|
| 本轮完成 | 0 | 从标准输出或 JSON 的 `reply` 读取回复 |
| 需要输入、审批或恢复队列 | 2 | 返回 ICE Code 处理阻塞，已入队的消息无需再发 |
| 运行失败、中断、等待超时或连接中断 | 1 | 用 `show` 核对会话。若发送后连接断开，先确认是否送达，避免重复发送 |

## 本机访问范围

Windows 使用仅限本机的命名管道和当前用户的 DPAPI 保护。Linux 使用仅属于当前用户的 Unix 套接字。该入口不依赖网页分享，不新增网络端口。同一系统用户下能访问该通道的进程可读写本环境的会话，请仅运行可信脚本。

Desktop 切换到 WSL 或远端时，本机 CLI 仍连接本机服务。要操作另一个环境，请在目标环境里运行匹配版本的 CLI，并指向该环境的 ICE Code 数据目录。
