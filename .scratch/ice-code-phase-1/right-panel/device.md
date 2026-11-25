# Ice Desktop 右侧 Device 调研

调研基线为 `refrence/t3code` 的 `024dba275d9e5ade1b29a0a240c5f8661cdbdb51`，及 Ice 工作区 `36d20a4d5a151020c205fec523f8d0fee0eb79be` 上正在开发的右侧面板。T3 Code 引用行号对应干净检出的提交，Ice 入口引用对应调研时的工作树。结论来自源码与官方资料，Windows、Linux、macOS 均待实际工具链验证。

## T3 Code 的 Device

### 入口、设备与主机

- 右侧空白页和顶栏加号都有 `Device`，快捷键为 `M`。入口依赖活动线程，未完成引导或 Device 支持关闭时打开设置向导，完成后在该线程打开 surface。面板按环境订阅状态，按线程及 `hostId + deviceId` 选会话。发现列表用 `Open` 打开运行中的设备，用 `Start` 启动关闭的模拟器。 [空白页入口][t3-launcher] · [加号入口][t3-add] · [打开入口][t3-entry] · [设备面板][t3-panel] · [发现列表][t3-list-ui]
- 本机设备包括 Xcode 的 **iOS Simulator**、已创建的 **Android AVD**、当前运行的 **Android Emulator**，以及主机 ADB 已接入且处于 `device` 状态的 **Android 真机**。面板把 Android 分组标题写成 `Android Emulators`，但服务保留 `physical`，底层 Hub 明确列出已连接的真机。AVD 名和启动后的 ADB serial 可能不同。iOS 发现走 CoreSimulator/simctl，本机源码路径覆盖 iOS 虚拟设备。 [设备契约][t3-contract] · [ADB 发现回退][t3-adb-list] · [关闭的 AVD][t3-avd-list] · [Expo Hub 实际设备类别][expo-list] · [iOS 枚举][expo-ios]
- `local` 指**运行该环境 T3 Code Server 的机器**。本机 iOS 的预检要求 macOS 与 `xcrun`，真正枚举还需可用的 Xcode Simulator runtime。Android 预检同时要求 SDK 根、`adb`、`emulator` 和最新 `avdmanager`，Windows 有独立的文件名与路径处理。即使只看真机，这一版 T3 Code 的本机 Android 入口仍经过完整 SDK 预检。环境启用支持后服务可准备固定版本的 `expo-device-hub`，用 Node 启动在回环地址并检查 `/readyz`。Agent 自动化另有开关和 `agent-device` daemon。 [本机工具探测][t3-local] · [回环 Hub][t3-hub-spawn] · [Hub 准备][t3-hub-ready] · [Agent 开关][t3-agent] · [工具版本][t3-versions] · [Apple Simulator 官方文档][apple-sim]
- **SSH 主机**当前要求 macOS 或 Linux，需服务所在机器能非交互登录、校验主机密钥，远端非交互环境有 Node 22.12+、npm 和相应设备工具。Windows 上可通过运行在该 Windows 机器的环境服务使用其本机 Android 能力。SSH 模式转发远端 Hub 到服务器回环端口，设备工具仍在远端运行。**Expo EAS Simulators** 是凭证和付费账户下的云会话。**Simlock** 是可选的 Alpha 来源，用网关 agent token 租用设备，能力取决于网关目录与 lease。 [SSH 平台限制][t3-ssh-win] · [SSH 认证][t3-ssh-auth] · [远端预检][t3-ssh-probe] · [转发与健康检查][t3-ssh-forward] · [EAS 与 Simlock 契约][t3-cloud-contract] · [远程来源注册][t3-sources] · [租约释放][t3-simlock]
- Web 和移动端是已连接环境的客户端。Web 按 `environmentId` 获取 Hub 访问参数，再带上 `hostId`。移动端从该环境读取线程已有会话，将画面与输入接到 WebView。服务端代理只放行列明的 HTTP/WS 路径，分别检查读与操作权限，消费访问票据后转发，凭证失效会中断代理。默认 Android WS 同时传画面与输入，该路径要求操作权限。能在 Windows、Linux 或移动客户端看到远端 iOS 画面，与本机能否运行 iOS Simulator 是两个独立的能力。 [Web 访问参数][t3-web-access] · [移动端选会话][t3-mobile-sessions] · [移动端 WebView][t3-mobile-view] · [代理鉴权][t3-proxy] · [票据与转发][t3-proxy-ticket]

### 连接、画面与释放

