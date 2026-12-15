# `html_render` 离屏交互渲染与能力对齐实施计划书

## 1. 目标与设计原则

本计划旨在将本仓库的 `html_render`（及配套 `html_preview`）完善至与参考实现 [HtmlRender.ts](file:///E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/htmlRender/HtmlRender.ts)、[HtmlRenderFrame.tsx](file:///E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/web/src/components/chat/HtmlRenderFrame.tsx)、[HtmlRenderDialog.tsx](file:///E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/web/src/components/chat/HtmlRenderDialog.tsx) 对齐的能力水平，同时严守本仓库原生 Iced 桌面端架构（跨 Windows / Linux，支持 `wgpu` / `tiny-skia` / `cpui` 三渲染后端）与现有 MCP 浏览器自动化契约：

1. **像素级一致渲染**：复用 Chromium 内核（CDP），完整支持 HTML5 / 现代 CSS / V8 JavaScript / Canvas / SVG，保证 Agent 在 `html_preview` 自检所见与用户在对话流中所见 100% 一致。
2. **共享单实例 + 冷态快照缓存 / 热态按需附着**：静止卡片以 HiDPI 位图纹理驻留（0% CPU、无常驻 Tab），交互时按需无缝挂载活跃 Tab，空闲自动休眠回收。
3. **原生级真实交互**：完整支持悬停（`:hover` / 图表 Tooltip）、点击/双击/拖拽、智能滚轮穿透、键盘焦点与宿主快捷键放行、中文 IME 输入法、系统剪贴板读写、原生 `<select>` 下拉弹层渲染、动态鼠标光标、外链安全打开、点击图片联动画廊放大、以及应用内全屏缩放预览弹窗。
4. **浏览器自动化零干扰**：在进程、`--user-data-dir`、网络代理策略、会话状态与生命周期回收上与现有 `preview_*` 自动化子系统（[session.rs](file:///E:/RUST_WORKSPACE/t3coder/crates/mcp/src/preview/session.rs)）完全物理隔离。

---

## 2. 总体架构与隔离边界

### 2.1 与浏览器自动化（`preview_*`）的物理隔离设计

现有 `preview_*` 自动化（`preview_open`、`preview_navigate`、`preview_act`、`preview_snapshot` 等）用于驱动有头或无头浏览器测试用户的本地开发端口（如 `127.0.0.1:3000`）或外部站点。为确保其**绝对不受 `html_render` 影响**，采用严格的雙轨隔离架构：

```mermaid
flowchart TD
    subgraph Server["ice-code-server (服务端进程)"]
        Previews["Previews 自动化管理器<br/>(preview_open / preview_act / ice_preview_list)"]
        HtmlTools["html_preview / html_render 发布器<br/>(vh 校验 + 图片内联 + Bootstrap + 多宽度测量)"]
        AutoChrome["自动化 Chromium 进程 (每 Session 独立)<br/>• 允许 visible 有头模式<br/>• 允许访问 localhost 开发端口与公网<br/>• 独立临时 user-data-dir"]
        MeasurePool["服务端无头测量池 (Semaphore <= 2)<br/>• 强制 --headless=new<br/>• 内网/回环阻断安全代理<br/>• 专用临时 user-data-dir"]
        Previews --> AutoChrome
        HtmlTools --> MeasurePool
    end

    subgraph Desktop["ice-desktop (桌面客户端进程)"]
        Transcript["对话时间线与全屏弹窗<br/>(HtmlRenderWidget / HtmlRenderDialog)"]
        ColdCache["冷态 HiDPI 快照缓存<br/>(内存 LRU image::Handle + 高度缓存)"]
        OsrPool["桌面端共享单实例 OSR 引擎 (最多 1 个 Browser)<br/>• 强制 --headless=new + CREATE_NO_WINDOW<br/>• 独立 ice-html-osr-* user-data-dir<br/>• Target.createBrowserContext 卡片级源隔离<br/>• 热态活跃 Tab LRU <= 2，空闲 120s 退出进程"]
        Transcript --> ColdCache
        Transcript <-->|"按需热附着 / 输入与帧流"| OsrPool
        OsrPool -->|"烘培首帧 / 休眠定格帧"| ColdCache
    end

    HtmlTools -->|"本地文件或远端 visualization RPC"| Transcript
```

> [!IMPORTANT]
> **四重防串台保障**：
> 1. **禁止共享 `Browser` 实例与 `--user-data-dir`**：若共用用户目录，Chromium 的 `SingletonLock` 会将无头实例合并进已有有头窗口导致桌面弹窗抢焦点；为 OSR 分配独立临时 `user-data-dir` 可确保与 `preview_*` 乃至用户日常开启的 Chrome/Edge 彻底隔离。
> 2. **状态表零耦合**：[session.rs](file:///E:/RUST_WORKSPACE/t3coder/crates/mcp/src/preview/session.rs) 的 `Previews` 会话表不做任何混用，保留 [local_services.rs](file:///E:/RUST_WORKSPACE/t3coder/crates/server/src/mcp/tests/local_services.rs#L209-L212) 中“`html_render` 后 `preview_status.tabId == null` 且 `ice_preview_list.sessions == []`”的不变式。
> 3. **网络沙盒互不干扰**：`preview_*` 保持直连以访问本地开发服务器；`html_render` 的 OSR 实例通过本地安全过滤代理 + `Fetch.enable` 阻断 `file://*`、`127.0.0.0/8`、RFC1918 私网段与本机网卡地址（对齐 [publicProxy.ts](file:///E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/htmlRender/publicProxy.ts)），仅放行虚拟页面源 `http://ice-page.localhost/page.html` 与公网 HTTPS 静态资源（如 CDN 图表库），并注入脚本移除 `RTCPeerConnection` 防止 WebRTC 绕过。
> 4. **子进程确定性回收**：Windows 下附加 `CREATE_NO_WINDOW` 标志与独立 Job Object（复用 [windows.rs](file:///E:/RUST_WORKSPACE/t3coder/crates/server/src/terminal/process/windows.rs#L77) 的句柄托管思路），在 `Desktop::shutdown`（[app.rs](../crates/desktop-app/src/app.rs)）、空闲回收与 `Drop` 异常路径均执行 `Browser.close` -> 超时 `kill` -> `wait` 回收并清理临时目录，绝不残留僵尸进程。

---

### 2.2 「冷态快照缓存 / 热态按需附着」生命周期

每张 `html_render` 卡片按 `(thread_id, reply_id, path)` 唯一寻址，在桌面端按以下状态机流转：

```mermaid
stateDiagram-v2
    [*] --> Pending: 解析到 visualize 标记
    Pending --> Cold: 视口加载 HTML + 首帧 HiDPI 烘培完成 (关闭临时 Tab)
    Pending --> Fallback: 未检测到本机 Chromium/Edge
    Cold --> Warming: 指针悬停 >= 60ms / 点击卡片 / 打开全屏弹窗
    Warming --> Hot: 后台 Tab 就绪并接管画面 (期间继续显示 Cold 位图，零闪烁)
    Warming --> Cold: 指针在就绪前移出且无点击
    Hot --> Cold: 失焦且鼠标移出静止 >= 30s / 被 LRU 淘汰 (定格最后一帧写回 Cold)
```

- **`Pending`（零跳动占位）**：利用 marker 中携带的 `height` 与多断点 `heights`（对齐 [htmlRender.ts](file:///E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/shared/src/htmlRender.ts#L99-L119) `htmlRenderFrameHeight` 算法）按当前对话列宽直接算出高度占位，避免异步加载造成聊天列表滚动跳动。
- **`Cold`（冷态静态纹理）**：
  - 共享 Browser 实例在独立 `BrowserContext` 中打开临时 Target，按 `width_css` 与窗口 `window_scale_factor`（HiDPI，如 1.25 / 1.5 / 2.0）设置 `Emulation.setDeviceMetricsOverride`。
  - 通过 `Fetch.fulfillRequest` 响应 `http://ice-page.localhost/page.html#t3-theme=...&t3-contain-scroll`（避免 `data:` URL 的 2 MiB 限制，支持最大 25 MiB 页面）。
  - 等待 `document.fonts.ready` 与双 `requestAnimationFrame` 后测量精确 `contentHeight`，截取高分屏 RGBA 位图构造 `iced::widget::image::Handle`，随后**立即销毁临时 Target**。
  - 宿主切换主题配色或窗口列宽变化（120ms 防抖）时，后台静默重烘培新快照，就绪后原子替换旧帧。
- **`Warming` -> `Hot`（热态实时附着）**：
  - 悬停 60ms 防抖（防止快速滚过长对话时误唤醒沿途卡片）或点击时申请活跃 `LiveSession`（全局 LRU 上限 2 个：内联当前交互卡片 + 全屏放大弹窗）。
  - 在 `Warming` 加载期间继续展示 `Cold` 位图，并将用户在 `Warming` 期间触发的首次点击/指针坐标缓存，待 Tab 就绪后立即回放。
  - 退回 `Cold` 时保留最后一帧渲染画面作为新的冷态快照（用户在卡片内切换过的 Tab 或展开的折叠项在休眠后依然保持最新视觉结果）；全部热态 Tab 释放且空闲满 120 秒后关闭后台共享 Browser 进程。
- **`Fallback`（无浏览器优雅降级）**：若环境未安装 Chrome / Edge / Chromium，优先尝试现有 [chart.rs](../crates/desktop-transcript/src/transcript/visualization/chart.rs) 解析结构化图表，并提供原有的「在外部浏览器打开交互式预览」按钮兜底。

---

## 3. Headless Chromium 真实交互详细设计

参考本仓库终端组件 [viewport.rs](../crates/desktop-terminal/src/viewport.rs) 的 Iced 0.14 自定义 `Widget<Message, Theme, Renderer>` + `Focusable` 模式，构建 `HtmlRenderWidget`，打通完整双向交互链路：

```mermaid
sequenceDiagram
    participant User as 用户输入 / Iced Shell
    participant Widget as HtmlRenderWidget (Iced)
    participant Worker as OSR Session 后台驱动
    participant Chrome as Headless Chromium (CDP)

    User->>Widget: 鼠标移动 / 按下 / 拖拽 / 滚轮 / 键盘 / IME
    Widget->>Widget: 命中检测 + 宿主快捷键放行 + 滚轮可滚方向判定
    Widget->>Worker: 非阻塞发送 InputCommand (坐标按 zoom 换算，move 按帧合批)
    Worker->>Chrome: Input.dispatchMouseEvent / dispatchKeyEvent / insertText
    Chrome-->>Worker: Page.screencastFrame (仅脏帧推送)
    Worker->>Chrome: Page.screencastFrameAck (最新帧覆盖背压，零积压)
    Worker-->>Widget: 解码 HiDPI RGBA 更新 image::Handle + request_redraw
    Chrome-->>Worker: Runtime.bindingCalled (__iceHtmlBridge)
    Worker-->>Widget: 同步 contentHeight / CSS cursor / IME 光标框 / scroll 掩码 / 外链 / 图片点击
```

### 3.1 帧传输与 HiDPI 清晰度策略
- **合成器脏帧驱动**：进入 `Hot` 态后启用 `Page.startScreencast`。Chromium 仅在 DOM/CSS/Canvas 发生视觉变化时推送帧，静止页面零帧开销。
- **背压丢帧（Latest-Frame Wins）**：后台解码线程维护单槽位最新帧缓冲，收到新帧立即回发 `Page.screencastFrameAck`；若 UI 线程尚未消费上一帧则直接覆盖，杜绝快速拖拽滑块或图表十字准星时的画面滞后。
- **无损实时帧与静止定格**：首帧通过 `Page.captureScreenshot` 获取。进入热态后，`Page.startScreencast` 按同一物理尺寸输出无损 PNG，静止时直接保留最后一帧。分数缩放下额外补截图会使 Chromium 临时调整合成表面，造成文字跳动和重复刷新，因此取消原定的 100ms 补截图。切换缩放时只接收目标物理尺寸的帧，桌面端在新纹理上传完成前继续显示旧帧。

### 3.2 完整输入事件与桌面级细节处理

| 交互维度 | 具体工程实现方案 |
| :--- | :--- |
| **指针与拖拽** | 逻辑坐标换算为页面 CSS 坐标（弹窗模式下除以 `zoom`）；`CursorMoved` 按 8ms/每帧合批发送 `mouseMoved`；完整维护按下期间的 `buttons` 位掩码与基于时间/位移的 `clickCount (1..=3)`，支持悬停 Tooltip、Canvas/Range 拖拽、双击选词；按下鼠标左键捕获拖拽直至释放（即便指针暂时移出卡片边界也能平滑结束拖拽）。 |
| **智能滚轮穿透** | Bootstrap 脚本在指针移动时检测目标祖先链在上下左右四个方向是否存在未达边界的可滚容器（`overflow: auto/scroll`），通过 `__iceHtmlBridge` 实时同步 `scroll_mask: u8`。`WheelScrolled` 触发时：**若该方向内部可滚**，调用 `shell.capture_event()` 并派发 CDP `mouseWheel`；**若内部不可滚或已触顶/触底**，不捕获事件，滚轮自然交给外层对话列表滚动，彻底杜绝聊天滚动被卡片“卡住”。同时注入 `CONTAINED_SCROLL_INTO_VIEW` 防止页面内脚本带动宿主滚动。 |
| **键盘与快捷键协调** | 点击卡片内获得 `Focusable` 焦点，点击外部自动 `unfocus`。按下按键时先经 `Shortcut::from_key`（参考 [viewport.rs](../crates/desktop-terminal/src/viewport.rs)）校验工作台全局快捷键（如开关侧边栏/终端、切换会话等），命中宿主保留快捷键则直接放行；其余按键映射 `key`、`code`、`windowsVirtualKeyCode` 与修饰键发送 `Input.dispatchKeyEvent`。 |
| **中文 IME 输入法** | 当页面聚焦 `<input>`、`<textarea>` 或 `[contenteditable]` 时，Bootstrap 上报输入框光标矩形，Widget 启用 `shell.request_input_method(&InputMethod::Enabled { cursor, purpose: Purpose::Normal, preedit })`；`Preedit` 阶段调用 `Input.imeSetComposition` 实时渲染组词串，`Commit` 阶段调用 `Input.insertText` 提交文本。 |
| **系统剪贴板打通** | 拦截聚焦态下的复制/剪切/粘贴快捷键：`Ctrl+C` / `Ctrl+X` 在页面执行选区提取/剪切并调用 Iced `clipboard.write` 写入宿主机剪贴板；`Ctrl+V` 读取 `clipboard.read` 并向页面派发粘贴/文本插入。 |
| **原生 `<select>` 适配** | **关键坑点修复**：无头 Chromium 下点击原生 `<select>` 依赖系统窗口弹层，不会绘制进网页位图帧。在 OSR 模式的 Bootstrap 脚本中内置轻量级 `<select>` 浮层代理：拦截点击并在页面顶层用宿主 `--popover` / `--border` / `--ring` CSS 变量绘制同宽下拉列表，点选或键盘上下回车后写回 `select.value` 并触发标准 `input` 与 `change` 事件。 |
| **鼠标光标样式** | Bootstrap 监听指针下的 `getComputedStyle(el).cursor`，在值变化时经 `__iceHtmlBridge` 上报，映射为 Iced `mouse::Interaction`（`Pointer`、`Text`、`Grab`、`Grabbing`、`Crosshair`、`ResizingHorizontally`、`NotAllowed` 等）。 |

### 3.3 页面回调桥接、主题同步与全屏缩放弹窗

1. **零轮询桥接（`Runtime.addBinding`）**：
   - 注册 `__iceHtmlBridge`，统一承载：
     - `size-changed`：`ResizeObserver` 监听到折叠面板展开或动态内容高度变化时，实时更新桌面端卡片高度（上限 `HTML_RENDER_MAX_FIT_HEIGHT = 20_000`）与 CDP 视口高度；
     - `open-link`：拦截 `http://` / `https://` 外链点击（校验近期用户交互标记，阻断加载期自动弹窗脚本），交由桌面端现有的链接处理器安全打开；
     - `open-image`：对齐 [htmlRender.ts](file:///E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/shared/src/htmlRender.ts#L334-L361)，点击独立 `<img>`（非 `<a>`/`<button>` 内）时提取页面图片集合（支持 `https://` 与已内联的 `data:image/...`）与当前索引，扩展 [gallery.rs](../crates/desktop-transcript/src/gallery.rs) 的 `Source` 枚举以直接打开应用内高清图片画廊。
2. **宿主主题实时同步**：
   - 将 [style.rs](../crates/ui/src/style.rs) 的 `Appearance` 与 `Colors` 完整映射为参考实现 [htmlRender.ts](file:///E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/shared/src/htmlRender.ts#L211-L259) 规范的 CSS 变量集（含 `--background`、`--foreground`、`--card`、`--popover`、`--muted`、`--secondary`、`--border`、`--ring`、`--primary`、经 WCAG 3:1 对比度修正的 `--accent`、`--destructive`、`--warning`、`--success`、`--info`、`--code-background`、`--chart-1..6`、`--radius`、`--font-sans`、`--font-mono`）。
   - 用户在桌面端切换主题时：对 `Hot` 会话直接更新 `Emulation.setEmulatedMedia` 并派发 `ui/notifications/host-context-changed` 消息（页面不刷新、交互状态不丢失）；对 `Cold` 卡片标记主题版本过期并在可见时重绘快照。
3. **悬浮工具栏与应用内全屏缩放弹窗（`HtmlRenderDialog`）**：
   - 内联卡片右上角在指针悬停时渐显悬浮操作按钮：「全屏展开」（对齐 [HtmlRenderFrame.tsx](file:///E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/web/src/components/chat/HtmlRenderFrame.tsx#L102-L133)）与「在浏览器中打开」。
   - 全屏展开在 Workbench 顶层（与 `Gallery` 同级的遮罩层）渲染 `HtmlRenderDialog`：最大宽度 `min(92vw, 1176px)`，支持 `50%` ~ `200%`（步长 `25%`）缩放按钮与一键重置 `100%`、`Esc` 关闭；缩放时按 `width / zoom` 触发布局重排，并以 `scale_factor * zoom` 进行高倍率清晰栅格化。

---

## 4. 服务端与远端环境对齐项

为使 Agent 调用 `html_preview` / `html_render` 的行为与 [HtmlRender.ts](file:///E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/htmlRender/HtmlRender.ts) 完全一致，同步升级服务端与远端加载链路：

1. **浏览器可执行文件探测增强**：
   - 在 `crates/mcp` 中补充跨平台 Chromium 内核可执行文件查找逻辑（在 `headless_chrome::browser::default_executable()` 基础上，确保 Windows 下的 Chrome / Microsoft Edge `msedge.exe` / Chromium 及 Linux 下的 `chromium` / `chromium-browser` / `google-chrome` / `microsoft-edge` 均可可靠检出）。
2. **视口高度单位拦截（`reject_viewport_height`）**：
   - 在 [html.rs](file:///E:/RUST_WORKSPACE/t3coder/crates/server/src/mcp/preview/html.rs) 中扫描 `<style>`、标签 `style="..."` 属性及 `<script>` 内的样式字符串（跳过 HTML/CSS 注释、CSS 字符串字面量与未加引号的 `url(...)`），拒绝 `vh` / `vb` / `vmax`（含 `svh`/`lvh`/`dvh` 等变体），返回清晰的 `invalid_request` 错误引导 Agent 改用内容高度或固定像素值。
3. **全量本地图片魔数校验与内联**：
   - 扩展现有的 `img[src]` 重写，覆盖 HTML 属性、CSS `url(...)` 与 `<script>` 字面量中的本地图片路径（支持 Windows 反斜杠转义与 URL 百分号解码）；校验文件头字节魔数（PNG / JPEG / GIF / WEBP / AVIF / BMP / ICO 及合法 `<svg>` 根节点）防止敏感非图片文件泄露；限制单图 ≤ 10 MiB、内联后总页面 ≤ 25 MiB。
   - `html_preview` 收集并返回 `missingImages`；`html_render` 遇到缺失本地图片直接报错阻止发布残缺页面。
4. **双通道 Bootstrap 与主题注入**：
   - 替换固定死色的简单样式注入，改为注入与 `refrence/t3code` 一致的 `<style id="t3-theme">` 默认深浅色双主题规则 + `BASE_CSS` + 双通道 Bootstrap 脚本（同时兼容 `window.parent.postMessage` 与 `__iceHtmlBridge`，确保同一份落盘 HTML 在桌面端 OSR、Web 客户端及外部系统浏览器中均表现一致）。
5. **多断点高度预测量与向后兼容 Marker**：
   - `html_render` 发布时，在受控并发（最多 2 个测量实例、6 秒超时，失败仅降级不阻塞发布）下测量 `[320, 375, 430, 520, 640, 728, 860, 1000, 1144]` 宽度对应的内容高度 `heights`。
   - 返回 `{ htmlRender: { attachmentId, title, height, heights }, message: ... }`，并将 `title`、`height`、`heights` 作为可选字段一并写入回复中的 `\u{e200}visualize\u{e202}...\u{e201}` JSON 标记（[visualization.rs](file:///E:/RUST_WORKSPACE/t3coder/crates/server/src/local/visualization.rs#L24-L44) 反序列化时对旧标记的缺失字段使用默认值，100% 兼容已有历史会话）。
6. **远端环境（Remote Workspace）无缝支持**：
   - 解除桌面端 [transcript.rs](../crates/desktop-transcript/src/transcript.rs) 仅从本地磁盘加载可视化的限制：当连接远端环境时，通过现有服务端接口 `GET /api/orchestration/threads/{thread}/visualizations/{reply}?path=...`（[rpc.rs](file:///E:/RUST_WORKSPACE/t3coder/crates/server/src/rpc.rs#L91)）拉取 HTML 文档，并放宽已发布 `ice-render-*.html` 的 CSP 使其允许加载页面引用的公网 HTTPS 资源，随后交由客户端本机 `OsrPool` 进行同样的冷热态离屏渲染。

---

## 5. 模块划分与分阶段实施路线

遵循 `AGENTS.md` 的 `<module>.rs` + `<module>/` 模块组织规范与显式 crate 依赖边界，拆分为 4 个可独立验证的阶段：

### 阶段一：服务端 HTML 准备管线与安全无头测量（`crates/mcp` & `crates/server`）
- **改动位置**：
  - `crates/mcp/src/html_osr.rs` 及 `crates/mcp/src/html_osr/`（新建模块：跨平台 Chrome/Edge 探测、本地回环/私网阻断安全代理、独立 `user-data-dir` 与 Windows Job Object/无窗口子进程管理、`Fetch.fulfillRequest` 页面装载、多宽度并发测量与 `html_preview` 截图重构）。
  - [crates/server/src/mcp/preview.rs](file:///E:/RUST_WORKSPACE/t3coder/crates/server/src/mcp/preview.rs) 与 [crates/server/src/mcp/preview/html.rs](file:///E:/RUST_WORKSPACE/t3coder/crates/server/src/mcp/preview/html.rs)（补齐 `vh` 校验、全量本地图片魔数内联、双通道 Bootstrap 与主题变量生成、多断点 `heights` 输出）。
  - [crates/server/src/local/visualization.rs](file:///E:/RUST_WORKSPACE/t3coder/crates/server/src/local/visualization.rs) 与 [crates/server/src/rpc.rs](file:///E:/RUST_WORKSPACE/t3coder/crates/server/src/rpc.rs)（扩展 `Reference` 元数据字段并保持向后兼容，调整已发布渲染页的远端传输）。
- **阶段验收**：`html_preview` 支持最大 25 MiB 页面与 `missingImages` 检测；`html_render` 正确拦截 `vh`、内联 CSS/JS 本地图片、输出 `heights`；现有 `preview_*` 自动化测试与 [local_services.rs](file:///E:/RUST_WORKSPACE/t3coder/crates/server/src/mcp/tests/local_services.rs) 全部通过。

### 阶段二：共享单实例 OSR 引擎与冷热态会话池（`crates/mcp` & `crates/desktop`）
- **改动位置**：
  - `crates/desktop-transcript/Cargo.toml`（显式声明对 `ice-code-mcp` 的路径依赖以复用 `html_osr` 核心引擎，不触碰 `Previews`）。
  - `crates/mcp/src/html_osr/live.rs`（`LiveSession` 热态会话：`Target.createBrowserContext` 隔离、`Page.startScreencast` 无损脏帧流与最新帧背压、`Runtime.addBinding("__iceHtmlBridge")` 回调分发、CDP 鼠标/滚轮/键盘/IME 命令封装）。
  - `crates/desktop-transcript/src/html_render.rs` 及 `crates/desktop-transcript/src/html_render/`（桌面端 `Pool` 控制器：冷态 LRU 快照缓存、60ms 悬停防抖升温、最多 2 个热态 Tab LRU 调度、30s 静止降冷定格、120s 全局空闲进程休眠、`Desktop::shutdown` 确定性清理、宿主 `Colors` 到 `HtmlRenderTheme` 映射）。
- **阶段验收**：单实例进程在多卡片场景下零弹窗、Tab 数量严格受控、主题切换冷热态均正常更新、退出桌面端无任何残留浏览器子进程。

### 阶段三：Iced 真实交互组件、画廊桥接与全屏缩放弹窗（`crates/desktop`）
- **改动位置**：
  - `crates/desktop-transcript/src/html_render/widget.rs`（实现 `Widget` + `Focusable`：HiDPI 位图绘制、鼠标点击/双击/拖拽与移动合批、`scroll_mask` 智能滚轮穿透、宿主快捷键放行、IME 候选框定位、系统剪贴板读写、动态 `mouse::Interaction` 光标、原生 `<select>` 浮层交互验证）。
  - `crates/desktop-transcript/src/html_render/dialog.rs` 与 [crates/desktop-app/src/app/workbench.rs](../crates/desktop-app/src/app/workbench.rs)（右上角悬浮全屏按钮、顶层 `HtmlRenderDialog` 50%–200% 缩放重排模态框）。
  - [crates/desktop-transcript/src/gallery.rs](../crates/desktop-transcript/src/gallery.rs)（支持从 `html_render` 点击图片打开的 `data:image/...` 或远程图片预览）。
  - [crates/desktop-transcript/src/transcript.rs](../crates/desktop-transcript/src/transcript.rs)、[visualization.rs](../crates/desktop-transcript/src/transcript/visualization.rs)、[remote.rs](../crates/desktop-app/src/app/workbench/remote.rs)（接入本地与远端 HTML 加载、挂载内联 `HtmlRenderWidget`、保留无浏览器时的 `chart.rs` + 外部浏览器降级体验）。
- **阶段验收**：在 `wgpu`、`tiny-skia`、`cpui` 三种渲染引擎下均能流畅内联展示并交互操作各类 Canvas/SVG 图表、按钮/Tab/下拉框/输入框，聊天列表滚轮顺滑不卡顿，图片放大与全屏缩放工作正常。

### 阶段四：全链路回归测试与代码质量校验
- **自动化验证清单**：
  - 单元测试：覆盖 `reject_viewport_height`（含注释/字符串/base64 干扰项）、本地图片路径提取与魔数校验、多断点 `htmlRenderFrameHeight` 计算、旧版 marker 向后兼容解析、主题对比度 `graphic_color_on` 计算、滚轮穿透掩码与快捷键放行逻辑。
  - 集成与 UI 交互测试：验证无浏览器降级分支、远端 `visualization_document` 加载、以及携带 `#[ignore = "requires a locally installed Chromium"]` 的真实 Chromium OSR 冷热切换与 `preview_*` 自动化并行互不干扰测试。
  - 工程规范检查：依次执行 `cargo fmt --all -- --check`、`cargo check --workspace`、`cargo clippy --workspace --all-targets` 及受影响包与工作区的 `cargo test`。

---

## 6. 已确认的默认行为

1. 网络策略对齐 `refrence/t3code` 的 “Remote URLs load as-is”。保留远程资源 URL，允许公网 HTTPS 资源，阻断回环、私网和本机网卡地址。浏览器自动化的网络访问继续独立管理。
2. 鼠标移出、卡片失焦且静止满 30 秒后定格最后一帧并回收热态 Tab。全局无活跃热态 Tab 满 120 秒后关闭桌面共享无头 Chromium 进程。

## 7. 实现边界与复验

- `crates/mcp/src/html_osr.rs` 管理 Chromium、代理和 CDP 会话。服务端预览与测量共用两个并发名额，测量超时后仍可发布。桌面端按需启动自己的浏览器。两者均不占用 `preview_*` 自动化会话。
- `crates/desktop-transcript/src/html_render.rs` 管理桌面生命周期。最多保留两张热态页面，冷快照按最近使用顺序最多保留 24 张，RGBA 像素预算合计 192 MiB。单张大图按最长边 16,000 物理像素和总计 1,600 万像素限制栅格倍率，CSS 布局和鼠标坐标仍按原尺寸计算。
- 冷快照保留最后一帧。重新唤醒或单独打开全屏弹窗时，Chromium 从已发布文档重新执行脚本。需要跨会话保存的表单内容或图表选择不会从位图还原。
- 页面资源的地址检查由受控 Chromium 的代理执行。Web 客户端和用户主动打开的外部浏览器使用各自的网络设置和文档 CSP。两端字体、配色和设备缩放不同，截图可能存在像素差异。

正常的工作区测试会跳过依赖系统浏览器的用例。安装 Chromium、Chrome 或 Edge 后，可在仓库根目录复验。

```powershell
mbx +stable test --locked -p ice-code-mcp --lib -- --ignored --nocapture
mbx +stable test --locked -p ice-desktop-transcript --lib cold_hot_and_idle_shutdown -- --ignored --nocapture
```

第二条命令使用真实计时，覆盖多卡片共用进程、热态淘汰、静止时停止更新纹理、失焦移出后 30 秒定格，以及再过 120 秒关闭共享进程。
