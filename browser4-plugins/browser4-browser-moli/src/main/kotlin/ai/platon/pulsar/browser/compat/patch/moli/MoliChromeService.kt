package ai.platon.pulsar.browser.compat.patch.moli

import ai.platon.pulsar.api.model.BrowserTab
import ai.platon.pulsar.api.model.ChromeVersion
import ai.platon.pulsar.api.model.DevToolsConfig
import ai.platon.pulsar.chrome.ChromeDevToolsService
import ai.platon.pulsar.chrome.ChromeService
import ai.platon.pulsar.chrome.util.ChromeServiceException
import com.fasterxml.jackson.databind.JsonNode
import com.fasterxml.jackson.databind.ObjectMapper
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.slf4j.LoggerFactory
import java.net.URI
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import java.util.function.Consumer

/**
 * moli's [ChromeService]: standard HTTP tab discovery, CDP sessions repaired by the moli
 * compat layer.
 *
 * moli serves the DevTools HTTP endpoints, so tab discovery and activation stay with the
 * standard implementation. What it does not do is honour the CDP schema: its
 * `Network.requestWillBeSent` omits `request.initialPriority`, so the base event dispatcher
 * drops the event. Building the session over [PayloadAdaptingTransport] lets
 * [MoliCdpEventPatch] fill the gap before decoding.
 *
 * The same seam repairs commands on the way out: moli compiles `Runtime.callFunctionOn`
 * functions in the page's main realm even for a frame element, so [MoliCdpCommandPatch]
 * resolves the base library's `this instanceof HTMLElement` guard against the element's own
 * realm before the command is sent.
 *
 * This class is the moli-specific behaviour override; per the repository compatibility
 * policy it sits under `ai.platon.pulsar.browser.compat.patch.moli` and no core code knows
 * about it.
 */
internal class MoliChromeService(
    private val delegate: ChromeService,
) : ChromeService {

    private companion object {
        /** The CDP request id; each close uses its own connection, so one id is enough. */
        const val CLOSE_TARGET_REQUEST_ID = 1

        /** How long to wait for moli to acknowledge `Target.closeTarget`. */
        const val CLOSE_TARGET_TIMEOUT_MILLIS = 5_000L
    }

    private val logger = LoggerFactory.getLogger(MoliChromeService::class.java)

    private val mapper = ObjectMapper()

    /** DevTools sessions, keyed by tab id, like the standard implementation caches them. */
    private val remoteDevTools = ConcurrentHashMap<String, ChromeDevToolsService>()

    private val closed = AtomicBoolean()

    override val isActive: Boolean get() = !closed.get() && delegate.isActive

    override val version: ChromeVersion get() = delegate.version

    override val host: String get() = delegate.host

    override val port: Int get() = delegate.port

    override fun canConnect(): Boolean = delegate.canConnect()

    override fun listTabs(): Array<BrowserTab> = delegate.listTabs()

    override fun createTab(): BrowserTab = delegate.createTab()

    override fun createTab(url: String): BrowserTab = delegate.createTab(url)

    override fun activateTab(tab: BrowserTab) = delegate.activateTab(tab)

    override fun closeTab(tab: BrowserTab) {
        remoteDevTools.remove(tab.id)?.let { runCatching { it.close() } }
        // moli does not implement Chrome's HTTP `PUT /json/close/{id}` (it answers 405), so the
        // standard close is a silent no-op there: the tab stays in /json/list and every retry
        // fails with "tab still exists". `Target.closeTarget` is implemented (verified against
        // moli 1.1.28) and removes the target from /json/list.
        val closed = runCatching { closeTargetOverCdp(tab) }
            .onFailure { logger.debug("Failed to close moli target {} over CDP | {}", tab.id, it.message) }
            .getOrDefault(false)
        if (!closed) {
            // Chromium engines implement the HTTP endpoint; keep the standard path as the
            // fallback and as the loud failure when neither path can close the tab.
            delegate.closeTab(tab)
        }
    }

    /**
     * Close [tab] with CDP `Target.closeTarget` on the browser-level socket.
     *
     * @return true when moli acknowledged the command with `{"result":{"success":true}}`
     */
    private fun closeTargetOverCdp(tab: BrowserTab): Boolean {
        val browserUrl = delegate.version.webSocketDebuggerUrl
            ?: throw ChromeServiceException("moli reports no browser web socket url")
        val transport = MoliProtocolBridge.newTransport()
        try {
            transport.connect(URI.create(browserUrl))
            val reply = CompletableDeferred<JsonNode>()
            transport.addMessageHandler(Consumer { message ->
                val frame = runCatching { mapper.readTree(message) }.getOrNull() ?: return@Consumer
                if (frame.path("id").asInt(-1) == CLOSE_TARGET_REQUEST_ID) {
                    reply.complete(frame)
                }
            })
            val frame = runBlocking {
                transport.send(
                    mapper.writeValueAsString(
                        mapper.createObjectNode().apply {
                            put("id", CLOSE_TARGET_REQUEST_ID)
                            put("method", "Target.closeTarget")
                            set<JsonNode>("params", mapper.createObjectNode().put("targetId", tab.id))
                        }
                    )
                )
                withTimeout(CLOSE_TARGET_TIMEOUT_MILLIS) { reply.await() }
            }
            val error = frame.get("error")
            if (error != null && !error.isNull) {
                throw ChromeServiceException("Target.closeTarget failed for '${tab.id}': $error")
            }
            return frame.path("result").path("success").asBoolean(false)
        } finally {
            runCatching { transport.close() }
        }
    }

    override fun createDevTools(tab: BrowserTab, config: DevToolsConfig): ChromeDevToolsService {
        return remoteDevTools.computeIfAbsent(tab.id) { createDevTools0(tab, config) }
    }

    override fun close() {
        if (closed.compareAndSet(false, true)) {
            remoteDevTools.values.forEach { runCatching { it.close() } }
            remoteDevTools.clear()
            runCatching { delegate.close() }
                .onFailure { logger.debug("Failed to close the moli CDP service | {}", it.message) }
        }
    }

    private fun createDevTools0(tab: BrowserTab, config: DevToolsConfig): ChromeDevToolsService {
        val browserUrl = delegate.version.webSocketDebuggerUrl
            ?: throw ChromeServiceException("moli reports no browser web socket url")
        val pageUrl = tab.webSocketDebuggerUrl
            ?: throw ChromeServiceException("moli reports no web socket url for tab '${tab.id}'")

        val browserTransport = MoliProtocolBridge.newTransport()
        browserTransport.connect(URI.create(browserUrl))
        val pageTransport = MoliProtocolBridge.newTransport()
        pageTransport.connect(URI.create(pageUrl))

        logger.info("Creating moli CDP session with event repair | tab: {} | page: {}", tab.id, pageUrl)
        return MoliProtocolBridge.newChromeDevTools(
            PayloadAdaptingTransport(browserTransport, MoliCdpEventPatch::patch),
            // Runtime.callFunctionOn must also be repaired on the way out: moli compiles the
            // function in the main realm while `this` may be a frame element (see
            // MoliCdpCommandPatch).
            PayloadAdaptingTransport(pageTransport, MoliCdpEventPatch::patch, MoliCdpCommandPatch::patch),
            config,
        )
    }
}