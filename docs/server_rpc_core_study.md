# RPC、OpenAPI 和 Core 编译成本研究

2026-12-30，延续 [Server 的第一轮拆分](server_build_results.md)。实验以拆出 `ice-server-mcp` 后的本地工作区为基线。协议包和文案调整只在隔离副本里测试，产品代码保持原状。

**建议暂不合入实验协议包。** 单独修改 OpenAPI 或 RPC 权限提示能明显缩短开发等待，但本轮模拟常见提交的多文件修改没有测到收益。优先把纯展示文案的变化限制在使用它的界面。暂不改变 `justfile` 的 4 个名额和全局 mbx 设置。

## 实验边界

- **OpenAPI**　[命令行](../crates/server/src/main.rs)通过 `--export-openapi` 导出文档。[构造器](../crates/server/src/api_schema.rs)是 Server 库的公开模块，编译 Desktop 也会构建它。原型把 JSON 构造移到 `ice-server-protocol`，保留 `ice_code_server::api_schema::{openapi, write_openapi}`、文件和标准输出逻辑，以及与 [docs/openapi.json](openapi.json) 的一致性测试。继续复用 Core 的端口、授权范围和附件大小上限，由 Server 传入 `ClientError::INVALID_CURSOR.code`。
- **RPC**　[reply](../crates/server/src/rpc.rs) 处理帧、终端请求、权限、订阅、游标、命令执行和错误映射。第二步仅把普通请求的权限判断移到同一个实验包，继续调用 `Client::allows`。终端分支、订阅状态和业务代码留在 Server。授权取决于请求内容，例如保存文件需要读写权限，创建工作树还要检查源码管理权限。不能直接把 OpenAPI 中的静态字段当成运行时授权规则。
- **Core**　[共享权限表](../crates/core/src/sharing.rs)同时包含权限标识和英文回退文案。[桌面翻译](../crates/desktop-i18n/src/settings.rs)原来直接使用英文回退值。原型在英文分支为 `orchestration:read` 指定同一显示文案，不改变授权范围或共享结构。这里只验证一次显示改动会触发多少编译，不代表已经迁移整个权限表。

## 为什么要一起改多个文件

从 `fa3f39f` 向前按第一父提交取最近 100 个提交（2026-12-15 至 12-28）。用 Git 路径过滤分别取文件和目录的提交集合，按提交哈希求交集。这里的“其他 Server 源码”排除 `api_schema.rs` 和 `rpc.rs` 两个入口，保留 `rpc/` 下的实现。

| 修改范围 | 涉及提交 | 同时修改其他 Server 源码 |
| --- | ---: | ---: |
| `crates/server/src/api_schema.rs` | 6 | 6 |
| `crates/server/src/rpc.rs` | 10 | 10 |
| `crates/core/src` | 17 | 16 |

提交是判断哪些文件常一起修改的线索，无法还原提交前开发者运行了几次构建。下面用三处同时编辑的实验补充单文件计时。

## 实测结果

总耗时单位为秒，包含桌面宿主和最终链接。每行两边使用相同的逻辑改动。单元数量来自 mbx 会话记录。下表各轮均未命中 mbx 成品缓存。预热后无改动的一次构建耗时 2.89 秒。

| 改动 | 原结构 | 原型 | 单元数量 | 对照内容 |
| --- | ---: | ---: | ---: | --- |
| 同时改三个文件 | 46.38 | 47.63 | 3 → 4 | OpenAPI、权限提示和 Provider 提示一起改 |
| OpenAPI 摘要 | 36.98 | 18.21 | 3 → 4 | 仅提取 OpenAPI |
| RPC 未知操作提示 | 34.79 | 17.01 | 3 → 4 | 提取 OpenAPI 和 RPC 权限检查 |
| Provider 业务提示 | 51.66 | 43.84 | 3 → 3 | 修改保留在 Server 的 `rpc/providers.rs` |
| 同一英文标签 | 82.26 | 21.61 | 28 → 14 | 原结构下，改 Core 对比改桌面翻译包 |

仅提取 OpenAPI 时，修改 RPC 未知操作提示仍需 37.52 秒。进一步提取权限判断后，修改这条提示时实验包编译 0.55 秒，Server 编译 6.94 秒。多文件一起改时，实验包编译 3.46 秒，Server 仍需 40.37 秒。Provider 提示的原结构在上轮也测到过 43.92 秒，单次差异不足以证明收益。

### Core 的影响范围

默认 Desktop 构建中，26 个工作区包直接依赖 `ice`，包括启用 `wasm-grammars` 后的 `ice-desktop-syntax`。第一次改 Core 英文标签，Core 本身只编译了 2.55 秒，Server 编译了 60.70 秒。Settings 等待了 62.37 秒，实际编译 5.69 秒。Server 和 Settings 分别占 3 和 2 个名额，单次构建上限为 4。等待和编译发生重叠，不能相加。

