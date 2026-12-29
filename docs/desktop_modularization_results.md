# Desktop 模块拆分与编译实测

2026-12-30 更新见 [Server 拆分与 mbx 调度实测](server_build_results.md)，包含 PR、RPC、共享代码和整包重编的独立对照。

2026-12-15 · Windows x64 MSVC · Intel Core i7-1165G7（4 核 8 线程）· 32 GB · Rust 1.100.0 stable · mbx 1.29.1

[原计划](desktop_modularization_plan.md)中的六个业务页面已拆开。**本机改一行 Usage 后，日常构建从 595.9 秒降至 42.1 秒，减少 92.9%。** 在最终代码上限制为 4 个逻辑处理器再改同一行，整条命令用时 30.4 秒。两次无缓存构建都在 18 分钟左右。下面的计时覆盖模块拆分和 profile 改动的组合效果。

## 日常用法

仓库根目录的 [justfile](../justfile) 提供两个快捷命令。直接运行 `just` 查看用法。Windows 使用 PowerShell 7.4 及以上的 `pwsh`，Linux 使用 Bash。两条命令都先构建同一 profile 的语法库，再调用 PATH 中的 `cargo`，已配置的 mbx 包装器会继续生效。

```powershell
just run
just run -r
just run -- --check-grammars
just test
just test -- -p ice-desktop-updater
just test -r -- -p ice-desktop-updater
```

`run` 默认使用 `dev`，`test` 默认使用 `test`。两者都可用 `-r`（`--desktop-release`）切换到优化构建。`--` 后的参数分别交给桌面程序或 cargo-nextest。默认同时运行最多 4 个编译任务、2 个测试，可通过 `CARGO_BUILD_JOBS` 和 `NEXTEST_TEST_THREADS` 调整。nextest 不执行文档测试，需要时单独运行 `cargo test --locked --workspace --doc`。

### 仅构建桌面程序

在仓库根目录执行下面任意一条构建命令。第一条使用本机 Cargo 的默认工具链和包装器，后两条显式选择 mbx 和 Rust 工具链。切换工具链会改变缓存键。

```powershell
cargo desktop-release
mbx +stable build --locked --profile desktop-release -p ice-desktop -p ice-grammars
mbx +nightly build --locked --profile desktop-release -p ice-desktop -p ice-grammars
```

别名已经选择了两个包。默认输出目录从带目标三元组的路径改为 `target/desktop-release/`。Windows 下保留同目录的 `ice-desktop.exe` 和 `ice_grammars.dll`，Linux 下保留 `ice-desktop` 和 `libice_grammars.so`。单独构建 `-p ice-desktop` 不会生成语法库。

```powershell
.\target\desktop-release\ice-desktop.exe --check-grammars
.\target\desktop-release\ice-desktop.exe
```

在这台 4 核 8 线程的电脑上，建议同时只运行一条构建或测试命令，并在命令末尾追加 `-j 4` 限制 Cargo 并发。带 `--` 的测试命令把 `-j 4` 放在 `--` 之前。

只检查页面代码时可运行 `mbx +stable check --locked -p ice-desktop-usage`。运行工作区测试前先生成调试版语法库，与 CI 的顺序一致。

```powershell
mbx +stable build --locked -p ice-grammars
mbx +stable test --locked --workspace -- --test-threads=1
```

无需扩展语法的本地开发可以关闭 `wasm-grammars`。这会保留随包的原生语法，移除 Wasmtime 和 Cranelift，也会停用七种可下载语法及已安装 Wasm 语法的加载。恢复默认功能时去掉 `--no-default-features` 重新构建。

```powershell
mbx +stable build --locked --profile desktop-release --no-default-features -p ice-desktop -p ice-grammars
```

## 构建选项与取舍

| 用途 | profile | LLVM 代码生成单元 | LTO | 入口 |
| --- | --- | ---: | --- | --- |
| 日常验证 | `desktop-release` | 16 | `"off"` | `cargo desktop-release` |
| 正式归档 | `desktop-packaging` | 1 | `"thin"` | [构建脚本](../packaging/desktop/build.py) |

