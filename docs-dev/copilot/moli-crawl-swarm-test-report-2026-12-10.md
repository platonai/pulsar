# moli 通道 crawl / swarm 实测报告（复杂场景）

- 日期：2026-12-10
- 代码：`4.17.x`，`4.17.6-SNAPSHOT`（含 `30eb3d173b fix(swarm): rebind the crawl loop when its fetch session is closed or replaced`）
- 通道：moli 1.1.28（`%LOCALAPPDATA%\Moli\bin\moli.exe serve --host … --port … --layout`）
- 后端：源码 dev 后端 `http://127.0.0.1:18999`（由 `./b4w.ps1` 自动构建 bundle 后启动）
- 测试站点：MockSite `http://127.0.0.1:18080`（`/ec/` 1 首页 + 20 类目 + 101 商品）
- 测试资产：`.test/moli-scenarios/`（`seed-products-5.txt`、`seed-mixed.txt`、`extract-products.sql`、`extract-listing.sql`、`crawl-products.csv`；该目录已被 `.gitignore` 忽略）

> 说明：本报告只覆盖 moli 通道，结论不可直接外推到其他引擎（chrome 仅作对照组）。

---

## 1. 测试环境与关键前置条件

| 项 | 值 / 注意事项 |
|---|---|
| moli 二进制 | `C:\Users\pereg\AppData\Local\Moli\bin\moli.exe`（1.1.28） |
| 启动参数 | resolver 生成：`serve --host <host> --port <port> --layout` |
| **localhost 可达性** | `MoliBinaryResolver.buildCdpStartCommand` 在未配置时默认追加 `--block-private-networks`，会屏蔽 127.0.0.1。本地测试必须设置 `BROWSER4_SERVER_OPTS="-Dmoli.block-private-networks=false"` 后再启动后端 |
| 并发上限 | resolver 声明 `maxConcurrentPages = 1`，swarm 会话被钳制为 `maxOpenTabs=1 / maxBrowserContexts=1`，fetch 层用 per-channel 信号量串行化 |
| 环境清理 | 机器上遗留的 `PULSAR_CHROME` 进程会锁住 profile，使 Chrome 以 `exit code 21` 启动失败（见缺陷 M-2），测试前需清理 |

---

## 2. 测试过程（按执行顺序）

