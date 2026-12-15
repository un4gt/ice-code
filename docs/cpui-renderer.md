# CPUI 实验渲染后端

在桌面端打开「设置 → 高级设置 → 渲染引擎」，选择「CPUI（实验性）」，退出应用后重新启动。在设置中搜索 `cpui` 也能找到这个选项。下拉框显示保存的偏好，说明文字显示当前窗口实际使用的引擎。

偏好保存在 `~/.config/ice/config.toml` 的 `[desktop]` 下，字段为 `render_engine`。默认值 `auto` 优先使用 WGPU，初始化失败时尝试 Tiny Skia。也可选择 `wgpu`、`tiny-skia` 或 `cpui`。如果所选合成器初始化失败，桌面端会尝试其余的非实验性引擎，方便重新打开设置。恢复设备默认设置会将此项重置为自动。

Tiny Skia 模式下，弹窗保留边框和背景遮罩，省略大面积阴影，避免 `iced_tiny_skia` 0.14.1 局部重绘时反复叠加阴影，导致面板变暗、出现亮块。

## 临时指定引擎

环境变量 `ICED_BACKEND` 优先于界面设置，不会更改已保存的偏好。要单独验证 CPUI 且禁用自动回退，可以在仓库根目录用 PowerShell 运行以下命令。

```powershell
cargo build --locked -p ice-grammars
$env:ICED_BACKEND = "cpui"
cargo run --locked -p ice-desktop
```

退出桌面端后，用 `Remove-Item Env:ICED_BACKEND` 清除环境变量，下次启动时将使用界面中保存的偏好。Linux 下可以只给本次启动设置环境变量。

```sh
cargo build --locked -p ice-grammars
ICED_BACKEND=cpui cargo run --locked -p ice-desktop
```

## 接入位置

- `vendor/iced_renderer` 基于 [iced_renderer 0.14.0](https://github.com/iced-rs/iced/tree/3997291f318a8bc06fa522f5579836fb3feb94df/renderer)，保留上游 MIT 许可，在 `fallback.rs` 中接入桌面端的引擎偏好和当前窗口的后端信息。工作区通过 Cargo 补丁让 iced、shadcn-iced 和项目组件使用同一渲染器类型。桌面端启用 `cpui` 特性，沿用原有的 Tiny Skia 离屏图表接口。
- `crates/iced-cpui` 实现 iced 的渲染器、窗口合成器和无窗口截图接口。它复用 [iced_tiny_skia](https://crates.io/crates/iced_tiny_skia) 的图层记录，并参考 iced 的 [vello-cpu-reloaded](https://github.com/iced-rs/iced/tree/55454b5bf32747785abd2c7acf87701aab517592/vello_cpu) 和 [vello_cpu-incremental](https://github.com/iced-rs/iced/tree/a9c2c8ec7425d42ebe5a40c9ffafe0f970ab07fd/vello_cpu) 分支。
- [cpui-render](https://github.com/DEEIX-AI/cpui/tree/f5bd4f271771a591ce4322b74d1f2c9c03414862/crates/cpui-render) 固定到 `dev` 的一次提交。CPUI 在离屏画布上绘制矩形、渐变、圆角、描边、阴影和纯色路径，并合成文字及图片。窗口通过 softbuffer 提交像素，截图从同一画布读取。

## 实验范围

iced 的 cosmic-text 和 Swash 继续负责文字排版与字形栅格化，以保持输入框、富文本、终端和图标字体的字形位置。SVG、旋转图片和含渐变或虚线的 Canvas 组由 Tiny Skia 栅格化。图片缩小时支持带透明度的面积采样，放大时使用 CPUI 的最近邻采样。自定义 GPU 着色器和三角网格没有软件实现。

当前每帧完整重绘并复制窗口像素，物理尺寸改变时重建离屏画布。比较性能时应使用相同构建配置、窗口尺寸、缩放比例和工作区。运行 `cargo test --locked -p iced-cpui` 可以检查圆角边框、分数缩放、图片和 Canvas 的颜色及裁剪。
