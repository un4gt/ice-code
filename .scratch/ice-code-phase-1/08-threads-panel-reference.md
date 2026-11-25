# Iced Threads 面板的 T3 Code 参考

## 菜单与线程分组

- Electron 桌面端通过窗口 IPC 弹出原生菜单。菜单项和业务动作由 React 侧栏提供。Iced 复用同样的动作语义，使用当前主题绘制菜单。 [窗口 IPC](../../refrence/t3code/apps/desktop/src/ipc/methods/window.ts#L339) · [Electron 菜单](../../refrence/t3code/apps/desktop/src/electron/ElectronMenu.ts#L228) · [侧栏菜单项](../../refrence/t3code/apps/web/src/components/threadActionMenu.logic.ts#L143)
- `New thread on…` 在 T3 Code 中继承原线程的分支和工作树。ice 目前以项目目录当前 checkout 的分支开启草稿，并在首发时记录分支。`Filter by…` 切换侧栏的项目筛选范围。 [侧栏动作](../../refrence/t3code/apps/web/src/components/Sidebar.tsx#L2748)
- 上游 `Un-settle thread` 会恢复活跃状态，ice 菜单显示 `Activate thread`。归档可恢复，删除会移除线程记录。ice 将置顶、活跃、已结算依次排列，自动结算规则放在 General 设置中，默认闲置 7 天后生效。 [侧栏菜单项](../../refrence/t3code/apps/web/src/components/threadActionMenu.logic.ts#L163) · [删除菜单项](../../refrence/t3code/apps/web/src/components/threadActionMenu.logic.ts#L293) · [领域分组](../../crates/core/src/orchestration/threads.rs)
- Snooze 暂缓展示线程，正在运行的 turn 可以继续。到期、手动 Wake、新审批以及失败会使线程恢复活动。预设为 1 小时、3 小时、今天 18:00、明天 09:00 和下周一 09:00，可输入自定义时间。 [可暂缓和唤醒规则](../../refrence/t3code/packages/client-runtime/src/state/threadSettled.ts#L96) · [默认预设](../../refrence/t3code/packages/contracts/src/settings.ts#L131)
- `Copy` 提供 Path、Branch、Thread 和 Thread ID。Thread 是带环境身份的可引用标识，ice 生成 `ice-thread://v1/` 引用。项目设置项先保留入口。 [菜单项](../../refrence/t3code/apps/web/src/components/threadActionMenu.logic.ts#L269) · [线程引用](../../refrence/t3code/packages/client-runtime/src/threadReference.ts#L30) · [ice 环境身份](../../crates/core/src/environment.rs)

## 标题与运行状态

- 草稿显示 `New thread`。首发即时显示首条消息的简短标题，独立生成成功后替换。Codex 的标题生成使用独立的 `exec` 进程和结构化结果。重生成失败时保留当前标题，ice 用标题版本号防止延迟结果覆盖手动编辑。 [标题回退](../../refrence/t3code/packages/client-runtime/src/operations/threadTitle.ts#L54) · [Codex 文本生成](../../refrence/t3code/apps/server/src/textGeneration/CodexTextGeneration.ts#L310) · [重生成服务](../../refrence/t3code/apps/server/src/orchestration-v2/ThreadTitleRegenerationService.ts#L221) · [ice 标题服务](../../crates/server/src/orchestration/title.rs)
- Core 管理可持久化的线程状态和每轮时间戳。Iced 订阅时钟，按最新 turn 的请求和开始时间刷新运行时长，按最后活动时间排序。环境通过 Core 的 `EnvironmentSource` 接口提供，本地实现读取电脑名称和数据目录中持久化的 ID。 [线程状态](../../crates/core/src/orchestration/threads.rs) · [本机环境](../../crates/server/src/environment.rs)