| # | 场景 | 命令（要点） | 结果 |
|---|---|---|---|
| 1 | moli 基础可用性 | `open --channel moli http://127.0.0.1:18080/ec/dp/B0E000001` | 标题 `Product: 4K OLED TV 55`；`eval navigator.userAgent` 为 Chrome 伪装 UA；`moli serve --layout` 进程存在 |
| 2 | crawl 批量 + X-SQL + CSV | `crawl --seed-file seed-products-5.txt -d 0 --refresh --sql @extract-products.sql --format csv -o crawl-products.csv` | 26.4s，5/5 行，标题/价格/面包屑类目全部正确 |
| 3 | crawl 深度 2 递归（首次） | `crawl http://…/ec/ -d 2 -ol "a[href]" -olp "ec/" -tl 3` | **失败**：`waiting for first page` ≥250s → `HTTP request failed …/result`；后端随后消失（缺陷 M-2） |
| 4 | crawl 深度 1（复现） | `crawl http://…/ec/ -d 1 -ol "a[href]" -olp "ec/" -tl 2 --timeout 5m` | **失败**：85s 后 HTTP 失败，日志出现 `ChromeLauncher Failed to start chrome process … exit code 21`（缺陷 M-2） |
| 5 | 对照：清理残留 Chrome 后 chrome 通道 | `open http://…/ec/` + 同款 `-d 1` | 31s 通过，1 个类目页 |
| 6 | **moli 深度 1** | `open --channel moli http://…/ec/` + `-d 1 -tl 2` | 29s 通过，2 个类目页，`peak 1` |
| 7 | **moli 深度 2** | `-d 2 -tl 2 --parallel 2 --timeout 5m` | 61s 通过，7 页（1 首页 + 2 类目 + 4 商品），去重/预算正确，`peak 1` |
| 8 | moli 404 失败语义 | `crawl http://…/ec/dp/DOES_NOT_EXIST -d 0 --refresh --sql …` | `exit 6`，`The X-SQL extracted no data: every field is empty`；chrome 对照一致 |
| 9 | moli 后台 crawl | `crawl --seed-file … -d 0 --refresh --background` + `crawl status <id>` | 正常，`remaining=0`、`resumable=false` |
| 10 | swarm 会话创建（moli + 高并发请求） | `swarm create --channel moli --max-open-tabs 6 --max-browser-contexts 2` | 后端 WARN 钳制：`engine caps concurrent page loads at 1: maxOpenTabs 6 -> 1, maxBrowserContexts 2 -> 1`（缺陷 M-3：CLI 仍回显 6/2） |
| 11 | swarm 5 URL X-SQL | `swarm query --sql @extract-products.sql --seed-file seed-products-5.txt --refresh --wait` | 89s；5 任务严格串行（13.4–19.2s/任务，无重叠）；结果正确；batch 汇总/时长正常 |
| 12 | swarm 混合批次（2 有效 + 3 无效：404/404/400） | `swarm query --sql … --seed-file seed-mixed.txt --refresh --wait` | **缺陷 M-1**：`All 5 job(s) completed`、`exit 0`；404 任务 `statusCode 200 / lifecycleState completed`、空结果行 |
| 13 | 会话重绑回归（今日修复点） | moli → `swarm close` → `--channel chrome` → `swarm close` → `--channel moli` | 日志出现 `Fetch session #4 was closed or replaced; rebinding the crawl loop` 与 `Creating channel-scoped browser components \| channel=moli`，页面确实由新通道服务 → **修复有效** |
| 14 | 重定向（TabOriginMismatch 守卫） | `swarm query http://github.com --sql …` | 最终 URL `https://github.com/`，`pageContentBytes=613557`，无守卫误判 |
| 15 | iframe 页面 | `swarm query http://…/b4/frame-switch.html --sql …` | 抓取成功（body 文本可提取）；`DOM_FIRST_TEXT(dom,'title')` 返回空，chrome 对照同样为空 → X-SQL 语义限制，非引擎缺陷 |
| 16 | JS 水合列表页 | `swarm query http://…/ec/b?node=1292115012 --sql @extract-listing.sql` | moli 渲染出 6 个商品标题与价格（`(4K OLED TV 55, …, Wireless Mouse)`）→ JS 渲染可用 |

---

## 3. 成功边界（已验证可用范围）

以下边界是在 moli 1.1.28 + 本机环境下**实测通过**的范围，超出该范围需重新验证：

1. **并发边界**：moli 序列化页面的上限为 1。swarm 请求 6 tabs / 2 contexts 会被钳制到 1/1；5 个任务的批次耗时 ≈ 单任务耗时之和（实测 89s vs 单任务 13–19s）。
2. **crawl 深度**：`-d 0`（批量抓取 + X-SQL）、`-d 1`、`-d 2` 均可用；`-ol`/`-olp`/`-tl` 的组合能正确去重并遵守页面预算（7 页 = 1+2+4）。
3. **单页成本**：MockSite 本地页面 moli 约 5–19s/页（swarm 含队列开销），深度 2 的 7 页约 61s；据此估算大批次需按串行时间规划 `--timeout`。
4. **失败判定**：crawl 在“所有 X-SQL 字段为空”时判失败并 `exit 6`（404/400 页面），**swarm 不判失败**（见 M-1）。
5. **重定向**：跨 scheme 重定向（http→https，跨 origin 提交）可用，`DOM_BASE_URI` 返回最终 URL，未触发 `TabOriginMismatchException`。
6. **JS 水合**：moli 能执行页面脚本并捕获水合后的 DOM（列表页商品卡片可提取）。
7. **X-SQL 选择器**：`#id` / `.class` / 组合选择器可用；`title` 等 `<head>` 元素在 chrome 与 moli 下都取不到，需改用 `body` 内选择器，勿据此判断引擎缺陷。
8. **后台任务**：`crawl --background` + `crawl status` 在 moli 下可用。

---

## 4. 缺陷清单

### M-1（高）swarm 把 404/400 页面判成成功

