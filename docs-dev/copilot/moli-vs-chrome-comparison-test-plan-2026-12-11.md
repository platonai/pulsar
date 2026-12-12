# B4 框架下 moli × Chrome 对照测试计划

- 日期：2026-12-11
- 代码基线：`4.17.x`（`4.17.7-SNAPSHOT`）
- 被测引擎：moli 1.1.28（非 Chromium，原生 CDP） / Google Chrome（默认通道，Chromium）
- 前置材料：
  - [moli 测试适用性矩阵](moli-browser-test-matrix-2026-12-10.md)（能力边界、A/B/C/D 分档）
  - [moli 未验证项补充测试计划](moli-supplementary-test-plan-2026-12-11.md)（U1–U8、G0 能力探针）
  - [moli crawl/swarm 实测报告](moli-crawl-swarm-test-report-2026-12-10.md)
  - [bot-stealth-probes](../bot-stealth-probes/README.md)（反检测归因探针）
- 目的：回答一个矩阵和补充计划都没有单独回答的问题——**同一个功能、同一份断言，在 moli 与 Chrome 下是否等价；不等价时，是引擎边界、预期差异，还是产品缺陷。**

---

## 1. 目标与非目标

### 1.1 目标

| # | 目标 | 产出 |
|---|---|---|
| 1 | 建立可重复的双引擎对照基线（Chrome 为基线，moli 为候选） | `comparison.json` + 差异表 |
| 2 | 把每条差异归因到具体能力（CDP 方法 / 并发上限 / 窗口模式 / 资源加载 / stealth） | 归因列，不允许「moli 不行」这类结论 |
| 3 | 量化 moli 相对 Chrome 的时延、启动、资源开销 | 性能对比表 |
| 4 | 证明 moli 的能力缺口**显式失败**，而不是静默成功 | 失败语义断言 |
| 5 | 为「哪些用例可以继续跑 moli、哪些必须固定 Chrome」提供决策依据 | 矩阵与回归集更新 |

### 1.2 非目标

- 不为 moli 补齐并发、headed、扩展、PDF、Emulation 等缺失能力。
- 不把 moli 放进 PR 门禁：moli 串行 + 冷启动成本决定它只适合 nightly / 发布前 / 定点验证。
- 不比较两者在真实公网上的绝对排名或速度，只比较同一固定页面集上的相对行为。
- 不重复补充计划的 U1–U8 用例设计，只在其上增加**双引擎对照**维度。

---

## 2. 对照方法与判定模型

### 2.1 控制变量

对照的两个 run 必须只有 `browser.channel` 不同，其余全部一致：

| 变量 | 固定方式 |
|---|---|
| 代码版本 | 同一 commit、同一 runtime bundle |
| 后端 | 各自独立 JVM（REST 测试为 `RANDOM_PORT`，两次 Maven 调用天然隔离） |
| 页面集 | MockSite / `pulsar-tests-common` static fixture，同一 URL |
| 命令参数 | 同一 CLI 参数；并发显式对齐（见 §2.2） |
| 显示模式 | 功能对照双方都用 headless；反检测对照额外加 Chrome headed 基线 |
| 机器与网络 | 同一机器、同一时段、本地 fixture 优先 |
| 测试标签 | 同一 `-Dtest` 清单、同一 `surefire.excludedGroups` |

### 2.2 并发对齐（关键）

moli 的 `maxConcurrentPages = 1`，Chrome 默认 8/2。直接对比吞吐会把「并发差异」误读成「引擎性能差异」。因此每次对照分两档：

| 档位 | Chrome 参数 | moli 参数 | 用途 |
|---|---|---|---|
| **公平档** | `--parallel 1`、`--max-open-tabs 1`、`--max-browser-contexts 1` | 后端自动钳制为 1/1 | 比较单页时延、单页吞吐、资源占用 |
| **产能档** | 默认并发（8/2 或指定值） | 自动钳制 1/1 | 比较「同样批次规模下的总耗时」，结论必须写明并发差异 |

`swarm` 的生效并发要读 CLI 回显值，而不是读请求参数（后端会钳制）。

### 2.3 四分类判定

每条用例只允许落在以下四类之一，并写入对照报告：

