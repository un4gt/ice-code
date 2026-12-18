# Iced 组件独立发布计划

2026-12-18 · 提案，尚未发布

建议先在现有 Cargo workspace 内抽出一套可独立使用的 Tree-sitter 高亮接口，用 Desktop 的文件预览和聊天代码块验证。两个入口都能通过公共 API 工作后，再决定是否单独发布代码块组件。下列 crate 名称均为暂定名，尚未确认 crates.io 上的名称是否可用。

## 候选组件

| 建议顺序 | 暂定名称 | 对外提供的能力 | 现有代码与待解决的问题 |
| --- | --- | --- | --- |
| 1 | `iced-tree-sitter` | 提供 Iced 编辑器和只读文本共用的高亮结果，支持调用方选择语言、查询和配色 | [desktop-syntax](../crates/desktop-syntax/src/lib.rs) 已供两个入口复用。需要解除对 IceCode 安装目录、内部 HTTP 客户端和语法库 ABI 的强制依赖。 |
| 2 | `iced-code-block` | 显示语言标签、高亮、复制、换行和滚动，允许调用方自定义样式和事件 | [code.rs](../crates/desktop-transcript/src/transcript/code.rs) 与 [prose.rs](../crates/desktop-transcript/src/transcript/prose.rs) 仍使用会话消息、选择状态和应用主题。 |
| 3 | `iced-mermaid` | 在 Iced 中用 merman 渲染 Mermaid 图，支持切回源码和渲染失败时回退 | [mermaid.rs](../crates/desktop-transcript/src/transcript/mermaid.rs) 需要和聊天图库、消息路由分离。沿用现有布局功能，不引入 ELK。 |
| 4 | `iced-cpui` | 为 Iced 提供 CPU 渲染后端 | [现有 crate](../crates/iced-cpui/Cargo.toml) 设有 `publish = false`，依赖指定 Git 提交的 `cpui-render`。需先解决依赖来源，并验证在未修改的上游 Iced 中如何接入。见 [CPUI 说明](cpui-renderer.md)。 |

## 高亮目前放在哪里