两个 profile 均采用 `opt-level = "z"`、`strip = "symbols"` 与 `panic = "abort"`。未恢复的 panic 会直接终止进程。日常构建关闭 LTO，允许直接链接其他 rlib 中已有的原生代码。最终归档保留全局 ThinLTO。普通 `release` 和 `desktop-dev` 的配置维持原样。

旧别名的 `--target host-tuple`、`-Clinker-plugin-lto` 和 `/lldltocache` 参数已移除。Windows 打包在 Cargo 优先使用的环境变量中追加静态 CRT 参数，保留已有参数。目标三元组、CRT、profile、工具链与特性集不同仍可能触发重新编译。不要在全局 `RUSTFLAGS` 中重复添加旧链接选项来复现日常命令。

## 模块边界

| 阶段 | 已落地的边界 |
| --- | --- |
| 零 | 日常构建与归档分开，移除别名独有的插件 LTO 参数。 |
| 一 | [入口](../crates/desktop/src/main.rs)保留命令行、原生资源与启动处理。[宿主](../crates/desktop-app/src/lib.rs)是独立的 rlib。[语法库](../crates/grammars)和[高亮加载器](../crates/desktop-syntax)通过无额外依赖的 [ABI 包](../crates/grammar-api)共享 `ice_grammar_v1`。 |
| 二 | [核心包](../crates/core/src)承载客户端数据与服务接口，服务端从原有模块重导出共享类型。[平台集成](../crates/desktop-platform)使用 `iced_core`、`iced_runtime`、`iced_futures`，不拉入窗口后端和渲染器。[国际化](../crates/desktop-i18n)无 Iced 依赖。[UI](../crates/ui/src)统一主题、字体、标题栏、动效与滚动，并提取部分与消息类型无关的计算。 |
| 三 | [设置](../crates/desktop-settings)、[用量](../crates/desktop-usage)、[终端](../crates/desktop-terminal)独立。 |
| 四 | [对话流](../crates/desktop-transcript)含 HTML 交互和图库，[输入框](../crates/desktop-composer)含 IME、模型与补全，[面板](../crates/desktop-panels)含会话树、文件、Diff、PR、详情与搜索。 |
| 五 | [测试工作流](../.github/workflows/test.yml)先构建独立语法库。[发布工作流](../.github/workflows/release.yml)、打包脚本与 [发布说明](../RELEASE.md)使用归档 profile。 |

为保持六个页面相互独立，额外提取了 [ice-desktop-client](../crates/desktop-client) 和 [ice-workspace](../crates/workspace)。前者共享偏好、键位、远程连接与媒体展示类型，后者复用文件、Git、PR、附件和文档处理逻辑。客户端无需通过服务端实现读取这些能力。

用 Cargo 元数据检查了六个页面的传递依赖。常规构建均不依赖其他页面、桌面宿主或服务端。输入框和面板的测试仍通过开发依赖创建真实的本地会话。跨页面路由使用页面消息与动作，部分异步操作通过 [ChatService 和 ProjectService](../crates/core/src/client.rs) 调用，由 [Session](../crates/server/src/local/client.rs) 实现。这里保留了原有任务和回调语义，没有把全部操作转换为纯值 Action。

入口 115 行。宿主约 1.52 万行 Rust 源码，包含约 5,400 行单独的测试文件，以及内联快照和窗口测试。排除这些测试后约 8,800 行，仍超过计划中 4,500 行的估计。工作台右栏与 Side Chat 需要同时组合输入框和对话流，因此留在宿主。当前单页重编中，宿主仍占最多时间。

### 后续调整：独立更新器

[ice-desktop-updater](../crates/desktop-updater) 负责 Velopack 启动与卸载回调、检查、下载、安装和更新状态转换。入口负责注册钩子，宿主持有更新器并将进度交给设置页和侧栏。页面只读取[展示状态](../crates/desktop-platform/src/updates.rs)并发出命令。修改更新器实现时，六个页面均无需依赖该包。

