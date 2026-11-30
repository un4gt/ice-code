# T3 Code 的 Usage 成本、token 与限额

核对本地 `refrence/t3code` 的 `024dba275d9e5ade1b29a0a240c5f8661cdbdb51`，依据源码和现有测试。

## 统计范围

- **支持范围由 reader 定义。** Usage 的八种 Provider 为 Codex、Claude、Grok、Cursor、OpenCode、Antigravity、Pi、Muse。OpenCode、Antigravity 和 Cursor 走专用扫描器，其余五种走 transcript reader。Cursor 读取 API key 或 T3 登录对应的账号历史。运行时还注册了 Kiro、fx 和 ACP Registry，这三项没有 Usage reader。Claude 的 Usage ID 为 `claude`，实例的 driver ID 为 `claudeAgent`。 [Usage 枚举][contract] · [驱动列表][drivers] · [扫描分派][dispatch] · [Cursor 账号测试][cursor-test] · [Claude 实例配置][instance-test]
- **历史与实例配置。** 服务按 driver 取所有已配置实例，合并实例环境变量与服务器进程环境，再加一份仅继承主机环境的默认配置。对于 Codex、Claude、OpenCode、Pi，目录中的有效历史可来自 T3、原生 CLI 或其他客户端，扫描入口无需安装状态、启用状态或 T3 线程 ID。外部会话须位于 reader 可达的目录。相同 Provider 的同一规范化目录只扫一次，多个不同目录分别贡献用量。测试覆盖禁用的 Claude 实例、Codex 共享目录和别名，以及默认实例迁移到自定义目录后仍统计旧默认目录。 [实例枚举][instances] · [目录去重][realpath] · [多实例测试][instance-test] · [默认目录测试][default-test]

| Provider | 历史来源和归一化 |
| --- | --- |
| Codex | 扫共享 home 的 `sessions`，默认 `~/.codex/sessions`。显式 `homePath` 优先，非托管且未设 home 时读 `CODEX_HOME`，认证 shadow home 共用历史。独立的 `archived_sessions` 不在扫描根内。带 `response_id` 的 `token_usage_record` 为请求账本，旧日志用 `token_count` 的本次量与累计量校验，跳过重复快照和 fork 复制的历史。未缓存输入是 `input − cached input − cache write`，reasoning 已在 output 内。 [目录][codex-dirs] · [共享 home][codex-home] · [请求账本][codex-ledger] · [旧日志][codex-snapshot] · [字段][codex-totals] |
| Claude | 按 `homePath`、`CLAUDE_CONFIG_DIR`、`~/.claude` 的顺序选 home，再扫 `projects`，含下级子代理日志。assistant usage 的输入、缓存读、缓存写各自独立，thinking 已含在 output。忽略 `<synthetic>`，advisor 的调用以自己的模型单独记账。可读 `costUSD` 和 1 小时缓存写入明细。 [目录][claude-dirs] · [字段、advisor 与去重键][claude-record] |
| OpenCode | 从当前 T3 服务端可读的 `OPENCODE_DATA_DIR`（逗号分隔）、绝对的 `$XDG_DATA_HOME/opencode` 或 `~/.local/share/opencode` 读 SQLite 和旧 `storage/message` JSON。数据库文件名为 `opencode.db` 或 `opencode-*.db`，支持 `message`、`session_message` 以及新版 compaction 开销。扫描器只读本机文件，配置远端 `serverUrl` 不会拉取远端历史。output 为原始 output 加 reasoning，正成本优先，并认可官方网关免费模型的显式零价。 [成本字段][oc-record] · [数据库名称][oc-dbs] · [数据库扫描][oc-rows] · [旧日志][oc-legacy] · [目录][oc-dirs] |
| Pi | 目录优先级为 `PI_CODING_AGENT_SESSION_DIR`、`PI_CODING_AGENT_DIR/sessions`、`~/.pi/agent/sessions`。另加 T3 启动参数中的绝对 `--session-dir`（支持展开 `~`），终端默认来源仍计入。reader 依据这些路径查找历史，未读取 Pi 的 `settings.json`。读 assistant、显式 usage（如预热）、带 usage 的工具结果和摘要。优先用 `responseModel` 确定实际模型，辅助记录归到 `Tools/summaries`。输入与缓存读写已互斥，正的 `usage.cost.total` 可直接使用。 [目录][pi-dirs] · [字段][pi-record] · [fork、工具与估价测试][pi-test] |

## 汇总与去重