- 现象：`swarm query` 对 `/ec/dp/DOES_NOT_EXIST`、`/ec/b?node=DOES_NOT_EXIST`、`/ec/b`（缺参）返回 `statusCode: 200`、`lifecycleState: completed`、`isDone: true`，结果行全为空；批次输出 “All N job(s) completed”，退出码 0。
- 对照：同样 URL 在 `crawl -d 0` 下判失败并 `exit 6`（`The X-SQL extracted no data: every field is empty`）。
- 范围：chrome 通道同样复现（`swarm query http://…/DOES_NOT_EXIST` + `swarm status` → 200），**不是 moli 特有**。
- 影响：批量采集会把整页失败当成功，`--wait`/`exit code`/批次汇总都无法暴露数据缺失。
- 建议：swarm 复用 crawl 的“所有字段为空 → 失败”判定（抽公共判定函数，crawl/swarm 共用），并补单测：404 页面 task 必须终态失败且批次 `exit 6`。
- 补充验证：该缺陷与 HTTP 状态码无关——正常 200 页面只要选择器全不匹配就会复现；边界与证据见 §6。

### M-2（高，环境触发但暴露鲁棒性问题）Chrome 启动失败链会拖垮 moli crawl，并导致后端 JVM 静默退出

- 证据（两次复现，moli 为会话通道）：
  - `13:12:43` 提交 `-d 2` crawl → `waiting for first page` 持续 250s → CLI `HTTP request failed …/result`；后端 `pulsar.log` 在 `13:16:53` 后无任何 shutdown 记录，java 进程消失。
  - `13:19:04` 提交 `-d 1` crawl → `13:20:22–13:20:32` 出现 `ChromeDestroyer`/`ChromeLauncher - Failed to start chrome process. alive: false, exit code: 21`（`…\app-data\browser\chrome\default\PULSAR_CHROME`），随后日志中断、JVM 消失。
- 对照：手动用同一 profile 启动 Chrome → `exit 21`；用全新 profile → `exit 0`。清理残留 `PULSAR_CHROME` 进程后，moli 的 `-d 1/-d 2` crawl 立即恢复正常（29s/61s）。
- 结论：直接诱因是 Chrome profile 被残留进程锁定；但两点属于产品问题：
  1. moli 会话下的 crawl 仍会尝试拉起 Chrome（默认驱动池回退），单页引擎因此被无关的 Chrome 故障拖住；
  2. Chrome 启动失败/重试期间后端 JVM 会静默退出（无 shutdown 日志、无 `hs_err_pid*.log`、Windows 事件日志无记录），失败没有被隔离在任务层。
- 建议：
  - crawl 的 tab/驱动池创建应继承会话 channel（moli 时不得回退到 Chrome），失败应作为该 crawl 任务的错误上抛；
  - 对“浏览器启动失败”设置明确的重试上限并保持 JVM 存活，输出可诊断信息；
  - 启动前做一次 profile 锁检测，给出 `kill-browsers.ps1` 提示（当前 `kill-browsers.ps1` 生成后为 0 字节，提示无效）。

### M-3（中）`swarm create` 回显请求值而非生效值

- 现象：`--max-open-tabs 6 --max-browser-contexts 2` 时 CLI 打印 `Swarm session created: SWARM (display=HEADLESS, contexts=2, max-tabs=6)`；实际后端已钳制为 1/1，仅 WARN 日志可见。
- 影响：用户按 6 并发规划批次时长/超时，实际串行，误判为“任务卡住”。
- 建议：`swarm create` 从后端响应读取生效值（或让后端在响应里返回 `effectiveMaxOpenTabs/effectiveMaxBrowserContexts`），CLI 打印生效值并附一行说明钳制原因。

### M-4（中）moli CDP 事件缺少 schema 必填字段，事件被丢弃

- 日志：`Dropped CDP event 'Network.requestWillBeSent' (#2): the payload is missing the schema-required field 'initialPriority' (the engine does not send it).`
- 影响：依赖 Network 事件的功能（等待网络空闲、响应状态/头判定、抓包类场景）在 moli 上会缺数据，可能进一步放大 M-1 的“状态码恒为 200”。
- 建议：`initialPriority` 按可选处理（或按引擎能力做 schema 降级），并对丢弃事件做一次性告警而非静默丢弃。

### M-5（低）噪音与清理问题

- 每条命令都会打印 `Backend sources are newer than the runtime bundle; the next backend command rebuilds it automatically`，即使刚刚构建完成（陈旧性判断误报）。
- `app-data/tmp/…/scripts/kill-browsers.ps1` 生成为 0 字节，M-2 的恢复提示指向一个空脚本。

---

## 5. 复现指引