| 判定 | 含义 | 关闭条件 |
|---|---|---|
| `SAME-PASS` | 两引擎断言都通过，且产出/语义等价 | 用例入库，moli 可选进入回归集 |
| `DIFF-EXPECTED` | 差异由已声明的能力边界导致（并发=1、无 headed、无扩展、资源默认关闭…） | 文档写明；CLI/工具**显式降级或提示**；断言改为验证该边界 |
| `ENGINE-GAP` | moli 不提供某能力，且当前是静默成功/静默无效果 | compat 层或命令层改为显式非零退出 + 可操作消息；帮助文档更新 |
| `PRODUCT-BUG` | Chrome 对照同样失败（或 Chrome 失败而 moli 通过） | 与引擎无关地修复 + 单测/E2E；两引擎回归通过 |

> `SILENT-NOOP`（命令成功、页面无效果）按最严重处理：它比 `ENGINE-GAP` 更危险，必须升级为显式失败后才能关闭。

### 2.4 差异归因链

任何 `DIFF-EXPECTED` / `ENGINE-GAP` 必须能沿下面这条链落到具体节点，否则视为未完成归因：

```
命令 → MCP 工具 → WebDriver 方法 → CDP domain.method → 引擎实现/能力声明
```

可引用的能力声明源：

- `MoliBinaryResolver.maxConcurrentPages = 1`、`buildCdpStartCommand()`（`--layout`、`--resource`、`--block-private-networks`）
- `MoliCdpEventPatch`（`Network.requestWillBeSent` 缺字段）
- `MoliCdpCommandPatch`（`Runtime.callFunctionOn` realm 守卫）
- `MoliChromeService.closeTab`（`PUT /json/close/{id}` 不支持，走 `Target.closeTarget`）

---

## 3. 对照维度与用例

下表每个维度给出：对照对象、关键断言、可复用的现有资产、以及 moli 的预期归类。**预期归类只是先验，最终以实测为准。**

### D1 导航与页面加载

| ID | 用例 | 断言（两引擎必须同值） | 资产 | moli 先验 |
|---|---|---|---|---|
| N1 | 静态页 `goto` → 等 `load` | `document.title`、`readyState=complete`、最终 URL、`performance.getEntriesByType('navigation')[0].duration` | MockSite `generated/crawl/product/1.html` | SAME-PASS |
| N2 | 跨 scheme 重定向 | 最终 URL 与页面正文 | 已有实测 | SAME-PASS |
| N3 | JS 水合页面 | 水合后的 DOM 文本/字段 | MockSite 水合 fixture | SAME-PASS |
| N4 | 404 / 连接失败 | 非零退出 + 错误文本含状态码/原因 | `assets/error.html`、不可达端口 | SAME-PASS |
| N5 | `wait --network-idle` / `wait --selector` | 等待条件成立且不超时 | `b4/network-fixture.html` | 待验证（依赖 Network 事件补丁） |

### D2 页面交互

| ID | 用例 | 断言 | 资产 | moli 先验 |
|---|---|---|---|---|
| I1 | 主文档 `click` | fixture 记录的点击计数 +1 | `b4/mcp-tool-controller-mouse-fixture.html` | SAME-PASS |
| I2 | iframe 内 `click` / `fill` | frame 内状态变化 | `b4/frame-switch.html` + `frame-inner.html` | SAME-PASS（compat 修复后） |
| I3 | `fill` + 键盘输入 | `input` 事件计数、最终 value、光标位置 | `b4/mcp-tool-controller-form-fixture.html`、`keyboard-fixture.html` | SAME-PASS |
| I4 | hover / scroll / drag | fixture 副作用（`data-*` 标记） | `b4/drag-test.html` | 待验证（依赖 `--layout`） |
| I5 | 焦点与选区 | `document.activeElement`、`selectionStart` | 同 I3 | SAME-PASS（realm 修复后） |
| I6 | `isTrusted` 事件 | fixture 记录 `event.isTrusted` | 新增 `b4/event-trust-fixture.html` | 待验证 |

### D3 采集与提取

| ID | 用例 | 断言 | 资产 | moli 先验 |
|---|---|---|---|---|
| C1 | 单页 X-SQL | 每字段值与 Chrome 逐字段相等（空值归一化后） | `CommandXSqlTest` | SAME-PASS |
| C2 | crawl d0 / d1 / d2 | 页面 URL 集合、行数、字段值；`parallelTabs=1` | `CrawlXSqlE2ETest`、`CrawlLinkDiscoveryTest` | SAME-PASS |
| C3 | HTML snapshot capture/query/export | 归一化后 DOM 文本指纹、字段值 | `HtmlSnapshotScenariosE2ETest` | 待补（1d/1f/1g…） |
| C4 | swarm 串行批次 | 任务终态、结果行数、`maxOpenTabs` 回显 | `SwarmCrawlFixtureTest` | SAME-PASS |

