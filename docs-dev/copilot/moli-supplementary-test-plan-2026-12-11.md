# moli 未验证项补充测试计划

- 日期：2026-12-11
- 代码基线：`4.17.x`（`4.17.6-SNAPSHOT`，moli 相关修复已提交 `73b8f4a525`）
- 被测引擎：moli 1.1.28（非 Chromium，原生 CDP）
- 依据：[moli 测试适用性矩阵](moli-browser-test-matrix-2026-12-10.md)（下称「矩阵」）§3 C 档与 §6 的未验证项、[moli 实测报告](moli-crawl-swarm-test-report-2026-12-10.md)
- 目的：把「还没测」变成「有结论」——通过、引擎缺口（需显式报错 + 文档）、还是产品缺陷（两个引擎都要修）。

---

## 1. 范围

### 1.1 纳入

矩阵中尚未定点验证、或验证结论不足以进入回归的条目：

| 编号 | 未验证项 | 矩阵出处 |
|---|---|---|
| U1 | `console` / `errors` / `dialog-status` / `cdp` / `tool call` 诊断链路 | §3 C 档 `console-errors-and-cdp` |
| U2 | 下载（`download` / `wait --download` / `Browser.setDownloadBehavior`） | §3 C 档 `file-upload-and-download`（upload 已通过） |
| U3 | Emulation：`set geo/offline/headers/media/device`、`resize` | §3 C 档 `device-and-network-emulation` |
| U4 | 图片 / 字体 / 音视频资源（`moli.resource=false` 默认跳过） | §1 能力边界、§3 C 档 `plugin-image-detection-download`、`plugin-media-video-detection` |
| U5 | 交互自测：`InteractivePagesTest`、`AccessibilityAndDragDropTest`（含滚轮、拖拽、焦点） | §3 B 档「理论支持」 |
| U6 | HTML snapshot 剩余用例：1d/1f/1g/1h/1i/1j/1k、2a–2c、3a | §6.1「1a/1b/1c/1e 通过」 |
| U7 | 硬约束项的行为断言：并行、headed、扩展、PDF、capture-ignore | §3 C 档 |
| U8 | real-world 场景显式 `--channel moli` 批量执行 | §2.2、§3 A/B 档 |

### 1.2 不纳入（已闭环）

- crawl d0–d2 + X-SQL、link discovery、swarm 串行、cookie path、storage export、html snapshot 1a/1b/1c/1e、upload、截图、tab new/list/select/close、frame 内 fill/click —— 见矩阵 §6。
- `CrawlParallelTabsTest`、`MassiveScrapeTaskTest`、`CaptureIgnoreDomFeaturesE2ETest` 等**按设计不可用**的用例本身：不追平功能，只验证「行为可预期、失败可诊断」（归入 U7）。

### 1.3 判定口径

每条用例最终只能落在以下三类之一，并写回矩阵：

| 结论 | 含义 | 关闭条件 |
|---|---|---|
| `PASS` | moli 行为正确 | 用例入库并进入回归集 |
| `ENGINE-GAP` | moli 不提供该能力 | CLI/工具**显式失败或明确降级**，帮助文档写明限制；不得静默成功 |
| `PRODUCT-BUG` | Chrome 对照同样失败 | 修复 + 单测/E2E（与引擎无关） |

---

## 2. 总览

| 批次 | 组 | 内容 | 优先级 | 主要产出 |
|---|---|---|---|---|
| B0 | G0 | CDP 能力探针矩阵（domains × methods） | P0 | `target/moli-cdp-capabilities.json` + 结论表 |
| B1 | G1 | 诊断链路（console/errors/dialog/cdp） | P0 | `ConsoleAndCdpE2ETest`（moli × Chrome） |
| B1 | G7 | 硬约束项行为断言 | P0 | 失败语义用例 + 文档 |
| B2 | G2 | 下载 | P1 | `MoliDownloadE2ETest` 或明确 `ENGINE-GAP` |
| B2 | G3 | Emulation | P1 | 分能力结论表 + 显式错误/降级 |
| B2 | G5 | 交互自测补齐 | P1 | `InteractivePagesTest` / `AccessibilityAndDragDropTest` 跑通结果 |
| B3 | G4 | 资源加载（图片/媒体） | P2 | 开关前后对照 + 插件场景结论 |
| B3 | U6 | HTML snapshot 剩余用例 | P2 | 全量用例结果回填 |
| B3 | U8 | real-world 场景 | P2 | 场景结果清单 |

