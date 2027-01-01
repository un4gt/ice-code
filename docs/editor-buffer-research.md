# ICE Code 文件编辑器调研

2027-01-01 · 调研基线为 `8e83645` 和当时的工作区。下方先列实现进展，后续调研和实验记录描述改造前的行为。

## 实现进展

1. [远端保存](../crates/desktop-panels/src/files/editing.rs)在保存时提交基于磁盘版本的一处 UTF-8 字节范围替换。相距很远的修改会合并为一个较大的区间。普通修改走现有 RPC，序列化后的请求接近 256 KiB 时改用[独立的 HTTP 入口](../crates/desktop-client/src/remote/files.rs)。两种入口都要求文件读写权限，共用[版本校验和临时文件替换](../crates/workspace/src/files/save.rs)。旧服务端仍可接收小文件的全文保存。
2. [iced-code-editor](../crates/iced-code-editor/src/lib.rs)负责选区、定位、变更行的撤销和重做、首次排版及离屏回收。沿用 iced 的文档存储，未额外引入 Rope。通过 [iced_graphics 的可选接口](../vendor/iced_graphics/src/text/editor.rs)只对使用该组件的编辑器启用视窗策略。撤销上限为 256 次或 4 MiB。
3. [工作区行窗口](../crates/workspace/src/files/window.rs)对超过 64 KiB 的远端文件返回局部正文。初次请求取锚点前 80 行和后 160 行，正文受 64 KiB 上限约束。每 256 行缓存一个字节位置，保留最多 16 份索引，每份最多 4,096 个位置。冷定位从最近检查点扫描，单次扫描上限为 128 MiB。[Files](../crates/desktop-panels/src/files/paging.rs)靠近边缘时预取相邻区间。首次编辑按需读回完整文件，核对版本和已显示的正文，再顺序回放输入。若外部修改导致无法补齐，保留可复制的局部草稿并阻止写入。

[Windows 回环测试](../crates/desktop-panels/src/files/remote_tests.rs)覆盖 300 KiB 小修改、转义密集的大替换、权限、过期版本、相邻行预取、迟到的响应、首个按键后立刻保存，以及外部替换后的草稿保护。底层性能实验只说明优化方向，正式客户端的端到端延迟和长期内存仍需单独测量。

## 调研结论

**建议先解决远端保存，再让首次排版受视窗约束，最后给远端预览加行窗口。** 这三项可以独立验收。普通文件继续用一个稳定的可编辑文档。远端初次查看或跳行时优先返回目标附近的内容，局部预览永远没有覆盖整份文件的权限。

| 用户操作 | 目前发生的事 | 应该在哪一层处理 |
|---|---|---|
| 打开 960 KiB 文本 | 本机实验中，仅创建 iced 编辑内容就花了约 427 ms | 编辑组件在正文进入排版器前给定有限高度 |
| 点击 `file.rs:10000` | 首次请求没有传行号，超出预览范围时会落在预览末行 | Files 把锚点传给工作区，编辑组件用全局逻辑行定位 |
| 远端改一个字符并保存 | 整份文件随 JSON 发回，300 KiB 用例实际断连 | 客户端提交修改范围，工作区按基线版本校验并写入 |

