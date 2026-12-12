# moli 通道测试适用性评估

- 日期：2026-12-10
- 代码：`4.17.x`（`4.17.6-SNAPSHOT`）
- 通道：moli 1.1.28（非 Chromium 内核，CDP 接入）
- 关联材料：`docs-dev/copilot/moli-crawl-swarm-test-report-2026-12-10.md`（moli 实测报告）
- 未验证项的补充计划：`docs-dev/copilot/moli-supplementary-test-plan-2026-12-11.md`

> 目的：盘点系统中现有的浏览器测试资产，判断哪些可以用 moli 作为后端浏览器执行，给出分档清单、运行前提和推荐回归集。2026-12-10 已按 §5 接入最小回归集并回填实测结果（§6）。

---

## 1. 判定依据：moli 的能力边界

以下边界决定了测试能否在 moli 上成立，均来自代码声明或实测结论。

| 能力项 | moli 行为 | 依据 |
|---|---|---|
| 内核类型 | 非 Chromium（Rust 自研，原生 CDP） | `MoliBinaryResolver.isChromiumBased = false` |
| 并发页面数 | **上限 1**，swarm/会话被钳制为 `maxOpenTabs=1 / maxBrowserContexts=1` | `MoliBinaryResolver.maxConcurrentPages = 1`；`PulsarSessionManager.engineMaxConcurrentPages()` |
| 窗口模式 | 始终 headless（`moli serve --layout`），无可见窗口 | `buildCdpStartCommand()` |
| 扩展支持 | 无 Chromium 扩展能力 | 非 Chromium 架构 |
| 私网访问 | 默认追加 `--block-private-networks`，**屏蔽 127.0.0.1/localhost** | `buildCdpStartCommand()` |
| 资源加载 | 默认不加载图片/字体/音视频，需 `--resource` | `MoliBinaryResolver` 可选参数 |
| Profile | 无 Chromium `user-data-dir` / Preferences 概念 | 启动路径为 ProcessBuilder |
| CDP 覆盖 | 自研实现，`Network.requestWillBeSent` 缺 `initialPriority`/`referrerPolicy`，已由 compat 层补齐 | `MoliCdpEventPatch`；M-4 修复记录 |
| 单页成本 | 本地 MockSite 约 5–19s/页，串行 | 实测报告 §3 |

已实测通过的边界（moli 1.1.28）：`open`/`eval`、`crawl -d 0/1/2` + X-SQL + CSV、swarm 串行批次、404/空提取失败语义、后台 crawl、跨 scheme 重定向、iframe 抓取、JS 水合页面。

---

## 2. 测试资产盘点

### 2.1 JUnit 测试

- 真正的浏览器 E2E / 集成测试集中在 `browser4-tests/browser4-rest-tests/src/test/kotlin/ai/platon/pulsar/rest/api/controller/`
- 跨模块 E2E：`browser4-tests/browser4-e2e-tests/`（`AgentE2ETest`、`SkillInstallE2ETest`，均 `ManualOnly` + 需 LLM）
- 测试基础设施自检：`browser4-tests/pulsar-tests-common/src/test/kotlin/ai/platon/pulsar/test/self/`
- moli 适配层单测：`browser4-plugins/browser4-browser-moli/src/test/`

测试标签体系：`IntegrationTest` / `E2ETest` / `Heavy` / `RequiresBrowser` / `Slow` / `ManualOnly` / `RequiresAI` / `TestInfraCheck`。CI 门禁与 nightly 对标签有不同包含/排除策略。

### 2.2 real-world 场景

`browser4-tests/real-world-scenarios/tasks/` 下 50 个 markdown 场景，由 LLM agent 通过 browser4-cli 执行：

- `mock-site/`：19 个，依赖本地 MockSite（`localhost:18080`）
- `real-world/generic/`：10 个，通用浏览器任务
- `real-world/browser4/`：21 个，Browser4 特性（X-SQL、crawl、agent、attach、扩展、插件）

