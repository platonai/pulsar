package ai.platon.pulsar.browser.compat.patch.lightpanda

import ai.platon.pulsar.api.BrowserId
import ai.platon.pulsar.api.model.BrowserSettings
import ai.platon.pulsar.protocol.browser.attach.CdpBrowserConnectorRegistry
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test

/**
 * `attach --cdp <root ws>` uses [LightpandaCdpConnector]: the base transport cannot drive a
 * single-socket endpoint, so the connector must claim it and build its own ChromeService.
 *
 * Claiming is gated on the endpoint *proving* it is lightpanda — a Chromium endpoint can have
 * the very same URL shape, and it must keep the default transport.
 */
class LightpandaCdpConnectorTest {

    private fun connectorClaiming(isLightpanda: Boolean) = LightpandaCdpConnector { isLightpanda }

    private val lightpanda = connectorClaiming(true)
    private val chromium = connectorClaiming(false)

    @Test
    @DisplayName("connector claims bare root sockets and leaves devtools paths alone")
    fun supportsOnlyRootSockets() {
        assertTrue(lightpanda.supports("ws://127.0.0.1:9405/"))
        assertTrue(lightpanda.supports("ws://127.0.0.1:9405"))
        assertTrue(lightpanda.supports("wss://example.com"))

        // Chromium's browser/page sockets keep the default transport.
        assertFalse(lightpanda.supports("ws://127.0.0.1:9222/devtools/browser/abc"))
        assertFalse(lightpanda.supports("ws://127.0.0.1:9222/devtools/page/ABC"))
        assertFalse(lightpanda.supports("http://127.0.0.1:9222"))
        assertFalse(lightpanda.supports("not a url"))
    }

    @Test
    @DisplayName("connector refuses a root socket that is not lightpanda")
    fun refusesNonLightpandaEndpoint() {
        // The shape is the same for a Chromium root URL, so identity is what decides.
        assertTrue(chromium.supports("ws://127.0.0.1:9222/"), "shape matches — this is why verify exists")
        assertFalse(
            chromium.verify("ws://127.0.0.1:9222/"),
            "A Chromium endpoint must keep the default transport, never be driven by this patch",
        )
        assertTrue(lightpanda.verify("ws://127.0.0.1:9405/"))
    }

    @Test
    @DisplayName("the identity probe reads /json/version instead of the disguised Browser.getVersion")
    fun identityProbeRequiresLightpandaHttpMarker() {
        // Nothing listens on this port: no marker, no claim.
        assertFalse(claimsLightpandaEndpoint("ws://127.0.0.1:1/", timeoutMillis = 500))
    }

    @Test
    @DisplayName("connect builds a PulsarBrowser driven by the lightpanda ChromeService")
    fun connectBuildsLightpandaBrowser() {
        val pulsarBrowser = lightpanda.connect(
            "ws://127.0.0.1:9405/",
            BrowserId.external("lightpanda-attach-test"),
            BrowserSettings(),
        )

        assertEquals(9405, pulsarBrowser.port)
        assertEquals("127.0.0.1", pulsarBrowser.host)
        assertTrue(
            pulsarBrowser.chrome is LightpandaChromeService,
            "Expected LightpandaChromeService, got ${pulsarBrowser.chrome::class.qualifiedName}",
        )
    }

    @Test
    @DisplayName("the registry claims nothing when no lightpanda answers the endpoint")
    fun registryClaimsOnlyLiveLightpanda() {
        CdpBrowserConnectorRegistry.resetForTest()

        assertNull(
            CdpBrowserConnectorRegistry.find("ws://127.0.0.1:9222/devtools/browser/abc"),
            "Chromium browser sockets must keep the default transport",
        )
        assertNull(
            CdpBrowserConnectorRegistry.find("ws://127.0.0.1:9405/"),
            "A dead root socket must not be claimed — the identity probe has to fail",
        )
    }
}
