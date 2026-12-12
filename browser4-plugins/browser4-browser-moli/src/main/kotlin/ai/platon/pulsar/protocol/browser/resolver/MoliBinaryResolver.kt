package ai.platon.pulsar.protocol.browser.resolver

import ai.platon.pulsar.api.Browser
import ai.platon.pulsar.api.BrowserId
import ai.platon.pulsar.api.model.BrowserSettings
import ai.platon.pulsar.browser.compat.patch.moli.MoliChromeService
import ai.platon.pulsar.chrome.PulsarBrowser
import ai.platon.pulsar.common.config.ImmutableConfig
import org.slf4j.LoggerFactory
import java.nio.file.Files
import java.nio.file.Path

/**
 * Moli (Engine) 浏览器 resolver。
 *
 * Moli 是 Lexmount 出品的开源 Rust 无头浏览器，专为 AI Agent 设计。它不是 Chromium
 * 内核（没有 v8，用自己的引擎），原生支持 CDP、WebDriver Classic 和 WebDriver BiDi 三种
 * 自动化协议。单二进制，无需额外驱动，Windows/macOS/Linux 全覆盖。
 *
 * 在 Browser4 中的定位：**轻量级采集内核**。主要承担 crawl / swarm 的规模化数据采集，
 * 用更低的资源占用与启动成本换取采集吞吐；不替代 Chrome 做兼容性验证或强交互场景。
 *
 * 启动命令（工厂分配好 host/port 后 resolver 填充）：
 * ```
 * moli serve --host 127.0.0.1 --port 9222 --layout
 * ```
 *
 * 二进制查找优先级：
 * 1. 配置项 `moli.path`（config 优先，system property 兜底）
 * 2. 系统 PATH 中的 `moli`
 * 3. 常见安装路径（Windows: `%USERPROFILE%\moli\moli.exe`, macOS Homebrew, Linux ~/.local/bin）
 *
 * stealth 注入：[stealthInjectable] = true，让 Browser4 的 stealth.js 和 UA 重写正常应用。
 *
 * 注意：Moli 的 CLI 参数名（`--host` / `--port` / `--layout` / `--block-private-networks` 等）
 * 按 Moli 官方文档和 Railway 部署模板假设。如果 Moli 版本参数名有变化，可直接用配置驱动覆盖：
 *
 * ```properties
 * browser.channels = moli
 * browser.channel.moli.engine.type = native-cdp
 * browser.channel.moli.binary.path = /path/to/moli
 * browser.channel.moli.engine.start-command = serve --layout --listen \${cdpHost}:\${cdpPort}
 * ```
 */
class MoliBinaryResolver : BrowserBinaryResolver {
    private val logger = LoggerFactory.getLogger(MoliBinaryResolver::class.java)

    companion object {
        /** 显式 binary override 配置键 */
        const val MOLI_PATH_PROPERTY = "moli.path"
    }

    override val id: String = "moli"

    override val channelAliases: Set<String> = setOf("moli", "moli-engine", "lexmount", "moli browser")

    override val stealthInjectable: Boolean = true

    /** Moli 是 Rust 自构建浏览器，非 Chromium 内核。 */
    override val isChromiumBased: Boolean = false

    /**
     * Moli 的并发模型（上游 2026-12-08 在 issue #664 确认）：
     * **一个 moli 进程只跑一个活跃页面**。1.1.28 实测中同一进程 6–12 个并发标签抓商品页
     * 返回 `got 200 0`（空 body）并转入 `Retry(1601)` 风暴；单标签 37–40s 成功。
     * Moli 团队确认该上限符合预期，需要并行时应给每个 worker 一个独立进程（process-per-worker），
     * 而不是在同一个进程里多开标签——所以这不是 Browser4 的误判，也不是待修的产品缺陷。
     *
     * Browser4 的两处规避：
     * 1. `PulsarSessionManager.clampSwarmConcurrency` 在会话层收敛 `maxOpenTabs × maxBrowserContexts`；
     * 2. `ChannelAwareBrowserFetcher` 按 channel 用 Semaphore 在 fetcher 层串行化，保证落到
     *    单个 moli 进程的页面始终是一页一个（会话记账之外的共享任务循环也被覆盖）。
     *
     * 空页问题的另一个混淆变量是 CDP 事件缺字段（I2），已由 compat patch + base v4.11.36 修复；
     * 但事件修复不等于并发上限解除，上游建议仍是单进程一页。
     */
    override val maxConcurrentPages: Int? = 1

    /**
     * 接管 CDP 连接：沿用标准 HTTP 发现链路（moli 提供 `json/list`、`json/version` 等端点），
     * 但把 DevTools 会话建在 moli 兼容层提供的 transport 上。
     *
     * moli 的 `Network.requestWillBeSent` 缺少 schema 必填的 `request.initialPriority`，
     * 基座事件分发器会整条丢弃该事件，导致网络空闲等待、响应状态判定等能力在 moli 上缺数据。
     * 修复只发生在 moli 引擎侧（`ai.platon.pulsar.browser.compat.patch.moli`），不修改
     * 基座的 CDP schema，符合仓库的浏览器兼容代码规范。
     */
    override fun connectCdp(
        browserId: BrowserId, cdpHost: String, cdpPort: Int, settings: BrowserSettings
    ): Browser? {
        // The standard service owns HTTP tab discovery; only the DevTools sessions need the
        // engine-specific payload repair.
        val discovery = PulsarBrowser(cdpPort, settings)
        try {
            val service = MoliChromeService(discovery.chrome)
            logger.info("Creating moli browser with CDP event repair | {}:{}", cdpHost, cdpPort)
            return PulsarBrowser(browserId, service, settings, null)
        } catch (e: Exception) {
            runCatching { discovery.close() }
            throw e
        }
    }