### D4 会话状态

| ID | 用例 | 断言 | 资产 | moli 先验 |
|---|---|---|---|---|
| S1 | cookie path 作用域 | 深路径仅在该路径可见 | `StorageStateCookiePathE2ETest` | SAME-PASS |
| S2 | storage state export/import | 导入后 cookie/localStorage 内容 | 同上 | 待验证 |
| S3 | 多 tab new/list/select/close | GUID 列表、关闭后不再出现 | `MCPToolControllerE2ETest` | SAME-PASS（close 修复后） |
| S4 | profile 语义 | Chrome 有 `user-data-dir`，moli 无 | — | DIFF-EXPECTED（文档化） |

### D5 诊断链路

| ID | 用例 | 断言 | 资产 | moli 先验 |
|---|---|---|---|---|
| G1 | `console`（log/warn/error） | 条目存在性与级别过滤 | `assets/consolelog.html`、`b4/console-probe-fixture.html` | 待验证 |
| G2 | `errors` 未捕获异常 | 异常文本与来源；空结果必须能解释 | `assets/error.html` | 待验证 |
| G3 | dialog pending/accept/dismiss | 类型、消息、处理后页面状态 | `b4/mcp-tool-controller-interactive-fixture.html` | 待补 `dialog-status` |
| G4 | `network requests` | 请求 URL 集合、额外头可见性 | `b4/network-fixture.html` | 待验证 |
| G5 | raw `cdp` 透传 | `Runtime.evaluate`、`Page.getFrameTree` 结果形状 | — | 待 G0 结论 |
| G6 | `tool list` / `tool call` | 列表与调用一致 | — | SAME-PASS（引擎无关） |

### D6 资源与媒体

| ID | 用例 | 断言 | 资产 | moli 先验 |
|---|---|---|---|---|
| R1 | `screenshot` | 非空载荷、尺寸、非全白 | `MCPToolControllerE2ETest` | SAME-PASS |
| R2 | `pdf` | 文件非 0 字节、页数合理 | — | 待 G0 |
| R3 | 图片/字体/视频加载 | `naturalWidth>0`、`document.images.length`；默认与 `moli.resource=true` 两档 | `plugin-image-detection-download` | DIFF-EXPECTED（默认不加载） |
| R4 | 下载 | 文件存在、内容正确、无 `.crdownload` | `b4/download-test.html` | 待 G0 |
| R5 | upload | `DOM.setFileInputFiles` 生效 | `MCPToolControllerE2ETest` | SAME-PASS |

### D7 设备与网络模拟

| ID | 能力 | 断言 | moli 先验 |
|---|---|---|---|
| E1 | geolocation | `window.geolocationPromise` 值 | 待 G0 |
| E2 | offline | `goto` 失败且原因明确；关闭后恢复 | 待 G0 |
| E3 | extra headers | 请求头在 `network requests` 可见 | 待 G0 |
| E4 | emulated media | `matchMedia('(prefers-color-scheme: dark)')` | 待 G0 |
| E5 | device metrics | `innerWidth`、`devicePixelRatio` | 待 G0 |
| E6 | resize | 视口尺寸变化 | 待 G0 |

> 每一项都要配合页面副作用断言，防止把「返回成功但无效果」误判为 PASS。

### D8 运行时与资源

| ID | 用例 | 断言 | 资产 |
|---|---|---|---|
| T1 | 启动到 ready | `open` 到首个 `snapshot` 成功的时间 | CLI 计时 |
| T2 | close 回收 | close 后引擎子进程消失 | `NonChromiumBrowserSmokeTest` |
| T3 | 20 轮 open/close | 子进程数归零；RSS 增长阈值 | 新增脚本 |
| T4 | 并发钳制 | swarm 回显 `1/1` | `SwarmConcurrencyClampTest` + E2E |
| T5 | 30 分钟连续 crawl | 无挂起、无泄漏、最终任务数为预期 | 新增长跑脚本 |
| T6 | headed 行为 | moli：显式 headless 或明确拒绝；禁止「成功但无窗口」 | G7-2 |

### D9 反检测对照

对照三方：**Chrome headless / Chrome headed / moli**（moli 恒 headless）。

