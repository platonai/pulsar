package ai.platon.pulsar.browser.compat.patch.lightpanda

import ai.platon.pulsar.api.Browser
import ai.platon.pulsar.api.BrowserId
import ai.platon.pulsar.api.model.BrowserSettings
import ai.platon.pulsar.chrome.PulsarBrowser
import ai.platon.pulsar.common.config.ImmutableConfig
import ai.platon.pulsar.protocol.browser.resolver.BrowserBinaryResolver
import org.slf4j.LoggerFactory
import java.nio.file.Files
import java.nio.file.Path

/**
 * Lightpanda 浏览器 resolver。
 *
 * Lightpanda 是用 Rust 从零构建的 AI 原生无头浏览器，原生支持 CDP（Chrome DevTools Protocol）、
 * WebDriver 和 MCP。它**不是 Chromium 内核**，因此工厂在 launch() 中会走非 Chromium 分支：
 * 调用 [buildCdpStartCommand] 拿到命令行，ProcessBuilder 拉起，连接。
 *
 * 在 Browser4 中的定位：**轻量级采集内核**。与 Moli 一样，主要承担 crawl / swarm 的规模化
 * 数据采集——没有 Chromium/V8 包袱、单二进制、原生 CDP，用更低的部署与运行成本换采集吞吐；
 * 不替代 Chrome 做兼容性验证或强交互场景。
 *
 * 启动命令格式（工厂分配好 host/port 后 resolver 填充）：
 * ```
 * lightpanda serve --host 127.0.0.1 --port 9222 --obey-robots
 * ```
 *
 * 二进制查找优先级：
 * 1. 配置项 `lightpanda.path`（config 优先，system property 兜底）
 * 2. 系统 PATH 中的 `lightpanda`
 * 3. 常见安装路径（`/usr/local/bin/lightpanda`, `/usr/bin/lightpanda`, Homebrew, WSL 场景）
 *
 * stealth 注入：[stealthInjectable] = true，让 Browser4 的 stealth.js 和 UA 重写正常应用。
 *
 * profile 硬化：无 postLaunchHook（Lightpanda 没有 Chromium 的 Profile/Preferences 结构）。
 * Lightpanda 的持久化存储通过 `--storage-engine sqlite --storage-sqlite-path` 配置，
 * 工厂会把 browserId.userDataDir 作为进程工作目录，Lightpanda 自己管理。
 */
class LightpandaBinaryResolver : BrowserBinaryResolver {
    private val logger = LoggerFactory.getLogger(LightpandaBinaryResolver::class.java)

    companion object {
        /** 显式 binary override 配置键 */
        const val LIGHTPANDA_PATH_PROPERTY = "lightpanda.path"
    }

    override val id: String = "lightpanda"

    override val channelAliases: Set<String> = setOf("lightpanda", "lp", "light-panda", "light panda")

    override val stealthInjectable: Boolean = true

    /** Lightpanda 是 Rust 自构建浏览器，非 Chromium 内核。 */
    override val isChromiumBased: Boolean = false

    override fun resolveBinary(config: ImmutableConfig?): Path? {
        // 1. 显式配置优先
        val configured = config?.get(LIGHTPANDA_PATH_PROPERTY)?.takeIf { it.isNotBlank() }
            ?: System.getProperty(LIGHTPANDA_PATH_PROPERTY)?.takeIf { it.isNotBlank() }
        if (configured != null) {
            val path = Path.of(configured).toAbsolutePath()
            if (Files.isExecutable(path)) return path
            logger.warn("{} points to a non-executable file: {}", LIGHTPANDA_PATH_PROPERTY, path)
        }

        // 2. PATH 中的 lightpanda
        findInPath("lightpanda")?.let { return it }

        // 3. 常见安装位置
        return installDirCandidates().firstOrNull { Files.isExecutable(it) }?.toAbsolutePath()
    }

