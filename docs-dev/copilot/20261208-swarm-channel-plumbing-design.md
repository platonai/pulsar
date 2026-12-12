# Swarm 会话级 channel 贯通（I1）— 设计与落地计划

> **日期:** 2026-12-08 · **状态:** **已实现并验证**（Phase 1 + Phase 2 + fetcher 门控；实现方式见 §7） · **关联:** platonai/Browser4#664（I1，[修复评论](https://github.com/platonai/Browser4/issues/664#issuecomment-7511329875)）
> **原始行为:** `swarm create --channel moli` 只在「后端本身以 `-Dbrowser.channel=moli` 启动」时被接受；
> 否则 `PulsarSessionManager.swarmChannelRefusal` 直接拒绝（不再静默用 Chrome）。
> **目标:** 让会话能力里的 `channel` 真正决定 swarm 抓取所用的引擎，而不需要改后端启动参数。

---

## 1. 现状：为什么会话 channel 到不了 swarm 抓取

| 环节 | 位置 | 事实 |
|---|---|---|
| 协议注册 | `browser4-boot/.../Browser4AutoConfiguration.kt:197-210` | 全局**单例** `browserEmulatorProtocol` bean，由单个 `browserFetcher` 构造，装进全局 `ProtocolFactory` |
| 抓取组件 | `browser4-core/browser4-protocol/.../DefaultBrowserComponents.kt:76-90` | `DefaultBrowserComponents(conf).incognitoBrowserFetcher` 按 `ObjectCache.get(conf)` 缓存——**服务端 conf** |
| 隐私上下文 | `.../emulator/context/MultiPrivacyContextManager.kt:178` | `BrowserPrivacyContext(..., conf, profile)` 用构造时的服务端 `conf`；只维护一个 `#default` 永久上下文 |
| 驱动池 | `.../driver/WebDriverPoolManager.kt:283` | `LoadingWebDriverPool(browserId, browserManager, immutableConfig)`——服务端 `conf` |
| 会话侧 | `browser4-core/browser4-skeleton/.../AbstractPulsarSession.kt:196-199, 326-414` | 只有**绑定驱动**（`createBoundDriver`）用 `sessionConfig`（含 channel）启动浏览器；swarm 走的是上面的共享 fetcher |

所以 `open --channel moli` 生效、`swarm create --channel moli` 不生效：两条路径拿的不是同一份配置。

## 2. 关键发现：抓取路径上已经带着会话配置

`.../emulator/impl/PrivacyManagedBrowserFetcher.kt:257`（既有注释）：

> `?: page.conf.getBeanOrNull(WebDriver::class) // page.conf data inherits from session.sessionConfig`

同时 `AbstractPulsarSession` 为每个任务页面设置 `options.conf = sessionConfig.toVolatileConfig()`
（`AbstractPulsarSession.kt:196-199`），`WebPage` 自身有 `getConf()/setConf(VolatileConfig)`
（`pulsar-persist` API）。

**结论:** `task.page.conf[B4Constants.BROWSER_CHANNEL]` 在隐私上下文/驱动池那一层是**可读的**——
不需要新的跨层载体，这使 I1 可以在本仓库内完成（`MultiPrivacyContextManager`、`WebDriverPoolManager`
都在 `browser4-core/browser4-protocol`）。

## 3. 建议方案：按 channel 分配隐私上下文与驱动池

**Phase 1（核心）**

1. `MultiPrivacyContextManager` 增加 `channel` 维度：
   - 取有效 channel：`task.page.conf[BROWSER_CHANNEL]?.trim()`，为空时回落到服务端默认（`chrome`）；
   - 以 `Map<String, BrowserPrivacyContext>`（或带 channel 的 key）缓存上下文，**每个 channel 一个**；
   - 为每个 channel 复制服务端 `conf` 并 `set(BROWSER_CHANNEL, channel)`，用这份 conf 构造
     `BrowserPrivacyContext` 与 `DefaultWebDriverPoolManager(channelConf)`；
   - 关闭时逐个释放（保持现有 `closeCascaded` 语义）。