| ID | 读取项 | 方法 | 判定 |
|---|---|---|---|
| A1 | `navigator.webdriver` | `eval` | moli 必须为 `false` 或显式说明 |
| A2 | `navigator.userAgent` / UA-CH | `eval` + `navigator.userAgentData` | 不得出现 `Headless` 以外的额外自动化标记 |
| A3 | `window.chrome`、plugins、languages | 探针 JSON | 差异逐项解释 |
| A4 | WebGL renderer、canvas hash | 探针 JSON | 记录差异，不作硬断言 |
| A5 | `Function.prototype.toString` 原生性 | `bot-stealth-probes/native-tostring.js` | moli 不得因 Browser4 注入而多出 Proxy 信号 |
| A6 | 事件 `isTrusted` | 交互 fixture | click/type 必须走可信路径 |
| A7 | creepjs / rebrowser 分数 | `creep-blocks.js`、`plain-rebrowser.mjs` | 只作归因参考，不作门禁 |

### D10 真实站点抽样

固定 3–5 个稳定站点（如 `example.com`、`books.toscrape.com`、`quotes.toscrape.com`、`news.ycombinator.com`），只断言**结构性结果**（标题、条目数、字段值），不对耗时排名。

> 采集类重负载任务不得使用持有社交账号登录态的浏览器实例（见项目约束）；真实站点抽样一律用 TEMPORARY profile、headless。

---

## 4. 一致性阈值

### 4.1 功能与数据

- 断言层：两引擎都必须 `PASS` 才记 `SAME-PASS`；一过一败必须归入 `DIFF-EXPECTED` / `ENGINE-GAP` / `PRODUCT-BUG`。
- 数据层：X-SQL / snapshot 结果做归一化后逐字段比较：
  - 去首尾空白、合并连续空白、绝对 URL 归一（去掉临时端口差异）；
  - 数值列允许 ±0 误差（同一 fixture 应完全相同）；
  - 空字符串、`null`、缺失列三者视为同一种「无值」。
- 页面集合：crawl 的发现 URL 集合必须相等；顺序不比较。

### 4.2 性能（初始候选阈值，B0 标定后固化）

| 指标 | 候选阈值 | 说明 |
|---|---|---|
| 单页 `goto` P50 时延 | moli ≤ 3.0 × Chrome(headless, 并发 1) | 首次运行只记录，不判定 |
| 单页 X-SQL 提取 P50 | moli ≤ 3.0 × Chrome | 同上 |
| 启动到 ready | moli ≤ 2.0 × Chrome | 冷启动，各 5 次取中位数 |
| 空闲 RSS | moli ≤ 1.0 × Chrome | 记录实际值，不设硬门禁 |
| 批次总耗时（产能档） | 只报告，不判定 | 并发不同，不可比 |

采样方法：预热 1 次（丢弃）、正式 5 次、取 P50 与 P90；同一时段、同一机器；记录引擎版本与 bundle 版本。

### 4.3 稳定性与资源

- T2：close 后引擎进程必须消失（已有断言）。
- T3：20 轮 open/close 后子进程数为 0；RSS 增长 < 10%（以第 5 轮为基准）。
- T5：长跑期间任务失败率不高于 Chrome 同批次；无 hang（超过任务预算即失败并输出诊断）。

---

## 5. 执行机制

### 5.1 双跑脚本

已落地 `bin/tests/run-channel-comparison.ps1`（与 `run-moli-regression.ps1` 同目录、同风格），stage 清单在同目录的 `channel-comparison-stages.psd1`（当前有 `smoke`、`core`、`interaction`、`swarm`、`boundary`；`diagnostics` 等新增测试类落地后再加）：

```powershell
pwsh bin/tests/run-channel-comparison.ps1 `
  -Baseline chrome `
  -Candidate moli `
  -Stage core,interaction `
  -Repeat 5 `
  -Out target/comparison/20261211-101500
