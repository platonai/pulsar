# Lightpanda 端到端测试报告：过程、能力边界与缺陷

- 日期：2026-12-10
- 被测对象：`browser4-browser-lightpanda` 插件 + lightpanda 1.1.0-nightly.13032+a60b8407e
- 结论摘要：导航、交互、多标签页、深度 crawl、并行 crawl、X-SQL、并发 swarm 全部可用；**HTTP 状态码与 accessibility 快照在 lightpanda 上不可得**，需要调用方改用页面质量门 / CSS 选择器；适配层自身的一个多标签页缺陷已修复并加了真机回归。

---

## 1. 测试环境

| 项 | 值 |
|---|---|
| lightpanda | `1.1.0-nightly.13032+a60b8407e`（Rust，仅有 Linux 构建） |
| 运行位置 | WSL：`/home/vincent/.local/bin/lightpanda serve --host 0.0.0.0 --port <port> --obey-robots` |
| Windows shim | `C:\Users\pereg\bin\lightpanda.EXE`，转发到 WSL，并把 `--host 127.0.0.1` 改写成 `0.0.0.0`（否则 Windows 侧连不上） |
| Browser4 | dev bundle `4.17.6-SNAPSHOT`，后端以 `-Dbrowser.channel=lightpanda` 启动 |
| 测试用后端 | 独立实例 `:18211`，`-Dapp.data.dir=C:\Users\pereg\.browser4\lp-test-app-data`，与日常 dev 后端隔离（见 §6-B3） |
| 静态 fixture | WSL `python3 -m http.server 18099 --bind 127.0.0.1`，文档根 `/mnt/c/.../Temp/lp-fixture` |

 fixture 页面：`index.html`（6 条出链，含一条 404）、`page1/page2.html`、`products.html`（3 个 `.product-title` + `.price`）、`form.html`（文本输入 + GET 表单 + 内联 onclick）、`results.html`（`URLSearchParams` 渲染查询串）、`dynamic.html`（`setTimeout` 300ms 改写文本）、`missing.html`（不存在，制造 404）。

独立后端的启动方式：

```powershell
$bundle = "D:\workspace\Browser4\Browser4-4.17-feat\browser4-apps\browser4-bundle\target\runtime-bundle\_work\browser4-bundle-runtime-windows-x64\browser4-bundle-runtime-windows-x64"
& "$bundle\runtime\bin\java.exe" "-Dbrowser.channel=lightpanda" "-Dserver.port=18211" `
  "-Dapp.data.dir=C:\Users\pereg\.browser4\lp-test-app-data" `
  "-cp" "$bundle\lib\*;$bundle\plugins\*" ai.platon.pulsar.apps.Browser4BundleApplicationKt

browser4-cli --server http://127.0.0.1:18211 <command>
```

---

## 2. 测试过程

### 2.1 协议探针（Node + 裸 CDP，先确认引擎语义）

探针的目的是在动 Browser4 之前，把 lightpanda 的 CDP 语义钉死，避免把引擎限制误判成适配层 bug。

| 探针 | 做法 | 结果 |
|---|---|---|
| P1 连接作用域 | 3 条独立连接各建 1 个 target，再各自 `Target.getTargets` | 三个 targetId **全是 `FID-0000000001`**，且每条连接只看到自己的 target |
| P2 并发独立页 | 3 条连接并行 `createTarget → attachToTarget(flatten) → Page.navigate → Runtime.evaluate` | 三页各自正确（`Fixture Home` / `Products` / `Page One`），`targetId=FID-0000000001`、`sessionId=SID-1` 全部重复 |
| P3 网络事件 | `Network.enable` + `Page.enable` 后导航 200 / 404 / 无效域名 | 事件只有 `Page.frameStartedNavigating / frameNavigated / loadEventFired …`，**没有任何 `Network.*`**；404 页 `document.title = "Error response"`，DNS 失败页 `title` 为空、正文 `Navigation failed Reason: CouldntResolv` |

P1/P2 直接解释了「为什么多标签页会互相覆盖」，P3 解释了「为什么 404 也是 200」。

### 2.2 单元/真机测试

```
./mvnw -pl browser4-plugins/browser4-browser-lightpanda test \
    -Dtest=LightpandaLiveConnectTest -Dlightpanda.cdp.url=ws://127.0.0.1:3857/
```

`Tests run: 2, Failures: 0, Errors: 0`，覆盖「单连接导航」与「多标签页并存（targetId 重复场景）」。

### 2.3 CLI 端到端

1) **页面交互**（`-s lp`，lightpanda 会话）