相同的显示变更放在桌面翻译包时，Server 和 Provider 均无需重编。把权限标识、授权规则和跨端类型留在共享层，英文显示与中文显示由同一处管理，可以缩小重编范围。本次试验只覆盖一个标签，不能把 60.65 秒的差值外推到所有 Core 修改。

### 调度与重编

| Core 英文文案变化 | 原结构 | 协议包原型 | 原结构 Settings 等待 | 原型 Settings 等待 |
| --- | ---: | ---: | ---: | ---: |
| 4 个名额，首次 | 82.26 | 36.03 | 62.37 | 1.64 |
| 6 个名额，复测 | 63.73 | 38.54 | 0.17 | 1.80 |
| 4 个名额，复测 | 40.92 | 40.28 | 4.51 | 0.01 |

同为原结构、4 个名额，第一轮和复测的总耗时相差 41.34 秒。即使 Settings 等待只有 0.17 秒，Server 自己也可能编译 49.83 秒。原型增加了一个直接依赖 Core 的包，Core 改动会涉及 29 个单元。复测差异不足以支持全局提高并发，或证明拆协议包能稳定改善 Core 重编。

### 检查编译产物

用 LLVM 查看 Windows rlib 的 `.text` 段，原 Server 共 8,172,529 字节。原型 Server 和协议包分别为 7,901,469 和 270,798 字节，合计只少 262 字节。`rpc::reply` 的异步轮询符号由 77,455 降至 74,352 字节，缩小约 4%。协议构造器大部分机器码换了归属，`reply` 依旧是原型 Server 中最大的单个符号。这些数字不等于编译耗时或最终程序大小。

## 建议

1. **先缩小纯展示改动的影响范围。** 把权限的中英文显示交给同一翻译入口，保留 Core 标识及原有公开接口的回退行为。用第一项权限在两种语言下的展示和原有授权测试验收。
2. **暂缓拆出协议包。** 等有实际需求频繁单改 OpenAPI 或 RPC 权限时，再复核这项收益。若继续研究 `reply`，优先比较业务分发的异步代码和编译单元，保留现有错误映射与订阅时序。
3. **避免纯粹为减行数移动 Core 类型。** 如果 `ice` 仍依赖并重新导出拆出的实现，改动仍可传到所有下游。下一次选择真正只有少数使用方的模块，并验证修改后 Server 和 Provider 无须重编。

## 原型验证

在含 OpenAPI 和 RPC 权限检查的隔离原型上，运行 `cargo test --locked --offline -p ice-code-server -p ice-server-protocol --lib --no-fail-fast`。现有用例 125 项通过、0 项失败、11 项按原设置跳过。通过项包括导出文档与全部授权范围的一致性检查，以及外部会话发现需要明确 Provider 和文件权限的检查。未对所有 RPC 方法做逐项等价性验证。

## 如何复测

Windows x64 MSVC，4 核 8 线程，32 GB，Rust 1.101.0，mbx 2.6.0。相同源码目录和工具链，默认 Desktop 特性。由 Cargo 直接构建桌面程序，计到进程退出，包含链接，不运行应用或重建独立语法库。

```powershell
$env:CARGO_BUILD_JOBS = '4'
cargo build --locked --offline --profile desktop-release -p ice-desktop
cargo tree --locked --offline -p ice-desktop --edges normal --invert ice --depth 1
```

1. 在隔离副本中预热。先测无改动，再逐次改动和还原。每轮只运行一条计时构建。读取 mbx 会话的 `timing.phases_ns.compiler`、`permit_wait`，结合调度记录的 `build_capacity`、`charged_cpu` 复核实际名额。各进程的等待和执行可能重叠。
2. 原结构依次修改健康检查摘要（`Check server health`）、未知操作提示（`Unsupported operation`）、英文权限文案（`View environment` 的第二个词首字母改为大写）和 `rpc/providers.rs` 的 `Unexpected project settings patch`（补句号）。英文一组改 Core，另一组在桌面翻译里覆盖同一项。
3. 在相同副本里先提取 OpenAPI 构造器，再提取 RPC 权限检查。分别重复同样的单项改动。两次接入原型的首次构建为 157.32 秒和 83.03 秒，只表示切换结构的成本。第二次还等过 Cargo 包缓存锁。两者不参与增量对照。
4. 多文件对照同时改健康检查摘要、未知操作提示和 Provider 提示，三处都换成之前没用过的等价文案。先测原型，再恢复原结构复测。两种结构均以 6 和 4 的顺序补测 Core 文案，分别用 `Inspect environment` 和 `Read this environment`，同一档位两种结构的编辑一致。
5. 每种结构下，每个正式编辑场景各测一次。还原时可能直接复用 mbx 成品，单列看待。例如原结构还原 OpenAPI 只要 3.90 秒，三个单元全部命中。无成品命中时 rustc 仍可复用增量结果。过程存在学习和顺序效应，不能推算整个工作区冷构建、安装包耗时或运行时性能。
