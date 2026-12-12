# Browser4 浏览器内核支持全景

Browser4 通过一套 SPI 化的二进制解析器（`BrowserBinaryResolver`）实现浏览器支持，核心设计是 **工厂不硬编码任何浏览器名称**，浏览器差异全部下沉到可插拔的 resolver 实现中。

本文档系统性梳理当前支持的浏览器内核、支持方式、启动路径分流机制，以及新增浏览器的操作路径。

---

## 架构总览

所有浏览器启动经由统一入口 `DefaultBrowserFactory.launch()` 完成。工厂根据 resolver 的 `isChromiumBased` 字段分流：

```
session 配置 → BrowserBinaryResolverRegistry.select(channel)
                    │
                    ├─ isChromiumBased = true  → ChromeLauncher 拼接 Chromium 参数启动
                    └─ isChromiumBased = false → ProcessBuilder 拉起 CDP server → 端口就绪轮询 → connect
```

新增浏览器分两种路径：
- **Chromium 衍生浏览器**：纯配置驱动，`application.properties` 里加几行即可，无需编译
- **非 Chromium 浏览器**：实现 `BrowserBinaryResolver` 接口，override `isChromiumBased = false` 和 `buildCdpStartCommand()`

---

## 一、Chromium 内核浏览器（7 款）

| 浏览器 | 支持方式 | stealthInjectable | 备注 |
|---|---|---|---|
| **Google Chrome** | 内建兜底 resolver（DefaultChromiumBinaryResolver） | ✅ | 默认通道，二进制由外部库自动查找 |
| **Microsoft Edge** | 配置驱动（模板已注释在 application.properties） | ✅ | 取消注释即可使用，无需改代码 |
| **Brave Browser** | 独立 jar（ServiceLoader：`browser4-browser-brave`） | ✅ | 自带跨平台 install-dir 查找逻辑 |
| **Ego Lite** | 独立 jar（ServiceLoader：`browser4-browser-egolite`） | ❌ | 指纹浏览器，自带反检测，Browser4 不注入 stealth.js；WebRTC policy 硬化 |
| **CloakBrowser** | 独立 jar（ServiceLoader：`browser4-browser-cloakbrowser`） | ❌ | 源码级指纹补丁的 stealth Chromium；二进制由用户自备（专有许可），从 `~/.cloakbrowser/chromium-*` 解析 |
| **Vivaldi / 任何 Chromium fork** | 配置驱动 | ✅ | 参考 Edge 模板，改 aliases + install-dirs 即可 |
| **配置驱动通用通道** | ConfigDrivenBrowserResolver | 可配 | `engine.type = chromium` 时工厂走 ChromeLauncher 分支 |

### 关键实现文件（jar 清单）

- `browser4-core/browser4-protocol/.../resolver/DefaultChromiumBinaryResolver.kt` — Chrome 默认 resolver，返回 `null` 交给外部库查找二进制
- `browser4-core/browser4-protocol/.../resolver/ConfigDrivenBrowserResolver.kt` — 纯配置驱动，支持 post-launch action（`none` / `webrtc_policy` / `write_json_key`）
- `browser4-plugins/browser4-browser-brave/` → `BraveBinaryResolver.kt` — 跨平台 install-dir 查找（Windows ProgramFiles/LOCALAPPDATA/macOS/Linux/Flatpak）
- `browser4-plugins/browser4-browser-egolite/` → `EgoLiteBinaryResolver.kt` — `stealthInjectable = false`，`postLaunchHook` 写入 `webrtc.ip_handling_policy = disable_non_proxied_udp`
- `browser4-plugins/browser4-browser-cloakbrowser/` → `CloakBrowserBinaryResolver.kt` — `stealthInjectable = false`（源码级指纹补丁），按 `cloakbrowser.path` → `CLOAKBROWSER_BINARY_PATH` → `~/.cloakbrowser/chromium-*`（新版本优先）解析用户自备二进制；找不到时**抛异常**而不是回退到系统 Chrome

### 配置示例（以 Edge 为例）