> 注意：场景是自然语言 prompt 交给 agent，**agent 不会自动选择 moli**。要跑 moli 必须在任务文案或 agent 指令中显式要求 `--channel moli`。

### 2.3 生产脚本

`browser4-tests/tests-production/*.ps1` 主要验证 CLI 路由、安装、帮助等与浏览器引擎无关的行为，少量页面访问脚本默认走 Chrome，不纳入本次评估。

---

## 3. 分档评估

### A 档：直接可用（已有 moli 实测证据或明确无冲突）

| 测试 | 驱动能力 | 说明 |
|---|---|---|
| `NonChromiumBrowserSmokeTest` | 启动/关闭/进程回收 | ✅ 实测 5/5 通过（moli/lightpanda/obscura 均已安装）；测试位于 moli 插件模块，三个 resolver jar 都在测试类路径上（原在 `browser4-protocol` 时全 skip，见 §6.2） |
| `CrawlXSqlE2ETest` | crawl d0 + X-SQL | ✅ 实测 2/2 通过（moli 1.1.28） |
| `CommandXSqlTest` | 单页 X-SQL | ✅ 实测 2/2 通过 |
| `CrawlLinkDiscoveryTest` | 深度发现 | ✅ 实测 3/3 通过（d1、d2，7 页，峰值并发 1） |
| `CrawlDeliveryRetryTest` | 投递重试 | 不依赖并行 |
| `CrawlFixtureMetadataTest` | 页面元数据 | 不依赖并行 |
| `CrawlInFlightProgressTest` | 进度采样 | **仅 `parallelTabs=1` 的用例**；`parallelTabs=2` 用例不可用 |

对应 real-world 场景：`crawl-advanced-extraction`、`crawl-link-options`、`crawl-sql-formats`、`x-sql-extraction-functions`、`javascript-evaluation`、`navigation-basics`、`hacker-news`、`plugin-markdown-conversion`、`plugin-pptx-generation`。

### B 档：定点验证结果（2026-12-10 回填）

| 测试 | 待验证点 |
|---|---|
| `HtmlSnapshotScenariosE2ETest` | ✅ 1a/1b/1c/1e 通过（2026-12-11 全类复跑 39/39） | `html_snapshot_scrape`、X-SQL 读取、export、tab-new→select 回切、expires、live DOM 等全部通过 |
| `StorageStateCookiePathE2ETest` | ✅ 4/4 通过：`/ec/dp` 深路径 cookie 只在该路径可见，根路径对照正常 |
| `MCPToolControllerE2ETest` | ⚠️ 部分：upload / browser_snapshot / browser_take_screenshot 通过；`browser_tabs close` 与 frame 内 `click` 均已修复并通过（见 §6.2） |
| `CommandControllerE2ETest` | 页面访问主体可用；headed 相关断言不可用 |
| `InteractivePagesTest` | 静态 fixture 自检（`TestInfraCheck`，不启动浏览器）：索引元素 id/testid 一致、唯一 |
| `AccessibilityAndDragDropTest` | 静态 fixture 自检（`TestInfraCheck`）+ 真实交互由 `MCPToolControllerE2ETest` 覆盖 |

对应 real-world 场景：`form-filling`、`advanced-mouse-interaction`、`element-assertions-and-focus`、`iframes-and-popups`、`storage-state-management`、`network-observability`、`snapshot-mastery`、`tab-management`、`bot-stealth-check`。

### C 档：明确不可用（硬依赖冲突）

