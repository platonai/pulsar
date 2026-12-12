package ai.platon.pulsar.protocol.browser.impl

import ai.platon.browser4.behavior.BrowserBehavior
import ai.platon.browser4.behavior.stealth.StealthLaunchContext
import ai.platon.browser4.common.B4Constants
import ai.platon.pulsar.api.ChromeOptions
import ai.platon.pulsar.api.LauncherOptions
import ai.platon.pulsar.api.Browser
import ai.platon.pulsar.api.BrowserId
import ai.platon.pulsar.api.BrowserLauncher
import ai.platon.pulsar.api.model.BrowserLaunchException
import ai.platon.pulsar.api.model.BrowserSettings
import ai.platon.pulsar.api.manage.AbstractBrowserFactory
import ai.platon.pulsar.chrome.ChromeLauncher
import ai.platon.pulsar.chrome.PulsarBrowser
import ai.platon.pulsar.chrome.manage.PulsarBrowserLauncher
import ai.platon.pulsar.chrome.util.ChromeLaunchException
import ai.platon.pulsar.common.browser.BrowserType
import ai.platon.pulsar.common.config.ImmutableConfig
import ai.platon.pulsar.protocol.browser.resolver.BrowserBinaryResolver
import ai.platon.pulsar.protocol.browser.resolver.BrowserBinaryResolverRegistry
import org.slf4j.LoggerFactory
import java.io.IOException
import java.net.InetSocketAddress
import java.net.ServerSocket
import java.net.Socket
import java.nio.file.Files
import java.util.concurrent.TimeUnit

/**
 * 统一的浏览器启动工厂。
 *
 * 所有浏览器启动（Chrome / Edge / Brave / Ego Lite / Lightpanda / …）都经由此单入口。
 * 工厂根据 [BrowserBinaryResolver.isChromiumBased] 分流：
 *
 * | resolver.isChromiumBased | resolver.resolveBinary() | 启动路径 |
 * | ------------------------- | ------------------------- | -------- |
 * | true | null | PulsarBrowserLauncher.launch（外部库查找 Chrome 二进制） |
 * | true | 有路径 | ChromeLauncher.launch（Chromium 参数拼接） |
 * | false | 不关心 | ProcessBuilder 启动 resolver.buildCdpStartCommand() → 等待端口 → launcher.connect |
 *
 * 新增 Chromium 衍生浏览器（Edge / Brave / Vivaldi …）不需要写 Kotlin 代码 ——
 * 在 application.properties 加 `browser.channel.<name>.*` 配置块即可（resolver registry
 * 会构造 ConfigDrivenBrowserResolver，isChromiumBased 默认 true，二进制走 install-dirs）。
 *
 * 新增非 Chromium 浏览器（如 Lightpanda）需要两步：
 * 1. 实现 [BrowserBinaryResolver]，override isChromiumBased = false 并实现
 *    buildCdpStartCommand() 返回该浏览器的 CDP server 启动命令
 * 2. 在 built-in 列表注册（或走 ConfigDrivenBrowserResolver 的 engine.type 配置）
 */