```properties
browser.channels += edge

browser.channel.edge.aliases = edge, msedge, microsoft-edge
browser.channel.edge.stealth.injectable = true
browser.channel.edge.binary.path =
browser.channel.edge.binary.install-dirs = \
    ${ProgramFiles}\Microsoft\Edge\Application\msedge.exe, \
    ${ProgramFiles(x86)}\Microsoft\Edge\Application\msedge.exe, \
    ${LOCALAPPDATA}\Microsoft\Edge\Application\msedge.exe
browser.channel.edge.post-launch.action = none
```

所有字符串值支持 `${xxx}` 占位符展开（config → system property → env，带 `${name:-default}` 语法）。

### CloakBrowser（用户自备二进制的 stealth Chromium）

CloakBrowser 是标准 Chromium 二进制 + 源码级指纹补丁，因此走 Chromium 启动路径；
resolver 由独立 jar `browser4-browser-cloakbrowser` 提供（ServiceLoader 发现），不需要维护配置块：

```properties
# 可选：显式指定二进制。留空时自动从 ~/.cloakbrowser/chromium-*（新版本优先）解析
cloakbrowser.path = C:\Users\me\.cloakbrowser\chromium-146.0.7680.177.5\chrome-win\chrome.exe
```

```bash
browser4-cli open --channel cloakbrowser https://example.com
```

- **二进制许可**：CloakBrowser 二进制是 CloakHQ 专有资产（禁止再分发），Browser4 不下载、不打包；`bin/setup-cloakbrowser.ps1 -DownloadOnly` 可下载到本机用户目录后再用。
- **License Key**：最新大版本需要 `CLOAKBROWSER_LICENSE_KEY`，设在启动后端的环境里即可，浏览器子进程会继承（v146 免费版不需要）。
- **失败方式**：找不到二进制时启动直接失败并给出安装与配置指引，**不会静默退化成系统 Chrome**。
- **stealth**：`stealthInjectable = false`，Browser4 不注入 stealth.js、不重写 UA；人类化输入仍然生效。

---

## 二、非 Chromium 内核浏览器（3 款）

这三款都是用 **Rust 从零构建**的原生 CDP 浏览器，不依赖 Chromium/V8 内核，但 **原生支持 CDP 协议**，Browser4 可以直接连接。

| 浏览器 | 出品方 | stealthInjectable | CDP 启动命令 | 内存占用 | 启动速度 |
|---|---|---|---|---|---|
| **Lightpanda** | AI 原生无头浏览器 | ✅ | `lightpanda serve --host X --port Y --obey-robots` | 中等 | 快 |
| **Moli Engine** | Lexmount | ✅ | `moli serve --host X --port Y --layout` | 较低 | 快 |
| **Obscura** | h4ckf0r0day (36k★) | ❌ | `obscura serve --host X --port Y --allow-private-network --allow-file-access` | ~30MB | 瞬时 |

### 关键区别

- **Obscura 不注入 stealth**：它自己内置了反检测（`--stealth` 开关 → 随机 UA、拦截 tracker、隐藏 webdriver），Browser4 再注入会造成双层冲突
- **Lightpanda / Moli 注入 stealth**：它们不带自己的 stealth 层，让 Browser4 的 stealth.js 和 UA 重写正常工作

### Lightpanda / Moli 在 Browser4 中的定位（轻量采集内核）

Lightpanda 与 Moli 都是这组非 Chromium 通道里的**轻量级采集内核**：没有 Chromium/V8 包袱，
单二进制拉起原生 CDP server，启动快、部署轻。在本项目中它们主要承担 `crawl` 与 `swarm`
的规模化数据采集——目标是用更少的机器资源跑更多页面，把采集吞吐提上去、
把单页资源消耗与成本压下来。它们不替代 Chrome 做兼容性验证或强交互场景。