| 测试 / 场景 | 冲突原因 |
|---|---|
| `CrawlParallelTabsTest` | 断言 `maxConcurrentFetches >= 2` 且服务器侧并发 ≥2；moli 恒为 1，必然失败 |
| `MassiveScrapeTaskTest` | 显式 `maxBrowserContexts(5).maxOpenTabs(8)`，且 `@Ignore` |
| `SwarmCrawlFixtureTest` | ⚠️ 2/3 失败，但**与 moli 无关**：默认 Chrome 通道同样复现（见 §6.2） |
| `SwarmControllerE2ETest` 的 URL 提交用例 | ⚠️ 4/5：仅 `testSubmitUrlAndQuerySwarmScrapeStatusResult` 失败，Chrome 同样复现 |
| MCP `browser_tabs` 的 `close` | 已修复：moli 不实现 HTTP `PUT /json/close/{id}`（实测 405），改走 CDP `Target.closeTarget`；new/list/select/close 均通过 |
| `CaptureIgnoreDomFeaturesE2ETest` | 注释明确 "needs a real Chrome"，依赖 Chrome 专属 DOM feature 管线 |
| `AgentE2ETest` / `SkillInstallE2ETest` | `ManualOnly` + `RequiresAI`；技术上可跑但成本高、确定性差 |
| real-world `headed-window-visibility` | moli 无可见窗口 |
| real-world `extension-attach-single-connection` | moli 不支持 Chromium 扩展 |
| real-world `agent-run-session-hygiene` | 依赖扩展 attach 会话 |
| real-world `backend-browser-footprint` | Chrome 进程/footprint 专属 |
| real-world `amazon-cell-phone-60-pages` | 60 页并行采集 |
| real-world `swarm-parallel-scraping` | 并行 swarm |
| real-world `plugin-image-detection-download` | moli 默认不加载图片（需 `--resource`）；2026-12-11 已实测：开启 `--resource` 后图片正常加载（10×18），默认 0×0 |
| real-world `plugin-media-video-detection` | moli 默认不加载视频（需 `--resource`）；实测 `audio.readyState=4` 但 `duration=null`，媒体解码是否真实发生仍不确定 |
| real-world `visual-screenshot-controls` 的 PDF 部分 | ✅ 已实测：`Page.printToPDF` 生成 2 页、含 16 个 `/Font` 与 123 个文本操作（38KB），PDF 可用 |
| real-world `console-errors-and-cdp` | ⚠️ 部分可用：`Console.messageAdded` / `Runtime.consoleAPICalled` 正常，raw CDP `Runtime.evaluate`、`Page.getFrameTree` 正常；**未捕获异常不可见**（moli 不派发 `Runtime.exceptionThrown`、`Log.entryAdded`，`Console.messageAdded` 也没有 `source=javascript` 条目），`errors` 只能看到 `console.error` |
| real-world `device-and-network-emulation` | ✅ 实测通过：geo / offline / headers / media / device / timezone 均生效；`locale` 命令成功但 `navigator.language` 不变（且 `set` 未暴露该模式） |
| real-world `file-upload-and-download` | upload 已通过；下载实测 `Browser.setDownloadBehavior` 生效、blob 文件落盘（`example.txt`，11B）；CLI `wait --download` 端到端未跑 |

### D 档：不启动浏览器、直接覆盖 moli 逻辑的单元测试（全部可跑）

| 测试 | 覆盖点 |
|---|---|
| `MoliCdpEventPatchTest` | Network 事件缺字段修复（6 用例） |
| `PayloadAdaptingTransportTest` | 入站帧修复、出站原样委托（4 用例） |
| `MoliServiceLoaderTest` | resolver 的 ServiceLoader 注册 |
| `NonChromiumBrowserTest` | 进程回收、CDP 关闭异常、幂等关闭 |
| `SwarmConcurrencyClampTest` | `maxConcurrentPages=1` 的并发钳制 |
| `ChannelAwareBrowserFetcherTest` | 会话级 `browser.channel` 路由 |
| `StreamingTaskLoopFetchSessionTest` | `swarm close` + `create --channel moli` 后的 fetch 会话重绑 |
| `BrowserBinaryResolverRegistryTest` | channel 别名、配置覆盖 |
| `SnapshotOriginGuardTest` | TabOriginMismatch 守卫（含重定向证据） |
| `CrawlSessionBinderTest` | crawl 自建会话复制 `browser.channel`、绑定失败上抛（6 用例） |
| `TestLoadOptionsCompanion` | `-channel "moli"` 去引号并写入页面配置（25 用例） |