2. `PrivacyManagedBrowserFetcher`/`WebDriverPoolManager` 侧：租驱动的入口带上 channel（或由上下文自身持有），
   租到的 `driver.browser` 若与请求 channel 不一致，**报错而不是继续**（与 attach 的 `channelMismatch` 同契约）。
3. 现有守卫保留：未知 channel 仍在 `swarmChannelRefusal` 拒绝；已知 channel 不再要求与服务端默认一致。

**Phase 2（收敛）**

- 删除 `swarmChannelRefusal` 里"必须等于服务端 channel"的规则，只保留"channel 必须能解析"；
- `docs/browser-kernel-support.md` §二 的"服务级"说明改为"会话级"；
- `skills/browser4-cli/references/swarm.md` 同步。

**Phase 3（测试与观测）**

- 单测：给定 `page.conf[channel]=moli` 与默认 conf，断言选中的上下文/池 conf 为 moli、默认路径不被污染；
  两个 channel 并存时各有独立上下文；
- 集成（无浏览器）：桩 `LoadingWebDriverPool`，断言按 channel 路由、未知 channel 快速失败；
- E2E（有 moli 二进制）：**后端以默认 Chrome 启动** → `swarm create --channel moli` → 抓 2 个页面：
  数据正确、`moli.exe` 进程出现、Chrome 池没有新增浏览器；
- 指标：被丢弃/被拒绝的路由各计一个计数器。

## 4. 风险与取舍

| 风险 | 说明 | 缓解 |
|---|---|---|
| 资源 | 每个在用 channel 一套上下文 + 驱动池（≥1 个浏览器进程） | 只在真正使用时创建；空闲回收沿用现有 retired 机制 |
| 生命周期 | 现在只有一个永久上下文，改成 map 后关闭/维护逻辑要逐个处理 | `closeCascaded` 语义不变，map 迭代关闭；补单测 |
| 单例假设 | `ObjectCache`/`DefaultBrowserComponents` 的缓存键是 conf 实例 | 每个 channel 用**独立的 conf 副本**，天然隔离 |
| 指标归属 | 现有 metrics 挂在单例 pool manager 上 | 每 channel 的 pool manager 复用同一 metrics 前缀，按 channel 加 tag |
| 兼容性 | 服务端设置 `browser.channel` 的部署仍应工作 | 服务端值作为"page.conf 无 channel"时的回落，行为不变 |

## 5. 为什么不做另外两种方案

- **每会话一套 `DefaultBrowserComponents`**：正确但重，且要动 `Browser4AutoConfiguration` 的单例
  `browserEmulatorProtocol` + 全局 `ProtocolFactory`（抓取协议没有会话归属），改动面比 Phase 1 大。
- **把 channel 塞进 `LoadOptions` 再由池读**：`page.conf` 天然已携带会话 config，重复引入载体没有收益。

## 6. 验收口径

1. 后端默认 Chrome 启动，`swarm create --channel moli` 成功且抓取在 moli 上完成（进程可证）；
2. 同一后端里 `browser.channel` 未设置时，普通会话/默认 pool 行为与今天完全一致；
3. 未知 channel 仍然快速失败（消息含已知别名）；
4. 既有关卡：`PulsarSessionManagerTest`、`SwarmChannelGuardTest`、`NonChromiumBrowserTest` 全绿；
5. 文档与 CLI help 的语义从"服务级"改为"会话级"。

## 7. 实施记录（2026-12-08）

**实际落点比 Phase 1 更小**：产品里只有一个 `browserFetcher` bean（全局单例），所有抓取都经过
`PrivacyManagedBrowserFetcher.fetchContentDeferred(page)`。既然 `page.conf` 已经带着会话配置，
就在这一层按 channel 分派即可，不必改 `MultiPrivacyContextManager` 的上下文集合与维护循环。