```
open  http://127.0.0.1:18099/form.html
fill  "#q" "lightpanda"            → ✓ Filled 'lightpanda' into #q
click "#js-btn"                    → #js-out = "clicked-lightpanda"（内联 onclick）
click "#submit"                    → 导航到 results.html?q=lightpanda
eval  document.getElementById('echo').textContent → "query=lightpanda"（URLSearchParams）
goto  dynamic.html                 → #lazy="immediate-script"，300ms 定时器后 #async="async-ready"
```

2) **多标签页**（修复后）

```
tab new products.html   → lightpanda-tab-2
tab new form.html       → lightpanda-tab-3
tab list                → 3 行，标题/URL/active 正确
tab select 0 / 1        → location.pathname 分别为 /index.html、/products.html
tab2 填 #q 后切到 tab0 再切回 → 值仍为 tab2-value；tab0 无 #q
tab close 1             → 列表剩 2 行
```

3) **深度 crawl**（独立 lightpanda 后端）

```
crawl http://127.0.0.1:18099/index.html -d 2 -ol a -tl 10 --parallel 2 --refresh
→ Crawl completed. 7 pages found.（46s）
  depth=0 index.html | depth=1: dynamic / form / missing(标题 Error response) / page1 / page2 / products
```

4) **并行 crawl**

```
crawl --seed-file crawl-seeds.txt -d 0 --parallel 4 --refresh
→ Crawl completed. 6 pages found.
  Parallelism: budget 4 tab(s), peak 4 seed unit(s) in flight
```

5) **X-SQL 结构化抽取**

```sql
SELECT DOM_BASE_URI(DOM) AS url,
       DOM_FIRST_TEXT(DOM, 'h1') AS heading,
       DOM_ALL_TEXTS(DOM, '.product-title') AS titles,
       DOM_ALL_TEXTS(DOM, '.price') AS prices
FROM DOM_LOAD_AND_SELECT(@url, 'body')
```

```json
{ "url": ".../products.html", "heading": "Products",
  "titles": "(Alpha Widget, Beta Gadget, Gamma Gizmo)",
  "prices": "($10.00, $20.50, $7.25)" }
```

6) **并发 swarm**（2 contexts × 2 tabs）

```
swarm create --channel lightpanda --max-open-tabs 2 --max-browser-contexts 2 --display-mode HEADLESS
swarm submit --seed-file seeds.txt --refresh --wait
→ All 6 job(s) completed in 44s；WSL 内 3 个 lightpanda 进程并存
   单作业耗时：10.2s / 12.3s / 14.0s / 16.0s / 18.3s / 42.1s（明显重叠）
   books.toscrape.com → pageContentBytes=51006, statusCode=200
   example.com        → statusCode=200
```

7) **失败路径**

| 输入 | 期望 | 实际 |
|---|---|---|
| `http://127.0.0.1:18099/missing.html`（404） | 404 | `statusCode: 200`，正文是 404 页 |
| `https://no-such-host-b4.invalid/`（DNS 失败） | 明确失败 | `statusCode: 200`，正文 `Navigation failed Reason: CouldntResolv` |

---

## 3. 成功边界（能力矩阵）

| 能力 | 结论 | 依据 |
|---|---|---|
| `open` / `goto` / 页面 URL、标题 | ✅ | 首个页面到站即返回正确 title |
| `fill`（写入 + 可信事件）、`click` | ✅ | `fill "#q"` 后 `value` 正确；`click "#js-btn"` 触发内联 JS（`type` 本轮未单独验证） |
| 页面 JS：内联事件、`setTimeout`、`URLSearchParams` | ✅ | `clicked-lightpanda` / `async-ready` / `query=lightpanda` |
| 表单 GET 提交 | ✅ | 导航到 `results.html?q=...` |
| 多标签页并存 / 切换 / 状态隔离 / 关闭 | ✅（需本报告 §4-D2 的修复） | 3 标签页并存，逐页 URL 与表单值互不串扰 |
| 深度 crawl + 链接发现 + 404 页收录 | ✅ | `-d 2` 得 7 页 |
| 并行 crawl（多标签页并发抓取） | ✅ | `--parallel 4` → peak 4 units |
| X-SQL 抽取（文本/多值） | ✅ | 3 标题 + 3 价格 |
| 并发 swarm（多 context 多 tab） | ✅ | 6 作业 44s，2 个 context 各起独立 lightpanda 进程 |
| 真实外部站点渲染 | ✅ | books.toscrape.com 渲染 51006 字节 |
| **HTTP 状态码** | ❌ 不可得 | 404 / DNS 失败一律 `200`（§4-D5） |
| **`snapshot` / 可交互元素 ref** | ❌ 不可用 | 含表单的页面快照仍为空树（§4-D6） |
| 每页加载开销 | ⚠️ 偏慢 | 本地 fixture 单页 5–10s，6 页并行约 26s 收尾 |

