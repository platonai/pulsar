# 不止 Chrome：Browser4 如何同时驾驭 8 种浏览器内核

> 这是一篇给做浏览器自动化的开发者看的文章。读完你会知道，为什么你的自动化脚本只能跑在 Chrome 上，以及换个浏览器内核能解决哪些老问题。

---

## 共鸣层：Chrome 是万能的吗？

如果你做过浏览器自动化，大概率这套组合陪你熬过了无数加班的夜晚：

```
Chrome + Puppeteer/Playwright + 反检测插件 + 内存爆炸
```

我们不想说 Chrome 不好——它是浏览器自动化的事实标准，生态成熟、调试方便、几乎所有网站都兼容。但如果你遇到过下面的场景，你可能已经在偷偷叹气：

**场景一：Chrome 吃掉了你一半服务器内存**

一台 8 核 16G 的机器，开 20 个 Chrome Headless 实例，剩下能给业务逻辑的内存就不到 4G 了。并发一多，要么 OOM，要么每个 tab 等半天才加载出来。

**场景二：你的自动化被网站识别了**

`navigator.webdriver = true` 像一个贴在你脑门上的牌子。各种 stealth 插件、UA 重写、CDP 参数调优——你试过不少，但总有网站能识别出来。指纹浏览器（如 Ego Lite）能解决，但它们各自有自己的使用方式，你得重写一套适配代码。

**场景三：你想在没有 Chrome 的环境里跑自动化**

CI 容器里装 Chrome 得拉 200MB 的镜像；精简的容器根本装不下；轻量场景只想用最小的依赖跑个定时截图——不值得为这点事启动一个完整的 Chrome 实例。

这三个场景有一个共同点：**你被 Chromium 生态锁定了**。不是 Chromium 做得不够好，而是你的自动化工具只支持 Chromium。

---

## 信任层：Browser4 现在支持 8 种浏览器内核

Browser4 从一开始就没打算只支持 Chrome。我们做了一层可插拔的浏览器集成层，让工厂在启动浏览器之前先问一句：**你是哪种浏览器？我该怎么启动你？**

目前已支持的浏览器：

### Chromium 内核（7 款）

| 浏览器 | 适用场景 | 备注 |
|---|---|---|
| **Google Chrome** | 通用自动化、调试、兼容性测试 | 默认通道 |
| **Microsoft Edge** | Windows 企业环境、不想额外装 Chrome 的团队 | 配置驱动，取消注释即可用 |
| **Brave Browser** | 隐私友好场景、自带反追踪 | 跨平台 install-dir 自动查找 |
| **Ego Lite** | 需要指纹隔离的高风控场景 | Browser4 不注入 stealth（它自己管） |
| **CloakBrowser** | 需要源码级指纹补丁的高风控场景 | Browser4 不注入 stealth；二进制用户自备（专有许可），不在发行物中分发 |
| **Vivaldi / 其他 Chromium fork** | 任何需要自定义 Chromium 构建的场景 | 纯配置驱动，无需写代码 |
| **配置驱动通用通道** | 未来出现新的 Chromium 衍生浏览器 | 在配置里加 `browser.channel.<name>.*` 即可 |

### 非 Chromium 内核（3 款）

这三款用 Rust 从零构建，不依赖 Chromium/V8，但**原生支持 CDP 协议**——Browser4 连接它们的方式和连接 Chrome 完全一样。

| 浏览器 | 内存 | 启动速度 | 内建 stealth | 适用场景 |
|---|---|---|---|---|
| **Lightpanda** | 中等 | 快 | 无（Browser4 注入） | `crawl` / `swarm` 规模化采集（轻量、部署小、单页成本低），也适合 AI Agent / CI |
| **Moli Engine** | 较低 | 快 | 无（Browser4 注入） | `crawl` / `swarm` 规模化采集：轻量、省资源、单页成本低 |
| **Obscura** | ~30MB | 瞬时 | 有（`--stealth` 开关） | 轻量自动化、资源受限环境、对反检测有额外要求的场景 |

> **Lightpanda / Moli 的定位**：两者都是轻量采集内核，在 Browser4 中主要服务于 `crawl` / `swarm` 的规模化数据采集——没有 Chromium/V8 包袱，单二进制、快启动，用更低的部署与运行成本换取采集吞吐，降低资源消耗和成本。
>
> 区别在并发：Lightpanda 未声明并发页上限（按会话配置并行）；Moli 是上游确认的「单进程一个活跃页」（issue #664），Browser4 已用会话 clamp + fetcher 串行化规避空页，真正并行靠每个 worker 一个独立进程。

### 怎么实现的？

架构上就一件事：工厂不硬编码浏览器名称。

```
// DefaultBrowserFactory.launch() 的核心逻辑
val resolver = BrowserBinaryResolverRegistry.select(channel)

return if (!resolver.isChromiumBased) {
    launchNonChromium(resolver, ...)   // ProcessBuilder 拉起 CDP server
} else {
    launchChromium(resolver, ...)      // ChromeLauncher 拼接参数
}
```

`isChromiumBased` 这一个字段决定了整条启动路径：Chromium 走 ChromeLauncher，非 Chromium 走 ProcessBuilder + 端口就绪轮询。工厂本身不写任何浏览器名字。

