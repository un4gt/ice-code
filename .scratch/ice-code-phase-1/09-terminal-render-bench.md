# Iced 终端绘制基准

## 测试方法

- Windows 11，Intel Core i7-1165G7。用 release 构建 Iced 0.14 的渲染后端，分别执行 Tiny Skia 与 Iris Xe 上的 WGPU Vulkan。48 组用例各预热 20 帧，再记录 100 帧。 [基准入口](/D:/temp/ice-terminal-render-bench-024dba27/src/main.rs) · [离屏后端](/D:/temp/ice-terminal-render-bench-024dba27/src/surface.rs)
- 视口为 120×36（960×648）和 200×60（1600×1080），100% 缩放。内容为合成 ASCII 日志，每行有五个颜色片段。单行场景每帧变更末行，整屏场景每帧变更全部行。 [网格数据](/D:/temp/ice-terminal-render-bench-024dba27/src/workload.rs)
- Canvas 逐格路径每帧重新生成字形命令。Canvas 合并样式把所有行画到同一个 Frame。Canvas 行缓存合并连续样式，并失效变化行的 `geometry::Cache`。Widget 直绘缓存每行的段落，通过 `fill_quad` 和 `fill_paragraph` 提交。各组在相同的视口和后端上绘制。 [Canvas 绘制](https://docs.rs/crate/iced_widget/0.14.2/source/src/canvas.rs) · [几何缓存](https://docs.rs/iced_graphics/0.14.0/iced_graphics/geometry/struct.Cache.html) · [直绘接口](https://docs.rs/iced_core/0.14.0/iced_core/text/trait.Renderer.html)
- 计时从记录绘制命令开始，到 Tiny Skia 写完复用的像素缓冲区或 WGPU 的纹理提交完成为止。屏幕样本在计时后验证首尾两行有字形。表中的耗时覆盖终端视口。完整应用的事件、布局、IME、PTY 解析和窗口呈现属于集成验收。 [Tiny Skia draw](https://docs.rs/iced_tiny_skia/0.14.1/iced_tiny_skia/struct.Renderer.html#method.draw) · [WGPU present](https://docs.rs/iced_wgpu/0.14.0/iced_wgpu/struct.Renderer.html#method.present)

## 测量结果

下表为完整视口光栅化的 p95，单位 ms。单行和整屏是每帧变化的范围。

| 后端 | 网格 | 内容更新 | Canvas 逐格 | Canvas 合并样式 | Canvas 行缓存 | Widget 直绘 |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| WGPU | 120×36 | 单行 | 2.64 | 1.53 | 1.41 | 1.54 |
| WGPU | 120×36 | 整屏 | 2.27 | 3.15 | 4.61 | 3.14 |
| WGPU | 200×60 | 单行 | 4.85 | 2.20 | 1.74 | 2.24 |
| WGPU | 200×60 | 整屏 | 5.04 | 6.95 | 11.29 | 6.63 |
| Tiny Skia | 120×36 | 单行 | 113.86 | 29.89 | 34.69 | 26.47 |
| Tiny Skia | 120×36 | 整屏 | 119.16 | 32.33 | 60.27 | 35.01 |
| Tiny Skia | 200×60 | 单行 | 1157.49 | 81.77 | 95.41 | 51.52 |
| Tiny Skia | 200×60 | 整屏 | 854.25 | 146.80 | 117.45 | 71.64 |

Tiny Skia 单独测试了只提交末行的脏矩形，且在采样结束后验证了部分绘制与完整绘制的像素一致。

| 网格 | Canvas 行缓存 | Canvas 行级 clip bounds | Canvas 独立行层 | Widget 直绘 |
| --- | ---: | ---: | ---: | ---: |
| 120×36 | 24.95 | 25.17 | 0.99 | 0.80 |
| 200×60 | 73.85 | 58.28 | 1.93 | 1.02 |

- WGPU 适合需要持续更新的终端。行缓存对局部更新有效，整屏变化时 Canvas 合并样式和 Widget 直绘在 200×60 分别为 6.95 ms 与 6.63 ms。逐格路径在此 ASCII 负载的一些 WGPU 场景也很快，其 Tiny Skia 开销仍高。
- Tiny Skia 需要让 damage 和绘制层对齐。Canvas 缓存行限制自身 clip bounds 后仍要遍历共享层。每行独立 Iced layer 后，`Renderer::draw` 能跳过与末行无交集的层。Widget 直绘也在两种尺寸上获得约 1 ms 的单行开销。完整视口频繁变化仍明显更慢。 [Tiny Skia 光栅化](https://docs.rs/crate/iced_tiny_skia/0.14.1/source/src/lib.rs)

全部样本的统计量与验证路径见 [CSV](/D:/temp/ice-terminal-render-bench-024dba27/results.csv)。这是一次合成 ASCII 网格基准，终端集成后应测实际字体、CJK、DPI、窗口呈现与 PTY 输出突发。

## 绕开 Canvas 的接入方式

| 方式 | 如何接入 | 适用情况 |
| --- | --- | --- |
| 自定义 Iced `Widget` + 直接绘制 | 从终端读取可见行，按颜色和样式缓存段落。用 Iced renderer 画背景、文字、选区和光标。在 Widget 层处理焦点、键鼠和 IME。 | 可复用 Iced 自带的 WGPU 与 Tiny Skia 渲染。网格、输入、焦点和变化行可以由同一个控件管理。 [Widget trait](https://docs.rs/iced_core/0.14.0/iced_core/widget/trait.Widget.html) · [Iced IME](https://docs.rs/iced_core/0.14.0/iced_core/struct.Shell.html#method.request_input_method) |
| Iced `Shader` + 自定义 WGPU primitive | 把 cell 或 glyph 数据放进 GPU 缓冲区，复用 glyph atlas，在 Iced 的渲染流程里提交背景和文字。变化行可对应局部缓冲区上传。 | 适合大网格、频繁全屏刷新的场景。需实现 GPU 资源、字体回退与裁剪，Tiny Skia 需要对应的绘制路径。 [Shader Program](https://docs.rs/iced_widget/0.14.2/iced_widget/shader/trait.Program.html) · [WGPU Primitive](https://docs.rs/iced_wgpu/0.14.0/iced_wgpu/primitive/trait.Primitive.html) |
| 外部渲染器生成 Image | 用外部渲染器产出 RGBA，再交给 Iced Image。Rio 可以参考 `selectl-vision` 的 display list 和像素输出。尺寸较大时要计入每次拷贝和纹理上传。 | 适合快速验证画面，仍由 Iced 处理输入、焦点和缩放。 [Image handle](https://docs.rs/iced_core/0.14.0/iced_core/image/enum.Handle.html#method.from_rgba) · [selectl-vision Canvas](https://docs.rs/selectl-vision/0.1.0/selectl_vision/struct.Canvas.html) |

这些绘制路径接收同一种信息，即可见行的 glyph、样式、光标和变化范围。Rio VT 可从 `Crosswords::damage`、网格和选区取数据，libghostty-vt 提供 render state 与行、cell 迭代器。选择 VT 内核与选择绘制路径可以分别验证。用户输入仍走已有的共用 PTY 服务设计。 [Rio 网格](https://docs.rs/crate/rio-vt/0.5.32/source/src/crosswords/mod.rs) · [Ghostty render state](../../refrence/t3code/native/libghostty-vt/include/ghostty/vt/render.h#L27) · [共用服务设计](./09-terminal-research.md#共用-service-和-web-接线)

桌面首版建议采用自定义 Iced Widget 与逐行段落缓存。WGPU 在大网格整屏变化时有足够余量，Tiny Skia 也能通过局部 damage 支持日常输入，Widget 的事件接口可以把焦点、IME 和选择放在终端视口内部。若实际全屏 TUI 或多 pane 验收触及预算，再评估自定义 WGPU primitive。