Windows MSVC 和 Linux GNU 的 Cargo 依赖树都确认，平台层、客户端共享层和六个业务页面的常规依赖中已经没有 Velopack、`ureq`、`rustls` 或 `ring`。对话流的构建依赖仍经 `headless_chrome` 和 `auto_generate_cdp` 使用 `ring`。完整程序中的更新器、服务端和部分 Provider 也仍需要它。

可单独运行 `mbx +stable check --locked -j 4 -p ice-desktop-updater --all-targets` 检查更新器及其测试。下方计时与缓存数据来自更新器独立前的版本，不能据此推断此项改动后的缓存命中率。

## 前后对比

同一台机器上使用两个隔离的源码快照，分别从空目标目录运行 stable Cargo 的 `build --locked --profile desktop-release --timings`，绕过 mbx。旧版选择 `-p ice-desktop`，新版同时选择 `-p ice-grammars`。均保留默认 Wasm 语法支持。对照使用显式 profile，未启用旧别名的额外链接参数。随后仅在基准副本内将 Usage 的 `.max_height(495)` 改为 `.max_height(496)`，用 mbx 再构建一次。

| 指标 | 拆分前 | 拆分后 |
| --- | ---: | ---: |
| 无缓存构建墙钟时间 | 1,064.6 s | 1,071.9 s |
| Cargo 平均活跃单元数 | 4.36 | 6.64 |
| 仅有一个 Cargo 单元活跃的累计时间 | 519.58 s | 17.58 s |
| 冷构建最终 bin 单元耗时 | 416.39 s | 8.62 s |
| 改一行 Usage 后重编和链接 | 595.9 s | 42.1 s |
| 日常 exe 字节数 | 64,619,520 | 53,299,712 |
| 原生语法 DLL 字节数 | 11,356,160 | 11,361,280 |

![两次冷构建中同时活跃的 Cargo 单元数](desktop_build_parallelism.svg)

图表根据两份 Cargo timings 报告的 `CONCURRENCY_DATA` 计算，按每段持续时间加权。单个 rustc 进程内部也能并行，图中无法直接读出 CPU 使用率。两轮构建期间另有工作区检查等任务争用资源，冷构建差了 7.3 秒，无法据此判断冷启动提速。表中时间与体积来自完成六个页面拆分时的快照，之后还收窄了平台包依赖并调整了测试隔离。

单行改动的新版计时只有三个编译单元。Usage 用时 8.89 秒，宿主 32.79 秒，入口 4.10 秒，前两项部分重叠。其余五个页面、服务端和语法 DLL 都无需重编。这个对照测的是已有构建目录中的局部修改，不能外推到共享核心、锁文件、工具链或归档构建。

### 限制并发后的单行复测

在最终代码的独立副本中，上一轮构建完成后修改同一行 Usage。保持 mbx 默认增量学习，设置低优先级、4 个逻辑处理器、`-j 4`，没有并行运行其他验证。整条命令墙钟时间为 **30.4 秒**，Cargo 记录 30.1 秒。仍只编译了三个单元，Usage 用时 4.85 秒，宿主 20.56 秒，入口 3.45 秒。复测时的缓存状态、机器负载与首次对照不同，不能据此认定降低并行数本身就会提速。主工作区的高度始终为 495。

## 缓存观测

旧版单行改动时 `mbx explain` 报告一次绕过，原因是 Windows 资源文件 `ice-desktop.lib` 的链接参数无法建模。新版同样保留一次入口绕过，两个 rlib 首次查询未命中并写入本地缓存 30.8 MiB。即使这两个 rlib 都未命中，仍获得上述重编时间。未变化的 crate 通常由 Cargo 直接复用，无需向 mbx 发起查询。

### 换到新目录的两次对照

在两份内容相同的临时源码目录中顺序运行下面的命令，保留同一份共享缓存。没有切换用户的 Git 分支。每轮开始时，目标目录均为空。编译进程为低优先级，限制在 4 个逻辑处理器上。结果来自每次命令的 `mbx[cache]` 摘要和对应会话的逐包记录。全机累计的 `mbx stats` 不适合计算单次命中率。