```

职责：

1. 检查 moli 二进制；默认在 Windows 上停止命令行含 `.browser4|PULSAR` 的残留自动化 Chrome（`-KeepStaleChrome` 可跳过）。这些进程锁 profile 并挤占测试 JVM 的堆。
2. 对每个 stage，依次以 `-Dbrowser.channel=chrome` 和 `-Dbrowser.channel=moli` 调用**两次独立的 Maven 进程**。
3. 每次 Maven 前清空目标模块的 `target/surefire-reports`，避免上一轮（或上一次会话）的旧 XML 混入对比。
4. 每次 Maven 结束后复制 `TEST-*.xml` 到 `<Out>/runs/<channel>/<stage>/round-NN/<module>/`，并统计失败数。
5. 默认追加 `-Dcritical.memory.threshold.MiB=600`：15 模块 reactor + 串行引擎会把测试 JVM 的堆压力推过产品默认门槛，驱动池会以 `1601` 拒绝页访问，看起来像浏览器失败。`-CriticalMemoryThresholdMiB 0` 可恢复产品默认。
6. 失败判定读 Surefire XML，而不是 Maven 退出码：实测 Maven JVM 被内存压力杀死时，`mvnw.cmd` 可能留下 0，而 fork 出的测试 JVM 仍在跑。
7. 基线失败立即终止（基线不可信时任何候选差异都无法归因）；候选失败只记录并继续。
8. 调用聚合脚本生成 `comparison.json` 与 `comparison.md`。

Stage 定义集中在一个数据文件，避免与 `run-moli-regression.ps1` 各维护一份。

### 5.2 聚合脚本

新增 `bin/tests/summarize-channel-comparison.ps1`：

- 解析两侧 surefire XML：`testcase` 的 `name`、`classname`、`time`、`failure/error/skipped`。
- 按 `classname#name` 对齐，输出：`both-pass`、`only-chrome`、`only-moli`、`both-fail`。
- 合并 `comparison-meta.json`（引擎版本、bundle 版本、命令、时间、并发档位、性能采样）。
- 生成 markdown 差异表，列：`ID | 维度 | 用例 | Chrome | moli | 判定 | 归因 | 证据`。
- 判定默认由规则推导（both-pass → SAME-PASS；only-moli → PRODUCT-BUG 候选；both-fail → PRODUCT-BUG），人工复核后写入报告。

### 5.3 环境前置

```powershell
# moli 安装（缺失时）
pwsh bin/install-non-chromium-browsers.ps1 -Only Moli

# 关闭私网屏蔽（MockSite / 127.0.0.1 必需）
$env:BROWSER4_SERVER_OPTS = '-Dmoli.block-private-networks=false'

# 清理残留自动化 Chrome（profile 锁会导致 M-2 回退链）
Get-Process chrome -ErrorAction SilentlyContinue |
  Where-Object { (Get-CimInstance Win32_Process -Filter "ProcessId=$($_.Id)").CommandLine -match '\.browser4|PULSAR' } |
  Stop-Process -Force
```

注意：

- JUnit / REST 的 `-D` 由 surefire 透传给 fork 出的测试 JVM；`BROWSER4_SERVER_OPTS` 只对 CLI 启动的独立后端有效。
- `moli.path` 未在 PATH 时通过 `-Dmoli.path=<abs>` 指定。
- Chrome 侧显式写 `-Dbrowser.channel=chrome`，不要依赖「默认通道」这一隐式条件。

### 5.4 命令样例

```powershell
# REST / JUnit：Chrome 基线（公平档：并发 1）
.\mvnw.cmd -B -DrunRestTests=true -pl browser4-tests/browser4-rest-tests -am test `
  "-Dtest=CrawlXSqlE2ETest,CommandXSqlTest,CrawlLinkDiscoveryTest" `
  -Dsurefire.failIfNoSpecifiedTests=false "-Dsurefire.excludedGroups=ManualOnly,RequiresAI" `
  -Djacoco.check.skip=true "-Dcritical.memory.threshold.MiB=600" "-Dbrowser.channel=chrome"

# REST / JUnit：moli 候选
.\mvnw.cmd -B -DrunRestTests=true -pl browser4-tests/browser4-rest-tests -am test `
  "-Dtest=CrawlXSqlE2ETest,CommandXSqlTest,CrawlLinkDiscoveryTest" `
  -Dsurefire.failIfNoSpecifiedTests=false "-Dsurefire.excludedGroups=ManualOnly,RequiresAI" `
  -Djacoco.check.skip=true "-Dcritical.memory.threshold.MiB=600" "-Dbrowser.channel=moli" "-Dmoli.block-private-networks=false"

# CLI 层：同一会话名下切换通道，便于人工复核
./b4w.ps1 -s cmp-chrome open --headless --channel chrome https://example.com
./b4w.ps1 -s cmp-moli  open --headless --channel moli  https://example.com
./b4w.ps1 -s cmp-chrome eval "document.title"
./b4w.ps1 -s cmp-moli  eval "document.title"
```

真实站点场景（real-world）必须在任务文案或 agent 指令中显式写 `--channel moli`；agent 不会自动选择 moli。

---

## 6. 批次计划