| 文件 | 改动 |
|---|---|
| `browser4-core/browser4-protocol/.../protocol/browser/ChannelAwareBrowserFetcher.kt`（新） | 继承 `PrivacyManagedBrowserFetcher`；`fetchContentDeferred` 读 `page.conf[browser.channel]`，与自身引擎不同则交给按 channel 缓存的 `DefaultPrivacyManagedBrowserFetcher(channelConf)`（`channelConf` 取自**调用方会话配置**，仅覆盖 channel，使 clamp 后的 `browser.max.open.tabs` / `browser.context.number` / profile mode 也能到达 channel 池）；关闭时级联关闭这些 fetcher |
| `browser4-boot/.../BrowserPluginAutoConfiguration.kt` | `browserFetcher` bean 改为构造 `ChannelAwareBrowserFetcher`（bean 类型仍是 `PrivacyManagedBrowserFetcher`，既有测试不受影响） |
| `browser4-rest/.../PulsarSessionManager.kt` | `swarmChannelRefusal(requestedChannel)` 只校验 channel 可解析（消息列出支持的别名）；并发 clamp 的引擎改为**会话请求的 channel**（缺省回落服务端），这样 Chrome 后端上的 moli 会话也会按 moli 的 1 页上限 clamp |
| `ChannelAwareBrowserFetcherTest`（新，5 例） | 路由决策：无 channel / 同名 / 别名 → 共享路径；moli → 分派；服务端本身是 moli 时反向成立 |
| `SwarmChannelGuardTest`（重写，3 例） | 已知 channel 不再要求等于服务端；未知 channel 拒绝并带 `'chrome'` 与 issue 链接 |

未采用原 Phase 1 的原因：`MultiPrivacyContextManager` 的 `permanentContexts/temporaryContexts`、
`activeContexts` 维护、`close` 级联都在 base 的 `AbstractPrivacyManager` 里，逐 channel 扩展要绕开
base 的簿记；而 fetcher 层分派只需要一个 map，且每个 channel 的组件仍复用既有
`DefaultPrivacyManagedBrowserFetcher(conf)` 构造器，生命周期随 fetcher 关闭。

**真机验收（2026-12-08，默认 Chrome 后端，无 `BROWSER4_SERVER_OPTS`）：**
- `swarm create --channel moli` 被接受；日志出现 `Creating channel-scoped browser components | channel=moli`
  与 `Launching non-Chromium browser 'moli'`，clamp WARN `maxOpenTabs 4 -> 1`；
- 单页 Amazon 商品页经 moli 抓取成功（1.29 MB，ASIN 正确）；
- **遗留缺陷（可复现）**：两页 batch 里**必有一页失败**（`statusCode=417, pageContentBytes=0`，
  “The page was never fetched”，约 80s 后判定），失败的是先抢到 channel pool 的那个任务：
  - 第 1 轮（channel 池用服务端 conf）：第 1 页 ✓ 32.6s，第 2 页 ✗；
  - 第 2 轮（channel 池改用 `page.conf` 继承会话 conf）：第 1 页 ✗，第 2 页 ✓ 35.7s（1.33 MB）；
  - 对照组（服务端 `-Dbrowser.channel=moli`，不建 channel fetcher）：**2/2 ✓**（1m34s / 49.5s）。

  结论：问题在**独立 channel 组件集的首轮抓取**，不是 channel 路由、也不是并发上限继承本身
  （第 2 轮已把会话 clamp 带进 channel 池，失败形态不变）。

**修复（已落地）：按引擎上限在 fetcher 层串行化。** 会话的 clamp 只到达会话自己的记账，
真正跑抓取的是共享任务循环，所以一个 batch 仍可能同时把两页压到单标签引擎上。
`ChannelAwareBrowserFetcher` 现在为每个 channel 维护一个 `Semaphore`，配额取
`BrowserBinaryResolverRegistry.select(channel).maxConcurrentPages`（moli=1；未声明上限的引擎
不设限），抓取在信号量内执行。这样无论客户端提交多少页、任务循环并发多少，落到 moli 上的
页面永远是一页一个。诊断用的 `No driver available` WARN 保留在
`MultiPrivacyContextManager.runWithPrivacyContextChecked`（池耗尽时才会出现，罕见且有价值）。