| 维度 | Lightpanda | Moli Engine |
|---|---|---|
| 角色 | 批量采集的执行引擎 | 批量采集的执行引擎 |
| 主战场 | `crawl`（种子列表 / 递归抓取）与 `swarm`（并行 X-SQL 抽取） | 同左 |
| 资源与成本 | Rust 非 Chromium、单二进制；文档记录内存中等，CI 无需 Chrome 镜像 | 内存较低、启动快，单二进制 |
| 并发口径 | 未声明 `maxConcurrentPages`（`null`，不限制），按会话配置并行 | 单进程只跑一个活跃页（上游 #664 确认）；Browser4 以会话 clamp + fetcher 串行化规避空页，真正并行靠 process-per-worker |

### 关键实现文件（jar 清单）

- `browser4-plugins/browser4-browser-lightpanda/` → `LightpandaBinaryResolver.kt` — `isChromiumBased = false`，实现 `buildCdpStartCommand()`，支持 `--obey-robots`、`--log-level`、`--http-proxy` 等可选参数
- `browser4-plugins/browser4-browser-moli/` → `MoliBinaryResolver.kt` — 同样 override `isChromiumBased = false`，默认开启 `--layout` 让 Browser4 的点击/截图/坐标输入正常工作
- `browser4-plugins/browser4-browser-obscura/` → `ObscuraBinaryResolver.kt` — `stealthInjectable = false`（内建 stealth），默认开启 `--allow-private-network`（Browser4 自己通过 127.0.0.1 连 CDP，关了会把自己也拦掉）

### CDP 事件容错（base ≥ 4.11.36）

自研引擎可能漏发 CDP schema 里 required 的字段——实测 moli 1.1.28 不发
`Network.Request.initialPriority`（`cdt-kotlin-client` 把它生成成非空参数）。这类事件现在**只丢这一个事件**：

- 每个 CDP 连接里，同一 `<事件>:<缺失字段>` 第一次出现打一条 WARN（消息里点名缺失字段），之后每分钟最多一条；其余只计数、静默；
- 每次丢弃都计入 `c.i.BasicDevTools.global.dropped_events` 计数器（限流不影响计数）；
- 事件流与其他 listener 不受影响，页面加载、X-SQL 提取继续工作。

对比 4.11.34 及更早：每个这类事件都会打一条完整栈（一次 Amazon 采集实测 3282 条），把真正的失败埋掉。
上游修复见 platonai/Browser4base `2a84b0aaa`（v4.11.36），产品侧记录见 issue #664 / I2。

### CDP 命令容错（moli 1.1.28 实测）

moli 的 `Runtime.callFunctionOn` 把函数编译在主 frame 的 realm，即使 `objectId` 来自同源
iframe：函数里的 `HTMLElement` 是主文档构造器，`this` 却是子 frame 元素，于是
`this instanceof HTMLElement` 恒为 false。base 的 DOM click/focus 脚本正是用这个守卫，
结果 frame 内 `click` 命令成功返回但页面无变化（fill 不走坐标/守卫，所以正常）。

moli 兼容层（`ai.platon.pulsar.browser.compat.patch.moli.MoliCdpCommandPatch`）在出站
`PayloadAdaptingTransport` 中把该守卫改写为按元素自身 realm 判定
（`this.ownerDocument.defaultView.HTMLElement`），与 Chrome 的 per-realm 编译语义一致；
其他命令与函数内容原样透传。核心与 CDP driver 不含任何引擎分支。

已验证可用（moli 1.1.28，详见 `docs-dev/copilot/moli-browser-test-matrix-2026-12-10.md` §6.3）：
`Page.getFrameTree` / `captureScreenshot` / `printToPDF`、`Console.messageAdded`、对话框事件与
处理、`Network.setExtraHTTPHeaders` / `emulateNetworkConditions`、`Emulation` 的
geo / media / device / timezone、`Browser.setDownloadBehavior`、`Target.createTarget` /
`closeTarget`，以及 hover / 拖拽 / 滚轮 / 焦点输入。

已知缺口：moli 不派发 `Runtime.exceptionThrown` 和 `Log.entryAdded`，`Console.messageAdded`
也没有 `source=javascript` 条目，因此**未捕获页面异常不会出现在 `errors` 输出里**
（`console.error` 仍可见）；`Emulation.setLocaleOverride` 返回成功但无效果。moli 仅 headless，
无 Chromium 扩展能力。

