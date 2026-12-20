# Mist 正文绘制

Windows 的 Mist 聊天正文使用两项调整。汉字在原始横向落点与左右各 0.25 个物理像素之间选择竖边对比度最高的位置。灰度蒙版按前景亮度校正，浅色混合 25%，深色混合 8%。这两个百分比表示校正结果在最终覆盖率中的占比。

正文组件在绘制期间标记段落。iced 先记录段落，再交给后端绘制，因而用本帧的弱引用识别原始排版缓冲区。段落内容、换行、命中测试和选区仍由 iced 处理。独立颜色的文字、行内代码和其他控件不参与校正。

三个后端均使用完整的 cosmic-text 字形缓存键计算落点。只缓存分数，每个缓存最多保留 16,384 项。修改字体、字号或字重会使用不同的键。软件渲染在预乘颜色前调整覆盖率，缓存键包含校正档位。WGPU 保留原始纹理，在普通蒙版的片元着色器中应用相同曲线。彩色字形沿用原路径。

## 维护

- `vendor/iced_renderer` 在记录段落时传递本帧的样式。
- `vendor/cryoglyph` 基于 [0.1.0](https://github.com/iced-rs/cryoglyph/tree/bb8f59f9f075267f44448e271c867b1278bfd849)，在图集查找前选择落点，借用内容类型字段的空闲字节传递强度。
- `vendor/iced_tiny_skia` 基于 [0.14.1](https://github.com/iced-rs/iced/tree/0ecf60664df7b8ac7d7aef5f7279d5323027f693/tiny_skia)，与 `crates/iced-cpui` 共用软件处理函数。
- 校正曲线来自 [Windows Terminal](https://github.com/microsoft/terminal/blob/1283c0f5b99a2961673249fa77c6b986efb5086c/src/renderer/atlas/dwrite.hlsl)，参照 [GPUI 灰度着色器](https://github.com/zed-industries/gpui/blob/ae352876787d0f3ec39592b7ba8fc6186eb4700e/crates/gpui_renderer_d3d11/src/shaders.hlsl#L1303-L1378)。固定使用预览时的 Gamma 1.8 和灰度增强 1.0。更新时需同步核对 Rust 与 WGSL 两处公式。
