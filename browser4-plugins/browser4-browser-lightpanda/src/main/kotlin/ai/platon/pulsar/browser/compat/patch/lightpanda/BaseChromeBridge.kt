package ai.platon.pulsar.browser.compat.patch.lightpanda

import ai.platon.pulsar.api.model.DevToolsConfig
import ai.platon.pulsar.chrome.ChromeDevToolsService
import ai.platon.pulsar.chrome.Transport
import ai.platon.pulsar.chrome.util.ChromeServiceException

/**
 * Access to the base library's devtools implementation.
 *
 * `ChromeDevToolsImpl` is `internal` in `pulsar-browser`, so a browser engine plugin cannot
 * reference it at compile time, and there is no public factory that accepts caller-supplied
 * transports. Its bytecode is public, so this bridge reflects on the one constructor
 * lightpanda needs. A base upgrade that renames or reshapes it fails here (and in
 * [BaseChromeBridgeTest]) instead of at a random call site.
 *
 * The WebSocket transport itself is **not** taken from the base library: it is a JDK
 * `java.net.http.WebSocket` inside [LightpandaCdpConnection], which avoids both the
 * `internal` visibility and a coroutine-dispatcher deadlock.
 *
 * The base-library issue asks for a public single-socket transport; once it ships, delete
 * this file and use that API.
 */
internal object BaseChromeBridge {
    private const val DEVTOOLS_CLASS = "ai.platon.pulsar.chrome.protocol.transport.ChromeDevToolsImpl"

    /**
     * A devtools session whose browser-level and page-level [Transports][Transport] are
     * supplied by the caller — that is what lets lightpanda serve both over one socket.
     */
    fun newChromeDevTools(
        browserTransport: Transport,
        targetTransport: Transport,
        config: DevToolsConfig,
    ): ChromeDevToolsService {
        val type = try {
            Class.forName(DEVTOOLS_CLASS)
        } catch (e: ClassNotFoundException) {
            throw ChromeServiceException(
                "$DEVTOOLS_CLASS is missing from pulsar-browser; the lightpanda transport bridge cannot work", e
            )
        }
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
}