Iced 0.14 的[内置高亮器](https://docs.rs/iced_highlighter/0.14.0/src/iced_highlighter/lib.rs.html)通过 two-face 使用 Syntect。Desktop 复用了 Iced 的高亮接口，语法解析和查询由 Tree-sitter 完成。此前聊天代码块走 shadcn 的轻量着色器，导致文件预览里能高亮的 C++ 在消息里显示为单色。

| 环节 | 代码入口 | 目前的职责 |
| --- | --- | --- |
| 语言识别 | [builtin.rs](../crates/desktop-syntax/src/builtin.rs) 和 [lib.rs](../crates/desktop-syntax/src/lib.rs) | 按文件名、扩展名或 Markdown 围栏标签匹配语言。`cpp`、`C++`、`cxx`、`hpp` 等共用 C++ 语法。 |
| 原生语法 | [grammars](../crates/grammars/src/lib.rs) 和 [grammar-api](../crates/grammar-api/src/lib.rs) | 将 14 种内置语言和查询编入动态库，另有 Markdown 行内语法。通过 `ice_grammar_v1` 读取语法和查询。Windows 下随应用分发 `ice_grammars.dll`。 |
| 可选语言包 | [pack.rs](../crates/desktop-syntax/src/pack.rs) | `wasm-grammars` 控制语法包的下载、校验、安装和加载。 |
| 解析与配色 | [desktop-syntax/src/lib.rs](../crates/desktop-syntax/src/lib.rs) | `highlight` 和 `highlight_fence` 共用文档解析，生成按行组织的 UTF-8 字节范围和标记。由 `EditorHighlighter` 按主题提供颜色。 |
| 文件预览 | [files.rs](../crates/desktop-panels/src/files.rs) | 通过 Iced `text_editor.highlight_with` 消费高亮结果。 |
| 聊天代码块 | [prose.rs](../crates/desktop-transcript/src/transcript/prose.rs) 和 [code.rs](../crates/desktop-transcript/src/transcript/code.rs) | 处理流式围栏、可见性、后台解析和缓存。绘制与选区使用同一组文本片段，避免复制时引入软换行。 |

当前聊天入口最多并发解析 2 个代码块，最多缓存 64 项，按文本及样式片段估算的缓存预算为 8 MiB。单块源码超过 256 KiB、语法不可用或结果超出预算时回退到原代码展示。流式消息末尾的围栏闭合后再启动解析。这些值属于 Desktop 的资源策略，公共高亮 API 应允许宿主自行安排任务和缓存。

## 第一阶段的接口边界

- **公共库** 接受源码和语言配置，提供高亮范围、主题映射及 Iced `Highlighter` 适配。调用方能够使用自定义语法、查询和配色，也能直接消费只读文本的高亮范围。保留错误原因，交给宿主决定如何回退。
- **语言选择** 允许按 Cargo feature 启用常用语法，也允许宿主传入语法。记录每种语法实际需要的原生构建工具和依赖。C++ 当前会合并 C 和 C++ 的查询，拆分 feature 时需要保留这一行为。
- **宿主应用** 继续管理本地目录、动态库加载、可选 WASM 语法包安装、网络访问、并发、缓存和聊天交互。公共库默认不要求安装 IceCode、分发专用 DLL、启动 Tokio 或使用 shadcn。
- **下游验证** 用一个独立于本仓库的最小 Iced 工程，同时展示编辑器和只读代码块。验证它无需仓库根目录的 `[patch.crates-io]` 即可编译和运行。

以下是期望的依赖写法，仅用于讨论 feature 设计。版本号、包名和 feature 均未发布。

```toml
[dependencies]
iced-tree-sitter = { version = "0.1", default-features = false, features = ["cpp", "rust", "python"] }
```

## 发布前检查

在仓库根目录执行以下本地检查可复现当前打包问题。该命令不会上传 crate。

```sh
cargo package --offline --locked --allow-dirty -p ice-desktop-syntax
```

2026-12-18 的检查在验证清单时停止。[Cargo.toml](../crates/desktop-syntax/Cargo.toml) 中可选依赖 `ice` 只声明了本地路径，缺少版本要求。`ice-grammar-api` 也只有路径。即使关闭默认 feature，Cargo 仍会检查发布清单里的可选依赖。详见 [Cargo 对多来源依赖的说明](https://doc.rust-lang.org/cargo/reference/specifying-dependencies.html#multiple-locations)。

- [ ] 确认包名、版本策略、维护者和授权范围，核对语法及查询文件的许可与署名。补充 crate 的许可证、描述、仓库地址、README 和最小示例。
- [ ] 将应用专用依赖留在宿主侧。公共库保留的依赖需有 crates.io 可解析的版本，并检查默认 feature 和传递依赖。
- [ ] 验证最小配置、单语言及多语言组合。检查中文、空行、跨行字符串、嵌套模板、Markdown 内嵌语言和未知标签的回退行为。
- [ ] 对照文件预览和聊天入口检查浅色、深色、长行、拖选与复制。对比引入前后的编译时间、包体积和内存占用。
- [ ] 在干净工程中验证打包产物，执行 `cargo package` 和 `cargo publish --dry-run`，检查包内文件和示例。实际发布另行决定。

## Desktop 与 Web 的对照样例

两端可以用下面的代码块核对用户看到的效果。Desktop 使用 Tree-sitter，Web 延续现有前端技术栈，Mermaid 继续使用 Pele。具体色值和解析器可以不同。

```cpp
template <CheckPayload... Ts>
struct CheckBundle final {
    QString batchId;
    std::tuple<std::optional<CheckRecord<Ts>>...> parts;

    // 编译期展开遍历所有已有子项
    template <typename Fn>
    void forEachPresent(Fn&& fn) const;
};
```

1. 分别用 `cpp`、`C++`、`cxx`、`hpp` 作为围栏标签，检查关键字、类型和中文注释在浅色与深色主题下是否可辨。
2. 在窄窗口切换换行，确认长行可以完整阅读。用复制按钮和双向拖选复制，核对缩进、空行和中文，不应把视觉换行写入剪贴板。
3. 分段追加消息直到围栏闭合，检查源码始终可读，闭合后出现高亮。滚出视口再返回，检查重复解析和缓存失效。
4. 使用未知语言及无法渲染的 Mermaid 示例，确认仍能查看并复制源码。记录平台、版本、复现步骤和实际结果，分别跟踪两端的差异。
