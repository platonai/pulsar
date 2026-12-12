package ai.platon.pulsar.protocol.browser.resolver

import ai.platon.pulsar.api.Browser
import ai.platon.pulsar.api.BrowserId
import ai.platon.pulsar.api.model.BrowserSettings
import ai.platon.pulsar.common.config.ImmutableConfig
import java.nio.file.Path

/**
 * 浏览器二进制解析器。
 *
 * 每个浏览器通过实现此接口声明：
 * - 自己的 channel 名称别名集合
 * - 是否允许 Browser4 注入 stealth 层
 * - 浏览器是否基于 Chromium 内核（决定工厂走 ChromeLauncher 还是原生 CDP 启动路径）
 * - 如何找到可执行的浏览器二进制（配置优先，install dirs 兜底）
 * - 非 Chromium 浏览器如何构建 CDP 启动命令
 * - 启动后需要对 profile 做哪些硬化（如 WebRTC policy）
 *
 * 实现通过 [BrowserBinaryResolverRegistry] 登记，
 * [BrowserBinaryResolverRegistry.select] 按 session 的 channel 字符串路由到正确的 resolver。
 */
interface BrowserBinaryResolver {
    /** 稳定字符串标识，如 "chrome", "ego-lite", "lightpanda" */
    val id: String

    /**
     * 接受的 channel 别名集合，全部小写。
     * 空集合意味着「default 通道」，channel 为 null 或空白时选中。
     */
    val channelAliases: Set<String>

    /**
     * Browser4 的 stealth 层（page-world stealth.js + launch-time UA 重写）
     * 是否应对此浏览器启用。指纹浏览器（如 ego lite）应返回 false。
     */
    val stealthInjectable: Boolean

    /**
     * 浏览器内核类型。
     *
     * - `true`（默认）：Chromium 内核，启动时由工厂走 ChromeLauncher 拼接 Chromium
     *   专属参数（--remote-debugging-port, --user-data-dir 等）。所有现有实现
     *   （Chrome / Edge / Brave / Ego Lite / ConfigDriven 非定制 channel）都走此分支。
     * - `false`：非 Chromium 内核（如 Lightpanda，Rust 自构建浏览器），启动时工厂
     *   会调用 [buildCdpStartCommand] 拿到命令行，用 ProcessBuilder 直接拉起 CDP server，
     *   然后连接到指定端口。
     */
    val isChromiumBased: Boolean get() = true

    /**
     * How many page loads this engine can sustain **concurrently**, when the engine has a known
     * ceiling; `null` means "no recommendation" and changes nothing.
     *
     * A swarm session that asks for more (`maxOpenTabs × maxBrowserContexts`) is clamped to this
     * number instead of being allowed to thrash: moli 1.1.28 answers a heavy page with an empty
     * 200 at 6–12 concurrent tabs and succeeds at 1 (see #664 / I4), so its resolver declares 1.
     *
     * Only engines with measured evidence should declare a value — a guessed cap silently
     * reduces throughput for everyone on that channel.
     */
    val maxConcurrentPages: Int? get() = null

    /**
     * 解析可执行的浏览器二进制路径。
     * 返回 null 时表示"交给外部库默认查找"（对 Chrome 就是 [Browsers.searchChromeBinary]）。
     */
    fun resolveBinary(config: ImmutableConfig?): Path?

    /**
     * 构建启动 CDP server 的命令行（非 Chromium 浏览器专用）。
     *
     * 工厂会分配好一个空闲端口后调用本方法，期望返回一个完整的命令列表，
     * 工厂直接用 ProcessBuilder 执行，然后等待端口就绪、连接。
     *
     * @param cdpHost CDP server 要绑定的 host（工厂决定，默认 "127.0.0.1"）
     * @param cdpPort CDP server 要监听的端口（工厂随机分配的空闲端口）
     * @param config 全局/会话配置，供 resolver 读取自定义的启动参数
     * @return 命令行列表（第一个元素是二进制路径），或 null 表示「不需要单独启动」。
     *         Chromium 内核浏览器（[isChromiumBased] = true）默认返回 null。
     */
    fun buildCdpStartCommand(
        cdpHost: String, cdpPort: Int, config: ImmutableConfig?
    ): List<String>? = null

    /**
     * 连接到本 resolver 刚启动的 CDP server，返回驱动它的 [Browser]。
     *
     * 默认返回 null —— 由工厂用 ``PulsarBrowser(port)``（Chromium 的 HTTP 发现链路，
     * ``GET /json/list`` + ``PUT /json/new``）包装。某些非 Chromium 引擎没有这条链路：
     * lightpanda 只提供根路径 ``ws://host:port/`` 的 CDP WebSocket，``/json/new``、
     * ``/devtools/page/<id>``、``/devtools/browser/<id>`` 全部 404，且页面命令必须走
     * ``Target.attachToTarget(flatten)`` 得到的 sessionId。这类引擎在 resolver 里
     * 构造自己的 [Browser]（携带自定义 ``ChromeService``），工厂直接使用它。
     *
     * @param browserId 本次启动的浏览器身份（含 userDataDir）
     * @param cdpHost CDP server 实际绑定的 host（工厂已确认端口就绪）
     * @param cdpPort CDP server 实际监听的端口
     * @param settings 会话设置
     * @return 可用的 [Browser]，或 null 表示交回工厂的默认 HTTP 链路
     */
    fun connectCdp(
        browserId: BrowserId, cdpHost: String, cdpPort: Int, settings: BrowserSettings
    ): Browser? = null

    /**
     * profile 硬化 hook —— 在 browser 进程启动前调用。
     * 典型用途是写入 Profile Preferences 以强制 WebRTC policy。
     */
    fun postLaunchHook(userDataDir: Path) {}
}