- 打开设备时先校验目标主机的平台能力、刷新并按主机和设备 ID 找设备。未运行的目标默认启动，重新枚举后用实际设备 ID 建立线程会话。已运行的 iOS Simulator 会通过 serve-sim 的 `grid/api/start` 附加画面 helper，Android 的附加在客户端连流时完成。T3 Code 在打开普通非真机 Android 时会验证主机上的 FFmpeg 是否有 `libx264`，可通过 `SERVE_EMU_FFMPEG` 指定可执行文件。真机及自带上游路由的云主机跳过这项特定探测。 [打开与编码预检][t3-open] · [启动、附加与发布][t3-open-session] · [iOS 附加][t3-attach] · [Android 连流][expo-attach]
- 此版本锁定 `expo-device-hub 0.26.1`。Hub 默认用 Emulator gRPC 取画面并在主机编码 H.264。serve-emu 自己的独立 CLI 默认用 scrcpy，两处默认值有差异。Android 真机的可用源是 scrcpy，设备侧编码，经 ADB 隧道传输。Emulator 也可选择 scrcpy。T3 Android 客户端通常经 serve-emu WebSocket 收 H.264 并用 WebCodecs 解码，遇到 WebRTC 主机则协商视频，另开输入 socket。iOS 经 serve-sim HTTP AVCC 流解码到 Canvas，普通 serve-sim 路径可降级 MJPEG 或切换 WebRTC，输入走独立 helper WebSocket。Simlock 以 serve-sim 兼容路径接入。 [T3 工具版本][t3-versions] · [Hub 默认值][expo-default] · [serve-emu 画面与输入][expo-stream-doc] · [真机源限制][expo-physical] · [T3 选择传输][t3-stream-select] · [iOS 降级][t3-ios-fallback] · [Simlock 路由标记][t3-stream-workspace]
- 画面与控制有独立状态。Web 按实际视口归一化指针，处理抬起或捕获丢失。Android 发送触控、键盘、文本、Back、Home 等，iOS 用带类型的触控、HID 键及设备控制消息，存有旋转时的坐标转换。首帧、输入连接、解码错误和重试分别更新，服务失联时可以保留画面但禁用输入。 [指针坐标][t3-pointer] · [画面会话状态][t3-view-session] · [Android / iOS 输入协议][t3-input] · [系统键与旋转][t3-buttons]
- **关标签或隐藏面板**释放该视图的播放订阅，播放器停止时清理 WS、HTTP 读取、解码器、WebRTC 和重试；线程的服务端会话可以继续留存。**服务端 close** 可释放指定线程的会话和关联的 agent claim。**Power off** 通过 `close(shutdown: true)` 关闭目标，并清理其他线程对同一目标的会话。远端 SSH 暂时失联时，服务端返回重连后重试，保留未确认的远端状态。 [显示订阅][t3-view-subscription] · [视图清理][t3-view-stop] · [关标签与关机][t3-panel-close] · [通用关标签][t3-tab-close] · [服务端释放与关机][t3-close]

## Ice 的实现选择

Ice 的 Device 入口只有图标与 `M`，菜单和空白页共用同一置灰项。当前桌面用 Iced `0.14.0`，Windows/Linux 依赖已启用 `image`、`wgpu` 和 `tiny-skia`。首个范围定为 Windows 和 Linux 的本机 Android，macOS 待实测。选中远程环境时显示该版本的本机范围，远程环境下的设备列表留待远端有明确的设备契约时接入。 [Ice 右侧面板][ice-entry] · [Iced 依赖][ice-iced] · [Ice 右侧计划][ice-plan]