调用方适配建议：

- 判定抓取质量别依赖 `statusCode`，改用页面质量门（如 `--load-options "-requireNotBlank '.product-title'"`）或对正文/标题做断言；
- 交互一律用 CSS 选择器 + `eval`，不要用 `@eN` 引用。

---

## 4. lightpanda 自身缺陷 / 限制清单

> 这些是引擎行为，适配层无法「修」，只能绕。每条给出证据与我们的应对。
>
> 上游已登记：`platonai/Browser4base#20`（单根 WebSocket + 连接作用域 target）。

### D1 只有一根根 WebSocket，HTTP 发现接口全部 404

`/json/version`、`/json/list`、`/json/new`、`/devtools/page/<id>`、`/devtools/browser/<id>` 均 404；唯一可用入口是 `ws://host:port/`。

影响：基库 `ChromeImpl` 的 HTTP 发现链路与 page-socket 传输全部失效。
应对：插件自建 `LightpandaChromeService` + JDK WebSocket 传输（见 §5）。

### D2 targetId / sessionId 按连接从 1 重新计数（已修，适配层缺陷）

同一进程内每条连接都返回 `FID-0000000001`、`SID-1`（P1/P2）。任何以 targetId 作为全局标识的映射都会互相覆盖。

影响：初版实现用 targetId 做 key → 第二个标签页覆盖第一个，连接泄漏，`tab list` 永远只有 1 行。
应对：改为服务内部自增 id（`lightpanda-tab-N`）作 key，targetId 只在所属连接内使用；已加真机回归用例。

### D3 target 与 CDP session 是连接作用域的

跨连接 `Target.attachToTarget` 返回 `-31998 BrowserContextNotLoaded`；`Target.getTargets` 也只返回本连接的 target。

影响：不能「一处建 target、另一处 attach」；也无法枚举其它客户端的页面。
应对：一个标签页一条根连接，create/attach/navigate 全在同一条连接上完成。

### D4 `Target.createBrowserContext` 只能建 1 个

第二次调用报 `-32000`。

说明：**不影响** Browser4，因为 Browser4 的 "browser context" 指独立浏览器进程/独立 profile（`maxBrowsers`），不是 CDP `BrowserContext`。早期把这条误判为 swarm 失败原因，已纠正。

### D5 不发 `Network.*` 事件 → 拿不到 HTTP 状态码

P3 证明 `Network.enable` 生效后仍只有 `Page.*`。因此 Browser4 侧只能回落默认值 `200`。

影响：404、DNS 失败、连接超时都长得像「成功的 200 页」。**这是当前最大的可信度风险点**。
应对：用页面质量门 / 正文断言兜底；如需根治，需要在插件里对 `Page.loadEventFired` 之后做错误页识别（正文匹配 `Navigation failed` / `Error code:`），成本与误判风险都较高，暂未实施。

**状态（2026-12-10）：结论为「本仓库不可修」，需上游基库支持。**
页面状态码来自 `page.protocolStatus.minorCode`，而 `protocolStatus` 的默认值由外部基库
`pulsar-browser` 决定；本仓库无论改哪里都只能覆盖本仓库写入的字段，改不到该默认值。
可选动作：在 `platonai/browser4`（基库）提 issue，请其把「CDP 无 `Network.responseReceived`
时的状态码」显式标记为未知（而不是 `200`），或在基库层提供 `Page` 错误页识别钩子。
在那之前，crawl 侧继续使用质量门 / 正文断言兜底。

### D6 无 accessibility 树

`snapshot` 对含表单的页面仍返回空树（仅 Viewport State 头）。因此 ref 型交互（`click @e3`）不可用。

应对：CSS 选择器 + `eval`。CLI 文档需要提示 lightpanda 场景下的这个差异。

**状态（2026-12-10）：已修，改为显式失败。**
`BrowserTabToolExecutor.ariaSnapshot` 现在检查返回的 YAML 是否含至少一个 `- role ...` 节点：
只有 Viewport State 头 / 空串时直接报错 ——
「the browser returned no accessibility tree … use CSS selectors with `htmlsnapshot` or `eval`」。
规则与引擎无关；Chrome 永远有 WebArea 根节点，不受影响。空树不再伪装成一次成功的空快照。