> 顺序原则：先 G0 探针再写断言，避免把「未实现」误判成「产品缺陷」；每组都跑 Chrome 对照，用来区分 `ENGINE-GAP` 与 `PRODUCT-BUG`。

---

## 3. 分组用例设计

### G0 — CDP 能力探针（P0，所有后续组的前置）

**目标**：得到一份 moli 对各 CDP domain/method 的「实现 / 返回错误 / 返回空但成功」清单。

**做法**：
- 复用 `MoliProtocolBridge.newTransport()`（或独立 PowerShell WebSocket 探针），对 page socket 逐个发送：
  - `Page.getFrameTree`、`Page.getLayoutMetrics`、`Page.captureScreenshot`、`Page.printToPDF`
  - `Runtime.evaluate`、`Runtime.callFunctionOn`、`Runtime.getProperties`
  - `Log.enable`、`Runtime.consoleAPICalled`（触发页面 `console.log` 后观察事件）
  - `Network.enable`、`Network.setExtraHTTPHeaders`、`Network.emulateNetworkConditions`、`Network.setCookies`、`Network.getAllCookies`
  - `Emulation.setGeolocationOverride`、`Emulation.setEmulatedMedia`、`Emulation.setDeviceMetricsOverride`、`Emulation.setTimezoneOverride`、`Emulation.setLocaleOverride`
  - `Browser.setDownloadBehavior`、`Browser.getVersion`
  - `Target.createTarget`、`Target.closeTarget`
- 每项记录：`method`、`ok/error`、`error.code`、`error.message`、`result` 摘要。
- 探针脚本产物放 `target/`，结论表回填矩阵 §1。

**验收**：清单覆盖上表全部 method；每个 `error` 的 message 可被 CLI 透出（不吞异常）。

---

### G1 — 诊断链路（P0）

**对应场景**：`real-world-scenarios/tasks/mock-site/console-errors-and-cdp.md`。

**用到的 fixture**（`browser4-tests/pulsar-tests-common/src/main/resources/static/`）：
- `assets/consolelog.html`（加载时 `console.log`）
- `assets/error.html`（`console.error` + 未捕获异常）
- `b4/console-probe-fixture.html`（`b4Probe.run()` 后才输出，验证序列化）
- `b4/mcp-tool-controller-interactive-fixture.html`（prompt/confirm 对话框）

**用例**：

| ID | 步骤 | 期望 | 备注 |
|---|---|---|---|
| G1-1 | 打开 consolelog → `console` | 返回 `here:<url>` 条目 | 依赖 `Runtime.consoleAPICalled` |
| G1-2 | `console warn` | 过滤掉 `log`，保留 warn/error | 级别过滤在产品侧，引擎无关 |
| G1-3 | 打开 error.html → `console` + `errors` | `errors` 含未捕获异常与来源；`console` 不冒充 page error | 依赖 `Runtime.exceptionThrown` |
| G1-4 | console-probe：读取 → 触发 `b4Probe.run()` → 再读 | 探针输出可观察（或记录 moli 不派发该事件） | 序列化覆盖 |
| G1-5 | `console --clear` / `errors --clear` 后再读 | 为空 | 产品侧 |
| G1-6 | `cdp Runtime.evaluate --json '{"expression":"document.title"}'` | 与 `eval document.title` 一致 | 原始透传 |
| G1-7 | `cdp Page.getFrameTree` | 返回可用树形（同源 iframe 可见） | 与 frame_switch 已修复路径呼应 |
| G1-8 | 点击 `#confirm-target` 不处理 → `dialog-status` | 报告 pending 及类型/消息 | 已部分覆盖：`MCPToolControllerE2ETest` 对话框用例通过，补 `dialog-status` 查询 |
| G1-9 | `tool list` / `tool list --filter` / `tool call` | 列表与调用符合 AC5；未知工具非零退出 | 与引擎无关，作对照 |