### 纯配置驱动的非 Chromium 通道

如果不想写 Kotlin，也可以通过配置让 `ConfigDrivenBrowserResolver` 走非 Chromium 路径：

```properties
browser.channels = my-native-browser
browser.channel.my-native-browser.aliases = mynb
browser.channel.my-native-browser.engine.type = native-cdp
browser.channel.my-native-browser.binary.path = /opt/my-browser/my-browser
browser.channel.my-native-browser.engine.start-command = serve --host ${cdpHost} --port ${cdpPort} --obey-robots
```

模板支持 `${cdpHost}`、`${cdpPort}`、`${binary}` 占位符，工厂会在运行时填充。

---

## 三、启动路径分流机制

`DefaultBrowserFactory.launch()` 的核心逻辑极简：

```kotlin
val resolver = BrowserBinaryResolverRegistry.select(channel)

// Stealth 层由 resolver 决定是否启用
val stealth = BrowserBehavior.stealth(config)
stealth.applyLaunchOptions(StealthLaunchContext(launchOptions, settings, channel))

// postLaunchHook 只对 Chromium 有意义（写 Profile Preferences）
resolver.postLaunchHook(browserId.userDataDir)

return if (!resolver.isChromiumBased) {
    launchNonChromium(resolver, browserId, launcherOptions)
} else {
    launchChromium(resolver, browserId, launcherOptions, launchOptions)
}
```

工厂只看 resolver 的一个字段决定走哪条路。**工厂零硬编码**——新增浏览器不碰工厂。

### Chromium 启动路径

ChromeLauncher 拼接 `--remote-debugging-port`、`--user-data-dir` 等 Chromium 专属参数，启动后直接返回 Browser 实例。

| resolver.resolveBinary() | 行为 |
|---|---|
| 返回具体路径 | 用 ChromeLauncher.launch(binary, launchOptions) 启动 |
| 返回 `null` | 交给 PulsarBrowserLauncher 从外部库默认查找（如 Chrome 走 Browsers.searchChromeBinary()） |

### 非 Chromium 启动路径（6 步）

```
1. 工厂用 ServerSocket(0) 分配一个空闲端口
2. 调 resolver.buildCdpStartCommand(host, port, config) 拿到命令行
3. ProcessBuilder 拉起进程，工作目录设为 userDataDir
4. 轮询等待端口就绪（最多 15s，150ms 间隔）
5. 把子进程句柄交给返回的 NonChromiumBrowser，并注册 JVM shutdown hook 作为兜底
6. launcher.connect(port, settings) 连接 CDP → 返回能回收子进程的 Browser 实例
```

端口就绪判断用的是 150ms 间隔的 Socket connect 轮询，确保进程启动、CDP server 开始监听后再连接。

**进程回收归 `NonChromiumBrowser`**：`close()` 会先清理 `descendants()`，再 `destroy()`，3s 未退升级为 `destroyForcibly()`（再等 2s，仍存活则记 ERROR 并明确提示可能有孤儿进程）；CDP 会话在进程被回收之后才关闭，避免引擎无响应时把关闭流程卡死。连接失败时工厂也会就地 `destroyForcibly()`，不会把一次启动失败变成一次泄漏。

没有这层包装时，子进程句柄只存在于 JVM shutdown hook 里：`Browser.close()` 仅断开 CDP，长驻后端每关闭一个非 Chromium 会话就泄漏一个引擎进程（moli 实测，见 issue #664）。`NonChromiumBrowserSmokeTest` 现在会在每个用例结束后断言引擎进程确实已消失。

---

## 四、Resolver SPI 接口详解

`BrowserBinaryResolver` 接口定义了 4 个必选扩展点 + 3 个可选扩展点：