| 方案 | 属性与采用条件 |
| --- | --- |
| ADB + Android Emulator | ADB 属于官方 Platform-Tools，适合枚举、按明确 serial 定位、抓 PNG 和基本输入。AVD 可在 Android Studio 预建并启动。管理 AVD 时可读取 `emulator -list-avds`，按名称启动并等待同一 AVD 的 serial 及画面就绪。当前官方文档也列出新的 `android emulator` 管理命令，接入启停时再按目标 SDK 版本选接口。Windows 验证 WHPX，Linux 验证 KVM 和当前用户权限。 [ADB 官方手册][android-adb] · [模拟器命令][android-emulator] · [硬件加速][android-accel] |
| ADB 单帧 + Iced `Image` | 通过 `adb -s <serial> exec-out screencap -p` 拿二进制 PNG，传给 `Handle::from_bytes` 并用 `ContentFit::Contain` 布局。也可在后台解码并限制像素数，再交给 `Handle::from_rgba`。按需抓图或低频更新各自使用同一路径，限制并发请求、输出字节和待显示帧。适合先验收右侧容器、旋转尺寸和断线状态。现场测量 PNG 压缩、解码和上传成本后再定刷新率。 [ADB 截图][android-screencap] · [Iced 0.14 Handle][iced-handle] · [Iced 0.14 Image][iced-image] |
| scrcpy | 上游项目覆盖 Windows/Linux/macOS，支持经 ADB 镜像并控制 Android。用户安装的 scrcpy CLI 可作为独立窗口验证同一 serial 的镜像能力。内嵌需要设备端 server、主机侧视频及控制 socket、解码和清理。主机 client 与设备端 server 必须严格同版本，协议没有跨版本兼容承诺。内嵌前先证明收到可解码首帧、能处理方向变化和重连，再决定是否承担这套集成维护成本。 [scrcpy README][scrcpy-readme] · [scrcpy 客户端与协议][scrcpy-dev] |
| Emulator gRPC / Android Studio 工具 | gRPC 路径适合官方 Emulator，可取帧和发送输入。直连要先验证各平台的 gRPC 端点、令牌和版本；若取原始帧供本地渲染，可以省掉 T3 为网络传输所做的 H.264 编码。Android Studio Device Mirroring 可用作实机行为参照；ADB 的 `screenrecord` 面向录制，优先用独立截图或专用实时源分别验证。 [模拟器启动参数][android-emulator] · [Expo gRPC 与 scrcpy 对照][expo-stream-doc] · [Android Studio 真机镜像][android-device] · [ADB 录屏][android-screenrecord] |
| Iced `wgpu` 纹理 | 实时视频压测若显示高频换 `Image` handle 造成解码、复制或显存分配负担，再以 Iced `shader::Program` / `Primitive` 复用纹理。固定尺寸连续上传，分辨率变化时重建；明确像素格式、行跨度、长宽比和上传背压。这里解决的是渲染与上传，H.264 解码需要另行选择。Shader 依赖 wgpu，普通 `Image` 路径可保留供低频或其他渲染后端使用。 [Iced 0.14 shader][iced-shader] · [iced_wgpu 0.14 Primitive][iced-primitive] |

### 最小可验收阶段

1. **Windows + Linux，本地 AVD 的只读截图。** 复用右侧 `Device` 入口。定位用户已安装的 `adb`，执行版本检查和 `adb devices -l`，让用户显式选择一个已启动的 Android Emulator，并按选中的 serial 抓 PNG，以 Iced 原生图像适配分栏和展开。Android Studio 预建并运行 AVD 即可完成这一步；已运行目标只需可用的 ADB 和实际截图成功。验收要在两平台各显示首张、手工旋转后刷新到新尺寸、同机有多个目标时仍抓取所选目标。可做手动刷新加可见时低频轮询，从每秒 1–2 张开始，单个采集请求在途。 [ADB 列表与指定设备][android-adb] · [ADB 截图][android-screencap] · [Iced 图像][iced-image]
2. **同一 AVD 的基本输入和释放。** 首帧有效且目标可操作后才启用 Back、Home、点按和单次拖动。按图像实际绘制矩形换算设备像素，留白区域忽略输入，旋转或换目标时丢弃旧坐标。用 ADB 的 `input` 先验收单次事件；连续触控、IME、剪贴板、音频等另测。按环境、线程、serial 与请求代数核对结果，切线程、收起、换目标和断开都应停止采集并回收 Ice 自己的子进程；保留外部启动的 AVD 和共享 ADB server。验收包括打开第二个目标后旧帧无回流，快速切换、停止 AVD 或工具超时时输入立即禁用。 [Android 输入命令源码][android-input] · [T3 指针与作用域参考][t3-pointer] · [Rust Child 生命周期][rust-child]
3. **按需求分别扩展启停、真机、实时流与远端。** 需要一键启动时添加 AVD 与运行 serial 的映射、启动进度、超时诊断和明确的关机动作。需要 USB 真机时先独立验收 Windows 驱动、Linux 设备权限及 RSA 授权。需要连续视频时，在两平台用同一场景对比 scrcpy 与 Emulator gRPC 的首帧、CPU/GPU、内存、旋转、重连和输入延迟，再选择解码与纹理实现。远端另验收主机标识、读/操作权限、取消和网络断线，macOS 单独实测。 [Android 官方真机设置][android-device] · [模拟器管理][android-emulator] · [scrcpy 协议][scrcpy-dev] · [T3 代理鉴权][t3-proxy]

### 状态与许可