| 批次 | 内容 | 进入条件 | 完成标志 |
|---|---|---|---|
| **B0 基线标定** | 记录引擎/Chrome 版本、bundle 版本、机器、并发档位；复用补充计划 G0 的 CDP 能力探针；性能首次采样 | 无 | `comparison-meta.json` + 能力清单；性能阈值确认或调整 |
| **B1 核心采集** | D1、D3、D4 的 P0 用例 | B0 完成 | 全部有 `SAME-PASS` / 归类结论 |
| **B2 交互与诊断** | D2、D5 | B1 完成 | 交互主路径一致；诊断缺口显式化 |
| **B3 边界行为** | D6、D7、D8 中能力缺口项（PDF、下载、Emulation、headed、扩展、capture-ignore） | B0 完成 | 每项 `ENGINE-GAP` 都有非零退出与可操作消息，无 `SILENT-NOOP` |
| **B4 性能与稳定性** | D8 的 T1/T3/T5 + D6/D9 采样 | B1 完成 | 性能表 + 20 轮/长跑报告；无泄漏 |
| **B5 真实站点抽样** | D10 + 矩阵中「应通过」的 real-world 场景 | B2 完成 | 每场景 `PASS/FAIL + 失败步骤 + 归因` |

执行顺序原则：**先探针后断言**（避免把「未实现」误判为产品缺陷），**每组都跑 Chrome 对照**（区分引擎边界与产品缺陷）。

---

## 7. 结果记录模板

```text
ID: C2-d1-moli
维度: D3 采集与提取
命令: crawl -d 1 --parallel 1 --sql @q.sql http://127.0.0.1:<port>/generated/crawl/
Chrome: PASS (7 页 / 42 行 / P50 1.8s)
moli:   PASS (7 页 / 42 行 / P50 19.4s)
判定: SAME-PASS（时延差异记录为性能观察，不判失败）
归因: 无
证据: target/comparison/<runId>/{chrome,moli}/core/TEST-*.xml
关闭: 已入库；moli 进入 run-moli-regression Stage 2
```

每条用例至少包含：ID、维度、命令、两侧结果、判定、归因、证据路径、关闭动作。

---

## 8. 调度与触发条件

| 触发 | 执行范围 | 位置 |
|---|---|---|
| 开发者本地改动浏览器相关路径 | 对应 stage（`-Stage core`） | 手工 |
| moli 版本升级 / compat 层变更 | B0 + B1 + B3 | 手工或 nightly |
| 发布前 | B1 + B2 + B4 | 发布清单 |
| 每周 | moli 最小回归（已有脚本） | CI 周任务 |
| 每月或大版本 | 完整 B0–B5 | 手工，报告归档 |

不进入 PR 门禁；`E2ETest` / `RequiresBrowser` 标签已默认被 PR 门禁排除。

---

## 9. 准出标准

1. 计划内每条用例都有 `SAME-PASS` / `DIFF-EXPECTED` / `ENGINE-GAP` / `PRODUCT-BUG` 之一，附证据路径。
2. 所有 `ENGINE-GAP`：CLI/工具显式非零退出 + 可操作消息；帮助或技能文档写明限制；无 `SILENT-NOOP`。
3. 所有 `PRODUCT-BUG`：Chrome 对照验证后修复，带单测/E2E；两引擎回归通过。
4. 性能与资源有 B0 标定值与 B4 实测值，差异超过阈值时给出结论（接受 / 需优化 / 引擎限制）。
5. `run-channel-comparison.ps1` 能在干净环境一条命令产出 `comparison.json` + `comparison.md`。
6. 矩阵文档、`docs/browser-kernel-support.md`、`skills/browser4-cli/references/browser-moli.md` 同步更新。
7. 兼容性改动只落在 `ai.platon.pulsar.browser.compat.patch.moli`；核心语义改动按仓库规范单独审批。

---

## 10. 风险与对策

| 风险 | 影响 | 对策 |
|---|---|---|
| 把并发差异误读为性能差异 | 结论错误 | 公平档强制并发 1；产能档单独报告 |
| 「空成功」掩盖引擎缺口 | 误判 `SAME-PASS` | 每个 CDP 能力都配页面副作用断言（D7/D6） |
| 探针结论随 moli 升级失效 | 报告过期 | 探针参数化版本号；升级时重跑并对比 JSON |
| Chrome 侧残留进程锁 profile | 启动失败、假阴性 | 运行前清理；失败重跑一次再定性 |
| headless 与 headed 指纹差异 | 反检测结论漂移 | 反检测固定三方基线；功能对照统一 headless |
| 真实站点波动 / 反爬 | 偶发失败 | 只用稳定 fixture 与少量稳定站点；失败重跑一次再定性 |
| 把引擎适配修进核心 | 违反兼容策略 | 缺口只做显式失败/降级；核心改动单独审批 |
| 串行引擎拉长 CI | 门禁变慢 | 不进入 PR 门禁；nightly/手工执行 |

