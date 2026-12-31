# ICE Code 本地工作流

ICE Code 将运行记录、已完成的步骤、等待中的问题和键值数据保存在服务端的 `userdata/workflows.sqlite`。服务重启后会继续处理未结束的运行。工作流定义默认放在与 `userdata` 同级的 `workflows` 目录，也可在启动服务前用 `ICE_WORKFLOWS` 指定绝对路径。

## 运行第一个工作流

1. 在服务所在机器安装 Node.js 24，并确认 ICE Code 服务进程的 `PATH` 能找到 `node`。
2. 在工作流目录运行 `npm install --save-exact effect@4.1.6`。
3. 将以下内容保存为该目录下的 `review.mjs`。ICE Code 会加载顶层的 `.ts`、`.mts` 和 `.mjs` 定义。定义以服务进程的权限运行。

```js
export default Ice.workflow(
  "review",
  { version: 1, payload: Schema.Struct({ title: Schema.String }) },
  Effect.fn(function* ({ title }) {
    const answer = yield* Ice.ask("confirm", { title, choices: ["通过", "退回"] });
    return Option.isSome(answer) ? answer.value.choice : "已撤回";
  }),
);
```

使用已有的 ICE Code 客户端凭证连接服务的 `/mcp`，调用 `ice_workflow`。读取运行需要 `orchestration:read`，启动、回答问题、修改存储和获取 webhook 地址还需要 `environment:maintain` 与 `terminal:operate`。

| 操作 | 工具参数 |
| --- | --- |
| 启动 | `{"action":"start","workflow":"review","idempotencyKey":"review-1","input":{"title":"通过此次变更？"}}` |
| 列出待答问题 | `{"action":"questions"}` |
| 回答 | `{"action":"signal","runId":"<启动时返回的 runId>","wait":"confirm","value":{"choice":"通过"},"signalId":"answer-1"}` |
| 查看结果 | `{"action":"read","runId":"<同一 runId>"}` |

重复启动时使用同一个 `idempotencyKey`，重复投递回答时使用同一个 `signalId`。完成的步骤会写入日志。若服务在外部操作完成后、日志提交前中断，恢复时该步骤可能再次执行，有外部副作用的步骤应向目标系统提供稳定的幂等键。

## 定时与 webhook

在工作流选项的 `triggers` 中使用 `Ice.every("5 minutes")` 或 `Ice.daily("09:00")`，并使用 `Ice.Tick` 接收 `scheduledAt`。每日时间使用服务所在机器的本地时区。使用 `Ice.webhook("incoming")` 和 `Ice.WebhookRequest` 接收 HTTP 请求，调用 `{"action":"hooks"}` 获取路径，向服务地址加该路径发送 POST。每个 hook 每分钟最多启动 60 个新运行，请求体上限为 1 MiB。

更新定义时保留仍有活动运行的旧版本。本地实现支持代码步骤、代理步骤、定时等待、信号、人工提问和步骤内的键值存储。当前版本尚未实现嵌套工作流、命名并发池以及 issue/PR 触发器。