**新增测试**：`browser4-tests/browser4-rest-tests/.../console/ConsoleAndCdpE2ETest.kt`，标签 `E2ETest`、`RequiresBrowser`；moli 与 Chrome 各跑一遍。若 moli 缺 `Reference` 相关事件，在 compat 层记录并显式降级（`errors` 返回空时必须能解释原因，而不是伪装成「没有错误」）。

**验收**：G1-1/3/4/6/7 至少各有一条自动断言；缺能力项在矩阵标注 `ENGINE-GAP` 并给出 CLI 提示文案。

---

### G2 — 下载（P1）

**对应场景**：`file-upload-and-download.md`（upload 已通过，仅下载部分）。

**fixture**：`assets/download-blob.html`（点击后生成 `example.txt`，内容 `Hello world`）。

| ID | 步骤 | 期望 |
|---|---|---|
| G2-1 | `download --dir <abs>` | 命令确认目录；底层 `Browser.setDownloadBehavior` 成功或显式报错 |
| G2-2 | 打开 blob fixture → 点击 Download → `wait --download --dir <abs> --timeout 20000` | 返回时 `example.txt` 已存在且内容正确，无 `.crdownload` 残留 |
| G2-3 | 不触发下载直接 `wait --download` | 超时并以清晰消息失败（非零退出） |
| G2-4 | `download --dir` 传只读/不存在目录 | 非零退出，消息可操作 |

**分支处理**：G0 已显示 moli 不支持 `Browser.setDownloadBehavior` 时，`download` 必须在 compat 层或命令层返回明确 `ENGINE-GAP` 错误（含「moli 不支持下载目录配置」），不允许「配置成功但文件落在别处」。

**产出**：`MoliDownloadE2ETest` 或在 `MCPToolControllerE2ETest` 增补下载用例；矩阵新增一行结论。

---

### G3 — Emulation（P1）

**对应场景**：`device-and-network-emulation.md`。逐能力拆分，避免一个失败掩盖其余：

| ID | 能力 | CDP 方法 | fixture / 断言 | 不支持时要求 |
|---|---|---|---|---|
| G3-1 | 地理位置 | `Emulation.setGeolocationOverride` | `assets/geolocation.html` 的 `window.geolocationPromise` | 明确报错或文档标注 |
| G3-2 | 离线 | `Network.emulateNetworkConditions` | `goto` 失败且消息指出网络错误；关闭后恢复 | 同上 |
| G3-3 | 额外请求头 | `Network.setExtraHTTPHeaders` | `network requests` / `network request <id>` 可见 `X-B4-Test` | 同上 |
| G3-4 | 媒体特性 | `Emulation.setEmulatedMedia` | `matchMedia('(prefers-color-scheme: dark)')` | 同上 |
| G3-5 | 设备指标 | `Emulation.setDeviceMetricsOverride` | `innerWidth` / `devicePixelRatio` / high-DPI fixture 的 `-webkit-min-device-pixel-ratio` | 同上 |
| G3-6 | resize 对照 | `Emulation.setDeviceMetricsOverride`（或 `Browser.setWindowBounds`） | `resize 1280 900` 改变视口 | 同上 |
| G3-7 | 时区/语言（可选） | `Emulation.setTimezoneOverride` / `setLocaleOverride` | `Intl.DateTimeFormat().resolvedOptions()` | 同上 |

> 2026-12-11 探针补充：CLI `set` 目前只暴露 `geo` / `offline` / `headers` / `media` / `device`，**未暴露 locale/timezone**；`Emulation.setLocaleOverride` 在 moli 上返回成功但 `navigator.language` 不变（SILENT-NOOP），在 CLI 暴露该模式前无产品影响。

**做法**：先跑 G0 探针；对「返回成功但页面无效果」的能力单独标记为 `SILENT-NOOP`（比报错更危险），需要在 compat 层改为显式失败。

**验收**：G3 表每行有 PASS / ENGINE-GAP 结论；CLI `set` 的帮助文本与结论一致；矩阵回填。

---

### G4 — 资源加载：图片 / 字体 / 媒体（P2）

**背景**：`MoliBinaryResolver` 默认不加 `--resource`，图片/字体/音视频不加载；`moli.resource=true` 才追加。

