# COSMIC Terminal 与 iced_term 的绘制实测

2026-11-25 在 Windows 11 的 Ubuntu 24.04.4 WSL2 上运行。机器为 Core i7-1165G7（4 核 8 线程）和 Intel Iris Xe，Windows 图形驱动 32.0.101.6967。两套上游用 Rust 1.97.1 构建 release，测量合计 15,744 帧。 [COSMIC Terminal 92b3fb5](https://github.com/pop-os/cosmic-term/commit/92b3fb5451e28d27059c2adc5379b6aee420b8c9) · [kemokempo/iced_term 65bd002](https://github.com/kemokempo/iced_term/commit/65bd002349f0e307bb69b8feea142cfef3bf58c6)

## 测试方法

- 基准通过各自的 Alacritty 解析器注入同一批 ANSI 数据，直接调用上游 `TerminalBox` 和 `TerminalView` 的布局及绘制。COSMIC 走 `fill_raw`，`iced_term` 走 Canvas 几何缓存。测试副本添加了入口和输入钩子。构建后的依赖版本和上游锁文件一致。 [COSMIC 接入](/D:/temp/ice-terminal-upstream-bench-20261125/cosmic_bench.rs) · [iced_term 接入](/D:/temp/ice-terminal-upstream-bench-20261125/iced_bench.rs) · [源码校验](/D:/temp/ice-terminal-upstream-bench-20261125/verify_sources.py)
- 每一帧由同样的彩色文本构造。比较末行改写、向上滚动一行后追加日志、ASCII 整屏改写、中英混合整屏改写。两边用 14 px 的 DejaVu Sans Mono、20 px 行高和 100% 缩放。列宽由各 Widget 测量，所以 120×36 下的像素尺寸分别是 1020×720 与 960×720，200×60 下是 1694×1200 与 1600×1200。每组都通过网格尺寸检查和首尾区域的字形像素校验。 [负载与检查](/D:/temp/ice-terminal-upstream-bench-20261125/bench_common.rs)
- 单帧计时覆盖 VT 解析、Widget 同步与绘制命令生成，以及纹理提交并等待完成或软件光栅化。Tiny Skia 每次绘制整个视口。计时点在同一进程内，真实 Shell 的 PTY 传输、输入设备、窗口合成和 VSync 的耗时另计。 [计时入口](/D:/temp/ice-terminal-upstream-bench-20261125/bench_common.rs) · [渲染后端](/D:/temp/ice-terminal-upstream-bench-20261125/bench_render.rs)
- Iris Xe 使用 WGPU 的 OpenGL ES 3.0 路径，由 Mesa 25.2.8 的 D3D12 驱动执行。WSL 的桌面 OpenGL 4.1 在初始化 Iced 渐变管线时报告 `unpackHalf2x16` 不受支持，本次通过 `MESA_GL_VERSION_OVERRIDE=2.1` 让 EGL 选用 GLES。Vulkan 样本显式使用 CPU 上的 llvmpipe。两个 WGPU 后端各跑三轮，每轮每组预热 35 帧并记录 160 帧，第二轮反转程序顺序。Tiny Skia 每组预热 12 帧并记录 48 帧。 [Iris Xe 日志](/D:/temp/ice-terminal-upstream-bench-20261125/iris-xe-measure.log) · [Vulkan 日志](/D:/temp/ice-terminal-upstream-bench-20261125/vulkan-measure.log) · [Tiny Skia 日志](/D:/temp/ice-terminal-upstream-bench-20261125/tiny-skia-measure.log)

## Iris Xe 硬件加速

下表为从 ANSI 输入到离屏渲染完成的 p50 与 p95，单位 ms。

| 网格 | 负载 | COSMIC p50 / p95 | iced_term p50 / p95 |
| --- | --- | ---: | ---: |
| 120×36 | 单行改写 | 2.66 / 3.02 | 4.07 / 4.80 |
| 120×36 | 连续滚动 | 3.36 / 3.85 | 3.80 / 4.56 |
| 120×36 | ASCII 整屏 | 3.45 / 4.13 | 3.19 / 3.97 |
| 120×36 | 中英混合整屏 | 3.87 / 4.37 | 2.93 / 3.42 |
| 200×60 | 单行改写 | 4.91 / 5.57 | 6.56 / 7.50 |
| 200×60 | 连续滚动 | 6.51 / 7.07 | 6.75 / 7.87 |
| 200×60 | ASCII 整屏 | 6.67 / 7.32 | 6.12 / 7.27 |
| 200×60 | 中英混合整屏 | 7.77 / 8.53 | 5.57 / 6.22 |

200×60 下，COSMIC 的单行改写 p95 比 `iced_term` 低约 26%，连续滚动低约 10%。ASCII 整屏的 p95 都在 7.3 ms 左右。中英混合整屏时，`iced_term` 的 p95 低约 27%。三轮里中英混合整屏的 p95 范围分别为 COSMIC 8.28–10.98 ms 和 `iced_term` 6.06–6.29 ms。

下面按阶段列出 200×60 下的 p50，单位 ms。Widget 阶段包括同步、排版和生成绘制命令。渲染阶段从接收这些命令直到离屏纹理完成。

| 200×60 负载 | COSMIC Widget 准备 | iced_term Widget 准备 | COSMIC 渲染阶段 | iced_term 渲染阶段 |
| --- | ---: | ---: | ---: | ---: |
| 单行改写 | 1.48 | 1.96 | 3.41 | 4.58 |
| 连续滚动 | 2.97 | 1.98 | 3.54 | 4.76 |
| ASCII 整屏 | 2.96 | 1.09 | 3.55 | 4.89 |
| 中英混合整屏 | 4.10 | 0.94 | 3.51 | 4.46 |

## WGPU Vulkan 软件渲染

Vulkan 使用 llvmpipe。单位仍为 ms。

| 网格 | 负载 | COSMIC p50 / p95 | iced_term p50 / p95 |
| --- | --- | ---: | ---: |
| 120×36 | 单行改写 | 6.36 / 7.01 | 8.33 / 9.56 |
| 120×36 | 连续滚动 | 7.16 / 9.23 | 8.26 / 9.21 |
| 120×36 | ASCII 整屏 | 7.07 / 7.83 | 7.94 / 9.24 |
| 120×36 | 中英混合整屏 | 7.61 / 9.26 | 7.75 / 9.31 |
| 200×60 | 单行改写 | 16.21 / 21.60 | 17.63 / 19.98 |
| 200×60 | 连续滚动 | 18.07 / 27.42 | 17.66 / 20.27 |
| 200×60 | ASCII 整屏 | 17.87 / 23.22 | 16.95 / 19.52 |
| 200×60 | 中英混合整屏 | 19.03 / 21.90 | 17.60 / 29.25 |

200×60 的中英混合整屏中，`iced_term` 三轮 p95 从 19.73 到 35.19 ms，COSMIC 从 20.11 到 23.02 ms。这个负载的中位数和尾部耗时呈现不同的排序。

## Tiny Skia 全视口绘制

| 网格 | 负载 | COSMIC p50 / p95 | iced_term p50 / p95 |
| --- | --- | ---: | ---: |
| 120×36 | 单行改写 | 10.14 / 19.28 | 106.14 / 126.24 |
| 120×36 | ASCII 整屏 | 8.52 / 9.13 | 107.58 / 122.27 |
| 200×60 | 单行改写 | 22.09 / 30.30 | 970.00 / 1312.90 |
| 200×60 | ASCII 整屏 | 23.57 / 28.47 | 991.09 / 1287.84 |

200×60 下，`iced_term` 的 p95 是 COSMIC 的约 43 至 45 倍。单行改写时，渲染阶段的中位数为 COSMIC 20.29 ms、`iced_term` 968.02 ms，耗时差集中在软件光栅化。

## 数据与复跑

[逐帧数据](/D:/temp/ice-terminal-upstream-bench-20261125/frames.csv) · [各阶段统计](/D:/temp/ice-terminal-upstream-bench-20261125/summary.csv) · [图表](/D:/temp/ice-terminal-upstream-bench-20261125/comparison.html) · [复跑脚本](/D:/temp/ice-terminal-upstream-bench-20261125/reproduce.sh) · [测试驱动](/D:/temp/ice-terminal-upstream-bench-20261125/measure.py) · [统计脚本](/D:/temp/ice-terminal-upstream-bench-20261125/summarize.py)

复跑脚本从同目录的两份固定提交源码归档构建上游副本。Ubuntu 需要可用的 C 工具链和 COSMIC 的 Linux 编译依赖，包括 `libxkbcommon-dev`。原始结果以各组帧耗时的中位数和最近秩 p95 统计。

```bash
bash /mnt/d/temp/ice-terminal-upstream-bench-20261125/reproduce.sh
```