- **环境维度。** 客户端按可读诊断的 `environmentId` 向各自 T3 服务器请求窗口，再合并用户所选环境。来源身份为 `hostId + provider + 规范化目录 + volumeId`（设备和 inode），桌面管理的 Windows 与 WSL 可用 `physicalSourceId` 识别同一 Windows 目录。相同来源优先完整结果，再按扫描时间取新。更新的部分结果仅在模型筛选相同且拥有独有分桶时补入。其他来源可继续贡献。会话数使用每个归属来源的 distinct sessions，横跨日期或模型的会话在该来源内只计一次。 [环境请求和筛选][web-env] · [主机身份][host-id] · [来源身份和归属][merge-source] · [会话计数][merge-sessions] · [跨环境测试][merge-test]
- **记录去重。** Claude 用 `message.id + requestId` 合并相同请求的内容块、恢复和 fork 副本，取各 token 字段和已报成本的最大值，保留首份的时间、模型和来源。Pi 用 entry ID、时间、模型去重 fork 副本。OpenCode 用消息 ID，并在支持 lineage 的 SQLite 历史中排除 fork 拷贝。Codex 裁掉 fork 复制段，同一 session 出现在多个文件时，还用时间、模型、用量及文件内出现序号去重，以保留同一文件里数值相同的多个真实请求。 [Claude 键][claude-record] · [合并语义][copy-merge] · [Pi 键][pi-record] · [OpenCode lineage][oc-lineage] · [Codex fork][codex-fork] · [目录间副本][cross-file] · [Claude 尾行合并测试][tail-test]
- **Token 和成本。** 总 token 等于未缓存输入 + 缓存读 + 缓存写 + 输出。Reasoning 属于输出子项。USD 逐请求按各类 token 乘以各自单价后相加，支持缓存写入 TTL、上下文大小及 fast/ultrafast 费率。Codex 可用 T3 的同一原生会话和 turn 历史补齐旧日志缺失的 service tier。成本优先级为用户价格覆盖、有效 Provider 已报成本、LiteLLM 模型价。缺价保留 token 和记录数，金额记 0 并标为 `unpriced`。源模型筛选先于模型别名和定价。 [总 token][total] · [费率档位][tiers] · [Codex 档位补齐][codex-tier] · [定价][pricing] · [按类计价测试][pricing-test] · [模型过滤][filter] · [LiteLLM 价表刷新][rates]

## 窗口、扫描缓存与刷新

- transcript 扫描递归枚举文件，以首日 UTC 零点或小时窗口的精确起点减 36 小时作为 mtime 预筛下界。分桶按事件时间，按日用请求时区且包含起止日期，按小时用 `[sinceTime, untilTime)` 且最多 24 小时。桶按时间、Provider、模型和来源路径分组。 [扫描预筛][list-files] · [窗口校验][scan-window] · [分桶][buckets] · [窗口测试][window-test]
- 新文件从头解析。已有文件的路径、Provider、size、mtime 命中时复用。文件增长时，用最后完整换行处的字节偏移、解析器状态及偏移前的局部哈希校验续读，未换行的尾部用副本状态解析并在后续重读。等长但 mtime 变化、文件缩短或续读校验失败时全量重读。`.jsonl.zst` 变动时全量解压读取。保留 size 和 mtime 的改写会命中缓存，局部哈希也只覆盖续读边界附近。 [缓存命中][cache-hit] · [续读校验][resume] · [尾行和偏移][tail] · [持久化、追写及等长修复测试][append-test]
- transcript 缓存保存归一化记录及续读状态，原子写入 `stateDir/usage-scan-cache-v17.json`。删除文件或目录后，仍归集扫描根内且 mtime 在窗口预筛和保留期内的旧记录。缓存默认保留 92 天，可设为无限，磁盘上的文件可重扫更早窗口。遇到成功读取的同名压缩归档且原文件未纳入本次候选时，换用归档记录。扫描出错可沿用已缓存记录并标记 `partial`。OpenCode SQLite 有独立的内存行缓存，按 DB/WAL 标记和 rowid、更新时间、大小复用，按当前查询列出的行输出。 [缓存格式][cache-format] · [原子落盘][persist] · [删除回补][retained] · [保留期测试][retention-test] · [归档处理][archive] · [删除后重启测试][deleted-test] · [OpenCode 行缓存][oc-rows]
- 首次客户端查询可用 `provisional`，各 transcript 目录须有完整扫描覆盖该窗口才可先返回缓存结果。有数据的缓存源标为 `refreshing`，客户端接着真实扫描，慢来源仍在刷新时再用 `awaitRefresh` 请求。窗口超出覆盖范围时直接扫描。手动刷新重算窗口，先请求更新价表，再刷新选中环境的汇总查询。重扫仍可命中未变文件的缓存，相同窗口和设置的并发请求复用在途扫描。 [缓存覆盖][coverage] · [前端查询][requests] · [刷新按钮][refresh-button] · [刷新命令][refresh-command] · [并发扫描][inflight] · [刷新测试][refresh-test]