| ID | 条件 | 步骤 | 期望 |
|---|---|---|---|
| G4-1 | 默认（无 `--resource`） | 打开图片页，读 `img.naturalWidth`、`document.images.length` | 记录真实行为；若为 0，必须能从文档解释 |
| G4-2 | `-Dmoli.resource=true` | 同上 | 图片加载成功、`naturalWidth > 0` |
| G4-3 | `-Dmoli.resource=true` | `screenshot` 一张含图页面 | 截图非空白（`--layout` + 资源） |
| G4-4 | 两种配置 | 跑 `plugin-image-detection-download` / `plugin-media-video-detection` 场景 | 结论写入矩阵；默认配置下应明确提示需要 `--resource` |

**产出**：矩阵 §1 能力表补「资源加载」默认值说明；`MoliBinaryResolver` KDoc 已有说明，若 G4-1 结论不同需同步修正。

---

### G5 — 交互自测补齐（P1）

**现有资产与定位**（2026-12-11 核实）：
- `browser4-tests/pulsar-tests-common/src/test/kotlin/ai/platon/pulsar/test/self/InteractivePagesTest.kt` —— `TestInfraCheck`，**静态 fixture 自检**（索引元素 id/testid 一致、唯一），不启动浏览器。
- `.../self/AccessibilityAndDragDropTest.kt` —— `TestInfraCheck`，**静态 HTML 断言**（aria-label、aria-expanded 等），不启动浏览器。
- 真正的浏览器交互覆盖在 `MCPToolControllerE2ETest`（click/dblclick/fill/hover/drag/select/upload/鼠标按下抬起/滚轮/dialog/frame）与 CLI real-world 场景。

**做法**：
1. 先跑两个 `TestInfraCheck` 类确认 fixture 本身一致（与引擎无关）。
2. 以 moli 通道重跑 `MCPToolControllerE2ETest` 全类，覆盖真实交互路径；已知 frame 内 click 已修复。
3. 对尚未覆盖的交互补定点探针（直连 CDP）：
   - 主文档拖拽：`mousedown` → `mousemove` → `mouseup`，检查 fixture 的 `dragDropped` 状态。
   - 滚轮：`Input.dispatchMouseEvent type=mouseWheel` 后页面 `scrollY` 变化。
   - frame 内拖拽：按现有设计应明确拒绝，验证错误信息（不得静默）。
4. 若测试类依赖服务端配置，按现有 `browser.channel` 透传方式运行，不新增引擎分支。

---

### G6 — HTML snapshot 剩余用例（P2）

**现有资产**：`HtmlSnapshotScenariosE2ETest`（1a/1b/1c/1e 已通过）。

| 用例 | 覆盖点 | 备注 |
|---|---|---|
| 1d | 读取反映实时 DOM 变更 | 依赖 live DOM 读取 |
| 1f | 二次 capture 覆盖副本 | 存储语义，引擎无关 |
| 1g/1h | 读取跟随 active tab / 读别的 URL 不动 active tab | 多页能力 = 1，需确认用例串行成立 |
| 1i/1j/1k | `expires` 语义（1d / 0s / 非法值） | 产品侧 |
| 2a–2c、3a | 新闻页/标题类 X-SQL 与计数 | 数据管线 |

**做法**：整类在 moli 上跑一遍；失败项按 1.3 判定。1g/1h 若因 `maxConcurrentPages=1` 无法成立，标注为「用例前提不满足」，不算引擎缺陷。

---

### G7 — 硬约束项的行为断言（P0）

这些不是「补功能」，而是保证**不静默误导用户**：

| ID | 项 | 断言 | 失败归属 |
|---|---|---|---|
| G7-1 | 并行 | swarm 创建后回显生效并发为 1/1；`CrawlParallelTabsTest` 保持排除 | 已有 `SwarmConcurrencyClampTest`，补一条 E2E 断言 |
| G7-2 | headed | `open --headed` 在 moli 下：要么仍然 headless 且帮助/日志说明，要么显式拒绝；禁止「成功但没有窗口」的模糊结果 | 产品提示 + 文档 |
| G7-3 | 扩展 | 依赖 Chromium 扩展的命令（attach/扩展面板）在 moli 下非零退出，消息说明不支持 | 显式错误 |
| G7-4 | PDF | `pdf`（`browser_pdf_save` → `Page.printToPDF`）：G0 确认支持则出 PDF 并校验页数/大小；不支持则显式 `ENGINE-GAP` 错误 | 不得生成 0 字节文件 |
| G7-5 | capture-ignore | `CaptureIgnoreDomFeaturesE2ETest` 的选项在 moli 下要么生效，要么明确报「仅 Chrome」；不得静默忽略 | 显式错误 |

