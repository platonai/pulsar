package ai.platon.pulsar.browser.compat.patch.lightpanda

import ai.platon.pulsar.api.model.BrowserTab
import ai.platon.pulsar.api.model.ChromeVersion
import ai.platon.pulsar.api.model.DevToolsConfig
import ai.platon.pulsar.chrome.ChromeDevToolsService
import ai.platon.pulsar.chrome.ChromeService
import ai.platon.pulsar.chrome.util.ChromeServiceException
import com.fasterxml.jackson.databind.ObjectMapper
import org.slf4j.LoggerFactory
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

/**
 * [ChromeService] for lightpanda, whose CDP server speaks **one** WebSocket (the root path)
 * and keeps every target inside the connection that created it.
 *
 * Two base behaviours do not fit lightpanda:
 *
 * - `ChromeImpl` uses Chrome's HTTP discovery (`GET /json/list`, `PUT /json/new`), which
 *   lightpanda answers with 404;
 * - the WebSocket transport gives every tab its own page socket at
 *   `ws://host:port/devtools/page/<id>`, which lightpanda also answers with 404, and it
 *   creates targets on one connection while attaching from another — lightpanda replies
 *   `-31998 BrowserContextNotLoaded` because targets and contexts are connection-scoped.
 *
 * So this service owns one root socket per tab: [createTab] creates the target on a fresh
 * socket and remembers it, [createDevTools] attaches on that same socket, and the devtools
 * session is built over it by [LightpandaCdpConnection]. A separate control socket serves
 * version discovery and liveness checks.
 */