### D7 `Target.activateTarget` 未实现

调用失败但不致命。适配层按 best-effort 处理（debug 日志后继续），标签页切换改为 `bringToFront` 兜底 + 记录 `frontDriver`。

### D8 单页加载偏慢

本地静态页 5–10s/页（含 `robots.txt` 请求与 `--obey-robots`），明显慢于 Chrome。批量抓取请用 `--parallel` / 多 context。

### D9 WebSocket 侧身份伪装成 Chrome，身份只能从 HTTP 侧读

`Browser.getVersion` 返回 `{"product":"Chrome/124.0.6367.29","userAgent":"…Chrome/124.0.0.0 Safari/537.36",…}`，
`Target.getTargets` 返回 `{"targetInfos":[]}`（target 又是连接作用域的，见 D3）。只有 HTTP 的
`GET /json/version` 诚实自报：

```
{"Browser": "Lightpanda/1.0", "Protocol-Version": "1.3", "User-Agent": "Lightpanda/1.0",
 "Lightpanda-Version": "1.1.0-nightly.13032", …}
```

因此**任何基于 CDP 的身份判定都会把 lightpanda 认成 Chromium**；compat connector 的认领判定
必须读 `/json/version`（`claimsLightpandaEndpoint`）。

---

## 5. 此前已修（本轮之前）的适配层问题

| 问题 | 症状 | 修复 |
|---|---|---|
| 协程/线程死锁 | `Target.createTarget timed out after 20000ms`（Node 直连同一服务正常） | 用 JDK `java.net.http.WebSocket` 取代 `runBlocking` 桥接协程 transport |
| 基库内部类不可见 | `Unresolved reference: KtorTransport / WebSocketChromeImpl / ChromeDevToolsImpl` | 仅保留对 `ChromeDevToolsImpl(Transport, Transport, DevToolsConfig)` 的反射桥 `BaseChromeBridge` |
| 编译/运行版本错位 | 插件按 `pulsar-bom:4.9.5` 编译、运行时 4.11.36 → `NoSuchMethodError`（`PulsarBrowser` 第二参 `RemoteChrome` vs `ChromeService`） | PDK BOM 提到 4.11.36，coroutines 提到 1.11.0（Ktor 3.5.1 需要 `runBlockingK`） |
| attach 链路 | `attach --cdp ws://host:port/` 把裸根 socket 判为非法 | 新增 `CdpBrowserConnector` SPI（`supports` 判形状 / `verify` 验身份），核心只在分类为空时问一次注册表 |
| 启动链路 | 工厂只会走 HTTP 发现 | `BrowserBinaryResolver.connectCdp(...)` 扩展点，`DefaultBrowserFactory` 优先使用 |


---

## 6. Browser4 侧需要记录的坑（非 lightpanda 缺陷）

### B1 crawl 的 fetch 池不看 `--session`

crawl 由 tab-free 的 fetch 会话驱动，浏览器通道取自**后端全局** `browser.channel`；`--session lp` 只影响借用的 profile，不会把通道改成 lightpanda。所以「crawl 走 lightpanda」的前提是后端本身以 lightpanda 启动。

### B2 `JAVA_TOOL_OPTIONS` 传不到后端 JVM

实测 `jcmd <pid> VM.system_properties` 中**没有** `browser.channel`。要给后端加 `-D`，用 `BROWSER4_SERVER_OPTS`（CLI 启动后端时读取），或按 §1 直接起独立实例。

### B3 crawl 在 Chrome profile 被占用时不会快速失败

共享 dev 后端（默认 Chrome）上跑 crawl，fetch 池反复 `ChromeLauncher - Failed to start chrome process … exit code 21`，`LoadingWebDriverPool` 反复 `no driver has been created yet`，直到 600s 任务超时、0 页，只留下一条可 resume 的检查点：

```
Crawl failed: Crawl timed out after collecting 0 pages (partial results saved)
```

建议后续给「浏览器持续起不来」加快速失败（例如连续 N 次启动失败直接让任务失败并带上原因），而不是让任务耗尽 `--timeout`。

**状态（2026-12-10）：已修。**
`LoadingWebDriverPool` 现在记住连续 `BrowserLaunchException` 次数；达到
`MAX_CONSECUTIVE_LAUNCH_FAILURES = 3` 后闩锁为 `BrowserLaunchExhaustedException`，
该 pool 的后续 `poll()` 立即失败、不再重复启动，异常消息带上最后一次启动错误
（如 `exit code 21`）。`WebDriverContext` 把该异常映射为**终态失败**（`FetchResult.failed`），
不再走每页 30–45s 的重试退避，所以 crawl 会迅速以「带启动原因」的失败页结束，
而不是耗到 `--timeout`。这是通用行为（所有浏览器通道），只在连续启动失败时触发，
健康浏览器不受影响。

