# moli × Chrome 公平性能对比测试计划

- 日期：2026-12-12 01:30（Asia/Shanghai）执行
- 代码基线：`4.17.x`（`4.17.7-SNAPSHOT`）
- 关联：[总对比计划](moli-vs-chrome-comparison-test-plan-2026-12-11.md)、[moli 适用性矩阵](moli-browser-test-matrix-2026-12-10.md)
- 脚本：[run-fair-comparison.ps1](file:///D:/workspace/Browser4/Browser4-4.17/bin/tests/run-fair-comparison.ps1)

## 1. 目的

回答一个比「一次跑下来谁快」更严格的问题：**在消除冷启动、并发差异、执行顺序和机器负载干扰后，moli 与 Chrome 在单页/单会话路径上的稳态耗时差异是多少，且这个差异是否稳定。**

首轮（B1/B2/B3）已经给出方向性观察：moli 在本地 fixture 上合计耗时约为 Chrome 的 61%–66%。但那一轮是单次采样、未预热、Chrome 先跑，不能作为结论。本计划只做公平化后的重复测量。

## 2. 首轮中的不公平因素

| 不公平因素 | 首轮表现 | 本计划的处理 |
|---|---|---|
| 冷启动 | Chrome 每轮第一个测试类包含驱动/页面初始化成本 | 每通道预热 1 轮并丢弃 |
| 单次采样 | 每用例只有 1 个样本，无法区分噪声与差异 | 每通道 5 轮，报告中位数与 P90 |
| 执行顺序 | 先跑完 Chrome 再跑 moli，机器状态可能漂移 | 交替执行 chrome → moli → chrome → moli |
| 并发差异 | moli `maxConcurrentPages=1`，Chrome 默认并行 | `fair` stage 只包含单页/单会话用例；多页 crawl 归入 `throughput`，只报告不判定 |
| 构建时间污染 | Maven 墙钟包含 15 模块 reactor 构建 | 主指标用 Surefire `testcase time`；墙钟单独记录 |
| 环境干扰 | 26 个残留自动化 Chrome、用户后端占内存 | 运行前清理残留 Chrome、停止 18182 后端、记录 CPU/内存/电源计划 |
| 测试自身波动 | `RequiresAI` 用例依赖模型与外部 CLI | 默认排除 `ManualOnly,RequiresAI` |

## 3. 被测范围

### 3.1 公平档（`fair` stage，判定快慢）

| 测试类 | 说明 | 首轮单轮耗时（Chrome / moli） |
|---|---|---|
| `CommandXSqlTest` | 单页 X-SQL 提取 | 22.6s / 13.8s |
| `HtmlSnapshotScenariosE2ETest` | 39 个单页 snapshot 场景 | 226.2s / 106.5s |
| `StorageStateCookiePathE2ETest` | 会话/cookie 状态 | 23.3s / 11.4s |
| `MCPToolControllerE2ETest` | 18 个单页交互用例（排除 2 个 RequiresAI） | 82.9s / 52.9s |

选择标准：一个用例只驱动一个页面或一个会话，不触发多 tab 并发。这样两边的并发设置相同，测到的是引擎本身而不是调度器。

### 3.2 产能档（`throughput` stage，只报告）

| 测试类 | 为什么单独报告 |
|---|---|
| `CrawlLinkDiscoveryTest` | 多页链接发现，Chrome 侧 `parallelTabs` 可能 >1，moli 被钳制为 1 |
| `CrawlXSqlE2ETest` | 多页 crawl，同上 |

产能档的结论必须写成「相同批次规模下的总耗时」，并注明「moli 串行、Chrome 并行」，不能直接换算成单页快慢。

## 4. 采样设计

| 项 | 值 |
|---|---|
| 预热 | 每通道 1 轮，丢弃 |
| 测量轮次 | 每通道 5 轮 |
| 顺序 | 交替：chrome → moli → chrome → moli … |
| 主指标 | 每用例每轮的 Surefire `testcase time`（秒） |
| 汇总指标 | 跨轮中位数、P90、min/max、moli/chrome 中位数比值 |
| 参考指标 | 每轮 Maven 墙钟（含构建，仅用于发现异常） |

每一轮都是独立的 Maven 进程、独立的 Spring 测试上下文、独立的浏览器进程，避免状态跨轮残留。

## 5. 判定规则

1. **用例级**：用跨轮中位数计算 `ratio = moli / chrome`。
   - `ratio < 0.90` → moli 更快
   - `ratio > 1.10` → Chrome 更快
   - `0.90 ≤ ratio ≤ 1.10` → 持平（噪声带）
2. **稳定差异**：5 轮中至少 4 轮的 moli 中位数落在同一侧，才算「稳定」；否则只写「方向一致但波动」。
3. **汇总级**：报告两侧「用例中位数之和」的比值，但不把它当作单一分数——它会被耗时长的大用例（HtmlSnapshot）主导。
4. **异常优先**：任一轮基线失败，本轮结果作废并停止；任一轮候选出现失败用例，该用例标记为异常，不参与快慢统计。
5. **不做外推**：结论只覆盖 `fair` stage 的单页路径；多页并发、启动时间、内存占用不在本计划结论内。

## 6. 环境控制

运行前（脚本自动执行）：

- 停止命令行含 `.browser4|PULSAR` 的残留自动化 Chrome（`-KeepStaleChrome` 可跳过）。
- 停止监听 18182 的 Browser4 后端（`-KeepBackend` 可跳过），避免其 JVM 与浏览器和被测 JVM 争抢 CPU/内存。
- 记录 CPU 型号/逻辑核数、总内存/空闲内存、电源计划、OS 版本、Chrome/moli/Java 版本。

运行期间的人工约束：

- 不在同一台机器上跑其他构建、测试或浏览器任务。
- 使用同一电源计划与同一网络环境；只用本地 MockSite fixture，不访问公网。
- 笔记本接通电源（电池模式的 CPU 调度会改变结果）。

已知不可控因素：Windows Defender 实时扫描、系统更新、后台索引。若某一轮墙钟明显偏离其余轮次，报告中标注该轮可疑，但不自动剔除（剔除规则需事先固定，不能事后挑选）。

## 7. 执行

```powershell
pwsh bin/tests/run-fair-comparison.ps1 `
  -Stage fair `
  -Warmup 1 `
  -Rounds 5 `
  -Out target/comparison/fair-20261212-0130
```

时间预算（基于首轮单轮耗时）：

| 阶段 | 估算 |
|---|---|
| 预热（chrome + moli） | ~13 分钟 |
| 5 轮测量（每轮 chrome ~7.5 分钟 + moli ~4.7 分钟） | ~61 分钟 |
| 环境准备与汇总 | ~3 分钟 |
| **合计** | **约 75–90 分钟** |

产物：

- `target/comparison/fair-20261212-0130/fair-metrics.json` / `.md` —— 每用例中位数/P90、比值、汇总
- `comparison.json` / `.md` —— 由 `summarize-channel-comparison.ps1` 生成的逐用例对齐与差异表
- `comparison-meta.json` —— 版本、环境快照、每轮墙钟
- `runs/<channel>/fair/round-NN/` —— 原始 Surefire XML

失败处理：基线（Chrome）任一轮失败会立即中止并保留现场；候选失败只记录不中止。中止后不自动重试，避免在异常机器状态下刷数据。

## 8. 凌晨一点半调度

一次性任务，2026-12-12 01:30（Asia/Shanghai）执行上面命令，输出固定到 `target/comparison/fair-20261212-0130`。任务完成后读取 `fair-metrics.md` 与 `comparison.md`，按 §5 的规则给出结论，并明确标注「仅覆盖单页路径」。

调度状态：已创建，任务 ID `e576873e`，名称「moli vs Chrome 公平性能对比」，下次运行 `2026-12-12T01:30:00+08:00`。

调度不改变上述协议；若机器在 01:30 不可用或 moli 缺失，任务失败并保留原因，不自动重试。

## 9. 结果记录模板

```text
Run: fair-20261212-0130
Rounds: 5 measured / 1 warmup discarded / alternating
Environment: <CPU>, <RAM>, <power plan>, Chrome <ver>, moli <ver>

Fair (single-page) cases: N
Chrome median sum: X s | moli median sum: Y s | moli/chrome = Z
moli faster: a cases | Chrome faster: b cases | tie: c cases

Stable moli wins:
  - <test>: chrome median A s (P90 A') vs moli median B s (P90 B'), ratio R

Stable Chrome wins:
  - <test>: ... ratio R

Caveats:
  - single-page only; multi-page throughput reported separately
  - one round deviated by >2x? <yes/no + round id>
```