```powershell
# 0) 前置：关闭 moli 私网屏蔽；清理残留自动化 Chrome
$env:BROWSER4_SERVER_OPTS = '-Dmoli.block-private-networks=false'
Get-CimInstance Win32_Process -Filter "Name='chrome.exe'" |
  Where-Object { $_.CommandLine -match 'PULSAR_CHROME' } |
  ForEach-Object { Stop-Process -Id $_.ProcessId -Force }

# 1) MockSite（另开终端）
pwsh -File ./bin/test.ps1 mock-site

# 2) moli 会话 + crawl 深度 2
pwsh ./b4w.ps1 open --channel moli "http://127.0.0.1:18080/ec/"
pwsh ./b4w.ps1 crawl "http://127.0.0.1:18080/ec/" -d 2 -ol "a[href]" -olp "ec/" -tl 2 --timeout 5m

# 3) swarm（moli，串行）
pwsh ./b4w.ps1 swarm create --channel moli --max-open-tabs 6 --max-browser-contexts 2
pwsh ./b4w.ps1 swarm query --sql "@.test/moli-scenarios/extract-products.sql" --seed-file .test/moli-scenarios/seed-products-5.txt --refresh --wait

# 4) M-1 复现：混合成败批次（应失败却报成功）
pwsh ./b4w.ps1 swarm query --sql "@.test/moli-scenarios/extract-products.sql" --seed-file .test/moli-scenarios/seed-mixed.txt --refresh --wait
pwsh ./b4w.ps1 swarm status <404 任务的 task id>   # 期望失败，实际 200 / completed
```

日志位置：`browser4-apps/browser4-bundle/target/runtime-bundle/_work/*/logs/pulsar.log`；启动器日志：`%TEMP%\browser4\browser4-cli\tmp\cli\browser4-server-jar-port<port>-*.log`。

---

## 6. M-1 补充验证：空提取判定的真实边界

目的：确认 M-1 不是“404 页面状态码丢失”的问题，而是“X-SQL 全字段为空”的判定只在 crawl 存在、swarm 缺失。

### 6.1 用例与结果

统一目标页：`http://127.0.0.1:18080/ec/dp/B0A000001`（HTTP 200，14241 字节，正常商品页）。

| 用例 | X-SQL | swarm 结果 | crawl 结果 |
|---|---|---|---|
| A 全空（选择器不匹配） | `SELECT DOM_FIRST_TEXT(dom,'#does-not-exist') AS x FROM DOM_LOAD_AND_SELECT(@url,'body')` | `statusCode 200` / `lifecycleState completed` / `isDone true`，`resultSet=[{x:""}]`，`error null`，`--wait` 退出码 **0** | `Summary: ok: 0, failed: 1`，警告 `X-SQL returned 1 rows but all fields are empty … selectors did not match`，退出码 **6** |
| B 部分有值 | 同页，`#productTitle AS t` + `#nope AS n` | 未单测（预期与 crawl 一致成功） | `1 rows extracted`，退出码 **0**（`t=Car Vacuum Mini`，`n` 为空） |

批次级：用例 A 的 batch `f0bc6ad5-…` 报告 `completed: 1  failed: 0  pending: 0`，`swarm list` 显示 `completed`。

### 6.2 结论

1. 触发条件与 HTTP 状态码无关：页面 200、内容完整，仅因选择器全不匹配即触发；此前 404 用例只是同一条件的另一种入口。
2. crawl 的判定规则明确为“**所有字段为空** → 该页失败（`exit 6`）”，且给出可操作警告；“部分字段有值”仍算成功（用例 B）。
3. swarm 缺少等价判定：任务终态、批次统计、`--wait` 退出码、`swarm list` 全部表现为成功，数据缺失不可见。
4. 修复应落在 swarm 侧并复用 crawl 的判定（同一函数/同一阈值），使 A 类用例得到 `failed (extraction empty)` 与批次 `exit 6`，B 类用例保持成功。

---

## 7. 修复记录（2026-12-10）

### 7.1 M-1：swarm 全空提取判失败