| 状态 | Ice 面板反馈 |
| --- | --- |
| 主机范围或平台未开放 | 显示「当前版本支持 Windows/Linux 的本机 Android」与当前环境，禁止启动采集。 |
| ADB 未找到、启动失败或版本查询失败 | 显示「未找到 Android SDK Platform-Tools」或具体执行失败，给出 SDK 位置或 PATH 提示及重试。仅启停功能缺 Emulator、系统镜像、AVD 或虚拟化权限时，保留已连接目标的截图能力。 |
| 枚举失败与列表为空 | 枚举失败显示有界原因并可重试。成功枚举无合格目标时提示先启动 AVD。区分 `offline`、`unauthorized` 和 USB 权限问题，识别不到细因时提供当前错误与检查入口。真机阶段提示解锁设备、开启 USB 调试并确认主机 RSA 指纹。 |
| 启动中、等待首帧、预览就绪 | ADB 状态 `device` 可能早于 Android 启动完成。有效首帧前显示等待并禁用输入；预览就绪后显示画面与当前 serial，控制能力单独标注。 |
| 断开、超时、画面恢复 | 保留最后画面时标明已断开和最后更新时间，禁用操作，停止采集并可重新枚举。重试前重新校验目标。用户关掉视图即可结束本轮采集；可取消的进程在正常、错误和关闭路径都要回收。 |

设备连接由用户明确选择。首阶段只调用用户已安装的工具，ADB server 可能由官方 CLI 按需启动。USB 调试授权、驱动、`udev` 和虚拟化权限由对应主机与设备处理；可见的截图属于设备内容，内存展示与显式导出足以完成验收。 [ADB 架构和授权][android-adb] · [USB 设置][android-device] · [Windows OEM 驱动][android-usb] · [硬件加速][android-accel]

分发时分别核对具体制品。Android SDK 协议 §2 要求使用方接受条款，§3.4 限制再分发，§3.5 允许按各开源组件自己的许可证处理，因此首阶段采用用户提供的 SDK。scrcpy 为 Apache-2.0，若随 Ice 分发，按 §4 保留适用的许可证、版权和 NOTICE，并核对发行包依赖。若选择包含 `libx264` 的 FFmpeg 或把 FFmpeg 作为解码库分发，检查实际构建的 GPL/LGPL 条件、第三方依赖与 H.264 的适用条款。Iced 路径沿用项目已有依赖。 [Android SDK 协议][android-license] · [scrcpy Apache-2.0][scrcpy-license] · [FFmpeg 官方许可说明][ffmpeg-license] · [Iced 0.14 许可证][iced-license]

