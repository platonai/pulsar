package ai.platon.pulsar.browser.compat.patch.lightpanda

import ai.platon.pulsar.api.model.DevToolsConfig
import ai.platon.pulsar.chrome.invoke
import ai.platon.pulsar.protocol.browser.attach.CdpBrowserConnectorRegistry
import kotlinx.coroutines.runBlocking
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assumptions.assumeTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test
import java.net.URI

/**
 * Opt-in end-to-end check against a real lightpanda server.
 *
 * Run with:
 * ```
 * lightpanda serve --host 0.0.0.0 --port 9405 &
 * ./mvnw test -pl browser4-plugins/browser4-browser-lightpanda \
 *     -Dtest=LightpandaLiveConnectTest -Dlightpanda.cdp.url=ws://127.0.0.1:9405/
 * ```
 *
 * Without `-Dlightpanda.cdp.url` the test is skipped: lightpanda has no Windows build, so CI
 * cannot provide a server.
 */
class LightpandaLiveConnectTest {

    @Test
    @DisplayName("drives lightpanda over its root CDP socket (session transport, no page socket)")
    fun navigatesOverRootSocket() {
        val url = System.getProperty("lightpanda.cdp.url")
        assumeTrue(!url.isNullOrBlank(), "Set -Dlightpanda.cdp.url to run the lightpanda live test")

        val uri = URI.create(url)
        val service = LightpandaChromeService(uri.host, uri.port, url)
        try {
            val tab = service.createTab("about:blank")
            assertNotNull(tab.id, "Target.createTarget must return a target id")

            val devTools = service.createDevTools(tab, DevToolsConfig())

            val title = runBlocking {
                // Page.navigate returns an object, Runtime.evaluate returns {result: {value: ...}}
                devTools.invoke<Map<String, Any?>>(
                    "Page.navigate", mapOf("url" to "https://example.com"),
                )
                val evaluation = devTools.invoke<Map<String, Any?>>(
                    "Runtime.evaluate",
                    mapOf("expression" to "document.title", "returnByValue" to true),
                )
                (evaluation?.get("result") as? Map<*, *>)?.get("value") as? String
            }
            assertEquals("Example Domain", title)
        } finally {
            service.close()
        }
    }

    @Test
    @DisplayName("keeps several lightpanda tabs alive although every connection reuses FID-0000000001")
    fun keepsMultipleTabsDistinct() {
        val url = System.getProperty("lightpanda.cdp.url")
        assumeTrue(!url.isNullOrBlank(), "Set -Dlightpanda.cdp.url to run the lightpanda live test")

        val uri = URI.create(url)
        val service = LightpandaChromeService(uri.host, uri.port, url)
        try {
            // lightpanda restarts target ids per connection, so the service must key tabs by
            // its own id or the second tab silently replaces (and leaks) the first.
            val first = service.createTab("about:blank")
            val second = service.createTab("about:blank")

            val tabs = service.listTabs()
            assertEquals(2, tabs.size, "both tabs must survive: ${tabs.map { it.id }}")
            assertEquals(2, tabs.map { it.id }.distinct().size, "tab ids must be unique")

            val firstTitle = runBlocking {
                val devTools = service.createDevTools(first, DevToolsConfig())
                devTools.invoke<Map<String, Any?>>("Page.navigate", mapOf("url" to "https://example.com"))
                devTools.invoke<Map<String, Any?>>(
                    "Runtime.evaluate",
                    mapOf("expression" to "document.title", "returnByValue" to true),
                ).let { (it?.get("result") as? Map<*, *>)?.get("value") as? String }
            }
            assertEquals("Example Domain", firstTitle)
        } finally {
            service.close()
        }
    }

    @Test
    @DisplayName("the connector registry claims a live lightpanda root socket")
    fun registryClaimsLiveLightpanda() {
        val url = System.getProperty("lightpanda.cdp.url")
        assumeTrue(!url.isNullOrBlank(), "Set -Dlightpanda.cdp.url to run the lightpanda live test")

        // The connector proves the identity over the wire: only a live lightpanda is claimed,
        // so `attach --cdp <root ws>` can be routed to it without touching Chromium endpoints.
        CdpBrowserConnectorRegistry.resetForTest()
        val connector = CdpBrowserConnectorRegistry.find(url)
        assertNotNull(connector, "A live lightpanda root socket must be claimed: $url")
        assertEquals("lightpanda", connector?.id)
    }
}
