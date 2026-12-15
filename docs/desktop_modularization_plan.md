# 大型 Iced 桌面项目分层调研与 `ice-desktop` 拆分及编译提速实施计划书

> **实施进度**　阶段零至五的实现、偏差和验证数据见[拆分结果与日常编译命令](desktop_modularization_results.md)及[构建并行度图](desktop_build_parallelism.svg)。下文保留原始规划，涉及旧源码位置和目标行数的内容按拆分前理解。

## 1. 行业标杆调研：`iced.rs` 与 System76 COSMIC 如何做大型项目分层与分 Crate？

围绕一级开源代码库（[`iced-rs/iced`](https://github.com/iced-rs/iced)、[`squidowl/halloy`](https://github.com/squidowl/halloy)、[`pop-os/libcosmic`](https://github.com/pop-os/libcosmic)、[`pop-os/cosmic-settings`](https://github.com/pop-os/cosmic-settings)、[`pop-os/cosmic-applets`](https://github.com/pop-os/cosmic-applets)、[`pop-os/cosmic-files`](https://github.com/pop-os/cosmic-files)、[`pop-os/cosmic-edit`](https://github.com/pop-os/cosmic-edit)）的 `Cargo.toml` 清单、模块边界与官方架构指南（`book.iced.rs` / `discourse.iced.rs`），当前生产级大型 Iced 应用在解决**巨石 Crate 编译缓慢、泛型单态化膨胀（Monomorphization Bloat）与 Elm 架构（TEA）路由耦合**上已形成高度一致的工程范式。

### 1.1 四大标杆项目的真实 Workspace 结构与解耦策略

| 标杆项目 | Workspace Crate 拆分形态 | 非 UI 逻辑与重型依赖隔离策略 | 跨模块消息路由与反泛型膨胀手段 | Cargo Profile 关键策略 |
| :--- | :--- | :--- | :--- | :--- |
| **`pop-os/libcosmic`** | `libcosmic`（根）+ `cosmic-config` + `cosmic-config-derive` + `cosmic-theme` | 配置读写与磁盘监听独立为 `cosmic-config`；主题令牌独立为 `cosmic-theme`，**零 `iced` / `wgpu` / `winit` 依赖**，供守护进程与子 crate 秒级编译复用 | 框架入口导出具体化 `cosmic::Element<'a, Message>`，在边界砍掉 `<Theme, Renderer>` 两个泛型维度；通过 `cosmic::Action<M>` 隔离框架消息与应用消息 | 下游统一 `default-features = false` 按需开启渲染与平台特性 |
| **`pop-os/cosmic-settings`** | `cosmic-settings`（薄主壳）+ `page`（路由/搜索契约）+ `pages/*`（20+ 独立设置页 crates）+ `subscriptions/*`（后台事件流 crates）+ `theme-bundle-config` | D-Bus / PipeWire / BlueZ / NetworkManager 等系统通信按域拆入 `subscriptions/*`，与页面排版物理隔离；改 UI 完全不重编后台协议栈 | `page::Page<Message>` + `Binder` 桥接各独立页面 crate；修改单个设置页时其余十几个 `pages/*` 的 `.rlib` 100% 命中缓存，冷编译支持多核满载并行 | `[profile.release]` 设 `opt-level = 3`, `lto = "thin"`, `panic = "abort"`（**不设 `codegen-units = 1`**）；另备 `release-with-debug`（`lto = "off"`） |
| **`pop-os/cosmic-edit` & `cosmic-applets`** | `cosmic-edit` 外置 `cosmic-text` 内核；`cosmic-applets` 拆为 15+ 个 `cosmic-applet-*` + `*-config` + 单一合入主壳 | **重内核外置**：复杂的文本整形、双向排版与缓冲区算法剥离至零 `Element<Message>` 耦合的 `cosmic-text`；配置拆入独立 `*-config` | `cosmic-applets` 开发期按单 crate 秒级 `cargo check -p <applet>`；发行期链接进单一 Multicall Binary，跨 15+ 组件共享同一份 `iced` 单态化机器码 | `opt-level = 3`, `lto = "thin"`, `panic = "abort"` |
| **`squidowl/halloy`**（Iced 官方旗舰客户端） | `irc/proto` -> `irc` / `ipc` -> **`data`（核心业务与状态层）** -> `halloy`（薄 GUI 视图壳） | **黄金样板**：配置、主题色值、会话历史、命令解析、持久化全部装入 **`data` crate，严禁依赖 `iced` / `iced_widget` / `wgpu`**（仅接触 `iced_core` / `iced_futures` 级基础值类型） | 顶层 `widget.rs` 锁死 `type Element<'a, M>`；弃用 `Component`，子面板保有私有 `State` + 局部 `Message`，`update` 返回 `(Task<M>, Option<Event>)` 向上冒泡 | **四级 Profile**：`dev` (`opt-level = 1`)、`ci` (`opt-level = 0, debug = false`)、常规 `release`（默认 16 CGU 并行，无 LTO）、专设 **`packaging`**（仅最终打包开 `lto = "fat"`, `codegen-units = 1`） |

### 1.2 `iced.rs` 官方（`@hecrj`）确认的四条大型应用铁律

1. **按业务域纵切（Vertical Feature Slicing），拒绝大一统横切**：
   - Iced 0.13 已正式将试图封装局部状态的 `iced_lazy::Component` 标记为 `#[deprecated]`（因其破坏单一数据源并引入冗余抽象层）。
   - 官方推荐按业务屏幕或面板划分为高内聚模块/子 crate，每个单元自包含 `State`、局部 `Message`、向上暴露意图的 `pub enum Action`、`update(&mut self, Message) -> Action` 与 `view(&self) -> Element<'_, Message>`。父层在视图中使用 `.map(ParentMsg::Child)`，在更新中匹配 `Action` 协调跨模块通信，**零父子双向引用、支持跨 crate 独立并行编译**。
2. **按最小集合依赖 Iced 微内核**：
   - `iced` 官方仓库自身拆分为 `core`、`futures`、`graphics`、`renderer`、`runtime`、`widget`、`wgpu`、`tiny_skia`、`winit` 等近 20 个正交子 crate。
   - 非 UI 领域 crate 如需 `Color`、`Rectangle`、`keyboard::Key` 仅依赖数秒即可编完的 `iced_core`；纯异步流 crate 仅依赖 `iced_futures`；**只有真正的视图 crate 才依赖 `iced`**。
3. **锁死 `<Theme, Renderer>` + 单态化下沉（Monomorphization Sinking）**：
   - Iced 原生 `iced::Element<'a, Message, Theme, Renderer>` 携带三维泛型。必须在 UI 底座 crate 顶部固化具体类型别名 `pub type Element<'a, Message> = iced::Element<'a, Message, ConcreteTheme, iced::Renderer>;`，禁止 `<Theme, Renderer>` 泛型向业务层泄漏。
   - 复杂公共组件优先定义自有局部 `sub::Message` 并返回无泛型的 `Element<'a, sub::Message>`（全程序仅编译 **1 次**，外层 `.map()` 仅套一层极轻量的消息转换节点）；自定义 `Widget<Message, Theme, Renderer>` 必须将与 `Message` 无关的几何计算、裁剪和绘制逻辑下沉到**非泛型自由函数**中，避免被几十种局部 `Message` 重复单态化几十遍。
4. **严格分离「日常 Release 构建」与「最终发行归档 Packaging 构建」**：
   - 对于大量使用泛型的 Iced 应用，单个代码生成单元（CGU）会限制单个 crate 内的 LLVM 并行度。跨 crate 的 ThinLTO 还会引入额外的优化和链接工作。

---

## 2. 拆分前的构建瓶颈

本节记录拆分前的目录、命令和诊断。用户遇到过 20 分钟以上的构建。下列四项分别影响缓存、代码生成、依赖规模和任务调度。各项耗时会重叠，本次前后对比测量的是组合效果。

### 2.1 全仓与 `crates/desktop` 代码体量严重失衡

全工作区主要 Crate 实测规模对比：

| Crate 路径 | Package 名称 | `.rs` 文件数 | 代码总行数 | 现状定位 |
| :--- | :--- | ---: | ---: | :--- |
| **[crates/desktop](file:///E:/RUST_WORKSPACE/t3coder/crates/desktop/Cargo.toml)** | `ice-desktop` | **146** | **75,844** | **超级巨石（占全仓代码量一半以上，比整个服务端还大 62%）** |
| [crates/server](file:///E:/RUST_WORKSPACE/t3coder/crates/server/Cargo.toml) | `ice-code-server` | 120 | 46,812 | 本地/远端编排服务端、HTTP/WS、SQLite、Git、PTY |
| [crates/core](file:///E:/RUST_WORKSPACE/t3coder/crates/core/src/lib.rs) | `ice` | 30 | 4,959 | 核心共享配置、协议与运行时路径 |
| `crates/providers/*`（7 个包合计） | `ice-provider-*` | 64 | 21,901 | 已按 Provider 良好拆分为 7 个并行子 crates |
| [crates/mcp](file:///E:/RUST_WORKSPACE/t3coder/crates/mcp/Cargo.toml) | `ice-code-mcp` | 15 | 3,395 | MCP 工具与 `html_osr` / `preview` 浏览器引擎 |
| [crates/ui](file:///E:/RUST_WORKSPACE/t3coder/crates/ui/Cargo.toml) | `ice-ui` | 12 | 3,127 | 仅含少量基础按钮/下拉菜单原语，大量通用 UI 仍滞留在 `desktop` |
| [crates/installer](file:///E:/RUST_WORKSPACE/t3coder/crates/installer/Cargo.toml) / [crates/iced-cpui](file:///E:/RUST_WORKSPACE/t3coder/crates/iced-cpui/Cargo.toml) / [crates/cli](file:///E:/RUST_WORKSPACE/t3coder/crates/cli/Cargo.toml) | `ice-setup` / `iced-cpui` / `ice-code-cli` | 14 | 3,164 | 体量健康的小型独立包 |

进一步解剖 `crates/desktop/src` 内部的 **75,844 行代码**，它实际上塞入了至少 **10 个职责截然不同的子系统**：

| 当前 `crates/desktop/src` 模块组 | 文件数 | 代码行数 | 独占重型依赖或特征 |
| :--- | ---: | ---: | :--- |
| `app::settings`（12 类设置页与 Provider/模型管理） | 25 | **13,694** | 桌面端第一大业务子域，日常开发聊天工作台时极少改动却每次跟着重编 |
| `app::workbench::composer`（输入框、补全、模型选择、提问卡） | 17 | **7,851** | 自定义 IME `preedit::Editor`、悬浮锚点 `Anchor` 等复杂交互组件 |
| `app::workbench::transcript`（对话流、活动卡、Markdown、可视化） | 15 | **7,357** | `pulldown-cmark`、`scraper` (html5ever)、`resvg`、`ice-code-mcp::preview` |
| `app::i18n`（多语言词条与 Locale 解析） | 10 | **5,568** | 纯静态文案与枚举，**本来零 Iced 渲染依赖**，却和 GPU 视图绑在一起 |
| `app::workbench::right_panel`（文件树预览、Git Diff、PR、Side Chat） | 7 | **5,165** | 语法高亮接入、Diff 计算与分栏交互 |
| `app::workbench::interaction_tests`（工作台交互回归测试） | 1 | **5,021** | 单文件超 5,000 行测试，跑测试需重编整个 7.58 万行 `bin` |
| `app::workbench::sidebar`（项目与会话树列表） | 6 | **3,668** | 自定义 `CardContent`、`EllipsizedText` 绘制组件 |
| `app::usage`（用量统计概览与单价配置） | 6 | **3,022** | 图表绘制与 `ice_code_server::usage` 统计模型 |
| `app::workbench`（工作台骨架、分栏与 `DraftDock` 转场） | 1 | **2,958** | 顶层工作台状态编排 |
| `app::motion` + `app::style` + `app::scrolling` + `app::titlebar` + `app::brand` | 9 | **5,510** | **9 个跨全应用复用的泛型 `Widget<Message, ...>`**、弹簧物理引擎与主题系统 |
| `app::workbench::terminal`（内置终端模拟器） | 6 | **2,168** | 独占 `alacritty_terminal` VT 状态机与自定义终端视口绘制 |
| `app::workbench::details` + `picker` + `search` + `gallery` + 辅助动作 | 13 | **5,468** | 仓库编辑器检测、路径选择器、全文搜索、媒体画廊 |
| `app::notifications` + `windows` + `accessibility` + `updates` + `updater` + `activation` | 11 | **2,990** | `windows` (Win32/WinRT)、`accesskit_windows`、`winreg`、`zbus`、`velopack` |
| `app` + `backend` + `remote` + `main`（主壳与会话连接） | 4 | **2,419** | `ice-code-server` 本地 `Session` / `Sharing` 与远端 `tokio-tungstenite` |
| `app::html_render`（离屏 Chromium 交互卡片与全屏弹窗） | 4 | **1,402** | `ice-code-mcp::html_osr` 生命周期池与自定义 `Html` Widget |
| `app::syntax` + `grammars` + `grammar_api`（Tree-sitter 语法高亮与 DLL） | 6 | **1,017** | **15 个 `tree-sitter-*` C 库 + `tree-sitter` `wasm`（拉入整个 Wasmtime/Cranelift！）** |

---

### 2.2 四大编译耗时核爆点

#### 病灶一：Windows 资源链接参数让整个桌面 bin 绕过 mbx

在当前仓库直接运行 `mbx analyze` 与 `mbx explain --last`，输出如下关键诊断：

```text
uncached compiler time by cause:
  not cacheable: unmodeled-link-argument (1) -> ice_desktop
  This action cannot be represented safely by the current cache model.
```

> [!IMPORTANT]
> **为什么配置了 `mbx` 依然要干等 20+ 分钟？**
> 1. **7.58 万行代码全部编译在单一 `[[bin]]` 目标上**：[crates/desktop/Cargo.toml](file:///E:/RUST_WORKSPACE/t3coder/crates/desktop/Cargo.toml#L6-L9) 把唯一的 `[lib]` 槽位分配给了 131 行的 `ice_grammars` (`crate-type = ["cdylib"]`)，导致其余 **75,600+ 行桌面端代码没有任何 `.rlib` 中间层**，全部直接塞进 `ice-desktop` 可执行二进制目标中编译。
> 2. **原生链接参数**。旧版 `mbx explain` 指向 `embed_resource` 注入的 `OUT_DIR/ice-desktop.lib`。即使不使用旧别名的 `/lldltocache` 参数，bin 也会绕过 mbx。
> 3. **构建入口的参数不同**。旧别名额外指定 `--target host-tuple` 和插件 LTO，打包脚本使用显式目标与静态 CRT。不同目标目录、profile 或有效 rustflags 会影响产物复用。打包脚本直接调用 `cargo build`，不会展开 `desktop-release` 别名。

#### 病灶二：单一 CGU 限制了大型 UI crate 内的并行代码生成

在根 [Cargo.toml](file:///E:/RUST_WORKSPACE/t3coder/Cargo.toml#L93-L98) 中：

```toml
[profile.desktop-release]
inherits = "release"
opt-level = "z"
lto = "thin"
codegen-units = 1
strip = "symbols"
```

- `crates/desktop` 内含 **42 个局部 `enum Message`**、**22 个自定义 `impl Widget<...>`**（其中 [motion/widgets.rs](file:///E:/RUST_WORKSPACE/t3coder/crates/desktop/src/app/motion/widgets.rs) 单个文件就有 7 个带 `<Message>` 泛型的动画容器组件）以及成千上万个 `iced` / `shadcn-iced` 泛型闭包组合子。
- 单个 CGU 限制了单 crate 内的 LLVM 并行度。Cargo 只剩一个活跃任务，仍可能有多个 rustc 或链接器线程在运行。
- 单行 UI 改动会使旧版桌面 bin 重新编译。ThinLTO 的实际复用范围还取决于模块摘要、跨模块导入与链接参数。

#### 病灶三：`cdylib` C 语法包与 Wasmtime/Cranelift JIT 编译器寄生在主 GUI 包中

- **同包双目标污染**：15 个 `tree-sitter-*` C 语法库本应只属于 `ice_grammars.dll`（见 [grammars.rs](file:///E:/RUST_WORKSPACE/t3coder/crates/desktop/src/grammars.rs#L1-L2) 顶部注释），但因与 `ice-desktop` 共用同一个 [crates/desktop/Cargo.toml](file:///E:/RUST_WORKSPACE/t3coder/crates/desktop/Cargo.toml#L49-L65)，执行 `-p ice-desktop` 默认同时触发 C 库编译、`cdylib` 链接与主程序编译。
- **Wasmtime + Cranelift 静态编译巨兽**：仅因 [syntax/pack.rs](file:///E:/RUST_WORKSPACE/t3coder/crates/desktop/src/app/syntax/pack.rs#L12) 一处按需加载扩展 `.wasm` 语法包，`tree-sitter` 开启了 `features = ["wasm"]`，直接把整个 **Wasmtime 运行时 + Cranelift JIT 编译器后端**（Rust 生态最庞大的编译器依赖树之一）静态拉入 `ice-desktop`，在跨语言 ThinLTO + `opt-level = "z"` 下耗费极高的编译与链接时间。

#### 病灶四：UI 依赖服务端实现，必须等它的元数据就绪

在 `crates/desktop/src` 中检索到 **60+ 处 `use ice_code_server::...`**。除 [backend.rs](file:///E:/RUST_WORKSPACE/t3coder/crates/desktop/src/app/backend.rs) 等极少数真正调用 `Session` / `Sharing` 运行时方法的模块外，绝大多数 UI 文件（如 `brand.rs`、`sidebar/thread_row.rs`、`composer/model_picker.rs`、`usage/prices.rs`、`details/editors.rs`、`html_render/widget.rs`）**仅仅是为了引用几个纯数据结构或枚举**（如 `ProviderDriver`、`ProviderCatalog`、`Editor`、`PriceOverride`、`Totals`、`visualization::Reference`、`MAX_ATTACHMENT_BYTES`）。

需要服务端类型的 crate 要等 `ice-code-server` 产出元数据才能开始编译。把纯数据与接口移到共享层，可以让 Cargo 更早调度各页面。

---

## 3. 目标分层架构与 Workspace 拆分蓝图

融合 System76 `cosmic-settings`（按业务域垂直拆页面 Crates）、`cosmic-edit`（重型非 UI 内核外置）与 Halloy（零 UI 依赖的数据契约下沉 + 极薄二进制外壳 + 双轨 Release Profile）的成熟经验，同时利用本仓库已通过 `vendor/iced_renderer` 固化具体 `iced::Renderer`（支持 `wgpu` / `tiny-skia` / `cpui`）的先天优势，将原有桌面包划分为四层，目标是缩小每次修改的重编范围，并把资源链接参数限制在入口。

### 3.1 目标依赖拓扑图

```mermaid
flowchart TD
    subgraph L0["Layer 0: 纯数据契约与外置重型内核 (零 Iced Widget 依赖)"]
        Core["crates/core (ice) - 共享领域模型与客户端 DTO 契约"]
        I18n["crates/desktop-i18n - 5.5k 行多语言词条与 Locale"]
        Grammars["crates/grammars (cdylib) - 15 个原生 Tree-sitter C 语法库"]
        Syntax["crates/desktop-syntax - 动态加载高亮内核与可选 Wasm 语法包"]
        Platform["crates/desktop-platform - Win32 / D-Bus / Velopack / AccessKit / 单实例唤醒"]
        Mcp["crates/mcp (ice-code-mcp) - html_osr 与浏览器预览内核"]
    end

    subgraph L1["Layer 1: 桌面设计系统与动效原语底座"]
        Ui["crates/ui (ice-ui) - 具体化 Element + AppTheme + 弹簧物理动画 + 通用控件"]
    end

    subgraph L2["Layer 2: 垂直业务特性页面 Crates (纯 rlib, 互不依赖, 满核并行编译)"]
        Settings["crates/desktop-settings - 13.7k 行设置中心"]
        Usage["crates/desktop-usage - 3.0k 行用量仪表盘"]
        Terminal["crates/desktop-terminal - 2.2k 行内置终端"]
        Transcript["crates/desktop-transcript - 9.2k 行对话流 + Markdown + HTML OSR 卡片"]
        Composer["crates/desktop-composer - 7.9k 行编辑器 + IME + 补全 + 模型选择"]
        Panels["crates/desktop-panels - 13.2k 行侧栏会话树 + 右栏文件/Diff/PR + 搜索"]
    end

    subgraph L3["Layer 3: 双层组装壳 (隔离服务端会话与原生链接参数)"]
        Server["crates/server (ice-code-server) - 46.8k 行本地/远端编排服务端"]
        App["crates/desktop-app (rlib, ~4.5k 行) - Backend 桥接 + Workbench 编排 + 交互测试"]
        Bin["crates/desktop (bin, ~120 行) - CLI 参数 + 图标资源 embed_resource + 启动入口"]
    end

    Ui --> Core
    Ui --> I18n
    Syntax --> Core
    Platform --> Core

    Settings --> Ui
    Settings --> Platform
    Settings --> Syntax

    Usage --> Ui
    Terminal --> Ui

    Transcript --> Ui
    Transcript --> Mcp

    Composer --> Ui

    Panels --> Ui
    Panels --> Syntax

    Server --> Core
    Server --> Mcp

    App --> Server
    App --> Platform
    App --> Settings
    App --> Usage
    App --> Terminal
    App --> Transcript
    App --> Composer
    App --> Panels

    Bin --> App
```

> [!TIP]
> **这张拓扑图带来的两个决定性编译加速效应**：
> 1. **页面和服务端可以并行编译**。六个页面的常规依赖排除 `ice-code-server`。实际并行数由就绪依赖、CPU 和构建任务上限共同决定。
> 2. **资源链接参数只保留在入口**。页面与宿主作为 rlib 单独编译。缓存覆盖和实际命中分别用 `mbx explain` 与第二次构建验证。

---

### 3.2 拆分后各 Crate 边界、体量与职责对照总表

| 层级 | 目标 Crate 路径（Package 名） | Target 类型 | 迁入的现有代码范围 | 预估行数 | 关键外部依赖隔离边界 |
| :--- | :--- | :---: | :--- | ---: | :--- |
| **L0** | `crates/core` (`ice`，扩展现有包) | `rlib` | 原 `core` + 从 `ice-code-server` 下沉的客户端纯 DTO（`ProviderDriver`、`ProviderCatalog`、`Editor`、`usage::*`、`sharing` 值类型、`visualization::Reference` 等） | ~6,200 | **零 `iced`、零 `actix-web`、零 `rusqlite`/`git2` 依赖** |
| **L0** | `crates/grammars` (`ice-grammars`) | `cdylib` | 原 `desktop/src/grammars.rs` + 共享 `grammar_api.rs` + `toml.scm` | ~180 | 独占 15 个 `tree-sitter-*` C 语法包，不进任何 Rust 二进制依赖树 |
| **L0** | `crates/desktop-syntax` (`ice-desktop-syntax`) | `rlib` | 原 `desktop/src/app/syntax.rs` 及 `syntax/*` + `grammar_api.rs` | ~900 | 独占 `libloading`、`tree-sitter-highlight`；将 `tree-sitter/wasm`（Wasmtime/Cranelift）置于默认或可选 feature `wasm-grammars` 内封闭隔离 |
| **L0** | `crates/desktop-i18n` (`ice-desktop-i18n`) | `rlib` | 原 `desktop/src/app/i18n.rs` 及 `i18n/**` | ~5,570 | 仅依赖 `serde`、`sys-locale`，**零 `iced` 依赖**，数秒编完 |
| **L0** | `crates/desktop-platform` (`ice-desktop-platform`) | `rlib` | 原 `activation.rs`、`notifications/**`、`updater/**`、`updates.rs`、`accessibility.rs`、`windows/native.rs` | ~2,900 | 封闭 `windows` (Win32/WinRT)、`winreg`、`accesskit*`、`zbus`、`velopack`、`clipboard-win`（如需少量 `window::Id` 仅引 `iced_core` 或薄封装） |
| **L1** | `crates/ui` (`ice-ui`，充实现有包) | `rlib` | 现有 `crates/ui` + 原 `desktop/src/app/{style, motion, scrolling, brand, titlebar}` | ~8,600 | 导出具体化 `ice_ui::Element<'a, M>`；收拢弹簧动画、平滑滚动与主题系统，完成泛型 `Widget` 单态化下沉 |
| **L2** | `crates/desktop-settings` (`ice-desktop-settings`) | `rlib` | 原 `desktop/src/app/settings.rs` 及 `settings/**` | ~13,700 | 仅依赖 `ice`、`ice-ui`、`ice-desktop-i18n`、`ice-desktop-platform`、`ice-desktop-syntax` |
| **L2** | `crates/desktop-usage` (`ice-desktop-usage`) | `rlib` | 原 `desktop/src/app/usage.rs` 及 `usage/**` | ~3,020 | 仅依赖 `ice`、`ice-ui`、`ice-desktop-i18n` |
| **L2** | `crates/desktop-terminal` (`ice-desktop-terminal`) | `rlib` | 原 `desktop/src/app/workbench/terminal.rs` 及 `terminal/**` | ~2,170 | 独占 `alacritty_terminal`，通过轻量 `TerminalBackend` 通道/句柄契约与宿主通信 |
| **L2** | `crates/desktop-transcript` (`ice-desktop-transcript`) | `rlib` | 原 `workbench/transcript/**` + `html_render/**` + `workbench/gallery/**` | ~9,180 | 独占 `pulldown-cmark`、`scraper`、`resvg`、`ice-code-mcp` |
| **L2** | `crates/desktop-composer` (`ice-desktop-composer`) | `rlib` | 原 `workbench/composer.rs` 及 `composer/**` | ~7,850 | 仅依赖 `ice`、`ice-ui`、`ice-desktop-i18n`、`rfd` |
| **L2** | `crates/desktop-panels` (`ice-desktop-panels`) | `rlib` | 原 `workbench/{sidebar, right_panel, details, picker, search}` | ~13,200 | 仅依赖 `ice`、`ice-ui`、`ice-desktop-i18n`、`ice-desktop-syntax`、`notify` |
| **L3** | `crates/desktop-app` (`ice-desktop-app`) | `rlib` | 原 `app.rs`、`backend.rs`、`windows.rs`、`workbench.rs` 编排骨架、`remote.rs`、`interaction_tests.rs` | ~4,500（+5k 测试） | 唯一桥接 `ice-code-server` 与各 L2 UI Crates 的纯 `rlib` 组装层（无 `build.rs`，100% 可被 `mbx` 缓存） |
| **L3** | `crates/desktop` (`ice-desktop`) | `bin` | 仅保留 `main.rs` + `build.rs` + `ice-desktop.rc` | **~120** | 极薄可执行入口，仅调用 `ice_desktop_app::run`，单次编译 + 链接仅需 1~3 秒 |

---

### 3.3 跨 Crate 通信与反单态化编码规范

遵循本仓库 `AGENTS.md`（不引入不必要的间接层和 `dyn Trait` 虚表、禁止 `unwrap()`、保持直观控制流），各拆分出的 L2 业务 Crate 统一采用 **Iced 官方 `Message` + `Action` 纯值组合契约**：

1. **统一具体化 `Element` 类型别名**：
   在 `crates/ui/src/lib.rs` 顶层导出：
   ```rust
   pub type Renderer = iced::Renderer;
   pub type Theme = iced::Theme;
   pub type Element<'a, Message> = iced::Element<'a, Message, Theme, Renderer>;
   ```
   所有 L2 业务 Crate 一律使用 `ice_ui::Element<'_, Message>`，严禁在业务视图辅助函数中编写带 `<M, T, R>` 泛型参数的布局构造函数。
2. **下发只读视图上下文，回传显式 `Action` 枚举（取代直接持有 `ice_code_server::local::Session`）**：
   - L2 子 Crate 的 `view` 仅接收只读领域快照引用（来自 `ice::orchestration::Workspace`、`ice_ui` 主题 `Colors`、`Locale` 等），返回 `ice_ui::Element<'_, Self::Message>`，由上层 `Workbench` 执行 `.map(workbench::Message::Settings)`。
   - L2 子 Crate 的 `update` 不直接依赖 `ice_code_server::local::Session`，而是返回显式表达业务请求的数据化 `Action`（例如 `settings::Action::SaveProviderInstance(InstanceEdit)`、`composer::Action::SubmitTurn(OutgoingMessage)`、`Action::Task(iced::Task<Message>)`），由 L3 `desktop-app` 统一投递给本地 `Backend`（`Session`）或远端 `Remote` WebSocket！这顺带还能消除目前本地 `Session` 与远端 `Remote` 两套分发的重复样板代码。
3. **泛型自定义 `Widget` 的单态化下沉（Monomorphization Sinking）**：
   将迁入 `crates/ui` 的 10+ 个泛型容器 `Widget`（特别是 2,122 行的 [motion/widgets.rs](file:///E:/RUST_WORKSPACE/t3coder/crates/desktop/src/app/motion/widgets.rs) 中的 `Collapse`、`Reveal`、`ClippedWidth`、`TabIndicator`、`DraftDockStage` 以及 `SmoothScroll`）中与 `Message` 无关的弹簧插值、裁剪视口计算、鼠标命中区域几何运算提取为**非泛型私有辅助函数**，仅保留 `Widget` trait 胶水层做薄转发，从源头削减各业务 Crate 中的 LLVM IR 体积。

---

## 4. 按阶段实施路线图

为确保重构全程平稳、不中断日常开发、每完成一个阶段都能立刻兑现可观的编译提速且保持全部现有功能与测试 100% 回归通过，拆分为 **6 个渐进阶段（阶段零 ~ 阶段五）**：

---

### 阶段零：构建 Profile 双轨化与 `RUSTFLAGS` 缓存一致性修复（零业务代码移动，立竿见影）

> [!WARNING]
> 本次基准同时改变了 profile 与 crate 边界，无法把总提速归因于单项配置。

- **实施内容**：
  1. **拆分「日常 Release 验证 (`desktop-release`)」与「最终发行归档 (`desktop-packaging`)」双轨 Profile**（参照 Halloy `[profile.packaging]` 与 COSMIC `[profile.release]`）：
     - 修改根 [Cargo.toml](file:///E:/RUST_WORKSPACE/t3coder/Cargo.toml#L93-L98) 中的 `[profile.desktop-release]`：
       - 恢复 `codegen-units = 16`，让 LLVM 可以并行处理多个 CGU。CGU 数量无法预测单行改动的重编比例。
       - 增加 `panic = "abort"`（经全仓核查，`crates/` 下零 `catch_unwind` 调用；对齐 System76 COSMIC，移除庞大的 unwind 栈展开表可同时加快 LLVM IR 生成并显著弥补 `codegen-units = 16` 的微小体积差）。
     - 新增 `[profile.desktop-packaging]`（`inherits = "desktop-release"`, `codegen-units = 1`），**仅留给最终 CI 发版归档脚本按需使用**。
  2. **消除 `.cargo/config.toml`、`packaging/desktop/build.py` 与 `mbx` 的三方冲突**：
     - 检查 [.cargo/config.toml](file:///E:/RUST_WORKSPACE/t3coder/.cargo/config.toml#L14-L21) 与 [packaging/desktop/build.py](file:///E:/RUST_WORKSPACE/t3coder/packaging/desktop/build.py#L86)：不再让 `build.py` 用不带先前标志的 `CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS` 粗暴覆写全局 `rustflags` 导致整棵依赖树缓存作废；
     - 评估移除 `desktop-release` alias 中阻塞 `mbx` 缓存的 `-Clink-arg=/lldltocache:...` 全局 target rustflags（因为拆好 `.rlib` crates 后，`mbx` 自身对 `.rlib` 的编译缓存 + `rust-lld` 默认多线程 ThinLTO 远比污染全 target `rustc` 命令行导致 `mbx` 报 `unmodeled-link-argument` 划算得多！）。
- **阶段验收**：
  - 执行 `mbx explain build --profile desktop-release -p ice-desktop`，确认所有外部依赖与内部 `.rlib` crates 零 `unmodeled-link-argument` 绕过；
  - 记录改动前后 `cargo build --profile desktop-release --timings` 基准耗时与二进制体积对比。

---

### 阶段一：极薄 `bin` 壳剥离 + 外置 `grammars` (`cdylib`) 与 `desktop-syntax`（救活 `mbx` 缓存 + 隔离 C/Wasmtime 巨兽）

本阶段改动风险极低（仅调整顶层入口与独立语法模块），却能直接解决 **`mbx` 对 7.58 万行代码无法缓存** 以及 **15 个 C 库 + Wasmtime/Cranelift 绑死主包** 两大顽疾。

- **实施内容**：
  1. **新建 `crates/grammars`（独立 `cdylib` 包，产物名保持 `ice_grammars`）**：
     - 将 [grammars.rs](file:///E:/RUST_WORKSPACE/t3coder/crates/desktop/src/grammars.rs)、[toml.scm](file:///E:/RUST_WORKSPACE/t3coder/crates/desktop/src/app/syntax/toml.scm) 及 15 个 `tree-sitter-*` C 依赖从 `crates/desktop` 彻底迁出。
     - 更新 [packaging/desktop/build.py](file:///E:/RUST_WORKSPACE/t3coder/packaging/desktop/build.py#L163-L167) 在打包时显式追加 `-p ice-grammars`，保证产出的 `ice_grammars.dll` / `libice_grammars.so` 路径与 ABI 100% 不变。
  2. **新建 `crates/desktop-syntax`（纯 `rlib`）**：
     - 迁入 [grammar_api.rs](file:///E:/RUST_WORKSPACE/t3coder/crates/desktop/src/grammar_api.rs)（供 `crates/grammars` 与 `crates/desktop-syntax` 共享 `#[repr(C)]` ABI 定义）及 `app/syntax.rs`、`app/syntax/{builtin, pack, tests}.rs`。
     - 将 `tree-sitter = { version = "0.27.2", features = ["wasm"] }` 封闭在此包内，并提供 Cargo feature `wasm-grammars`（默认开启以保持发行版行为一致，同时允许本地极致快速迭代时通过特性开关裁剪掉整个 Wasmtime/Cranelift 树）。
  3. **将 `crates/desktop` 拆分为「~120 行纯 `bin` 外壳 (`crates/desktop`)」+「纯 `rlib` 应用包 (`crates/desktop-app`)」**：
     - `crates/desktop` 仅保留 [main.rs](file:///E:/RUST_WORKSPACE/t3coder/crates/desktop/src/main.rs)、[build.rs](file:///E:/RUST_WORKSPACE/t3coder/crates/desktop/build.rs)（`embed_resource`）与 `ice-desktop.rc`，依赖 `ice`、`clap`、`velopack`、`rfd` 与 `ice-desktop-app`。
     - 其余桌面端模块暂整体迁入 `crates/desktop-app`（纯 `rlib`，无 `build.rs`，无特殊 link-arg），对外仅暴露 `run`、`check_grammars`、`cleanup_cli_on_uninstall` 三个入口函数。
- **阶段验收**：
  - `mbx analyze` 验证 `ice_desktop_app`（7.4 万行）已完全进入 `mbx` 可缓存的纯 `rlib` 模型，仅剩 ~120 行的 `ice_desktop` bin 带资源链接；
  - 验证 `ice-desktop --check-grammars`、内置代码预览高亮及 `.wasm` 扩展语言包安装/卸载测试全部通过；
  - 执行 `cargo fmt --all -- --check`、`cargo check --workspace`、`cargo clippy --workspace --all-targets` 及相关测试。

---

### 阶段二：下沉客户端数据契约（斩断 `ice-code-server` 串行依赖）+ 抽离 L0/L1 基础底座

本阶段为后续所有 UI 页面并行编译扫清障碍，把共享类型、国际化、OS 平台绑定与视觉动效原语抽成稳定的下层 Crates。

- **实施内容**：
  1. **下沉客户端共享 DTO 至 [crates/core](file:///E:/RUST_WORKSPACE/t3coder/crates/core/src/lib.rs)（包名 `ice`）**：
     - 梳理 `desktop` 中 60+ 处 `use ice_code_server::...`，将纯数据类型（不含服务端 SQLite / Actix / 进程实现的纯结构体、枚举与常量）：
       - Provider 元数据：`ProviderDriver`、`ProviderCatalog`、`ProviderCatalogs`、`InstanceEdit`、`MessageTarget`、`OutgoingMessage`、`HandoffDecision`、`LinkDecision`、`SecretAnswer`、`MAX_ATTACHMENTS`、`MAX_ATTACHMENT_BYTES`；
       - 工作区与编辑器值类型：`Editor`、`visualization::{Reference, PREFIX}`；
       - 用量与共享值类型：`usage::{Provider, Totals, Record, Speed, Snapshot, PriceTable, PriceOverride}`、`sharing::{Client, PairingLink, NetworkEndpoint, SCOPES, standard_scopes}`；
       迁入 `crates/core` 对应子模块，并在 `ice-code-server` 原路径 `pub use` 重导出（100% 保留服务端及现有外部调用者兼容性）。
  2. **新建 `crates/desktop-i18n`（5,568 行，零 `iced` 依赖）**：
     - 迁入 `app/i18n.rs` 及 `app/i18n/**`，使多语言词条库成为独立秒编底层包。
  3. **新建 `crates/desktop-platform`（~2,900 行，封闭 OS 原生与自动更新重依赖）**：
     - 迁入 `activation.rs`、`app/notifications/**`、`app/updater/**`、`app/updates.rs`、`app/accessibility.rs`、`app/windows/native.rs`，将 `windows`、`accesskit_windows`、`winreg`、`zbus`、`velopack`、`clipboard-win` 彻底与上层业务 UI 隔离。
  4. **充实 `crates/ui`（整合主题、动效引擎与通用控件，实施单态化下沉）**：
     - 将 `app/style/**`、`app/motion/**`、`app/scrolling/**`、`app/brand.rs`、`app/titlebar/**` 迁入 [crates/ui](file:///E:/RUST_WORKSPACE/t3coder/crates/ui/src/lib.rs)；
     - 导出统一具体化 `pub type Element<'a, Message> = iced::Element<'a, Message, iced::Theme, iced::Renderer>;`；
     - 对 `motion/widgets.rs` 与 `scrolling/smooth.rs` 中的泛型 `Widget` 执行**单态化下沉**（几何测量、裁剪与动画插值下沉到非泛型函数）。
- **阶段验收**：
  - `crates/desktop-i18n`、`crates/desktop-platform`、`crates/ui` 均可独立 `cargo check -p <pkg>` 与 `cargo test -p <pkg>`，且**完全不依赖 `ice-code-server`**；
  - 全工作区 `cargo check --workspace`、`cargo clippy --workspace --all-targets` 与现有桌面测试全绿。

---

### 阶段三：第一批高内聚业务域垂直拆 Crate（`settings` / `usage` / `terminal`）

参照 System76 `cosmic-settings` 的 `pages/*` 垂直分包模式，率先把边界最清晰、体量高达 **1.89 万行**的三大独立功能域从 `desktop-app` 中剥离。

- **实施内容**：
  1. **新建 `crates/desktop-settings`（原 `app/settings/**`，**13,694 行**）**：
     - 保持内部 12 个设置子模块结构不变，统一通过 `settings::Message` 与 `settings::Action`（如请求刷新 Provider、编辑实例、修改局域网共享、安装语言包、持久化用户配置）同宿主 `desktop-app` 交互，零 `ice-code-server` 依赖。
  2. **新建 `crates/desktop-usage`（原 `app/usage/**`，**3,022 行**）**：
     - 基于下沉至 `ice` 的 `usage` 数据模型独立编译渲染用量图表与价格设置，包含原有的 `usage/tests.rs` 单元测试（此后跑用量测试只需 `cargo test -p ice-desktop-usage`，2 秒跑完！）。
  3. **新建 `crates/desktop-terminal`（原 `app/workbench/terminal/**`，**2,168 行**）**：
     - 将 `alacritty_terminal` 依赖从主应用包彻底移除并封闭进此 crate；将原先对 `Session` 终端附着的调用抽象为轻量的异步读写通道/数据契约（`TerminalIo` / `TerminalAction`），同时兼容本地 PTY 与远端终端流。
- **阶段验收**：
  - `ice-desktop-settings`、`ice-desktop-usage`、`ice-desktop-terminal` 三个 crate 在编译图上与 `ice-code-server` 完全并行；
  - 修改聊天工作台代码时，上述 1.89 万行代码在 `desktop-release` 下 0 重编。

---

### 阶段四：工作台三大核心重视图垂直拆 Crate（`transcript` / `composer` / `panels`）

将剩余的工作台巨型 UI 子树拆分为三个职责清晰、可并行编译的视图 Crates，使顶层 `desktop-app` 彻底瘦身为精悍的编排骨架。

- **实施内容**：
  1. **新建 `crates/desktop-transcript`（原 `workbench/transcript/**` + `html_render/**` + `workbench/gallery/**`，约 **9,180 行**）**：
     - 封闭 `pulldown-cmark`、`scraper`、`resvg` 与 `ice-code-mcp`（`html_osr` / `preview`）依赖；
     - 承载对话消息流渲染、工具调用活动卡片、代码/Markdown 排版、内联 HTML 离屏交互卡片及全屏缩放弹窗、图片画廊。
  2. **新建 `crates/desktop-composer`（原 `workbench/composer/**`，**7,851 行**）**：
     - 承载底部与居中草稿态输入框、中文 IME 预编辑组件、`@`/`/` 技能与文件补全弹窗、模型选择器与交互式提问卡片（Questions）；通过 `composer::Action` 向上层提交发送消息或回答决策。
  3. **新建 `crates/desktop-panels`（原 `workbench/{sidebar, right_panel, details, picker, search}`，约 **13,196 行**）**：
     - 承载左侧项目/会话树侧栏、右侧面板（文件树与代码高亮预览、Git Diff、Pull Request、Side Chat）、顶部仓库/Agent 详情栏、工作区目录选择器与搜索框（如后续右栏继续膨胀，还可随时按同样模式将 `right_panel` 细拆为独立 crate）。
  4. **收敛 `crates/desktop-app`（约 **4,500 行**核心编排代码 + `interaction_tests.rs`）**：
     - 仅保留 `Desktop` 窗口守护进程、`Backend` / `Remote` 会话状态同步、`Workbench` 分栏骨架与 `DraftDock` 舞台过渡动画，以及将各 L2 子 Crate 的 `Action` 路由至 `Backend` 的胶水层。
- **阶段验收**：
  - 检查各 Crate 行数分布：最大的单个 UI Crate 不超过 ~1.37 万行，且 6 个 L2 业务 Crates 之间**零横向依赖**，在多核机器上 6 路并发编译；
  - 原 5,021 行 `interaction_tests.rs` 全量回归通过。

---

### 阶段五：打包流水线同步、编译耗时复验与全量工程门禁

- **实施内容**：
  1. 同步审查并更新所有发版与 CI 脚本：
     - [packaging/desktop/build.py](file:///E:/RUST_WORKSPACE/t3coder/packaging/desktop/build.py)
     - [scripts/package-windows.ps1](file:///E:/RUST_WORKSPACE/t3coder/scripts/package-windows.ps1)
     - `scripts/ci/{release.py, collect.py, smoke.py, velopack_desktop.py}`
     - `deny.toml`（核对新增内部 workspace 成员许可证与依赖检查规则）
  2. 产出重构前后对比实测报告（使用 `cargo build --profile desktop-release --timings` 与 `mbx stats` / `mbx analyze`）：
     - 冷编译（Clean / 无缓存）总墙钟耗时与 CPU 并行度曲线；
     - 单业务面板改动（如改一行 `desktop-composer` 或 `desktop-settings`）后的 `desktop-release` 增量重编 + 链接耗时；
     - 切换 Git 分支 / Worktree 后 `mbx` 缓存命中率。
  3. 全套质量门禁校验：
     - `cargo fmt --all -- --check`
     - `cargo check --workspace`
     - `cargo clippy --workspace --all-targets`
     - `cargo test --workspace`

---

## 5. 各阶段预期收益与风险控制总览

| 阶段 | 改动复杂度 | 核心解决的瓶颈 | 预期编译体验改善 | 关键风险控制手段 |
| :--- | :---: | :--- | :--- | :--- |
| **阶段零**（Profile & Flags） | 极低（仅改配置与脚本） | 缓解单 CGU 的并行瓶颈，保留已有编译参数 | 增加单 crate 内的并行度，固定日常构建参数 | 对比 `codegen-units = 16` + `panic = "abort"` 下的 `.exe` 体积变化；保留 `desktop-packaging` 供极致体积归档兜底 |
| **阶段一**（薄 Bin + Grammars/Syntax 外置） | 低 | 消除 7.57 万行代码上的 `unmodeled-link-argument`；剥离 15 个 C 库与 Wasmtime/Cranelift | 页面和宿主独立参与缓存，C 语法包可单独构建，Wasm 支持按需关闭 | 保持 `ice_grammars.dll` 导出符号 `ice_grammar_v1` 与 `#[repr(C)]` 内存布局零变更，用 `--check-grammars` 自动校验 |
| **阶段二**（DTO 下沉 + I18n/Platform/UI 底座） | 中 | 斩断 UI 层对 4.68 万行 `ice-code-server` 的编译等待链；收拢泛型动画 Widget 单态化开销 | 服务端与 UI 层实现并行编译；5.5k 行 i18n 与 Win32/D-Bus 平台层长期稳定驻留缓存 | 在 `ice-code-server` 原模块路径保留 `pub use` 重导出，确保服务端与测试零破坏平滑过渡 |
| **阶段三**（拆 Settings / Usage / Terminal） | 中 | 剥离 1.89 万行低频变动设置/用量页与 `alacritty_terminal` | 日常开发工作台时减少约 **25%** 的待编译与 LTO 代码量；单模块测试降至秒级 | 严格采用纯值 `Message` + `Action` 枚举契约，不引入额外运行时锁或跨线程副作用 |
| **阶段四 & 五**（拆 Transcript / Composer / Panels & 收尾） | 中高 | 彻底瓦解剩余巨石，形成 6 路互不依赖的并行 UI 业务 Crates + 4.5k 行薄编排层 | **单面板修改后的 `desktop-release` 增量构建预计从 20+ 分钟收敛至数十秒~1 分钟级**；日常 `cargo check -p <feature>` 秒级返回 | 按子域逐个搬迁、每迁完一个 crate 立即跑通 `interaction_tests.rs` 全量交互测试再进入下一个 |