---

## 4. 运行前提

### 4.1 必须设置

```powershell
# 关闭私网屏蔽，否则所有 localhost / 127.0.0.1 的 MockSite 测试不可达
$env:BROWSER4_SERVER_OPTS = '-Dmoli.block-private-networks=false'
```

REST / JUnit 测试的 server 与测试同 JVM，用 surefire 的 `-Dmoli.block-private-networks=false` 即可（`BROWSER4_SERVER_OPTS` 只作用于 CLI 启动的独立后端）。

### 4.2 通道切换

- **REST / JUnit 测试**：测试 server 继承服务端 `browser.channel`（当前 `application.properties` 未显式指定，默认走 Chrome）。跑 moli 需在测试 JVM 上覆盖为 `moli`。Maven surefire 会把命令行 `-D` 透传给 fork 出的测试 JVM，因此 `-Dbrowser.channel=moli` 即可；`@SpringBootTest` 启动的 server 与测试同 JVM，无需外部 `test.ps1 mock-site`。
- **crawl 传参**：`CrawlSupport.buildLinkArgs` 会把会话通道写成 `-channel "moli"`（引号用于含空格的别名），而 `LoadOptions` 之前只对 `outLink` 去引号，导致 `browser.channel` 变成字面量 `"moli"` 并被判为 unknown。已在 `LoadOptions.parse` 统一去引号并补单测。
- **real-world 场景**：agent 默认按 `discover` 推荐通道执行，必须在任务文案中明确写出 `--channel moli`。
- **swarm 类**：后端会把并发钳制为 1/1，CLI 已回显生效值（M-3 修复），参数无需按 6 传，但批次耗时按串行规划。

### 4.3 超时与资源

- 单页 5–19s，7 页深度 2 批次约 61s；大批次需按串行时间设置 `--timeout`。
- `CrawlTestBase` 的 10 分钟任务预算与 2 分钟 slack 在 moli 上可能不足，建议单独放宽。
- 测试前清理残留自动化 Chrome 进程，避免 profile 锁触发 M-2（Chrome 启动失败链）。

### 4.4 已知环境坑

- 机器上遗留的 `PULSAR_CHROME` 进程会锁住 profile，导致 Chrome 以 `exit code 21` 启动失败，并可能拖垮 moli 会话下的 crawl（M-2）。
- `kill-browsers.ps1` 当前生成为 0 字节，提示无效（M-5）。

---

## 5. 已接入的最小 moli 回归集

已固化为 `bin/tests/run-moli-regression.ps1`：脚本检查 moli 可执行文件、提示残留自动化 Chrome 进程，然后自动带上 `-Dbrowser.channel=moli` 与 `-Dmoli.block-private-networks=false` 跑两段：

1. `NonChromiumBrowserSmokeTest`（moli 插件模块；三个非 Chromium 引擎的启动/关闭/进程回收）
2. `CrawlXSqlE2ETest`（✅ crawl + X-SQL）
3. `CommandXSqlTest`（✅ 单页 X-SQL）
4. `CrawlLinkDiscoveryTest`（✅ 深度发现 d1/d2）

2026-12-10 端到端实测：REST 段 7/7 通过，脚本输出 `moli minimal regression passed.`。

`SwarmCrawlFixtureTest` 不进入默认集：moli 下 swarm 的“原始 URL 提交”路径（内部包成 `dom_base_uri(dom)` 查询）曾在 2026-12-10 返回 417，已定位为与浏览器无关的空提取判定缺陷并修复（见 §6.2），可用 `-Only SwarmCrawlFixtureTest` 复现。`rest-tests` 的 pom 已加入 `browser4-browser-moli` 的 test 依赖，否则 `browser.channel=moli` 无法被 ServiceLoader 解析。