    /**
     * 构建 Lightpanda CDP server 启动命令。
     *
     * 核心三参：serve / --host / --port。其余参数从 config 读取。
     * 二进制路径优先用 resolveBinary 的结果，确保工厂拿到的命令和 resolver 自己发现的是同一个。
     */
    override fun buildCdpStartCommand(
        cdpHost: String, cdpPort: Int, config: ImmutableConfig?
    ): List<String> {
        val binary = resolveBinary(config)
            ?: throw IllegalStateException(
                "Lightpanda binary not found. " +
                    "Set 'lightpanda.path' config or install via 'brew install lightpanda-io/browser/lightpanda'."
            )

        return buildList {
            add(binary.toString())
            add("serve")
            add("--host"); add(cdpHost)
            add("--port"); add(cdpPort.toString())

            // 可选参数，均有合理默认值
            if (config?.getBoolean("lightpanda.obey-robots", true) == true) add("--obey-robots")
            config?.get("lightpanda.log-level")?.trim()?.takeIf { it.isNotEmpty() }?.let {
                add("--log-level"); add(it)
            }
            config?.get("lightpanda.user-agent-suffix")?.trim()?.takeIf { it.isNotEmpty() }?.let {
                add("--user-agent-suffix"); add(it)
            }
            config?.get("lightpanda.http-proxy")?.trim()?.takeIf { it.isNotEmpty() }?.let {
                add("--http-proxy"); add(it)
            }
            config?.get("lightpanda.http-timeout")?.trim()?.takeIf { it.isNotEmpty() }?.let {
                add("--http-timeout"); add(it)
            }
            config?.get("lightpanda.block-private-networks")?.trim()?.takeIf { it.isNotEmpty() }?.let {
                add("--block-private-networks"); add(it)
            }
            config?.get("lightpanda.cdp-max-connections")?.trim()?.takeIf { it.isNotEmpty() }?.let {
                add("--cdp-max-connections"); add(it)
            }
        }
    }

    /**
     * 用 lightpanda 自己的 CDP 传输接管连接。
     *
     * 工厂默认的 `PulsarBrowser(port)` 走 Chromium 的 HTTP 发现链路（`GET /json/list`、
     * `PUT /json/new`），而 lightpanda 只提供根路径 `ws://host:port/` 的一条 WebSocket：
     * `/json/new`、`/devtools/page/<id>`、`/devtools/browser/<id>` 全部 404，页面命令
     * 必须带 `Target.attachToTarget(flatten)` 得到的 sessionId。因此这里返回
     * [LightpandaChromeService] 包装的 [PulsarBrowser]，由它用单 socket + sessionId
     * 建 driver。
     */
    override fun connectCdp(
        browserId: BrowserId, cdpHost: String, cdpPort: Int, settings: BrowserSettings
    ): Browser {
        val browserWebSocketUrl = "ws://$cdpHost:$cdpPort/"
        logger.info("Connecting lightpanda over its root CDP WebSocket: {}", browserWebSocketUrl)
        val chrome = LightpandaChromeService(cdpHost, cdpPort, browserWebSocketUrl)
        return PulsarBrowser(id = browserId, chrome = chrome, settings = settings, launcher = null)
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
        // Linux / macOS 系统位置
        candidates.add(Path.of("/usr/local/bin/lightpanda"))
        candidates.add(Path.of("/usr/bin/lightpanda"))
        // Homebrew on Apple Silicon
        candidates.add(Path.of("/opt/homebrew/bin/lightpanda"))
        // Homebrew on Intel Mac / Linuxbrew
        candidates.add(Path.of("/home/linuxbrew/.linuxbrew/bin/lightpanda"))

        // 用户安装位置
        System.getenv("HOME")?.let { home ->
            candidates.add(Path.of(home, ".local", "bin", "lightpanda"))
            candidates.add(Path.of(home, "lightpanda"))
            candidates.add(Path.of(home, ".lightpanda", "bin", "lightpanda"))
        }

        return candidates
    }
}