**产出**：失败语义单测（CLI 错误文案）或 E2E 断言；矩阵 C 档对应行改为带结论的描述。

---

### G8 — real-world 场景（P2）

在任务文案或 agent 指令中显式写 `--channel moli`，按矩阵 §3 清单分批执行：

| 组 | 场景 |
|---|---|
| 应通过 | `navigation-basics`、`javascript-evaluation`、`x-sql-extraction-functions`、`form-filling`、`advanced-mouse-interaction`、`element-assertions-and-focus`、`iframes-and-popups`、`storage-state-management`、`snapshot-mastery`、`tab-management`、`bot-stealth-check`、`hacker-news`、`plugin-markdown-conversion` |
| 有条件 | `network-observability`（依赖 Network 事件补丁）、`plugin-image-detection-download`（需 `--resource`）、`visual-screenshot-controls`（PDF 部分看 G7-4） |
| 预期不可用（保持排除） | `headed-window-visibility`、`extension-attach-single-connection`、`agent-run-session-hygiene`、`backend-browser-footprint`、`amazon-cell-phone-60-pages`、`swarm-parallel-scraping` |

**验收**：每个场景记录 `PASS / FAIL + 失败步骤 + 归因`；失败归因不能只写「moli 不行」，必须能对应到 G0 的 CDP 能力项。

---

## 4. 单条用例模板

新增用例统一按下面格式落到测试类注释或矩阵：

```
ID: G3-5
前置: moli 1.1.28, --layout, block-private-networks=false
步骤: open --channel moli → goto assets/mobile.html → set device --width 390 --height 844 --dpr 2 --mobile → eval window.innerWidth
期望: 页面无 `width=device-width` 时布局宽 980、高约 2121（与 Chrome 一致）；devicePixelRatio = 2
证据: surefire XML + 命令输出日志
归因: PASS / ENGINE-GAP(CDP: Emulation.setDeviceMetricsOverride 返回 -32601) / PRODUCT-BUG
关闭: 断言入库 + 矩阵回填
```

---

## 5. 执行批次与门禁

| 批次 | 内容 | 进入条件 | 完成标志 |
|---|---|---|---|
| B0 | G0 探针 | 无 | 能力矩阵 JSON + 结论表 |
| B1 | G1 + G7 | B0 完成 | P0 用例通过；每条 ENGINE-GAP 有显式错误文案 |
| B2 | G2 + G3 + G5 | B1 完成 | 下载/Emulation/交互各有结论；新增测试在 moli 与 Chrome 双跑 |
| B3 | G4 + G6 + G8 | B2 完成 | 矩阵全部条目有结论，回归脚本更新 |

**测试标签**（按 `docs/TESTING.md`）：
- 探针/能力单测：`Unit`、`Fast`
- REST E2E：`E2ETest`、`RequiresBrowser`（自动排除在 PR 门禁之外，nightly 覆盖）
- 需要手动判断的场景：`ManualOnly`，不进 CI

---

## 6. 环境与命令

```powershell
# REST / JUnit（server 与测试同 JVM，-D 会透传给 fork）
.\mvnw.cmd -B -DrunRestTests=true -pl browser4-tests/browser4-rest-tests -am test `
  "-Dtest=<Class>#<method>" -Dsurefire.failIfNoSpecifiedTests=false `
  "-Dsurefire.excludedGroups=ManualOnly" -Djacoco.check.skip=true `
  -Dcritical.memory.threshold.MiB=600 `
  "-Dbrowser.channel=moli" "-Dmoli.block-private-networks=false"

# 资源加载组额外加
"-Dmoli.resource=true"

# 既有回归入口（可扩展 Stage 2 用例清单）
pwsh bin/tests/run-moli-regression.ps1
```

- moli 不在 PATH 时设置 `-Dmoli.path=<abs>`。
- 所有失败证据统一放 `target/` 或 `$env:TEMP`，不提交日志。
- 新增 compat 代码只能落在 `ai.platon.pulsar.browser.compat.patch.moli`；核心/CDP 驱动如需为 moli 改语义，必须先按仓库规范单独申请批准。