real-world 侧可加：`crawl-link-options`、`crawl-sql-formats`、`x-sql-extraction-functions`。

---

## 6. 验证结果（2026-12-10 回填）

运行方式：`bin/tests/run-moli-regression.ps1`（或等价的 `mvnw -DrunRestTests=true -pl browser4-tests/browser4-rest-tests -am test -Dtest=... -Dbrowser.channel=moli -Dmoli.block-private-networks=false`）。moli 1.1.28，本地 Windows，MockSite 为测试内嵌实例。

| 优先级 | 实验 | 结果 | 说明 |
|---|---|---|---|
| 高 | `html_snapshot_*` | ✅ 通过 | 1a/1b/1c 均命中字段；1e 的 tab-new→select 回切也通过 |
| 高 | `Network.setCookies` 的 path 作用域 | ✅ 通过 | 深路径 cookie 仅在 `/ec/dp` 可见，根路径对照正常 |
| 高 | `browser_take_screenshot` | ✅ 通过 | `testFormControlsAndExports` 返回非空截图载荷 |
| 中 | upload（`DOM.setFileInputFiles`） | ✅ 通过 | `uploadName=upload.txt`、`uploadCount=1` |
| 中 | 多 tab 顺序切换 | ✅ 通过 | new/list/select/close 均正常；close 修复后附带“关闭后列表中不再出现该 GUID”的断言 |
| 中 | iframe | ✅ 通过（修复后） | list/switch/fill 正常；frame 内 `click` 修复后能触发 iframe 状态更新 |
| 低 | raw CDP 透传 | 未验证 | 本轮回填不覆盖 |
| 低 | Emulation / 设备模拟 | 未验证 | 本轮回填不覆盖 |

### 6.1 回归集实测明细

| 测试 | 结果 | 证据 |
|---|---|---|
| `NonChromiumBrowserSmokeTest` | ✅ 5/5（修复后） | 原在 `browser4-protocol`，ServiceLoader 看不到插件 jar，5 个用例全 skip；已迁移到 `browser4-browser-moli` 并把 lightpanda/obscura 声明为 test 依赖，本机三个引擎均实际启动并回收进程 |
| `CommandXSqlTest` | ✅ 2/2 | 单页 X-SQL，主动加载 moli |
| `CrawlXSqlE2ETest` | ✅ 2/2 | crawl d0 + X-SQL，无二次抓取 |
| `CrawlLinkDiscoveryTest` | ✅ 3/3 | d1/d2，4 页与 7 页两批，串行峰值 1 |
| `SwarmCrawlFixtureTest` | ✅ 3/3（修复后） | 修复前 2/3 失败：`dom_base_uri(dom)` 实际返回了正确 url，但被空提取判定误判为 417；修复后 Chrome 通道 3/3 通过 |
| `SwarmControllerE2ETest` | ✅ 5/5（修复后） | 修复前原始 URL 提交用例 417；修复后 Chrome 通道 5/5 通过 |
| `HtmlSnapshotScenariosE2ETest` | ✅ 39/39（2026-12-11 全类复跑） | 1a–1k、2a–2c、3a–3d、4a/4b、5a–5c、6a–6e、7a/7b、8a/8b、9a–9c、10a–10c 全部通过 |
| `StorageStateCookiePathE2ETest` | ✅ 4/4 | cookie path 作用域 |
| `MCPToolControllerE2ETest` | ✅ 3/3（修复后） | `testFormControlsAndExports`、`testMouseDialogAndTabCommands`（含 close 消失断言）与 `testFrameSwitchTools`（含 frame 内 click 断言）均通过 |

### 6.2 本轮回填发现的缺陷与修复