[ice-entry]: /E:/RUST_WORKSPACE/t3coder/crates/desktop/src/app/workbench/right_panel.rs:103
[ice-iced]: /E:/RUST_WORKSPACE/t3coder/crates/desktop/Cargo.toml:13
[ice-plan]: /E:/RUST_WORKSPACE/t3coder/.scratch/ice-code-phase-1/10-right-panel-plan.md:9
[t3-launcher]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/web/src/components/RightPanelTabs.tsx:411
[t3-add]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/web/src/components/RightPanelTabs.tsx:1254
[t3-entry]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/web/src/components/chat/useRightPanelActions.ts:165
[t3-panel]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/web/src/components/device/DevicePanel.tsx:55
[t3-list-ui]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/web/src/components/device/DevicePanel.tsx:314
[t3-contract]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/contracts/src/device.ts:175
[t3-adb-list]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/device/DeviceHubOperations.ts:127
[t3-avd-list]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/device/DeviceHubOperations.ts:210
[t3-local]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/device/LocalDeviceHost.ts:107
[t3-hub-spawn]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/device/LocalDeviceHost.ts:423
[t3-hub-ready]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/device/LocalDeviceHost.ts:729
[t3-agent]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/device/DeviceService.ts:700
[t3-versions]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/device/deviceToolVersions.json:1
[t3-ssh-win]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/device/SshDeviceHost.ts:33
[t3-ssh-auth]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/device/SshDeviceHost.ts:45
[t3-ssh-probe]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/device/sshDeviceScript.ts:135
[t3-ssh-forward]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/device/SshDeviceHost.ts:392
[t3-cloud-contract]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/contracts/src/device.ts:40
[t3-sources]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/device/DeviceService.ts:1571
[t3-simlock]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/device/SimlockDeviceHost.ts:670
[t3-web-access]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/web/src/state/device.ts:38
[t3-mobile-sessions]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/mobile/src/features/devices/threadDevicePreviews.ts:3
[t3-mobile-view]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/mobile/src/features/devices/DevicePreviewRouteScreen.tsx:407
[t3-proxy]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/device/DeviceHubProxy.ts:189
[t3-proxy-ticket]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/device/DeviceHubProxy.ts:221
[t3-open]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/device/DeviceService.ts:773
[t3-open-session]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/device/DeviceService.ts:811
[t3-attach]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/device/DeviceHubOperations.ts:256
[t3-stream-select]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/client-runtime/src/device/stream.ts:1304
[t3-ios-fallback]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/client-runtime/src/device/stream.ts:719
[t3-stream-workspace]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/web/src/components/device/DeviceWorkspace.tsx:89
[t3-pointer]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/web/src/components/device/DeviceStreamView.tsx:214
[t3-view-session]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/web/src/components/device/deviceStreamSession.ts:94
[t3-input]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/client-runtime/src/device/stream.ts:1370
[t3-buttons]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/client-runtime/src/device/stream.ts:1463
[t3-view-subscription]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/web/src/components/device/DeviceStreamView.tsx:114
[t3-view-stop]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/client-runtime/src/device/stream.ts:1340
[t3-panel-close]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/web/src/components/device/DevicePanel.tsx:148
[t3-tab-close]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/web/src/hooks/useRightPanelSurfaceClose.ts:53
[t3-close]: /E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/device/DeviceService.ts:908
[expo-list]: https://github.com/expo/expo-device-hub/blob/6f693d89fdb2597f8d88021b6f4db1a56d88ee9e/packages/expo-device-hub/src/server/devices.ts#L1-L15
[expo-ios]: https://github.com/expo/expo-device-hub/blob/6f693d89fdb2597f8d88021b6f4db1a56d88ee9e/packages/expo-device-hub/src/server/devices.ts#L83-L88
[expo-attach]: https://github.com/expo/expo-device-hub/blob/6f693d89fdb2597f8d88021b6f4db1a56d88ee9e/packages/expo-device-hub/src/server/serve-emu.ts#L92-L117
[expo-default]: https://github.com/expo/expo-device-hub/blob/6f693d89fdb2597f8d88021b6f4db1a56d88ee9e/packages/expo-device-hub/src/server/cli/options.ts#L17-L25
[expo-stream-doc]: https://github.com/expo/expo-device-hub/blob/6f693d89fdb2597f8d88021b6f4db1a56d88ee9e/packages/serve-emu/packages/serve-emu/README.md#L17-L39
[expo-physical]: https://github.com/expo/expo-device-hub/blob/6f693d89fdb2597f8d88021b6f4db1a56d88ee9e/packages/serve-emu/packages/serve-emu/src/device-capabilities.ts#L14-L20
[android-adb]: https://developer.android.com/tools/adb
[android-screencap]: https://developer.android.com/tools/adb#screencap
[android-screenrecord]: https://developer.android.com/tools/adb#screenrecord
[android-input]: https://android.googlesource.com/platform/frameworks/base/+/refs/tags/android-15.0.0_r1/services/core/java/com/android/server/input/InputShellCommand.java
[android-device]: https://developer.android.com/studio/run/device
[android-emulator]: https://developer.android.com/studio/run/emulator-commandline
[android-accel]: https://developer.android.com/studio/run/emulator-acceleration
[android-usb]: https://developer.android.com/studio/run/oem-usb
[android-license]: https://developer.android.com/studio/terms
[apple-sim]: https://developer.apple.com/documentation/xcode/running-your-app-in-simulator-or-on-a-device
[scrcpy-readme]: https://github.com/Genymobile/scrcpy/blob/c939183a7cdca4599cee337e60bc0e147b6c9828/README.md
[scrcpy-dev]: https://github.com/Genymobile/scrcpy/blob/c939183a7cdca4599cee337e60bc0e147b6c9828/doc/develop.md
[scrcpy-license]: https://github.com/Genymobile/scrcpy/blob/c939183a7cdca4599cee337e60bc0e147b6c9828/LICENSE
[ffmpeg-license]: https://ffmpeg.org/legal.html
[iced-handle]: https://docs.rs/iced/0.14.0/iced/widget/image/enum.Handle.html
[iced-image]: https://docs.rs/iced/0.14.0/iced/widget/image/struct.Image.html
[iced-shader]: https://docs.rs/iced/0.14.0/iced/widget/shader/index.html
[iced-primitive]: https://docs.rs/iced_wgpu/0.14.0/iced_wgpu/primitive/trait.Primitive.html
[iced-license]: https://docs.rs/crate/iced/0.14.0/source/LICENSE
[rust-child]: https://doc.rust-lang.org/std/process/struct.Child.html