- 共享判定：`ScrapeAPIUtils.hasExtractedData(rows)`（`browser4-agent-tools`），语义与 crawl 完全一致——只要存在一个非 url/uri/base 且有值的字段即视为有数据。
- 2026-12-10 后续修复（url-only 误判）：上述规则会把“只 select 页面标识列”的查询判成空提取——原始 URL 提交正是 `select dom_base_uri(dom) as url`，导致所有原始 URL 提交返回 417（与浏览器无关，Chrome/moli 同样复现）。现规则为：行内存在非标识列时忽略标识列（原语义不变）；**若全部列都是标识列，非空值本身即算提取成功**。`ScrapeAPIUtilsTest` 增 4 例，`XSQLScrapeHyperlinkTest` 增 url-only 用例，`SwarmCrawlFixtureTest` 3/3 通过。
- `CrawlXSql` 改为复用该函数（行为不变），`XSQLScrapeHyperlink.executeXSQL` 在查询成功后调用同一函数：行非空但全字段为空时置 `SC_EXPECTATION_FAILED`，消息 `The X-SQL extracted no data: every field is empty for '<url>'.`，行数据保留作为证据。
- 单测：`XSQLScrapeHyperlinkTest` 新增“全空失败 / 部分有值成功”两个用例；`CrawlXSqlTest` 保持通过。
- moli 实测（新后端，单 URL）：
  - 全空：`0 succeeded, 1 failed`，任务 `status 417 — The X-SQL extracted no data: every field is empty …`，退出码 **6**。
  - 部分有值（`#productTitle` + `#nope`）：`All 1 job(s) completed`，退出码 **0**。

### 7.2 M-3：swarm create 回显生效并发

- 后端 `MCPToolController.handleOpenSession` 对 SWARM 会话返回 `concurrency: {channel, maxOpenTabs, maxBrowserContexts}`（取钳制后的 `ManagedSession.capabilities`），普通会话响应不变。
- CLI 新增纯函数 `swarm_effective_limits`：优先使用后端返回的生效值，低于请求值时打印钳制说明；无法获得时回退请求值。`--json` 额外输出 `effective_max_open_tabs` / `effective_max_browser_contexts`。
- 单测：3 个用例（钳制、未钳制、无后端报告）。
- moli 实测：`Swarm session created: SWARM (display=HEADLESS, contexts=1, max-tabs=1)` + `Effective concurrency: 1 page(s) at a time — requested contexts=2, max-tabs=6; the 'moli' engine caps concurrent page loads …`。

### 7.3 M-4：moli Network 事件缺字段（compat.patch 层）

- 按 AGENTS.md 的兼容代码规范实现，**未改动核心与 CDP schema**；复用既有通用扩展点 `BrowserBinaryResolver.connectCdp`（默认返回 null）。
- 新增包 `ai.platon.pulsar.browser.compat.patch.moli`（`browser4-browser-moli` 模块）：
  - `MoliCdpEventPatch`：仅对 `Network.requestWillBeSent` 缺失的必填枚举字段补中性值（`initialPriority=Medium`、`referrerPolicy=strict-origin-when-cross-origin`）；`url`/`method`/`headers` 等载荷字段不伪造；非该事件帧原样返回。
  - `PayloadAdaptingTransport`：在事件分发器之前修复入站帧，出站命令与生命周期原样委托。
  - `MoliProtocolBridge`、`MoliChromeService`：沿用标准 HTTP 发现/标签管理，DevTools 会话建在带修复的 transport 上。
- 单测：帧修复 6 个用例（含“只补缺失字段”“完整帧不变”“非事件帧不变”“非法 JSON 不变”）、transport 4 个用例（含反射桥构造）。
- moli 实测：
  - 日志 `pulsar.bs.log`：`Creating moli CDP session with event repair | tab: …`、`moli omits Network.requestWillBeSent.initialPriority, referrerPolicy; defaulting {…}`。
  - 修复前错误链：先 `initialPriority` 缺字段丢事件；补上后暴露 `referrerPolicy` 缺字段；两者都补后本轮日志中不再出现 `Dropped CDP event 'Network.requestWillBeSent'`。
  - 回归：`open --channel moli` 正常（`Product: Car Vacuum Mini`）；`crawl -d 0 --sql extract-products.sql` 仍为 `1 rows extracted`、退出码 0。

> 说明：`Network.responseReceived` 等事件的 schema 差异尚未观测到；如后续出现，按同一模式在 `MoliCdpEventPatch` 中扩展默认字段即可。

### 7.4 M-2：crawl 不得静默切换引擎，绑定失败按任务错误上抛

