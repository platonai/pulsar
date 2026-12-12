package ai.platon.pulsar.browser.compat.patch.moli

import ai.platon.pulsar.api.model.DevToolsConfig
import ai.platon.pulsar.chrome.ChromeDevToolsService
import ai.platon.pulsar.chrome.Transport
import ai.platon.pulsar.chrome.util.ChromeServiceException

/**
 * Access to the base library's CDP transport implementations for the moli compat layer.
 *
 * Both classes are `internal` in `pulsar-browser`, so this module cannot reference them at
 * compile time: a WebSocket [Transport] has no public factory, and a [ChromeDevToolsService]
 * built over caller-supplied transports has no public constructor. That constructor is the
 * whole point here — it is the only seam that lets the moli payload repair sit between the
 * socket and the event dispatcher.
 *
 * This bridge mirrors the one in the lightpanda plugin and is the single place that reflects
 * on base internals, so a base upgrade that reshapes them fails here (and in
 * [MoliProtocolBridgeTest]) instead of at a random call site.
 */
internal object MoliProtocolBridge {

    private const val TRANSPORT_CLASS = "ai.platon.pulsar.chrome.protocol.transport.KtorTransport"
    private const val DEVTOOLS_CLASS = "ai.platon.pulsar.chrome.protocol.transport.ChromeDevToolsImpl"

    /** A fresh, unconnected WebSocket transport. */
    fun newTransport(): Transport = instantiate(TRANSPORT_CLASS) as Transport

    /**
     * A DevTools session whose browser-level and page-level [Transports][Transport] are
     * supplied by the caller, so the moli compat layer can wrap them.
     */
    fun newChromeDevTools(
        browserTransport: Transport,
        targetTransport: Transport,
        config: DevToolsConfig,
    ): ChromeDevToolsService {
        val type = load(DEVTOOLS_CLASS)
        return try {
            type.getConstructor(Transport::class.java, Transport::class.java, DevToolsConfig::class.java)
                .newInstance(browserTransport, targetTransport, config) as ChromeDevToolsService
        } catch (e: Exception) {
            throw ChromeServiceException(
                "Cannot create a CDP devtools session ($DEVTOOLS_CLASS) over caller-supplied transports; " +
                    "the pulsar-browser bridge is incompatible: ${e.message}", e
            )
        }
    }

    private fun instantiate(className: String): Any = try {
        load(className).getDeclaredConstructor().newInstance()
    } catch (e: Exception) {
        throw ChromeServiceException(
            "Cannot instantiate $className; the pulsar-browser bridge is incompatible: ${e.message}", e
        )
    }

    private fun load(className: String): Class<*> = try {
        Class.forName(className)
    } catch (e: ClassNotFoundException) {
        throw ChromeServiceException(
            "$className is missing from pulsar-browser; the moli CDP transport bridge cannot work", e
        )
    }
}