    override fun resolveBinary(config: ImmutableConfig?): Path? {
        // 1. 显式配置优先
        val configured = config?.get(MOLI_PATH_PROPERTY)?.takeIf { it.isNotBlank() }
            ?: System.getProperty(MOLI_PATH_PROPERTY)?.takeIf { it.isNotBlank() }
        if (configured != null) {
            val path = Path.of(configured).toAbsolutePath()
            if (Files.isExecutable(path)) return path
            logger.warn("{} points to a non-executable file: {}", MOLI_PATH_PROPERTY, path)
        }

        // 2. PATH 中的 moli
        findInPath("moli")?.let { return it }

        // 3. 常见安装位置
        return installDirCandidates().firstOrNull { Files.isExecutable(it) }?.toAbsolutePath()
    }

    /**
     * 构建 Moli CDP server 启动命令。
     *
     * Moli serve 命令的常用参数（来自 Railway 部署模板和官方文档）：
     * - `--layout`：启用真实 geometry、坐标输入和截图（默认建议开启）
     * - `--resource`：加载图片、字体、音视频、文本轨道资源（默认跳过，省带宽）
     * - `--block-private-networks`：阻止私有 IP 访问（生产环境建议开启）
     * - `--http-proxy`：HTTP 代理
     * - `--user-agent`：自定义 UA
     * - `--host` / `--port`：CDP 监听地址（参数名待 moli serve --help 最终确认）
     *
     * 工厂会分配好 cdpHost/cdpPort 后调用本方法。如果参数名不对，用户可用配置
     * 驱动的 `engine.start-command` 完全覆盖。
     */
    override fun buildCdpStartCommand(
        cdpHost: String, cdpPort: Int, config: ImmutableConfig?
    ): List<String> {
        val binary = resolveBinary(config)
            ?: throw IllegalStateException(
                "Moli binary not found. Install via 'irm https://github.com/lexmount/moli/releases/latest/download/moli-installer.ps1 | iex' (Windows) " +
                    "or 'curl https://github.com/lexmount/moli/releases/latest/download/moli-installer.sh | sh' (Linux/macOS), " +
                    "then set 'moli.path' config."
            )

        val cmd = buildList {
            add(binary.toString())
            add("serve")
            add("--host"); add(cdpHost)
            add("--port"); add(cdpPort.toString())

            // 默认开启 --layout，让 Browser4 的点击/截图/坐标输入能正常工作
            // （--layout 按需启用，不开的话只有 DOM 模式，截图空白）
            add("--layout")

            // 可选参数，均有合理默认值
            if (config?.getBoolean("moli.resource", false) == true) add("--resource")
            if (config?.getBoolean("moli.block-private-networks", true) == true) {
                add("--block-private-networks")
            }
            config?.get("moli.http-proxy")?.trim()?.takeIf { it.isNotEmpty() }?.let {
                add("--http-proxy"); add(it)
            }
            config?.get("moli.user-agent")?.trim()?.takeIf { it.isNotEmpty() }?.let {
                add("--user-agent"); add(it)
            }
        }

        logger.info("Moli startup command: {}", cmd.joinToString(" "))
        return cmd
    }

    // ---- 二进制查找 --------------------------------------------------------------------

    private fun findInPath(name: String): Path? {
        val pathEnv = System.getenv("PATH") ?: return null
        val pathSep = if (System.getProperty("os.name").lowercase().contains("win")) ';' else ':'
        val pathExt = if (System.getProperty("os.name").lowercase().contains("win")) {
            System.getenv("PATHEXT")?.split(';') ?: listOf("")
        } else {
            listOf("")
        }

        for (dir in pathEnv.split(pathSep)) {
            val dirPath = Path.of(dir.trim())
            for (ext in pathExt) {
                val candidate = if (ext.isEmpty()) dirPath.resolve(name) else dirPath.resolve(name + ext)
                if (Files.isExecutable(candidate)) return candidate.toAbsolutePath()
            }
        }
        return null
    }

    private fun installDirCandidates(): List<Path> {
        val candidates = mutableListOf<Path>()
        val isWin = System.getProperty("os.name").lowercase().contains("win")
        val home = System.getenv("HOME") ?: System.getenv("USERPROFILE")

        if (isWin) {
            home?.let { candidates.add(Path.of(it, "moli", "moli.exe")) }
            home?.let { candidates.add(Path.of(it, ".local", "bin", "moli.exe")) }
            home?.let { candidates.add(Path.of(it, "bin", "moli.exe")) }
            // Moli 官方 installer 装到 %LOCALAPPDATA%\Moli\bin\moli.exe
            System.getenv("LOCALAPPDATA")?.let { candidates.add(Path.of(it, "Moli", "bin", "moli.exe")) }
            System.getenv("LOCALAPPDATA")?.let { candidates.add(Path.of(it, "moli", "moli.exe")) }
            candidates.add(Path.of("""C:\Program Files\Moli\moli.exe"""))
        } else {
            // Linux / macOS
            candidates.add(Path.of("/usr/local/bin/moli"))
            candidates.add(Path.of("/usr/bin/moli"))
            candidates.add(Path.of("/opt/homebrew/bin/moli"))
            candidates.add(Path.of("/home/linuxbrew/.linuxbrew/bin/moli"))
            home?.let { candidates.add(Path.of(it, ".local", "bin", "moli")) }
            home?.let { candidates.add(Path.of(it, "moli")) }
        }

        return candidates
    }
}