- 根因（代码级，三处叠加）：
  - **发现页由共享任务循环抓取**：`crawl` 只在自己的会话里加载种子页，`session.submit` 把发现链接交给全局 URL 池，由 `StreamingTaskLoop` 为本轮新建一个 **tab-free fetch session**（`PulsarSettings(profileMode = SEQUENTIAL, label = FETCH)`，不带 channel）。种子页走 moli（日志 `Creating channel-scoped browser components | channel=moli`），发现页则落到服务端默认池 → Chrome（`16:27` 与 `16:55` 两次实测均如此；即使会话是 moli，也没有任何警告）。
  - **会话重建丢失 channel**：`PulsarSessionManager.recreateUnhealthySession` 用*当前请求*的 capabilities 重建会话；crawl 按 id 寻址会话（`--session` 只带 sessionId），于是被判定 unhealthy 的 moli 会话被重建为 Chrome 会话——后端日志却仍打印 `fetching through session 'moli-verify'`。这是"静默换引擎"最隐蔽的一处。
  - **绑定失败回退池**：`CrawlSessionBinder.bindSession` 的任何异常都被 `bind()` 吞掉并返回 `null`，`CrawlService` 随后走"历史驱动池路径"（服务端默认 Chrome）；Chrome profile 被残留 `PULSAR_CHROME` 锁定时即出现 `ChromeLauncher … exit code 21`。
  - JVM 消失与 Chrome 启动失败无直接因果：两次失败窗口内 launcher 日志均在启动后十余秒停止、无 shutdown 记录，且随后出现 7–8 秒的短命后端进程；与测试期间源码改动触发的 dev bundle 重建（M-5 的"Backend sources are newer…"）吻合，属于开发态重启，不是浏览器启动失败导致的进程崩溃。
- 修复（引擎无关；除 `LoadOptions` 新增通用 `-channel` 选项外，均为 REST 层，不改浏览器核心语义）：
  - `LoadOptions` 新增 `-channel`（`browser4-skeleton`）：解析时写入本次 load 的 conf 副本（`browser.channel`），fetch 层据此路由；未给出时不改动 conf，不污染会话/共享配置。
  - `CrawlSupport.buildLinkArgs` 把 crawl 会话的 channel 写进每条发现页的 args（`-channel "moli"`），使全局任务循环按同一引擎抓取发现页；服务端默认引擎的 crawl 行为不变（无 channel 时不追加）。
  - `CrawlSessionBinder`：
    - 会话的 `browser.channel` 复制到 crawl 自建会话，使池路径也解析同一引擎；
    - 会话明确命名 channel 时，若浏览器无法解析则抛 `CrawlBrowserBindingException`（`SESSION_BROWSER_UNAVAILABLE: … Refusing to fall back to the shared driver pool …`），由该 seed 的 catch 转为任务错误；未命名 channel 的会话保留原池回退行为；
    - 错误信息附带恢复提示（同一 profile 上仍有该引擎的 Browser4 浏览器时先停止再重试）。
  - `PulsarSessionManager.recreateUnhealthySession`：重建 unhealthy 会话时继承原会话的 capabilities（请求中的 capabilities 覆盖优先），channel/profileMode/contextDir 等不再丢失。
- 单测：
  - `CrawlSessionBinderTest`：命名 channel 的会话不得回退到池（断言抛出且消息含 channel/session）；无可解析会话仍回退池。
  - `CrawlSupportTest`：发现页 args 携带 `-channel "moli"`；默认 conf 不追加。
  - `TestLoadOptionsCompanion`：`-channel` 写入 load conf；无 `-channel` 时不改动 conf。
  - `PulsarSessionManagerTest`：unhealthy 会话重建后 `PulsarSettings.channel` 仍为 `moli`。
- 实测验证（moli 深度 1，`--session moli-v2`）：
  - 日志：`fetching through session 'moli-v2'`、`Creating channel-scoped browser components | channel=moli`；
  - 发现页 Task 行带 `-channel moli`，两页均 `200`、9.3/10.3 KiB、约 3 s/页；
  - 全程 **0 个 `PULSAR_CHROME` 进程**（修复前同一场景会拉起 Chrome），crawl 45 s 完成 2 页。
- 未覆盖（有意保留在 M-5 / 外部库）：
  - profile 锁的启动前检测与可用提示：`kill-browsers.ps1` 生成为 0 字节属 M-5；
  - 浏览器启动重试上限位于外部 `pulsar-browser` 的 `ChromeLauncher`/`BrowserManager`，本次不改核心依赖；crawl 侧已做到"失败即报错、不拖住任务"。