**修复后验收（默认 Chrome 后端，`swarm create --channel moli`，连跑 3 个两页 batch）：**

| batch | 第 1 页 | 第 2 页 |
|---|---|---|
| 1 | ✓ 35.7s | ✓ 37.7s（紧接第 1 页结束） |
| 2 | ✓ 34.2s | ✓ 27.9s |
| 3 | ✓ 22.8s | ✓ 28.7s |

6/6 任务 completed，`pageContentBytes` 1.19–1.57 MB、ASIN 全部正确；日志无
`No driver available`、无 `Null page`、无 `ValueInstantiationException`；每页抓取耗时
22.7–34.0s（信号量串行化生效，第二页不再与第一页重叠）。

## 8. 回归：`swarm close` 之后再 `swarm create --channel moli` 仍走 Chrome（2026-12-10）

issue #664 评论里的 macOS 复现（首个 swarm 会话用默认 Chrome 抓过页 → `swarm close` →
`swarm create --channel moli` → 页面仍出现在 Chrome 的调试目标列表）在 Windows 11 +
moli 1.1.28 上同样复现：会话被正确创建（clamp WARN 为 moli），但整场日志里
**没有** `Creating channel-scoped browser components | channel=moli`。

**根因不是 channel 贯通，而是任务循环绑定的会话。** `StreamingTaskLoop` 在启动时
`resolveFetchSession` 一次，把会话交给 `StreamingTaskRunner`；runner 里
`session.options(url.args)` 决定每一页的 `page.conf`（channel 即来自这里）。监督循环虽然会在
runner 退出后重新解析会话，但 runner 只有在自身退出时才回到监督循环——**会话被关闭并不会让它退出**，
于是循环一直用已关闭的 Chrome 会话的配置抓取，`page.conf` 里没有 moli，路由自然落回共享 Chrome 池。
日志佐证：整场只有一条 `Starting task loop ... #2`，`swarm close` 之后没有任何重启记录。

**修复（`browser4-core/browser4-skeleton`）：**

| 落点 | 改动 |
|---|---|
| `StreamingTaskRunner` | 每取一个 URL 前检查 `isFetchSessionStale()`（会话已关闭，或被同上下文里新的、无标签的 swarm 会话取代）；命中则把该 URL **重新入池**并退出，让监督循环重绑——URL 已从池中取出，直接退出会把任务丢掉（会挂死） |
| `StreamingTaskLoop` | 重绑时优先取 `liveSwarmSession(context)`，其次保留仍活跃的当前会话，最后才 `resolveFetchSession`；原实现 `?: currentSession` 会保留已关闭会话。runner 因会话退役退出时记 INFO（“rebinding”），不再误报 `exited unexpectedly` 并空等 2s |
| `StreamingTaskLoopFetchSessionTest`（新，6 例） | `liveSwarmSession` 选择（活跃 / 已关闭 / 已绑标签）；runner 的 stale 判定（仍是当前 swarm / 已关闭 / 已被新 swarm 取代） |

**修复后验收（Windows，隔离后端 18999，默认 Chrome 服务端）：**

- 默认 Chrome 会话抓 `https://example.com` → `swarm close` → `swarm create --channel moli`
  → 抓 `https://example.org`（`--refresh`）：日志出现
  `Fetch session #3 was closed or replaced; ... requeue ...`、
  `rebinding the crawl loop`、`Creating channel-scoped browser components | channel=moli`、
  `Launching non-Chromium browser 'moli'`，页面 26s 完成，`moli.EXE` 进程存在；
- 未改动的首轮（全新后端直接 `--channel moli`）行为不变。