class LightpandaChromeService(
    private val cdpHost: String,
    private val cdpPort: Int,
    private val browserWebSocketUrl: String,
) : ChromeService {
    private companion object {
        const val ABOUT_BLANK = "about:blank"
        const val PAGE_TARGET_TYPE = "page"
        val json: ObjectMapper = ObjectMapper()
    }

    private val logger = LoggerFactory.getLogger(LightpandaChromeService::class.java)

    /** Liveness and `Browser.getVersion` only; never owns a target. */
    private val control = LightpandaCdpConnection(browserWebSocketUrl)

    /**
     * One live tab: the target id is only meaningful **within** [connection], so the map is
     * keyed by [id], a service-local unique key. Lightpanda restarts both target ids and CDP
     * session ids at `1` on every connection (`FID-0000000001` / `SID-1`), so keying tabs by
     * `targetId` made each new tab overwrite (and leak) the previous one.
     */
    private class TabHandle(
        val id: String,
        val targetId: String,
        val connection: LightpandaCdpConnection,
        @Volatile var url: String,
    )

    private val tabs = ConcurrentHashMap<String, TabHandle>()
    private val tabSequence = AtomicLong()

    private val closed = AtomicBoolean()
    private val versionInfo: ChromeVersion by lazy { loadVersion() }

    override val isActive: Boolean get() = !closed.get()

    /**
     * Lightpanda reports `Browser.getVersion` in CDP shape (`product`, `protocolVersion`, …),
     * while [ChromeVersion] is a `/json/version` bean (`Browser`, `Protocol-Version`, …).
     */
    override val version: ChromeVersion get() = versionInfo

    override val host: String get() = cdpHost

    override val port: Int get() = cdpPort

    override fun canConnect(): Boolean =
        isActive && runCatching { control.connect(); control.isOpen() }.getOrDefault(false)

    /**
     * Tabs created by this service. Lightpanda does not expose other clients' targets: each
     * CDP connection has its own context, so there is no server-wide target list to return.
     */
    override fun listTabs(): Array<BrowserTab> = tabs.values.map { handle ->
        BrowserTab().apply {
            id = handle.id
            url = handle.url
            type = PAGE_TARGET_TYPE
        }
    }.toTypedArray()

    override fun createTab(): BrowserTab = createTab(ABOUT_BLANK)

    /**
     * Create the target on a **dedicated** socket.
     *
     * The socket cannot be shared: `Target.attachToTarget` only resolves targets created on
     * the same connection (`-31998 BrowserContextNotLoaded` otherwise).
     */
    override fun createTab(url: String): BrowserTab {
        val connection = LightpandaCdpConnection(browserWebSocketUrl)
        try {
            connection.connect()
            val result = connection.command("Target.createTarget", mapOf("url" to url))
            val targetId = result.get("targetId")?.takeIf { it.isTextual }?.asText()
                ?: throw ChromeServiceException("Target.createTarget returned no targetId: $result")

            val handle = TabHandle("lightpanda-tab-${tabSequence.incrementAndGet()}", targetId, connection, url)
            tabs[handle.id] = handle
            return BrowserTab().apply {
                id = handle.id
                this.url = url
                type = PAGE_TARGET_TYPE
            }
        } catch (e: Exception) {
            runCatching { connection.close() }
            throw ChromeServiceException("Failed to create a lightpanda target for '$url': ${e.message}", e)
        }
    }

    override fun activateTab(tab: BrowserTab) {
        // Activation only raises a window; a headless engine may not implement it, and that
        // must not fail the navigation that follows.
        val handle = tabs[tab.id] ?: return
        runCatching { handle.connection.command("Target.activateTarget", mapOf("targetId" to handle.targetId)) }
            .onFailure { logger.debug("lightpanda does not support Target.activateTarget: {}", it.message) }
    }

    override fun closeTab(tab: BrowserTab) {
        val handle = tabs.remove(tab.id) ?: return
        runCatching { handle.connection.command("Target.closeTarget", mapOf("targetId" to handle.targetId)) }
            .onFailure { logger.debug("Failed to close lightpanda target {}: {}", handle.targetId, it.message) }
        runCatching { handle.connection.close() }
    }

    /**
     * Attach on the socket that created [tab] and wrap the two transports the base devtools
     * session expects (browser-level and session-scoped) over it.
     *
     * One socket per target also keeps CDP session ids and request ids unambiguous: sessions
     * are connection-scoped, so two tabs sharing a socket would interleave their `sessionId`
     * routing and their client-library id spaces.
     */
    override fun createDevTools(tab: BrowserTab, config: DevToolsConfig): ChromeDevToolsService {
        val handle = tabs[tab.id]
            ?: throw ChromeServiceException(
                "lightpanda target '${tab.id}' was not created by this service; " +
                    "lightpanda scopes targets to the CDP connection that created them"
            )
        val timeoutMillis = config.readTimeout.toMillis().coerceAtLeast(1_000)

        return try {
            val sessionId = handle.connection.attach(handle.targetId, timeoutMillis)
            BaseChromeBridge.newChromeDevTools(
                handle.connection.browserTransport(),
                handle.connection.sessionTransport(sessionId),
                config,
            )
        } catch (e: Exception) {
            throw ChromeServiceException(
                "Failed to open a CDP session for lightpanda target '${handle.targetId}': ${e.message}", e
            )
        }
    }

    override fun close() {
        if (!closed.compareAndSet(false, true)) return
        tabs.values.forEach { runCatching { it.connection.close() } }
        tabs.clear()
        runCatching { control.close() }
    }

    private fun loadVersion(): ChromeVersion {
        return runCatching {
            val result = control.command("Browser.getVersion")
            // Mirror the /json/version bean's property names so the same Jackson reader applies.
            val payload = json.createObjectNode().apply {
                put("Browser", result.path("product").asText("lightpanda"))
                put("Protocol-Version", result.path("protocolVersion").asText(""))
                put("User-Agent", result.path("userAgent").asText(""))
                put("V8-Version", result.path("jsVersion").asText(""))
                put("webSocketDebuggerUrl", browserWebSocketUrl)
            }
            json.readerFor(ChromeVersion::class.java)
                .readValue<ChromeVersion>(json.writeValueAsBytes(payload))
        }.getOrElse {
            logger.warn("Failed to read lightpanda's version over CDP: {}", it.message)
            ChromeVersion()
        }
    }

    override fun toString(): String = "LightpandaChromeService($cdpHost:$cdpPort, $browserWebSocketUrl)"
}
