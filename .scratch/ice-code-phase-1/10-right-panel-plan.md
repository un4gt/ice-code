# Ice Desktop 右侧面板实施计划

上游调研基于 T3 Code 提交 `024dba275d9e5ade1b29a0a240c5f8661cdbdb51`。 [上游提交](https://github.com/pingdotgg/t3code/commit/024dba275d9e5ade1b29a0a240c5f8661cdbdb51)

## 当前 UI

右侧面板支持分栏、拖动分隔线、展开和恢复。顶栏 `+` 和 `Open a surface` 可打开 Terminal、Files、Diff、Pull request 和 Side chat。Git 入口由 checkout 探测控制。标签按环境和线程保存开启顺序及活动项，正常退出时写入 `desktop-settings.json`。 [右侧面板](/E:/RUST_WORKSPACE/t3coder/crates/desktop/src/app/workbench/right_panel.rs) · [工作台布局](/E:/RUST_WORKSPACE/t3coder/crates/desktop/src/app/workbench.rs)

Terminal 复用当前线程的 PTY 和渲染器。切换到底部或右侧只更新视图位置。关闭右侧面板后再打开会恢复右侧终端，终端工具栏的返回按钮会回到入口列表。 [终端停靠](/E:/RUST_WORKSPACE/t3coder/crates/desktop/src/app/workbench/terminal.rs)

在 850×545 的 WSL2 Iced 窗口验证了加号菜单、展开、恢复、关闭重开和终端换位。通过同一个进程 ID 核对 PTY 复用，并验证聊天框里的 `t` 和面板空态快捷键各自生效。Windows 上通过工作区测试、桌面 Clippy 和格式检查。

## 共用设计

- 右侧面板维护布局与当前 surface。实现多个 surface 后，再按环境和线程保存打开项、顺序及激活项。Browser、Terminal 这类有独立运行资源的 surface 用资源 ID 区分，Files 和 Diff 可直接通过项目及文件路径定位。切换线程时，异步结果按作用域与请求版本核对。 [上游面板状态](/E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/web/src/rightPanelStore.ts:47) · [Ice 线程模型](/E:/RUST_WORKSPACE/t3coder/crates/core/src/orchestration.rs:89)
- 每个 surface 持有自己的 Iced 状态、`Message`、更新和视图。面板负责入口、选中项和布局，工作台负责跨 widget 的动作，例如从 Diff 打开 Files。工作区、线程及 provider 能力通过 `core` 和 `server::local::Session` 复用，需要 Web 入口时从同一服务接入 RPC。 [本地 Session](/E:/RUST_WORKSPACE/t3coder/crates/server/src/local.rs) · [服务端 RPC](/E:/RUST_WORKSPACE/t3coder/crates/server/src/rpc.rs)
- 能力探测结果驱动入口状态，并给出工具缺失、项目类型不支持或服务断连等实际原因。后台任务按项目或线程的作用域创建和释放；关闭 UI 与关闭资源各自对应明确的操作和回执。 [上游打开动作](/E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/web/src/components/chat/useRightPanelActions.ts)

## 验收约定

- Windows 与 Linux 分别验证工作区可用性、路径处理和本机工具探测。桌面按 Iced 原生窗口核对顶栏、窄窗口、展开、键盘和主题。通过可重复夹具检查项目或线程切换时的资源归属，再做实际工具的目标平台验证。
- 验收涉及 Web 的能力时，复用同一个服务端契约，验证鉴权、断线重连及错误状态。真实外部账户与设备操作使用专门的验收环境。

## 功能阶段与选型

主线先走 **Files → Diff → Pull request**，便于共用项目文件定位与补丁展示。Side chat 可独立推进。

### 1. Files

先在 `Session` 增加项目内只读文件服务，用 `std::fs::read_dir` 懒加载一层目录，用 `std::io::Read::take` 限量读取 UTF-8 预览。Iced 用现有列表、滚动区和等宽文本控件，先交付展开、选择、手动刷新和外部编辑器打开。用已登记项目根解析相对路径，验证链接、junction、二进制与超长文件，切换项目时丢弃迟到的返回。 [Files 调研](right-panel/files.md) · [`read_dir`](https://doc.rust-lang.org/std/fs/fn.read_dir.html)

跨目录名称搜索选 `ignore` 0.4，自动刷新选 `notify` 8，分别在手动浏览可用后接入。编辑阶段复用 Iced `text_editor` 和 `highlighter` feature，支持显式保存和版本冲突。Web 的文件 RPC 调用同一个项目文件服务，按读写能力分发，并核对已登记根与传输上限。 [Files 调研](right-panel/files.md) · [`ignore`](https://docs.rs/ignore/0.4.27/ignore/) · [`notify`](https://docs.rs/notify/8.2.0/notify/)

首版已接入目录展开、手动刷新、文本复制和外部编辑器入口。预览上限为 1 MiB。Windows 验证了 junction，Linux 验证了符号链接、FIFO 和非 UTF-8 文件名。Linux 文件读取通过 `openat2` 和 `/proc/self/fd` 约束路径。 [Files 服务](/E:/RUST_WORKSPACE/t3coder/crates/server/src/local/files.rs) · [Files 面板](/E:/RUST_WORKSPACE/t3coder/crates/desktop/src/app/workbench/right_panel/files.rs)

### 2. Diff

在 `server::local` 的仓库读取层用 `git2` 0.21，开启 `vendored-libgit2`。Diff 与 Pull request 共用项目定位、checkout 和引用读取。沿用现有基准选择规则，`Changes` 比较 merge base 到当前工作树，`Uncommitted` 比较 `HEAD` 到当前工作树，空仓库使用空树。用 `diff_tree_to_workdir_with_index` 读取真实索引和工作树，启用未跟踪文件和重命名检测。文件列表先读取 `DiffDelta`，选中文件后用 `Patch` 读取 hunk 和行。重命名的文件保留新旧路径，单文件查询使用字面路径匹配。Iced 首版用单栏、行号、横向滚动和有界加载。 [上游 Diff 流程](right-panel/diff.md) · [`git2::Repository`](https://docs.rs/git2/0.21.0/git2/struct.Repository.html#method.diff_tree_to_workdir_with_index) · [`git2::Patch`](https://docs.rs/git2/0.21.0/git2/struct.Patch.html)

让 Thread Details 的 `Changes vs main` 打开同一面板。Windows 临时仓库已验证暂存后继续修改、未跟踪补丁、纯重命名、中文及方括号路径，读取前后索引字节一致。Windows 和 Linux 实现验收再覆盖 linked worktree、删除、二进制、空仓库和大补丁。Web 接入 `review.getDiffPreview` 时复用同一比较服务和权限校验。 [Git crate 选型复核](right-panel/git-crate-selection.md)

Windows 常规测试使用短临时根。长路径用独立夹具复验仓库发现和补丁生成。实测短仓库根下的 336 字符文件路径在 `core.longpaths=true` 时能读取补丁。326 字符的仓库根在 `Repository::discover` 阶段报 `path too long`，切换该设置或传入规范化路径仍会报错。首版将此类仓库读取失败显示为路径错误。 [Git crate 选型复核](right-panel/git-crate-selection.md)

Diff 已接通 Thread Details 的 `Changes vs main` 和 Files 文件定位。Windows、Linux 各通过五项 Git 夹具测试，覆盖 linked worktree、字面路径重命名、索引不变、空仓库和补丁预算。当前 libgit2 的 split index 读取失败会显示仓库错误。 [Diff 服务](/E:/RUST_WORKSPACE/t3coder/crates/server/src/local/diff.rs) · [Diff 面板](/E:/RUST_WORKSPACE/t3coder/crates/desktop/src/app/workbench/right_panel/diff.rs)

### 3. Pull request

用 `git2` 从实际 checkout 读取分支、remote 和跟踪引用，区分准备合入的仓库与发布分支所在的仓库。首期支持同仓库与常见 fork 布局，无法确定发布端时显示仓库状态。远端建议用 `octocrab` 0.54 接入 GitHub REST。打开或刷新时在目标仓库按 `head=owner:ref` 查询开放的 PR，核对返回的 head 仓库和分支，按需读取摘要、讨论、文件及当前 head SHA 对应的 checks 和 commit statuses。 [上游 Pull request 流程](right-panel/pull-request.md) · [Git crate 选型复核](right-panel/git-crate-selection.md) · [GitHub Pull requests API](https://docs.github.com/en/rest/pulls/pulls#list-pull-requests)

GitHub 凭据由 Ice 服务端显式配置。公开仓库可先用匿名 API 验证，私有仓库按端点权限接入。摘要、讨论、文件和检查各自显示授权失败或加载状态。验收使用临时 Git 仓库和固定 HTTP 响应，覆盖 fork 和异名跟踪分支、分页、限流及切换分支后的旧响应，再验证真实 GitHub 查询。 [GitHub Checks API](https://docs.github.com/en/rest/checks/runs#list-check-runs-for-a-git-reference) · [GitHub 分页](https://docs.github.com/en/rest/using-the-rest-api/using-pagination-in-the-rest-api)

PR 文件内容复用 Diff 的补丁展示。Linked items 后续保存用户显式关联的仓库与编号，沿用线程作用域。Web 由 PR 所属环境执行只读查询并返回同一数据模型。 [Pull request 调研](right-panel/pull-request.md)

首版在 Ice 进程环境读取显式配置的 `ICE_GITHUB_TOKEN`。公开仓库可匿名访问。各列表最多读取五页，单次 HTTP 请求限时八秒。Checks 展示目标仓库对该 PR head SHA 可见的 check runs 和 commit statuses。关闭标签、面板或切换线程会取消当前 PR 请求。 [Pull request 服务](/E:/RUST_WORKSPACE/t3coder/crates/server/src/local/pull_request.rs) · [Pull request 面板](/E:/RUST_WORKSPACE/t3coder/crates/desktop/src/app/workbench/right_panel/pull_request.rs)

### 4. Side chat

复用 `Thread`、`Run`、`Session` 和 Codex app-server。首轮提交时保存父子关系、上下文基点、有界的父对话快照和第一个 run，使用独立 `thread/start` 及 `thread/resume`。支持的 Codex 版本通过 `additionalContext` 传递历史，由服务端为创建、恢复和每轮执行固定只读策略。单独显示草稿、输出和停止动作，重开时继续使用相同的子线程。 [Side chat 调研](right-panel/side-chat.md) · [Codex app-server](https://developers.openai.com/codex/app-server/)

首交付使用现有 crate。用并行父子回合验证各自停止、重开继续、旧数据读取和只读权限。等应用持久化原生 turn ID 并能定位历史基点后，再以 `thread/fork` 接入原生历史。 [Side chat 调研](right-panel/side-chat.md)

首版的可发送路径在 Linux／WSL2 上使用原生 Codex 0.170.0、`bubblewrap` 和文件式登录。已用真实 app-server 配合本地模拟模型端点验证启动、继续和只读挂载。Windows 面板会显示隔离能力未验证，发送处于禁用状态。 [Side chat 编排](/E:/RUST_WORKSPACE/t3coder/crates/server/src/orchestration/side_chat.rs) · [Linux Codex 隔离](/E:/RUST_WORKSPACE/t3coder/crates/server/src/provider/codex/side_chat/linux.rs)

### Browser 和 Device

本轮保留禁用入口。 [Browser 调研](right-panel/browser.md) · [Device 调研](right-panel/device.md)

## 本轮验收

- Windows 与 WSL2 的完整工作区各通过 35 项测试。Windows 通过格式、桌面构建及全目标 Clippy 检查。Windows 进程启动通过，界面自动化桥不可用，点击验收在 WSL2 进行。
- 在 WSL2 的 1440×860 和 850×545 原生窗口验证了 Files 文本预览、两种 Diff 范围、Thread Details 跳转 Diff、由补丁打开 Files、公开 GitHub fork PR 摘要、Side chat 的只读提示与上下文基点，以及线程切换和标签恢复。 [Diff 验收截图](/D:/temp/ice-rp-f88bbad3/diff-verified.png) · [窄窗验收截图](/D:/temp/ice-rp-f88bbad3/narrow-side-chat.png)