```powershell
mbx +stable explain build --profile desktop-release --locked --offline -j 4 -p ice-desktop -p ice-grammars --timings
```

| 复用方式 | 命令墙钟时间 | 命中 | 未命中 | 未查询 | 绕过 | 命中占查询比例 | 六个页面命中 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 关闭目录预填，仅使用共享缓存 | 528.9 s | 566 | 132 | 1 | 162 | 81.1% | 0/6 |
| 默认预填，另复用共享缓存 | 246.7 s | 17 | 54 | 0 | 6 | 23.9% | 1/6 |

第一轮设置了 `MBX_TARGET_SEED=false`。在这台 Windows 机器上，mbx 1.29.1 因 `unportable-native-link` 绕过了部分原生链接，包括过程宏 DLL。逐项比较发现，`ice` 的编译参数一致，唯一变化的输入是 `async_trait` 的 DLL。两份 DLL 的 PE 时间戳和部分其他字节不同。下游的国际化包只有 `libice` 一项输入不同，也随之未命中。

第二轮清空第一个临时目录的私有构建状态，保留共享缓存，恢复默认的 `target.seed = true`。mbx 从刚完成构建的目录复制了 911 个 registry 构建单元，Cargo 实际执行的单元从 964 个降到 104 个，`ice`、`ice-desktop-i18n` 与 `ice-ui` 都命中共享缓存。六个页面中，终端命中，另外五个页面及宿主重新编译。平台包的差异输入来自 `ring` 的原生产物，语法加载器的差异输入来自 Tree-sitter 的原生产物。Windows 资源参数导致的 `unmodeled-link-argument` 都只发生在桌面 bin。

两轮有先后顺序，缓存内容和可查询的单元集合不同。表中命中比例为命中数除以命中与未命中之和。预填、Cargo 直接复用和本地增量状态不计入分母，不能用这一比例推算源码覆盖率。日常保留 mbx 默认预填即可。

## 验证范围

- Windows stable 串行执行 `cargo fmt --all -- --check`、工作区 `check`、桌面包 `--no-default-features` 检查、工作区所有目标的 Clippy、语法 DLL 构建及工作区测试。Cargo 并发上限为 4，测试线程为 1。另通过 `cargo-deny --offline check bans`。
- 更新器独立后的工作区测试通过 336 项，失败 0 项，按原设置跳过 32 项。其中更新器 5 项测试全部通过，覆盖切换频道时的旧响应、延迟到达的下载进度、取消重启后保留安装操作等情况。测试使用模拟响应，未联网更新、安装或卸载。首轮并行验证时有一个 ConPTY 用例超时，同一测试程序独立复跑三次和串行全量回归均通过，未修改超时阈值。
- 另外运行了默认跳过的两项视觉测试和一项联网语法测试。生成 7 张多主题界面截图与 14 帧输入框转场，七种 Wasm 语法均完成下载、安装、高亮和卸载。工作台 `interaction_tests` 的 38 个用例含单独执行的转场截图测试。
- WSL Ubuntu 24.04 的 stable Cargo 检查覆盖 `ice-desktop`、`ice-grammars` 与 `ice-code-server`。未在 Linux 运行桌面窗口或打包发行版。
- 现有警告涉及服务端参数数目、远程工作台枚举大小、Codex 测试模块位置和 Linux 下 ACP 的一个冗余 `mut`。本次新增的类型复杂度和平台条件导入警告已处理。
- 更新器独立前，在 Windows 隔离用户目录中实际启动了 `desktop-release`，WGPU/DX12 窗口正常绘制并以状态码 0 退出。两份目录的 `--version` 和 `--check-grammars` 都成功。另用 `desktop-packaging` 和打包脚本配置的静态 CRT 编译了语法 DLL，配合日常版 exe 通过全部内置语法检查。
- 在临时副本中用发布脚本改写版本并校验了 30 个包的 Cargo 元数据。用模拟二进制检查 Windows、Linux 暂存路径及独立服务端压缩包，并检查了打包脚本的 rustflags 优先级。未生成完整发行包，未触发 GitHub Actions。