| 接口方法/属性 | 作用 | 默认值 |
|---|---|---|
| `id` | 稳定字符串标识，如 `"chrome"`、`"obscura"` | — |
| `channelAliases` | 小写别名集合，用于路由选择 | — |
| `stealthInjectable` | Browser4 stealth 层是否注入 | — |
| `isChromiumBased` | 内核类型，工厂分流依据 | `true` |
| `maxConcurrentPages` | 引擎能承受的并发页面数；`null` = 不限制。swarm 会话据此收敛 `maxOpenTabs`/`maxBrowserContexts`，fetcher 层再按 channel 用信号量串行化。moli 声明 1 = 上游 #664 确认的「单进程一个活跃页」，不是 Browser4 误判；空页问题已规避，真正并行需 process-per-worker | `null` |
| `resolveBinary(config)` | 解析二进制路径 | `null`（交给外部库默认查找） |
| `buildCdpStartCommand(host, port, config)` | 构建 CDP 启动命令 | `null`（仅非 Chromium 需实现） |
| `postLaunchHook(userDataDir)` | Profile 硬化 hook | 空实现 |

`BrowserBinaryResolverRegistry` 按 `id` 去重——**配置驱动的同 id resolver 覆盖代码注册的**，所以可以用配置覆盖任何内置浏览器的属性。

---

## 五、运行时查询接口

其他模块不再硬编码浏览器名称，而是通过 registry 查询 channel 属性：

| 方法 | 返回 | 典型用途 |
|---|---|---|
| `Registry.select(channel)` | 匹配的 resolver | 工厂路由、resolver 属性查询 |
| `Registry.stealthAppliesTo(channel)` | Boolean | 决定是否注入 stealth.js |
| `Registry.isFingerprintBrowserChannel(channel)` | Boolean | 识别指纹浏览器走特殊逻辑 |
| `Registry.all()` | List\<BrowserBinaryResolver\> | 诊断/测试时列出所有已注册 resolver |

---

## 六、新增浏览器的操作路径

### 场景 A：新增 Chromium 衍生浏览器（如 Edge、Arc、Zen）

改 `application.properties`：

```properties
browser.channels += <name>
browser.channel.<name>.aliases = <alias1>, <alias2>, ...
browser.channel.<name>.stealth.injectable = true
browser.channel.<name>.binary.path =
browser.channel.<name>.binary.install-dirs = ${ProgramFiles}\...\...exe, ...
browser.channel.<name>.post-launch.action = none   # 或 webrtc_policy / write_json_key
```

**无需编译、无需写 Kotlin、无需重启服务**——运行时 `reloadFromConfig()` 可刷新。

### 场景 B：新增非 Chromium 浏览器

两步：
1. 实现 `BrowserBinaryResolver`，override `isChromiumBased = false` + `buildCdpStartCommand()`
2. 注册到 `BrowserBinaryResolverRegistry.builtInResolvers` 列表

也可以用配置驱动覆盖：
```properties
browser.channel.<name>.engine.type = native-cdp
browser.channel.<name>.engine.start-command = serve --host ${cdpHost} --port ${cdpPort}
```

### 场景 C：为现有 Chromium 浏览器定制启动行为

用 `post-launch` DSL：
- `post-launch.action = webrtc_policy` → 写入 `webrtc.ip_handling_policy = disable_non_proxied_udp`
- `post-launch.action = write_json_key` + `json-path` / `json-value` → 写入任意 Preferences JSON 键值对

---

## 七、stealth 注入策略

Browser4 的 stealth 层包含 page-world stealth.js 和 launch-time UA 重写。是否注入由 resolver 决策，规则如下：

| 类型 | stealthInjectable | 原因 | 示例 |
|---|---|---|---|
| 普通 Chromium 浏览器 | ✅ true | 不带自己的 stealth，Browser4 注入是唯一来源 | Chrome、Edge、Brave |
| 指纹浏览器 | ❌ false | 自带反检测，Browser4 再注入会冲突 | Ego Lite |
| 源码级指纹补丁的 stealth Chromium | ❌ false | 指纹补丁编译进二进制（启动时生成随机指纹种子），再注入 stealth.js / 重写 UA 会破坏指纹一致性 | CloakBrowser |
| 内建 stealth 的非 Chromium 浏览器 | ❌ false | 自己有 `--stealth` 开关控制反检测 | Obscura |
| 无内建 stealth 的非 Chromium 浏览器 | ✅ true | 让 Browser4 补充 stealth 层 | Lightpanda、Moli |