---

## 11. 与现有资产的关系

| 资产 | 职责 | 本计划如何复用 |
|---|---|---|
| [moli 测试适用性矩阵](moli-browser-test-matrix-2026-12-10.md) | 单引擎能力边界与 A/B/C/D 分档 | 提供用例池与 moli 先验归类 |
| [moli 未验证项补充测试计划](moli-supplementary-test-plan-2026-12-11.md) | U1–U8 的闭环设计、G0 探针 | B0 直接复用 G0；U1–U8 作为单侧用例，本计划增加双引擎对照 |
| `bin/tests/run-moli-regression.ps1` | moli 最小回归 | 保持原有最小集不变；双跑脚本使用独立的 `channel-comparison-stages.psd1`，避免改动已验证的回归入口 |
| `bin/tests/test.ps1` | 分档测试入口（fast/it/e2e/rest/…） | 双跑脚本内部调用同款 Maven 参数 |
| `NonChromiumBrowserSmokeTest` | 启动/关闭/进程回收 | D8 T2 直接用 |
| `bot-stealth-probes/` | 反检测归因探针 | D9 A5/A7 直接用 |
| `api/system/status`、`api/system/browsers` | 运行时 heap/driver 报告 | D8 RSS/会话采集（CLI 独立后端） |

---

## 12. 进展与下一步

已完成（2026-12-11）：

1. 落地 `bin/tests/channel-comparison-stages.psd1`（`smoke` / `core` / `interaction` / `swarm`）。
2. 落地 `bin/tests/run-channel-comparison.ps1` 与 `bin/tests/summarize-channel-comparison.ps1`。
3. 执行 B0（smoke）与 B1（core），结果见附录 A；两侧均全绿，无差异。

待办：

1. B4：用 `-Repeat 5` 重新采样，替换 §4.2 的候选阈值。首轮（B1/B2）只有单次采样，只能作观察，不能作标定值；moli 在本地 fixture 上并不慢于 Chrome，需要重复运行区分冷启动与稳态。
2. B2 剩余：`interaction` 已覆盖 `MCPToolControllerE2ETest` 的 18 个用例；D2 的 hover/scroll/drag、`isTrusted` 事件轨迹仍需要新增浏览器级测试或 real-world 场景。`InteractivePagesTest` / `AccessibilityAndDragDropTest` 是静态 HTML 资源检查（`TestInfraCheck`，不启动浏览器），不能作为引擎交互对照。
3. B3：`boundary` 首项（`CaptureIgnoreDomFeaturesE2ETest`）为 SAME-PASS；其余能力项（PDF、下载、Emulation、headed、扩展、资源加载）仍需 G0 探针与对应的显式失败断言。
4. B5：真实站点抽样的场景脚本化。

---

## 附录 A：首次执行记录（2026-12-11）

### A.1 环境

| 项 | 值 |
|---|---|
| OS | Windows 10.0.26300 |
| Java | 25.0.3 |
| Chrome | 159.0.8154.58 |
| moli | 1.1.28 |
| commit | `62fb29e5408ba70936994290bc5e48ce5169eafe` |
| 并发 | 测试自带 `parallelTabs`（moli 侧由引擎钳制为 1） |

### A.2 B0 smoke

命令：`pwsh bin/tests/run-channel-comparison.ps1 -Stage smoke -Out target/comparison/20261211-b0-smoke`

| 用例 | Chrome | moli | 判定 |
|---|---|---|---|
| `NonChromiumBrowserSmokeTest`（5 个用例） | 5/5 | 5/5 | SAME-PASS |

产物：`target/comparison/20261211-b0-smoke/comparison.{json,md}`。

### A.3 B1 core

命令：`pwsh bin/tests/run-channel-comparison.ps1 -Stage core -Out target/comparison/20261211-b1-core`

| 测试类 | Chrome | moli | 判定 |
|---|---|---|---|
| `CrawlXSqlE2ETest` | 2/2 | 2/2 | SAME-PASS |
| `CommandXSqlTest` | 2/2 | 2/2 | SAME-PASS |
| `CrawlLinkDiscoveryTest` | 3/3 | 3/3 | SAME-PASS |
| `HtmlSnapshotScenariosE2ETest` | 39/39 | 39/39 | SAME-PASS |
| `StorageStateCookiePathE2ETest` | 4/4 | 4/4 | SAME-PASS |
| **合计** | **50/50** | **50/50** | **50/50 SAME-PASS** |