## 账号限额

Usage 的限额页读取各环境的 Provider 状态快照 `usageLimits` 和已启用的 CLIProxyAPI 账号来源，独立刷新 Provider 状态。原生限额候选要求已启用、已安装、可用且提供限额。限额是账号窗口的已用百分比、重置时间和额度等数据。成本和 token 汇总则由 `serverGetUsageSummary` 返回。 [限额筛选][limits-filter] · [代理限额][limit-sources] · [限额刷新][limit-refresh] · [汇总 RPC][ws]

- **Codex** 通过 app-server `account/rateLimits/read` 读取账号限额、限额 ID 和重置额度，也可从 live rate-limit 快照更新窗口。 [账号探测][codex-limits] · [实时窗口更新][codex-live]
- **Claude** 使用 Claude Agent SDK usage 探测，传 `skipBehaviors: true` 只读限额。响应提供 5 小时、7 天、模型窗口及额外用量的月支出，运行中的 rate-limit 事件可以更新窗口。 [SDK 探测][claude-probe] · [限额映射][claude-limits]
- **OpenCode** 优先请求 OpenCode 2 服务的 `/api/experimental/usage/limits`，含 Go 时间窗口与 Console 预算，支持连接配置的外部服务。旧版、端点缺失或服务报告不支持时，可尝试本地 Go 凭证查询 `/zen/go/v1/usage`。外部服务实例不会借用本地凭证。 [驱动选择][oc-limit-probe] · [OpenCode 2 限额][oc-limits-v2] · [Go 限额][oc-limits]
- **Pi 与 ACP Registry** 均无原生账号限额探针。Pi 的 `get_session_stats` 用于线程用量展示。ACP 的 `usage_update` 处理上下文已用量、容量和可选货币金额，支持的适配器还可将 prompt 响应映射为单轮 token。通用 ACP Registry 没有历史汇总 reader，Grok 和 Antigravity 则有各自的驱动读取链路。 [Pi 状态][pi-probe] · [Pi 线程用量][pi-live] · [ACP 状态][acp-probe] · [ACP 会话用量][acp-usage] · [ACP 单轮用量][acp-turn] · [Usage 驱动][drivers]

## Ice Code 实现

- 桌面 Cost 和 Tokens 读取本地服务的真实历史。默认范围为该环境显式配置过或已有 Ice 会话的启用实例。Codex、Claude Code 读取这些实例所用的 CLI 历史目录。OpenCode、Pi 的默认范围为对应实例的 Ice 托管目录。Codex 的 `sessions` 支持 `.jsonl.zst` 归档。 [来源发现](../../crates/server/src/usage/sources.rs)
- Settings → Providers → Usage 下的 **Include other provider usage** 默认关闭。开启后可读取禁用及未配置实例、其他本地 CLI 目录和旧的 Ice 托管历史。该环境的配置键为 `[environment]` 下的 `includeOtherProviderUsage`。开关关闭后，后台刷新与持久缓存都按当前范围出数。 [设置入口](../../crates/desktop/src/app/settings.rs) · [缓存筛选](../../crates/server/src/usage/cache.rs)
- 每个环境将 92 天的归一化记录、文件签名和解析状态保存到 `userdata/usage-index-v1.sqlite3`。启动先读取本地索引，刷新时按文件签名跳过未变化的输入。追写的 JSONL 从上个完整行的字节偏移继续。截断、等长改写和续读校验失败会重读该文件。OpenCode 检查主库和 WAL，仅为缓存未命中的行读取用量字段。保留签名的改写无法通过元数据检测。 [历史索引](../../crates/server/src/usage/cache.rs)
- 图表按环境 UUID、Provider、模型和时间桶汇总。运行期间，切换筛选直接合并已有桶。追写可向已有桶追加计算，历史修订只重算受影响的桶。过去 24 小时的分桶随刷新移动，天级窗口按桌面当前本地偏移划分。重启后从持久索引重建图表。 [桌面汇总](../../crates/desktop/src/app/usage/data.rs)
- 估价使用自定义价格、Provider 已报金额和 LiteLLM 价格表，依次取可用值。保留未定价记录的 token。自动价表在本机缓存，用户价格和模型映射存入 `~/.config/ice/config.toml` 的 `usage_prices`。早期 Codex 日志的缺失服务档位仍以日志可读字段为准。 [定价](../../crates/server/src/usage/pricing.rs) · [自定义价格](../../crates/desktop/src/app/usage/prices.rs)
- 桌面当前连接本机环境，交叉筛选可合并多个环境快照。远端环境和通用 MCP 是后续接入方向。Usage 页面提供 Cost 和 Tokens，旧版保存的 Limits 视图选择落回 Cost。 [桌面入口](../../crates/desktop/src/app/usage.rs)