详见 [ICE Code 现状](#ice-code-现状)、[本机实验](#本机实验)、[实施顺序](#实施顺序)和[独立组件边界](#独立组件边界)。

## 上游实现

普通文本进入编辑模式时，Zed、Lapce 和 Helix 都会建立覆盖全文的 Rope。Rope 把文本分块组织，编辑器可以从中取出视口需要的内容。打开时的读取范围、网络传输内容和每帧绘制的行数可以分别决定。下面核对的 Zed 和 Lapce 远程打开流程都没有以起止行请求正文。

### Zed

- **打开与显示。** [工作树在后台加载](https://github.com/zed-industries/zed/blob/a83ce67129ca2ba66addf5f5707cd2aa775f9f5b/crates/worktree/src/worktree.rs#L1739-L1763)，[分块解码](https://github.com/zed-industries/zed/blob/a83ce67129ca2ba66addf5f5707cd2aa775f9f5b/crates/worktree/src/worktree.rs#L7803-L7848)并[读到文件末尾](https://github.com/zed-industries/zed/blob/a83ce67129ca2ba66addf5f5707cd2aa775f9f5b/crates/worktree/src/worktree.rs#L7856-L7933)，再用[加载完成的文本](https://github.com/zed-industries/zed/blob/a83ce67129ca2ba66addf5f5707cd2aa775f9f5b/crates/project/src/buffer_store.rs#L696-L721)初始化[缓冲区的 Rope 和编辑历史](https://github.com/zed-industries/zed/blob/a83ce67129ca2ba66addf5f5707cd2aa775f9f5b/crates/text/src/text.rs#L749-L773)。编辑器根据滚动偏移、裁剪量和可见高度计算[显示行范围](https://github.com/zed-industries/zed/blob/a83ce67129ca2ba66addf5f5707cd2aa775f9f5b/crates/editor/src/element.rs#L8905-L8930)，再把这个范围传给[正文排版](https://github.com/zed-industries/zed/blob/a83ce67129ca2ba66addf5f5707cd2aa775f9f5b/crates/editor/src/element.rs#L9328-L9337)。
- **远程同步。** 客户端[按路径打开并等待缓冲区](https://github.com/zed-industries/zed/blob/a83ce67129ca2ba66addf5f5707cd2aa775f9f5b/crates/project/src/buffer_store.rs#L305-L332)。首次发送时，[初始状态含完整的基线文本](https://github.com/zed-industries/zed/blob/a83ce67129ca2ba66addf5f5707cd2aa775f9f5b/crates/language/src/buffer.rs#L1047-L1057)，之后[分批发送操作](https://github.com/zed-industries/zed/blob/a83ce67129ca2ba66addf5f5707cd2aa775f9f5b/crates/project/src/buffer_store.rs#L1645-L1673)。接收端[应用操作，收到最后一批才通知等待者](https://github.com/zed-industries/zed/blob/a83ce67129ca2ba66addf5f5707cd2aa775f9f5b/crates/project/src/buffer_store.rs#L225-L255)。后续本地编辑通过 [`UpdateBuffer` 发送操作](https://github.com/zed-industries/zed/blob/a83ce67129ca2ba66addf5f5707cd2aa775f9f5b/crates/project/src/project.rs#L4157-L4179)。
- **保存。** [远程请求携带缓冲区 ID 和版本](https://github.com/zed-industries/zed/blob/a83ce67129ca2ba66addf5f5707cd2aa775f9f5b/crates/project/src/buffer_store.rs#L136-L164)，[接收端等到该版本再执行保存](https://github.com/zed-industries/zed/blob/a83ce67129ca2ba66addf5f5707cd2aa775f9f5b/crates/project/src/buffer_store.rs#L1448-L1487)。文件所在端[取得完整 Rope 快照](https://github.com/zed-industries/zed/blob/a83ce67129ca2ba66addf5f5707cd2aa775f9f5b/crates/project/src/buffer_store.rs#L391-L415)，无 BOM 的 UTF-8 文件可[直接按 Rope 块写入](https://github.com/zed-industries/zed/blob/a83ce67129ca2ba66addf5f5707cd2aa775f9f5b/crates/worktree/src/worktree.rs#L1877-L1906)。

### Lapce

- **打开与显示。** [本地与 SSH 工作区使用同一套代理 RPC](https://github.com/lapce/lapce/blob/9b4af1fcdfd1b797905955c45f59c34f106607cc/lapce-app/src/proxy.rs#L134-L159)。代理[读到文件末尾](https://github.com/lapce/lapce/blob/9b4af1fcdfd1b797905955c45f59c34f106607cc/lapce-proxy/src/disk.rs#L23-L39)，[解码并构建 Rope](https://github.com/lapce/lapce/blob/9b4af1fcdfd1b797905955c45f59c34f106607cc/lapce-proxy/src/buffer.rs#L53-L75)，再在 [`NewBufferResponse` 中返回全文](https://github.com/lapce/lapce/blob/9b4af1fcdfd1b797905955c45f59c34f106607cc/lapce-proxy/src/dispatch.rs#L463-L483)。客户端[用全文初始化文档](https://github.com/lapce/lapce/blob/9b4af1fcdfd1b797905955c45f59c34f106607cc/lapce-app/src/main_split.rs#L857-L879)，绘制时向文本组件传入[视口和屏幕行集合](https://github.com/lapce/lapce/blob/9b4af1fcdfd1b797905955c45f59c34f106607cc/lapce-app/src/editor/view.rs#L1343-L1390)。
- **编辑与保存。** 客户端[发送文本变更和递增的版本号](https://github.com/lapce/lapce/blob/9b4af1fcdfd1b797905955c45f59c34f106607cc/lapce-app/src/doc.rs#L1115-L1134)，代理[只按连续版本应用 `RopeDelta`](https://github.com/lapce/lapce/blob/9b4af1fcdfd1b797905955c45f59c34f106607cc/lapce-proxy/src/buffer.rs#L253-L270)。[普通保存请求](https://github.com/lapce/lapce/blob/9b4af1fcdfd1b797905955c45f59c34f106607cc/lapce-rpc/src/proxy.rs#L1169-L1188)无需重传全文。代理[核对版本与磁盘状态](https://github.com/lapce/lapce/blob/9b4af1fcdfd1b797905955c45f59c34f106607cc/lapce-proxy/src/buffer.rs#L138-L188)，允许写入时[截断文件并依次写入缓冲区各块](https://github.com/lapce/lapce/blob/9b4af1fcdfd1b797905955c45f59c34f106607cc/lapce-proxy/src/buffer.rs#L206-L231)。

### Helix

- **打开与显示。** [本地打开](https://github.com/helix-editor/helix/blob/ffcec2edeb996a0169ca50e5d3e707cf1a1fb4b4/helix-view/src/document.rs#L820-L856)时若未指定编码，会[先读完整文件检测编码](https://github.com/helix-editor/helix/blob/ffcec2edeb996a0169ca50e5d3e707cf1a1fb4b4/helix-view/src/document.rs#L464-L490)。解码过程分块追加文本，[读到末尾才完成 Rope](https://github.com/helix-editor/helix/blob/ffcec2edeb996a0169ca50e5d3e707cf1a1fb4b4/helix-view/src/document.rs#L537-L565)。渲染器[接收全文切片和视口锚点](https://github.com/helix-editor/helix/blob/ffcec2edeb996a0169ca50e5d3e707cf1a1fb4b4/helix-term/src/ui/document.rs#L30-L60)，[从锚点前的检查点开始排版，到视口底部停止](https://github.com/helix-editor/helix/blob/ffcec2edeb996a0169ca50e5d3e707cf1a1fb4b4/helix-term/src/ui/document.rs#L74-L112)。
- **保存。** [保存前取得文本快照](https://github.com/helix-editor/helix/blob/ffcec2edeb996a0169ca50e5d3e707cf1a1fb4b4/helix-view/src/document.rs#L1055-L1074)，再[创建输出文件](https://github.com/helix-editor/helix/blob/ffcec2edeb996a0169ca50e5d3e707cf1a1fb4b4/helix-view/src/document.rs#L1191-L1196)，[遍历 Rope 的块并按目标编码写出](https://github.com/helix-editor/helix/blob/ffcec2edeb996a0169ca50e5d3e707cf1a1fb4b4/helix-view/src/document.rs#L657-L734)。这里核对的是本地文件读写，不能据此推断远程传输方式。

## ICE Code 现状

### 读取与跳转

[Files 打开入口](../crates/desktop-panels/src/files.rs#L239-L274)已经接收行列。已打开的文件能直接跳转，未打开时先启动加载，再把目标记在本地。远端的 [`workspace.previewFile`](../crates/desktop-panels/src/files.rs#L594-L642) 只带[项目、线程和路径](../crates/desktop-panels/src/files.rs#L1345-L1351)。[Server](../crates/server/src/rpc/commands.rs#L63-L125) 解析工作树和写权限时看不到目标行。

本机和远端最终都调用 [`read_preview`](../crates/workspace/src/files.rs#L209-L240)，从文件头最多读 1 MiB 加一个判定截断的字节。完整、可写的 UTF-8 文本才有保存用的 `revision`。Desktop 还会[限制显示到 50,000 行、单行 16 KiB](../crates/desktop-panels/src/files.rs#L1301-L1323)，缩短后[禁止编辑](../crates/desktop-panels/src/files/editing.rs#L263-L266)。当前[跳行逻辑](../crates/desktop-panels/src/files/editing.rs#L117-L141)将行号夹到已加载范围，按字素把从 1 开始的列号转换成行内 UTF-8 字节位置。因此，目标在截断点之后和目标超过真实文件末尾会表现得一样。

### 排版与输入

- [文件预处理](../crates/desktop-panels/src/files.rs#L88-L123)在后台做规范化和语法高亮。随后 [`PreviewLoaded`](../crates/desktop-panels/src/files.rs#L382-L390) 在面板更新时创建 `Content` 并跳转。[行号栏](../crates/desktop-panels/src/files/gutter.rs#L98-L170)已经按 `layout_runs()` 绘制可见行。
- [每次编辑](../crates/desktop-panels/src/files/editing.rs#L147-L200)都会调用 `editor.text()` 逐行重建全文，再对比内容。首次编辑还要额外取一次修改前的文本。[撤销历史](../crates/desktop-panels/src/files/editing.rs#L47-L81)保留完整字符串和光标，最多 64 步或 4 MiB。按等长文本估算，300 KiB 约能保留 13 步，960 KiB 约 4 步。撤销与重做会重新构造 `Content`。
- 停止输入约 160 ms 后，[重新高亮](../crates/desktop-panels/src/files/editing.rs#L191-L229)会将当前内容交给 [desktop-syntax](../crates/desktop-syntax/src/lib.rs#L140-L198)。它重新建行索引并解析整段源码。iced 在显示时[更新高亮至可见末行](https://github.com/iced-rs/iced/blob/3997291f318a8bc06fa522f5579836fb3feb94df/graphics/src/text/editor.rs#L634-L710)，两处工作量要分别统计。

### 为什么能打开却存不回去

[Desktop 保存](../crates/desktop-panels/src/files/editing.rs#L329-L422)把全文和 `expectedRevision` 交给 [Remote 客户端](../crates/desktop-client/src/remote.rs#L556-L561)，序列化为一条 WebSocket JSON 消息。[Server 的 256 KiB 上限](../crates/server/src/rpc.rs#L16)同时用于[入站帧和聚合消息](../crates/server/src/rpc.rs#L474-L477)。仅切成 continuation 帧仍会触发聚合上限。限制按编码后的消息计算，路径、JSON 包装和转义都会占空间。预览正文走[出站响应](../crates/server/src/rpc.rs#L704-L723)，方向不同。

[巡检 C4.3](feature-audit-2027-01-01.md) 的隔离回环实验依次保存 4 KiB、300 KiB、4 KiB。第一次成功，第二次报 `Remote connection closed` 且磁盘未变，第三次成功。缩小预览响应无法消除保存请求超限。

工作区的 [`save_text`](../crates/workspace/src/files/save.rs#L10-L56) 使用整份文件的 BLAKE3 版本，校验路径和文件内容，在同目录写临时文件、保留权限，并在替换前再次检查版本。后续传输方案必须保留这条写入路径。

## 本机实验

Windows，Intel Core i7-1165G7，Rust 1.101.0。直接链接本机 `desktop-release` 构建的 `iced_widget 0.14.2`、`iced_graphics 0.14.0` 和 `cosmic-text 0.15.0`，探针使用 `opt-level=z`。数据由行号左补零至 79 个 ASCII 数字再加 LF 组成，每行 80 字节，末尾 LF 会使缓冲区多一行空行。预热字体后单进程串行测量。

### 创建、输入与取回文本

| 原始内容 | 有内容的行数 | 创建 `Content::with_text` | 插入单个字符 | 调用一次 `Content::text()` |
|---|---:|---:|---:|---:|
| 15.625 KiB | 200 | 6.875 ms | 0.0009 ms | 0.0218 ms |
| 300 KiB | 3,840 | 132.608 ms | 0.0011 ms | 0.3790 ms |
| 960 KiB | 12,288 | 426.856 ms | 0.0037 ms | 1.6312 ms |

创建耗时取 5 次中位数，不计析构。新建一个独立文档，在开头连续插入 64 次 `x`，每次分别计时 `perform` 与 [`text()`](https://github.com/iced-rs/iced/blob/54abf81d13fec06d4d9ac754b03ce2c3313e8a1f/widget/src/text_editor.rs#L431-L472)，丢弃前 3 次后取中位数，且逐次校验字节数。未计入 ICE 的撤销队列、网络、磁盘、高亮、窗口绘制和事件调度。以上数值不能直接当作用户感受到的延迟。

### 只改变首次排版高度

iced 的 [`Content::with_text`](https://github.com/iced-rs/iced/blob/54abf81d13fec06d4d9ac754b03ce2c3313e8a1f/widget/src/text_editor.rs#L404-L409) 将文本交给[渲染器的编辑器](https://github.com/iced-rs/iced/blob/3997291f318a8bc06fa522f5579836fb3feb94df/graphics/src/text/editor.rs#L89-L111)。它新建空缓冲区并立即调用 `set_text`，真实的控件尺寸在[后面的更新阶段](https://github.com/iced-rs/iced/blob/3997291f318a8bc06fa522f5579836fb3feb94df/graphics/src/text/editor.rs#L553-L631)才设置。cosmic-text [初始高度为 None](https://github.com/pop-os/cosmic-text/blob/c82ee1c5b5b8032e91eaff1cb34294b538727a7d/src/buffer.rs#L252-L262)，[`set_text` 分行后立即排版](https://github.com/pop-os/cosmic-text/blob/c82ee1c5b5b8032e91eaff1cb34294b538727a7d/src/buffer.rs#L675-L718)，[高度缺失时视口底部取无穷大](https://github.com/pop-os/cosmic-text/blob/c82ee1c5b5b8032e91eaff1cb34294b538727a7d/src/buffer.rs#L438-L480)。

直接测 cosmic-text，两组都保留全文。使用与 iced 构造阶段相同的 `Metrics::new(1.0, 1.0)`、`Shaping::Advanced` 和不限宽度。实验组仅在 `set_text` 前执行 `buffer.set_size(&mut fonts, None, Some(60.0))`。交替顺序各跑 5 次，取创建、设置尺寸和载入文本的总耗时中位数。计时结束后统计 `layout_opt().is_some()` 的行数。

| 内容 | 初始高度未设置 | 高度为 60 行 | 已排版行数变化 |
|---|---:|---:|---:|
| 15.625 KiB | 6.932 ms | 2.073 ms | 201 → 61 |
| 300 KiB | 131.923 ms | 3.451 ms | 3,841 → 61 |
| 960 KiB | 421.157 ms | 6.203 ms | 12,289 → 61 |

**这说明先限制排版范围值得优先验证。** 两组仍会为全文分行并建立存储。单纯给外层控件设高度已经晚于首次排版。这个实验没有更改 iced，也没有测软换行、中文字体、复杂脚本或超长单行。

### 第 10,000 行

沿用 960 KiB 样本，每次重建有限高度缓冲区，初始缓存 61 行。调用 [`shape_until_cursor`](https://github.com/pop-os/cosmic-text/blob/c82ee1c5b5b8032e91eaff1cb34294b538727a7d/src/buffer.rs#L313-L408) 前后比较缓存行数，关闭缓存清除。两组各 7 次，逐次断言目标出现在 `layout_runs()` 中。计时不含建文档。

| 操作 | 新增排版行数 | 耗时中位数 |
|---|---:|---:|
| 光标直达第 10,000 行 | 62 | 1.950 ms |
| 先把视口锚定到第 9,970 行，再定位光标 | 61 | 1.993 ms |

两种方式都跳过了绝大多数中间行的排版。第二种可让目标出现在视口中央。缓冲区此时已经知道每行在哪里。没有行索引的磁盘文件首次跳转仍需查找前面的换行符。单次实验也不能证明连续滚动后的缓存有上限。

### 连续翻页时，失效的缓存还占多少内存

同一个 960 KiB 样本，从首屏开始，每次向下移动 60 行，共 100 次。每种策略单独起进程，按 Rust 全局分配器的申请大小减去已释放大小，取相对首屏的**存活分配增量**。该读数包括进程内其他 Rust 分配，不能代替 Desktop 的工作集、GPU 内存或泄漏诊断。

| 策略 | 翻 10 屏后 | 翻 50 屏后 | 翻 100 屏后 | 结束时有效的缓存行数 |
|---|---:|---:|---:|---:|
| `shape_until_scroll(false)` | 12.350 MiB | 61.752 MiB | 123.505 MiB | 6,061 |
| `shape_until_scroll(true)` | 12.350 MiB | 61.752 MiB | 123.505 MiB | 61 |
| 实验性回收，保留当前和上一屏的排版 | 1.235 MiB | 1.235 MiB | 1.235 MiB | 121 |

[`prune` 会重置离屏行](https://github.com/pop-os/cosmic-text/blob/c82ee1c5b5b8032e91eaff1cb34294b538727a7d/src/buffer.rs#L438-L463)，但 [`reset_shaping`](https://github.com/pop-os/cosmic-text/blob/c82ee1c5b5b8032e91eaff1cb34294b538727a7d/src/buffer_line.rs#L199-L208) 调用的 [`set_unused`](https://github.com/pop-os/cosmic-text/blob/c82ee1c5b5b8032e91eaff1cb34294b538727a7d/src/cached.rs#L69-L75) 仍保存旧值供复用。三组销毁缓冲区后，存活分配均降回首屏基线以下。这个现象说明有缓存滞留，尚无证据证明泄漏。

第三组仅在纯文本探针里，把滑出保留区的行用相同正文、行尾和默认属性重新构造，释放旧行持有的排版。结束后逐字节核对全文成功。正式实现需要保留样式、元数据、输入法和选区，建议让排版缓存独立持有这些临时结果，并为其设置行数和字节预算。不可直接对带高亮的编辑器照搬此探针。

## 实施顺序

### 1. 先保证远端可保存

借鉴 Lapce 的版本化修改。ICE 第一步可在按下保存时批量提交，避免引入服务端常驻文档和逐键网络请求。

1. 客户端以最近一次成功读取或保存的完整内容为基线。首次可在保存时比较共同前后缀，把中间不同的部分表达为一处替换。偏移按**基线原始 UTF-8 字节**计算，使用左闭右开区间，边界要避开字符内部。若后续支持多个范围，统一基于相同版本，按序且不得重叠。
2. 服务端沿用项目、线程、工作树、路径与写权限校验。先核对 `expectedRevision`，再校验范围、长度与编码，合成完整内容，交给现有 `save_text` 复验并替换。保留未改动字节、BOM、换行及末尾换行。写入结果仍受 [1 MiB 限制](../crates/workspace/src/files.rs#L13)。
3. 保留通用 WebSocket 上限。若替换内容过大或 JSON 转义后超限，走有字节上限的专用 HTTP 写入，一次提交完整版本。可复用[现有 HTTP 客户端](../crates/desktop-client/src/remote/chat.rs#L485)的连接与认证逻辑，工作区写权限需单独核验。旧服务端只在完整请求编码后能放得下时走旧 RPC，否则提前提示并保留草稿。
4. 保存确认只更新所提交的基线。请求在途期间产生的新编辑保持未保存。遇到版本冲突，保留草稿和对比入口。断线且结果未知时先核对磁盘版本，避免盲目重试覆盖外部修改。

### 2. 限制首次排版和滚动缓存

- **先做最小原型。** 从文档开始就给排版器有限高度，真实布局完成后更新宽高、字体和缩放。优先验证 iced 的编辑器构造路径。现有 `Content::with_text` 没有尺寸参数，[ICE 的行号捕获](../crates/iced-text/src/lib.rs#L34-L55)发生在绘制阶段，无法提前限制构造成本。
- **文档与视图分离。** 全局行号、跨行选区、光标和修改历史属于稳定文档。视窗按实际可见范围加上下缓冲区排版，超出预算时释放远处行的字形与布局。不为每行创建一个独立输入框，不在滚动时反复替换 `Content`。
- **接着处理按键和撤销。** 用修改范围、被替换文本和前后光标记录撤销，避免按键取回全文与撤销时重建编辑器。高亮先让首屏文本可见，再按版本异步更新。跨行注释、字符串等必须保留完整解析上下文。等测出文档编辑本身的开销再决定是否引入 Rope，避免同时维护两份完整且可变的正文。

### 3. 按行取远端首屏和跳转目标

建议给工作区增加只读行窗口请求，沿用项目、线程、路径。下列数值用于第一版实验，实际缓冲大小由视窗高度和传输耗时调节。

| 情形 | 建议行为 |
|---|---|
| 普通打开 | 从第 1 行开始，先给当前视窗和下一屏。首包正文预算暂定 64 KiB，同时限制响应编码后的大小。文件能完整放下时直接返回可编辑预览，沿用权限判断。 |
| 点击第 10,000 行 | 例如请求 `anchorLine=10000, before=60, after=60`。优先返回目标及上下文，显示全局行号，按目标列定位。明确实际起止行和两侧是否还有内容。 |
| 继续滚动 | 接近缓冲边界才预取相邻区间，合并重复请求。切文件、换环境或新跳转后丢弃过时结果。命中已有草稿时以草稿为准。 |
| 首次进入编辑 | 对现有可编辑范围，按需补齐并验证同一版本的全文，保留滚动锚点和焦点。补齐期间明确显示加载状态，不能吞掉首次输入。超过现有限制时继续只读。 |

冷启动定位第 N 行通常要从文件头数换行，直到目标窗口末端。**首包小不保证磁盘读取少。** 文件所在端可在扫描中按间隔记录行号和字节位置，下一次从最近检查点继续。缓存需要区分环境、工作树、路径、文件身份与版本，文件替换、外部修改或监听丢失时失效。跨块要正确处理 UTF-8、CRLF 和超长行，在真正到达文件末尾前不能把窗口末行当作文件末行。

行窗口只提供读取状态，版本变化时丢弃旧窗口并重新定位。不要为得到首屏强制对整份大文件求哈希。仅当完整文档可写并通过现有校验时才签发保存用的 `revision`。禁止把缺少头尾的片段交给整文件保存接口。

## 独立组件边界

先在现有模块里验证，再按 [Iced 组件计划](iced-crates.md)的习惯拆出一个独立组件，暂称 `iced-code-editor`。内部区分文档和视图即可，初期无需同时新建多个 crate。

| 归属 | 负责 |
|---|---|
| 编辑组件 | 行列转换、选区、IME、编辑与撤销、高亮结果展示、视窗和有预算的排版缓存。对外发出需要的行范围、内容变更和保存意图。 |
| Desktop Files | 环境和工作树、文件切换、草稿、焦点恢复、请求调度、冲突处理、文件与 Diff 批注。把高亮服务和样式传给组件。 |
| 工作区、Server 和客户端 | 路径安全、行索引、读取范围、版本校验、协议能力、字节限制和原子写入。本机、WSL 和 SSH 复用同一套工作区语义。 |

### 验收重点

- **保存**　300 KiB 文件改一个字后远端保存成功，常规短路径的请求小于 4 KiB，连接仍可用。验证接近 1 MiB、转义密集文本和大粘贴。确认只读、链接、冲突、断线和中途切环境都不会覆盖原文或丢失草稿。
- **首屏与跳转**　测首包字节、文件所在端实际读取字节、首屏可见时间以及冷、热两次跳行。跳过原来的 1 MiB 前缀并准确命中，能区分真实 EOF 和片段边界。单独测超长首行、中文和 emoji 列号。
- **编辑与内存**　连续滚动 100 屏后往返，记录有效排版行数、存活分配及进程内存，检查缓存趋稳。切换文件再返回，验证跨页选择、输入法组合、焦点、撤销重做、批注、BOM、混合换行与缺少末尾换行的文件。