class DefaultBrowserFactory(
    conf: ImmutableConfig = ImmutableConfig(loadDefaults = true),
    settings: BrowserSettings = BrowserSettings(conf)
) : AbstractBrowserFactory(conf, settings) {
    private val logger = LoggerFactory.getLogger(DefaultBrowserFactory::class.java)
    private val launcher: BrowserLauncher = PulsarBrowserLauncher()

    constructor(conf: ImmutableConfig) : this(conf, BrowserSettings(conf))

    @Synchronized
    override fun launch(
        browserId: BrowserId, launcherOptions: LauncherOptions, launchOptions: ChromeOptions
    ): Browser {
        require(!browserId.isExternal) { "External browser is not allowed: $browserId" }

        val channel = launcherOptions.settings.config.get(B4Constants.BROWSER_CHANNEL)
        val resolver = BrowserBinaryResolverRegistry.select(channel)

        // Stealth 层由 resolver 决定是否启用（指纹浏览器自己 manage 反检测，不应注入）
        val stealth = BrowserBehavior.stealth(launcherOptions.settings.config)
        stealth.applyLaunchOptions(
            StealthLaunchContext(launchOptions, launcherOptions.settings, channel)
        )

        // postLaunchHook 只对 Chromium 有意义（写 Profile Preferences），非 Chromium 走空实现
        resolver.postLaunchHook(browserId.userDataDir)

        return if (!resolver.isChromiumBased) {
            launchNonChromium(resolver, browserId, launcherOptions)
        } else {
            launchChromium(resolver, browserId, launcherOptions, launchOptions)
        }
    }

    @Synchronized
    override fun connect(browserType: BrowserType, port: Int, settings: BrowserSettings): Browser =
        launcher.connect(port, settings)

    // ------------------------------------------------------------------
    // Chromium 内核启动路径（现有路径，未改动）
    // ------------------------------------------------------------------

    private fun launchChromium(
        resolver: BrowserBinaryResolver,
        browserId: BrowserId,
        launcherOptions: LauncherOptions,
        launchOptions: ChromeOptions,
    ): Browser {
        // A resolver that cannot find its binary fails loudly (e.g. CloakBrowser, whose
        // narrow binary would otherwise fall back to the system Chrome and run a
        // different browser under the requested channel). Surface that as a launch
        // error with the resolver's own guidance intact.
        val binary = try {
            resolver.resolveBinary(launcherOptions.settings.config)
        } catch (e: IllegalStateException) {
            throw BrowserLaunchException("$browserId, message: ${e.message}", e)
        }
        return if (binary != null) {
            val chromeLauncher = ChromeLauncher(browserId.userDataDir, launcherOptions)
            val service = try {
                chromeLauncher.launch(binary, launchOptions)
            } catch (e: ChromeLaunchException) {
                throw BrowserLaunchException("$browserId, message: ${e.message}", e)
            }
            PulsarBrowser(browserId, service, launcherOptions.settings, chromeLauncher)
        } else {
            // resolver 返回 null（Chrome），让 PulsarBrowserLauncher 从外部库默认查找
            launcher.launch(browserId, launcherOptions, launchOptions)
        }
    }

    // ------------------------------------------------------------------
    // 非 Chromium 内核启动路径（Lightpanda / 未来 Rust/Go 浏览器 …）
    // ------------------------------------------------------------------

    /**
     * 启动非 Chromium 浏览器。
     *
     * 流程：
     * 1. 工厂分配一个空闲端口（Chromium 让 ChromeLauncher 处理，非 Chromium 必须自己拿）
     * 2. 调 [resolver.buildCdpStartCommand] 拿到命令行
     * 3. ProcessBuilder 拉起进程
     * 4. 轮询等待端口就绪
     * 5. launcher.connect() 连上去
     * 6. 注册 JVM shutdown hook，防止进程成为孤儿
     *
     * 这条分支**不硬编码任何浏览器名称**，新增一个非 Chromium 浏览器只需：
     * - 让 resolver override isChromiumBased = false
     * - 让 resolver 实现 buildCdpStartCommand
     */
    private fun launchNonChromium(
        resolver: BrowserBinaryResolver,
        browserId: BrowserId,
        launcherOptions: LauncherOptions,
    ): Browser {
        val config = launcherOptions.settings.config

        // 1. 分配空闲端口 + 确定 host
        val port = pickFreePort()
        val host = config.get("browser.cdp.host")?.trim()?.takeIf { it.isNotEmpty() } ?: "127.0.0.1"

        // 2. 让 resolver 构建启动命令
        val command = resolver.buildCdpStartCommand(host, port, config)
            ?: throw BrowserLaunchException(
                "Resolver '${resolver.id}' 声明 isChromiumBased=false 但 buildCdpStartCommand 返回 null"
            )

        logger.info("Launching non-Chromium browser '{}': {}", resolver.id, command.joinToString(" "))

        // 3. 拉起进程
        val process: Process = try {
            Files.createDirectories(browserId.userDataDir)
            ProcessBuilder(command)
                .directory(browserId.userDataDir.toFile())
                .redirectErrorStream(true)
                .start()
        } catch (e: IOException) {
            throw BrowserLaunchException(
                "Failed to start '${resolver.id}' (command: ${command.joinToString(" ")}): ${e.message}", e
            )
        }

        // 4. 等待 CDP 端口就绪（最多 15s）
        val ready = waitForPort(host, port, timeoutMs = 15_000)
        if (!ready) {
            process.destroyForcibly()
            throw BrowserLaunchException(
                "'${resolver.id}' did not become ready on $host:$port within 15s. " +
                    "Command: ${command.joinToString(" ")}"
            )
        }

        // 5. JVM 退出时确保杀掉子进程（兜底）。句柄同时交给返回的 Browser：
        //    close() 才是常规回收路径，shutdown hook 只负责 JVM 退出这种极端情况。
        val shutdownHook = registerShutdownHook(process, resolver.id)

        logger.info("'{}' ready on {}:{} (pid={})", resolver.id, host, port, process.pid())

        // 6. 连接。连接失败必须就地回收子进程，否则一次失败就是一次进程泄漏。
        //    resolver 可以先接管：没有 Chromium HTTP 发现链路（/json/new、/devtools/page）
        //    的引擎（lightpanda）在这里构造自己的 Browser；返回 null 时沿用默认链路。
        val browser = try {
            resolver.connectCdp(browserId, host, port, launcherOptions.settings)
                ?: launcher.connect(port, launcherOptions.settings)
        } catch (e: Exception) {
            runCatching { process.destroyForcibly() }
            throw BrowserLaunchException(
                "Failed to connect the '${resolver.id}' session (pid=${process.pid()}): ${e.message}", e
            )
        }

        // The returned browser carries the process handle: unlike Chromium (ChromeLauncher owns
        // the child), nothing else in the product can reap this engine on close().
        return NonChromiumBrowser(browser, process, resolver.id, shutdownHook)
    }

    // ------------------------------------------------------------------
    // 辅助方法（非 Chromium 启动专用）
    // ------------------------------------------------------------------

    /** 在 OS 分配一个空闲端口，立即释放。 */
    private fun pickFreePort(): Int {
        val port: Int = ServerSocket(0).use { it.localPort }
        return port
    }

    /** 轮询等待 CDP 端口开始监听。 */
    private fun waitForPort(host: String, port: Int, timeoutMs: Long): Boolean {
        val deadline = System.currentTimeMillis() + timeoutMs
        while (System.currentTimeMillis() < deadline) {
            if (isPortOpen(host, port)) return true
            Thread.sleep(150)
        }
        return false
    }

    private fun isPortOpen(host: String, port: Int): Boolean {
        return try {
            Socket().use { it.connect(InetSocketAddress(host, port), 500); true }
        } catch (_: IOException) {
            false
        }
    }

    /**
     * Register a JVM-exit backstop for a non-Chromium child process and return the hook.
     *
     * [NonChromiumBrowser.close] removes the hook once it reaped the process itself; without
     * that removal a long-lived JVM would accumulate one hook per launched session.
     */
    private fun registerShutdownHook(process: Process, browserId: String): Thread {
        val hook = Thread(Runnable {
            runCatching {
                if (process.isAlive) {
                    process.destroyForcibly()
                    process.waitFor(3, TimeUnit.SECONDS)
                    logger.info("Shutdown hook terminated '{}' pid={}", browserId, process.pid())
                }
            }
        }, "browser4-shutdown-$browserId-${runCatching { process.pid() }.getOrDefault(-1L)}")
        Runtime.getRuntime().addShutdownHook(hook)
        return hook
    }
}