| 项 | 现象 | 处理 |
|---|---|---|
| `-channel "moli"` 引号 | crawl 传给页面参数的通道是字面量 `"moli"`，`ChannelAwareBrowserFetcher` 报 `Unknown browser.channel: '"moli"'`，所有后续页面走隐私上下文重试并最终 417 | 已修：`LoadOptions.parse` 对 `channel` 去引号（与 `outLink` 一致），并补 `TestLoadOptionsCompanion` 用例（25/25 通过） |
| M-2 回退 Chrome | crawl 自建会话未复制会话通道，失败后回退 Chrome 启动（profile 锁），后端 JVM 可能静默退出 | 修复已在工作区：`CrawlSessionBinder` 复制 `browser.channel` 并抛 `CrawlBrowserBindingException`；本轮 `CrawlSessionBinderTest` 6/6 通过 |
| swarm 页加载 | 原始 URL 提交（内部 `select dom_base_uri(dom) as url from load_and_select(...)`）返回 417；**默认 Chrome 通道同样复现**，与 moli 无关 | 已定位并修复（见下），与浏览器/DOM 解析无关 |
| 空提取判定误杀 url-only 查询 | `ScrapeAPIUtils.hasExtractedData` 把列名含 url/uri/base 的列一律视为“页面标识列”而忽略；原始 URL 提交只 select 一列 `url`，于是任何结果都被判“全字段为空”→ 417 | 已修：仅当行内**存在非标识列**时才忽略标识列；若全部列都是标识列（url-only 查询），非空 url 本身就是提取结果。`ScrapeAPIUtilsTest` 新增 4 个用例，`XSQLScrapeHyperlinkTest` 新增 url-only 完成用例；`SwarmCrawlFixtureTest` Chrome 通道 3/3 通过 |
| smoke 测试永不执行 | `NonChromiumBrowserSmokeTest` 位于 `browser4-protocol`，而 resolver 在各插件 jar 中且插件依赖 protocol（Maven 循环依赖，不能反加 test 依赖），ServiceLoader 永远看不到 resolver → 5 个用例全 skip | 已修：测试迁移到 `browser4-browser-moli` 测试源码（自带 moli resolver），并在 moli pom 中把 `browser4-browser-lightpanda`、`browser4-browser-obscura` 声明为 test 依赖；本机实测 5/5 通过（三个引擎均启动 + 进程回收） |
| tab close 静默失败 | moli 不实现 Chrome 的 HTTP `PUT /json/close/{id}`（实测 405），标准 `closeTab` 抛出的错误被关闭路径吞掉，`BrowserToolExecutor` 重试 3 次后报 “tab still exists” | 已在 moli compat 层（`MoliChromeService.closeTab`）改用 CDP `Target.closeTarget`（browser socket，实测返回 `{"success":true}` 并移出 `/json/list`），HTTP 路径保留为兜底；`MCPToolControllerE2ETest` 增加“关闭后列表不再包含该 GUID”断言，moli 与 Chrome 均通过 |
| frame 内 click 静默无效 | moli 把 `Runtime.callFunctionOn` 的函数编译在主 realm：`this` 虽指向 iframe 元素，函数里的 `HTMLElement` 却是主文档的构造器，base 的 DOM click/focus 脚本 `if (this instanceof HTMLElement)` 恒为 false，整段函数体被跳过；命令成功返回、页面无任何变化（实测 moli 1.1.28：同 frame 元素 `isHtml=false`、`this instanceof this.ownerDocument.defaultView.HTMLElement` 为 true） | moli compat 层新增 `MoliCdpCommandPatch`：出站 `Runtime.callFunctionOn` 把该 realm 相关的守卫改写为按元素自身 realm 判定（`this.ownerDocument.defaultView.HTMLElement`），`PayloadAdaptingTransport` 增加可选出站适配器（默认 identity，事件修复行为不变）；新增 `MoliCdpCommandPatchTest` 6 例与出站适配单测；`testFrameSwitchTools` 在 moli 与 Chrome 均通过 |

**深挖证据（2026-12-10，Chrome 通道，`testSubmitGeneratedCrawlContentQuery`）**：