Usage 回归覆盖默认查询范围、缓存加载时的来源限制、旧扫描结果丢弃、重启后续读、未换行尾部、等长改写、截断与压缩归档、OpenCode WAL 和 fork 去重、分项定价、TOML 价格映射及双环境交叉筛选。 [历史测试](../../crates/server/src/usage/tests.rs) · [桌面测试](../../crates/desktop/src/app/usage/tests.rs)

[contract]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/contracts/src/usage.ts:10
[drivers]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/provider/builtInDrivers.ts:33
[dispatch]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.ts:84
[cursor-test]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.test.ts:1986
[instances]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.ts:359
[realpath]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.ts:410
[instance-test]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.test.ts:2597
[default-test]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.test.ts:2716
[codex-dirs]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/provider/Drivers/codexUsage.ts:551
[codex-home]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/provider/Drivers/CodexHomeLayout.ts:43
[codex-ledger]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/provider/Drivers/codexUsage.ts:256
[codex-snapshot]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/provider/Drivers/codexUsage.ts:295
[codex-totals]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/provider/Drivers/codexUsage.ts:437
[codex-tier]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/provider/Drivers/codexUsage.ts:524
[claude-dirs]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/provider/Drivers/claudeUsage.ts:135
[claude-record]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/provider/Drivers/claudeUsage.ts:40
[oc-record]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-opencode/src/server/usage.ts:37
[oc-dbs]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-opencode/src/server/usage.ts:151
[oc-rows]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-opencode/src/server/usage.ts:278
[oc-legacy]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-opencode/src/server/usage.ts:391
[oc-dirs]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-opencode/src/server/usage.ts:463
[pi-dirs]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/usage.ts:128
[pi-record]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/usage.ts:54
[pi-test]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.test.ts:1050
[web-env]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/web/src/state/usage.ts:34
[host-id]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.ts:223
[merge-source]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/shared/src/usageMerge.ts:111
[merge-sessions]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/shared/src/usageMerge.ts:248
[merge-test]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/shared/src/usageMerge.test.ts:170
[copy-merge]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/usageAggregation.ts:145
[oc-lineage]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-opencode/src/server/usage.ts:358
[codex-fork]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/provider/Drivers/codexUsage.ts:177
[cross-file]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.ts:1086
[tail-test]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.test.ts:3242
[total]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-core/src/server/usage.ts:37
[tiers]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/usagePricing.ts:254
[pricing]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/usagePricing.ts:345
[pricing-test]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/usagePricing.test.ts:148
[filter]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.test.ts:2970
[rates]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.ts:295
[list-files]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/usageTranscriptReader.ts:77
[scan-window]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.ts:825
[buckets]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/usageAggregation.ts:278
[window-test]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.test.ts:1437
[cache-hit]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.ts:571
[resume]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/usageTranscriptReader.ts:334
[tail]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/usageTranscriptReader.ts:429
[append-test]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.test.ts:3120
[cache-format]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/usageScanCache.ts:13
[persist]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.ts:514
[retained]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.ts:918
[retention-test]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.test.ts:1870
[archive]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.ts:750
[deleted-test]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.test.ts:3330
[coverage]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.ts:879
[requests]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/client-runtime/src/state/server.ts:1614
[refresh-button]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/web/src/components/usage/UsagePage.tsx:301
[refresh-command]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/client-runtime/src/state/usage.ts:46
[inflight]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.ts:1201
[refresh-test]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageService.test.ts:2901
[limits-filter]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/shared/src/usageLimits.ts:162
[limit-sources]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/usage/UsageLimitSources.ts:159
[limit-refresh]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/web/src/components/usage/UsagePage.tsx:255
[ws]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/ws.ts:2786
[codex-limits]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/provider/CodexProvider.ts:707
[codex-live]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/provider/codexUsageLimits.ts:136
[claude-probe]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/provider/ClaudeProvider.ts:545
[claude-limits]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/apps/server/src/provider/claudeUsageLimits.ts:166
[oc-limit-probe]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-opencode/src/server/driver.ts:469
[oc-limits-v2]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-opencode/src/server/v2/usageLimits.ts:71
[oc-limits]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-opencode/src/server/usageLimits.ts:86
[pi-probe]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/driver.ts:149
[pi-live]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-pi/src/server/adapter.ts:1035
[acp-probe]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-acp-registry/src/server/driver.ts:280
[acp-usage]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-acp/src/server/runtimeModel.ts:1648
[acp-turn]: E:/RUST_WORKSPACE/t3coder/refrence/t3code/packages/provider-acp/src/server/adapter.ts:337