Maven 墙钟：Chrome 495.5 s，moli 295.0 s（构建占大头；两侧都是单次运行，不作性能结论）。

首轮观察（仅记录，不判定）：本地 fixture 上 moli 的单条用例耗时是 Chrome 的 0.36–0.7 倍。这与「moli 串行、单页 5–19 s」的旧结论不矛盾——旧结论测的是本地 MockSite 的端到端 crawl，本次是测试内已预热的单页操作。

产物：`target/comparison/20261211-b1-core/comparison.{json,md}`。

### A.4 首次运行暴露的问题与修复

| 问题 | 现象 | 修复 |
|---|---|---|
| 残留自动化 Chrome | 26 个 4 小时前启动的 Chrome 锁着 profile，测试 JVM 堆压力升高，`CommandXSqlTest` 以 `1601`（驱动池 critical memory）失败，基线不可信 | 脚本默认停止命令行含 `.browser4|PULSAR` 的 Chrome；`-KeepStaleChrome` 可跳过 |
| JVM 堆门槛 | 15 模块 reactor + 串行引擎让测试 JVM 剩余堆低于产品默认 reserve，驱动池拒绝创建驱动 | 默认追加 `-Dcritical.memory.threshold.MiB=600`（`-CriticalMemoryThresholdMiB 0` 关闭） |
| 陈旧 Surefire 报告 | `target/surefire-reports` 中上一次会话的 XML 被一起复制，对比里出现未运行的测试类 | 每次 Maven 前清空目标模块的报告目录 |
| 退出码不可靠 | Maven JVM 被内存压力杀死后 `mvnw.cmd` 留下 0，而 fork 的测试 JVM 继续输出 | 失败判定改读 Surefire XML 的 `failures/errors`；无报告也视为失败 |

### A.5 B2 interaction + B3 boundary（2026-12-11）

命令：`pwsh bin/tests/run-channel-comparison.ps1 -Stage interaction,boundary -Out target/comparison/20261211-b2-b3`

| 用例 | Chrome | moli | 判定 |
|---|---|---|---|
| `MCPToolControllerE2ETest`（18 个非 RequiresAI 用例） | 18/18 | 18/18 | SAME-PASS |
| `CaptureIgnoreDomFeaturesE2ETest`（含基类 smoke） | 2/2 | 2/2 | SAME-PASS |
| **合计** | **20/20** | **20/20** | **20/20 SAME-PASS** |

Maven 墙钟：interaction Chrome 225.8 s / moli 157.3 s；boundary Chrome 120.1 s / moli 107.0 s。

首轮观察（只记录，不判定）：

- moli 在交互路径上与 Chrome 一致：表单/导出、存储状态、滚轮、frame 切换、mouse/dialog/tab、batch 全部同结果。
- 单条用例耗时 moli 普遍更低，例如 `testFormControlsAndExports` 5.26 s → 0.47 s、`testStorageStateTools` 4.48 s → 0.16 s。差距里包含 Chrome 侧的首次驱动初始化成本，需 B4 用 `-Repeat 5` 分离稳态与冷启动。
- `CaptureIgnoreDomFeaturesE2ETest` 验证的是产品侧 `ignoreDOMFeatures` 标志在 capture 后被恢复（pipeline load 仍计算 DOM features），不是 Chrome 专属 CDP 能力，所以 moli 通过；该用例不能替代真正的 Chrome-only 能力探针（D7/D6）。

`-RequiresAI`：`MCPToolControllerE2ETest` 中两个 `@Tag("RequiresAI")` 用例（`testAgentExtractAndSummarizeTools`、`testAgentRunStatusAndResultTools`）依赖模型与外部 CLI。首次运行没有排除它们，其中 `testAgentRunStatusAndResultTools` 因 CLI 解析出 `localhost:0`、`allowServerAutoStart=false` 而超时失败，基线不可信。脚本现在默认 `-Dsurefire.excludedGroups=ManualOnly,RequiresAI`，与 CI 的 AI 排除策略一致。

### A.6 复现

```powershell
pwsh bin/tests/run-channel-comparison.ps1 -Stage smoke,core,interaction,boundary -Repeat 1
# 产物：target/comparison/<timestamp>/comparison.{json,md}
```