- 页面：`/generated/crawl/product/1.html`，`fetched=true`、6064 bytes、`PrimerHtmlParser`、document baseUri 与 `:root` 元素数 1 均正常。
- SQL 行结果：`rows=[{url=http://localhost:3913/generated/crawl/product/1.html}]` —— `dom_base_uri(dom)` **返回完全正确**。
- 紧接着日志：`X-SQL extracted no data: every field is empty` → 417。即 417 与 DOM、baseURI、缓存、moli 均无关，是判定规则对 url-only 查询的误判。

### 6.3 补充探针结果（2026-12-11）

运行方式：直连 moli 1.1.28 的 CDP WebSocket（`moli serve --layout`，默认不加 `--resource`；G4 另跑一次加 `--resource`），fixture 由本地静态站点提供。结论分 `PASS` / `ENGINE-GAP` / `SILENT-NOOP` / `INCONCLUSIVE`。

#### 6.3.1 CDP 能力矩阵

| 能力 | 方法 | 结果 | 实测细节 |
|---|---|---|---|
| 页面树 | `Page.getFrameTree` | PASS | 返回主 frame；同源 iframe 可见（与 frame_switch 修复路径一致） |
| 布局 | `Page.getLayoutMetrics` | PASS | 1920×1080 viewport，contentSize 正常 |
| 截图 | `Page.captureScreenshot` | PASS | PNG 14 KB；带图片页面 14.5 KB |
| PDF | `Page.printToPDF` | PASS | 文本页 38 KB、2 页、16 个 `/Font`、123 个文本操作 |
| 版本 | `Browser.getVersion` | PASS | `Chrome/156.0.8078.74`、`moliVersion=1.1.28` |
| 下载目录 | `Browser.setDownloadBehavior` | PASS | blob 下载落盘 `example.txt`（11 B） |
| 多 tab | `Target.createTarget` / `closeTarget` | PASS | create 返回 targetId，close 返回 `success=true` |
| JS 执行 | `Runtime.evaluate` / `callFunctionOn` / `getProperties` | PASS | `getProperties(window)` 924 项；frame realm 问题已由 `MoliCdpCommandPatch` 修复 |
| 控制台 | `Console.enable` + `Console.messageAdded` | PASS | `console.log` / `console.error` 均带 url/line；产品 `console` 走该通道 |
| 控制台（备用） | `Runtime.consoleAPICalled` | PASS | 事件齐全；`timestamp` 恒为 0（仅展示用途） |
| 未捕获异常 | `Runtime.exceptionThrown` | **ENGINE-GAP** | 未派发（error.html 抛 `Fancy error!` 无事件） |
| 日志 | `Log.enable` + `Log.entryAdded` | **ENGINE-GAP** | `Log.enable` 成功但无任何事件；未捕获异常也没有 `source=javascript` 的 `Console.messageAdded` |
| 对话框 | `Page.javascriptDialogOpening` / `handleJavaScriptDialog` | PASS | confirm 事件带 type/message；accept 后页面状态为 `confirmResult=accepted` |
| 网络请求 | `Network.requestWillBeSent` | PASS | 事件齐全；`request.initialPriority` 缺失（已由 `MoliCdpEventPatch` 补齐） |
| 额外请求头 | `Network.setExtraHTTPHeaders` | PASS | `X-B4-Test` 出现在请求头 |
| 离线 | `Network.emulateNetworkConditions` | PASS | 导航返回 `net::ERR_INTERNET_DISCONNECTED`，关闭后恢复 |
| 地理位置 | `Emulation.setGeolocationOverride` | PASS | 页面读到 31.2304 / 121.4737 |
| 媒体特性 | `Emulation.setEmulatedMedia` | PASS | `prefers-color-scheme: dark` → `true` |
| 设备指标 | `Emulation.setDeviceMetricsOverride` | PASS | dpr=2；无 `width=device-width` 时布局宽 980、高 2121，与 Chrome 行为一致 |
| 时区 | `Emulation.setTimezoneOverride` | PASS | `Intl` 返回 `Asia/Shanghai` |
| 语言 | `Emulation.setLocaleOverride` | **SILENT-NOOP** | 命令成功但 `navigator.language` 仍为 `en-US`；CLI `set` 未暴露该模式，暂无产品影响 |
| 图片 | `--resource` 开关 | PASS（配置相关） | 默认 `naturalWidth=0`；加 `--resource` 后 10×18，截图从 14.1 KB 增至 14.5 KB |
| 音视频 | `--resource` 开关 | INCONCLUSIVE | 两种配置下 `readyState=4`、`duration=null`，无法确认是否真正解码 |
| 悬停 | `Input.dispatchMouseEvent mouseMoved` | PASS | 交互 fixture：`hovered=true`，`hoverEnterCount=1` |
| 拖拽 | `mousePressed` → `mousemove` → `mouseReleased` | PASS | `dragStarted=true`，`dragDropped=drag-source` |
| 滚轮 | `Input.dispatchMouseEvent mouseWheel` | PASS | `scrollY=400`，页面收到 1 个 wheel 事件（deltaY=400） |
| 焦点 | `HTMLElement.focus()`（经 frame realm 补丁） | PASS | `document.activeElement.id=fill-target` |