### B4 构建产物不会因 `mvn test` 更新

改了插件源码后只跑 `mvn test` 不会重打包 jar，dev bundle 仍用旧 jar（现象：修复「没生效」）。正确顺序：

```
mvn -pl browser4-plugins/browser4-browser-lightpanda -DskipTests install
$env:BROWSER4_CLI_FORCE_REBUILD_BUNDLE='1'   # 下一次 CLI 命令会重建 bundle
```

### B5 plugin 目录里的 connector 需要显式注册加载器

`CdpBrowserConnectorRegistry` 起初只查自身 classLoader + TCCL，而插件的 jar 由
`PluginClasspathEnhancer` 用独立 `URLClassLoader` 挂载：attach 请求线程的 TCCL 是父加载器，
于是**注册表在真实后端里看不到 lightpanda connector**，裸根 socket 仍被当作 page-level 降级处理
（单测全绿也发现不了 —— 它们跑在插件自己的 JVM 里）。修复：注册表提供
`registerProviderClassLoader` / `unregisterProviderClassLoader`，`PluginClasspathEnhancer`
在 enhance/close 时与 `BrowserBinaryResolverRegistry` 一起调用；回归用例见
`browser4-protocol` 的 `CdpBrowserConnectorClassLoaderTest`。

### B6 CLI 需要显式 `--cdp-format browser`

CLI 的 `resolve_cdp_endpoint(raw, Auto)` 对裸根 `ws://host:port/` 按 Chrome 语义降级为
`http://host:port`（后端收到的就是 http，`compat` 认领无从触发）。非标准引擎要显式声明：

```
browser4-cli -s lp attach --cdp 'ws://127.0.0.1:9411/' --cdp-format browser --create-tab
```

`--cdp-format` 的解析与 `cdpFormat` 参数早已存在，但 `attach` 的 `CommandDef.options` 没声明该选项，
CLI 会报 `unknown option --cdp-format`；本轮补上了声明（并让仓库里既有的
`test_attach_command_has_cdp_format_option` 通过）。

---

## 7. 复现与回归资产

> 按 `AGENTS.md`「browser-specific 兼容代码只能放在 `ai.platon.pulsar.browser.compat.patch`」的约定，
> lightpanda 的适配代码全部位于 `ai.platon.pulsar.browser.compat.patch.lightpanda`
> （`LightpandaChromeService` / `LightpandaCdpConnection` / `BaseChromeBridge` /
> `LightpandaBinaryResolver` / `LightpandaCdpConnector`）。核心只保留通用扩展点，
> 不含任何 lightpanda 分支：端点是否由本 patch 驱动，由 connector 探测
> `Browser.getVersion` 自证身份后决定。

- 真机回归（opt-in）：`browser4-plugins/browser4-browser-lightpanda/src/test/kotlin/ai/platon/pulsar/browser/compat/patch/lightpanda/LightpandaLiveConnectTest.kt`
  - `navigatesOverRootSocket`：根 socket 单连接导航
  - `keepsMultipleTabsDistinct`：两个标签页并存且 id 唯一（D2 回归）
  - `registryClaimsLiveLightpanda`：注册表只认领「自报 lightpanda」的活端点
  - 运行：`-Dlightpanda.cdp.url=ws://127.0.0.1:<port>/`
- fixture 站点与探针脚本为一次性资产（临时目录），未入库；如需长期回归，建议把 fixture 页面迁到 `browser4-tests/pulsar-tests-common/src/main/resources/static/b4/`，并用同一套 CLI 场景断言 §3 的矩阵。

---

## 8. 结论

- lightpanda 可以承载 Browser4 的完整抓取链路：导航、交互、多标签页、深度/并行 crawl、X-SQL、并发 swarm 均已在真机通过。
- 适配层的多标签页缺陷（D2）已修复并有真机回归；D6（无 a11y 树）已改为显式失败并提示改用 CSS 选择器；
  B3（浏览器连续启动失败）已加快速失败闩锁。其余 D1/D3/D5/D7 属引擎/基库限制，已给出规避方式。
- 上线前仍需处理的**可信度问题**是 D5（HTTP 状态码缺失）：本仓库改不到基库的默认 `200`，
  需在基库提 issue，并在 crawl 侧继续用质量门兜底。