---

## 八、post-launch profile 硬化

仅对 Chromium 内核有意义——写入 `userDataDir/Default/Preferences` JSON 文件。

**ConfigDrivenBrowserResolver DSL 支持的动作：**

| 动作 | 效果 | 覆盖配置 |
|---|---|---|
| `none` | 什么都不做 | — |
| `webrtc_policy` | 写入 `webrtc.ip_handling_policy` | `browser.channel.<name>.post-launch.webrtc.policy` |
| `write_json_key` | 写入任意 dotted JSON path | `browser.channel.<name>.post-launch.json-path` + `.json-value` |

**通用规则**：值只有在该键**不存在**时才写入，已有值优先保留（不覆盖用户可能的已有配置）。

---

## 九、测试覆盖

`NonChromiumBrowserSmokeTest` 覆盖三款非 Chromium 浏览器的端到端冒烟（测试位于 `browser4-browser-moli` 模块：resolver 只能从插件 jar 通过 ServiceLoader 发现，而插件依赖 `browser4-protocol`，所以 protocol 不能反向依赖插件；moli 模块把 lightpanda / obscura 插件声明为 test 依赖）：

| 验证项 | 说明 |
|---|---|
| resolver 能发现二进制 | `resolveBinary` 返回非 null |
| factory.launch 成功 | 必须设对 channel，否则走不到非 Chromium 分支 |
| Browser close() 回收进程 | 每个用例结束后断言引擎进程已消失（`NonChromiumBrowser.isBrowserProcessAlive()`），不再只断言 close 不抛异常 |

另有 `NonChromiumBrowserTest`（Unit/Fast，无需浏览器）覆盖进程回收本身：close 杀子进程且只关一次 CDP 会话、CDP 关闭抛错时仍回收进程、进程已退出时 close 安全、`destroyForcibly` 委托、以及关闭幂等。

**Graceful skip**：任何一款浏览器在当前机器上找不到二进制，对应测试直接 Abort（绿色），不阻塞 CI。

**执行频率**：每周日 00:00 UTC，GitHub Actions `weekly-non-chromium-smoke.yml`。

---

## 十、设计原则

整个集成层遵循以下设计原则：

| 原则 | 体现 |
|---|---|
| **工厂零硬编码** | `DefaultBrowserFactory` 不出现任何浏览器名称字符串 |
| **配置覆盖代码** | 同 id 的 ConfigDriven resolver 覆盖代码注册的 |
| **单字段分流** | `isChromiumBased` 决定启动路径，工厂只有一个 if 分支 |
| **stealth 决策下沉** | 是否注入 stealth 由 resolver 声明，其他模块不判断浏览器类型 |
| **resolver 可独立测试** | 二进制查找、命令构造、profile 硬化都是纯函数，无 CDP 依赖 |
| **进程生命周期托管** | 非 Chromium 进程有 shutdown hook 确保 JVM 退出时被清理 |
| **错误直达用户** | 二进制找不到时 resolver 抛出带安装指引的异常，工厂直接透传 |

---

## 附录：完整 resolver 注册表

当前 `BrowserBinaryResolverRegistry.builtInResolvers` 包含：

| id | 类 | isChromiumBased | stealthInjectable |
|---|---|---|---|
| `chrome` | DefaultChromiumBinaryResolver | ✅ | ✅ |
| `ego-lite` | EgoLiteBinaryResolver | ✅ | ❌ |
| `lightpanda` | LightpandaBinaryResolver | ❌ | ✅ |
| `moli` | MoliBinaryResolver | ❌ | ✅ |
| `brave` | BraveBinaryResolver | ✅ | ✅ |
| `cloakbrowser` | CloakBrowserBinaryResolver | ✅ | ❌ |
| `obscura` | ObscuraBinaryResolver | ❌ | ❌ |

外加运行时通过 `browser.channels` 配置动态发现的 ConfigDrivenBrowserResolver 实例。