#### 6.3.2 由此确认的引擎缺口

| 缺口 | 影响 | 处理 |
|---|---|---|
| 未捕获页面异常不可见 | `errors`（= `console --min-level error`）只能看到 `console.error`，看不到紧挨着的未捕获 `Error`（场景 AC2 不成立） | 记录为 `ENGINE-GAP`；`Runtime.exceptionThrown`/`Log.entryAdded` 无法在 compat 层凭空合成，需 moli 上游实现；帮助文档与矩阵需注明 |
| `Emulation.setLocaleOverride` 无效果 | 若未来 CLI 暴露 `set locale`，会得到“成功但没变”的静默结果 | 暂不暴露该模式；文档标注，等上游修复 |
| 媒体解码状态不确定 | 图片检测可用，视频检测结论不可靠 | 默认按 `ENGINE-GAP` 处理，需 `--resource` 且人工确认 |
| 无 headed / 扩展 | `open --headed` 仍是无窗口，扩展命令不可用 | 维持矩阵 C 档；文档写明“moli 仅 headless” |

---

## 7. 结论

1. moli 可直接承接**采集类核心路径**：页面加载、JS 执行、X-SQL 提取、crawl 深度 0–2、后台任务；截图、cookie path、HTML snapshot、upload、多 tab 创建/切换也已实测通过。
2. **真正的硬边界**是：并行（恒为 1）、headed（无窗口）、Chromium 扩展、未捕获页面异常事件（`Runtime.exceptionThrown`/`Log.entryAdded` 均缺失）。**已解除**：raw CDP 的常用域（`Runtime`/`Page`/`Network`/`Console`/`Target`）、Emulation 的 geo/offline/headers/media/device/timezone、`Page.printToPDF`、下载目录配置、图片资源（需 `--resource`）。剩余缺口见 §6.3。
3. swarm 的**页加载路径**（原始 URL 提交）在 moli 和默认 Chrome 通道都返回过 417，属**与浏览器无关的空提取判定缺陷**，已修复并有单测与 REST 用例覆盖；tab `close` 已通过 CDP `Target.closeTarget` 在 moli compat 层修复；frame 内 `click` 已通过出站 `Runtime.callFunctionOn` 的 realm 自适应改写修复，`testFrameSwitchTools` 在 moli 与 Chrome 均通过。
4. 建议以最小回归集接入（`bin/tests/run-moli-regression.ps1`），而不是全量参数化；moli 的串行成本决定了它适合作为 nightly/定点验证通道，不适合作为主 CI 门禁。