新增一个浏览器，只要实现一个 40 行的 resolver 类，或者在配置里加 6 行——两种方式任选，工厂代码一行不动。

---

## 渴望层：想象一下你能用这些浏览器做什么

### 场景 1：轻量定时任务用 Obscura，省服务器又快

你有一个每天早上 9 点跑的价格监控脚本，只需要访问一个页面、提取几个数字。Chrome 启动要 2 秒、占 200MB 内存——太重了。换成 Obscura：

```bash
browser4-cli open --channel=obscura "https://example.com/prices" --headless
# Obscura 启动瞬时，内存稳定在 30MB 左右
```

一个小服务器就能跑几十个这样的定时任务，不需要担心 OOM。

### 场景 2：高风控场景用 Ego Lite，Browser4 配合不打架

你需要爬一个风控很严的电商平台，普通 Chrome 刚打开就被验证码拦住了。Ego Lite 自带指纹隔离，你只需要告诉 Browser4 用哪个通道：

```bash
browser4-cli open --channel=ego-lite "https://risky-platform.com"
```

Browser4 检测到你用的是 Ego Lite，自动关闭自己的 stealth 注入（避免和 Ego Lite 的反检测双层冲突），同时帮你把 WebRTC policy 硬化成 `disable_non_proxied_udp`。

### 场景 3：CI 里用 Lightpanda，不用装 Chrome 镜像

你的 CI pipeline 需要跑一个集成测试，验证前端页面在不同浏览器下的表现。传统做法是拉一个带 Chrome 的 Docker 镜像，200MB+，每次 CI 启动都要等。换成 Lightpanda：

```bash
# .github/workflows/test.yml
- name: Run E2E with Lightpanda
  run: |
    curl -L https://lightpanda.io/install.sh | sh
    browser4-cli open --channel=lightpanda "http://localhost:3000"
    browser4-cli snapshot
```

Lightpanda 的安装器只需拉一个 Rust 单二进制，几 MB，CI 启动速度直接起飞。

### 场景 4：同一个脚本，切不同内核做兼容性测试

你写了一个自动化脚本要跑在多个浏览器上验证。以前你得自己写切换逻辑、适配不同的启动参数、处理不同的反检测策略。现在只改一行：

```bash
# 跑 Chrome
browser4-cli run --channel=chrome "你的脚本"

# 跑 Edge（配置驱动，无需改代码）
browser4-cli run --channel=edge "你的脚本"

# 跑 Obscura
browser4-cli run --channel=obscura "你的脚本"
```

**同一个脚本，不同浏览器内核，Browser4 帮你搞定差异。**

---

## 行动层：怎么开始

### 第一步：选一个你想试的浏览器

如果你已经装了 Browser4，直接在 `application.properties` 里启用对应 channel。还没装的话，按下面的步骤先装一个 Rust 原生浏览器试试——体验差距最直观。

### 第二步：装一个非 Chromium 浏览器（以 Obscura 为例）

```bash
# macOS / Linux
cargo install obscura

# Windows（PowerShell）
cargo install obscura

# 或者直接从 GitHub Releases 下载二进制
# https://github.com/h4ckf0r0day/obscura/releases
```

### 第三步：启动 Browser4 后端，用 Obscura 打开一个页面

```bash
browser4-cli open --channel=obscura "https://example.com" --headless
browser4-cli snapshot
```

就这两步。Browser4 后端启动时会自动发现 Obscura（`lightpanda`、`moli`、`obscura` 三个非 Chromium resolver 已经内建注册，不需要额外配置）。

### 想加自己的浏览器？

如果你用的 Chromium fork Browser4 还没注册，在 `application.properties` 里加几行就行：

```properties
browser.channels += arc
browser.channel.arc.aliases = arc
browser.channel.arc.stealth.injectable = true
browser.channel.arc.binary.install-dirs = ${LOCALAPPDATA}\Programs\Arc\Arc.exe
```

重启 Browser4 后端，`--channel=arc` 就能用了。**不需要编译任何代码。**

### 想更进一步？

如果你用的是一个完全不同内核的浏览器（未来可能出现的 Rust/Go 原生 CDP 浏览器），写一个 resolver 类：

```kotlin
class MyBrowserResolver : BrowserBinaryResolver {
    override val id = "my-browser"
    override val channelAliases = setOf("my-browser")
    override val stealthInjectable = true
    override val isChromiumBased = false  // 关键！
    override fun buildCdpStartCommand(host: String, port: Int, config: ImmutableConfig?) =
        listOf("/path/to/my-browser", "serve", "--host", host, "--port", port.toString())
    // ...
}
```

加到 `BrowserBinaryResolverRegistry.builtInResolvers` 列表里，搞定。

---

## 最后

Browser4 的浏览器集成层是一个持续演进的能力。Chromium 生态很强大，但它不是浏览器自动化的唯一选择。我们希望通过这一层，让你在需要的时候可以灵活切换——从 Chrome 到 Edge，从 Ego Lite 到 Obscura，同一个自动化脚本，同一套 Browser4 工具链。

如果你用 Browser4 接入了新的浏览器，欢迎在 GitHub 上提交 PR 分享——我们很乐于把它内置注册。

---

*本文配套技术文档：[browser-kernel-support.md](browser-kernel-support.md)*  
*Browser4 GitHub：[github.com/platonai/Browser4](https://github.com/platonai/Browser4)*