---

## 7. 准出标准

1. 矩阵中 U1–U8 每一项都有 `PASS` / `ENGINE-GAP` / `PRODUCT-BUG` 结论与证据链接。
2. 所有 `ENGINE-GAP` 在 CLI 或工具层**显式失败**（非零退出 + 可操作消息），帮助/技能文档写明限制；无 `SILENT-NOOP`。
3. `PRODUCT-BUG` 已修复且带单测；Chrome 对照通过。
4. 新增测试带正确标签、可在 CI/nightly 运行；`bin/tests/run-moli-regression.ps1` 覆盖 P0 项。
5. moli 1.1.28 的兼容层无新增核心分支；`MoliCdpEventPatch` / `MoliCdpCommandPatch` 之外的修复均有对应单测。
6. 矩阵文档与 `docs/browser-kernel-support.md` 同步更新。

---

## 8. 风险与对策

| 风险 | 影响 | 对策 |
|---|---|---|
| moli 版本升级改变 CDP 行为 | 探针结论过期 | G0 脚本参数化版本号；升级时重跑并对比 JSON |
| 探针把「空成功」当实现 | 误判 PASS | G0 必须配合页面副作用断言（G3 的 fixture 断言） |
| `maxConcurrentPages=1` 导致用例前提不成立 | 误判引擎缺陷 | 先判「用例前提」，再看结果（G6 1g/1h） |
| headless + `--layout` 的坐标/截图差异 | 交互结论不稳定 | 交互组固定 `--layout`，并与 Chrome headless 对照 |
| 把引擎缺口修进核心 | 违反兼容策略 | 核心改动走单独审批；默认在 compat 层显式报错/降级 |
| 网络/环境波动 | 下载、Emulation 用例偶发 | 下载/offline 用本地 fixture 与固定超时，失败重跑一次再定性 |

---

## 9. 执行记录（2026-12-11）

| 组 | 执行内容 | 结果 | 证据 |
|---|---|---|---|
| G0 | 直连 moli CDP 的能力探针（默认 + `--resource` 两次） | 完成 | 矩阵 §6.3.1（24 项能力） |
| G1 | console / errors / 对话框 / raw CDP | `console` PASS（`Console.messageAdded`）；对话框 PASS；`Page.getFrameTree`/`Runtime.evaluate` PASS；**未捕获异常 ENGINE-GAP** | 矩阵 §6.3.2 |
| G2 | `Browser.setDownloadBehavior` + blob 下载 | PASS（`example.txt` 11 B 落盘）；CLI `wait --download` 端到端未跑 | 矩阵 §6.3.1 |
| G3 | geo / offline / headers / media / device / timezone | 全部 PASS（页面副作用确认）；locale 命令成功但无效果（未暴露，SILENT-NOOP） | 矩阵 §6.3.1 |
| G4 | 图片/媒体 + `--resource` | 图片 PASS（默认 0×0，开启后 10×18）；媒体 INCONCLUSIVE | 矩阵 §6.3.1 |
| G5 | fixture 自检 + 真实输入探针 | `InteractivePagesTest` 4/4、`AccessibilityAndDragDropTest` 5/5；hover / drag / wheel / focus 均 PASS | 本次探针输出 `moli-input-probe.json` |
| G6 | `HtmlSnapshotScenariosE2ETest` 全类，moli 通道 | **39/39 PASS**（含 1d/1f/1g–1k、2a–2c、3a–3d、4–10 组） | surefire XML |
| G7 | PDF / 并发钳制 | PDF PASS（2 页、16 个 `/Font`、123 个文本操作、38 KB）；并发由 `SwarmConcurrencyClampTest` 覆盖；headed/扩展/capture-ignore 未执行（文档化限制） | 矩阵 §6.3 |
| G8 | real-world 场景显式 `--channel moli` | 未执行（依赖 LLM agent，按 §G8 清单人工/夜间执行） | — |

**执行结论**：G0–G7 已具备结论；G8 仍为待执行项。矩阵 §3 的 C 档已按实测结果更新（console/emulation/download/PDF 部分解除，未捕获异常与 headed/扩展保持硬边界）。
