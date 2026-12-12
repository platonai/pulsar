package ai.platon.pulsar.browser.compat.patch.lightpanda

import ai.platon.pulsar.api.BrowserId
import ai.platon.pulsar.api.model.BrowserSettings
import ai.platon.pulsar.chrome.PulsarBrowser
import ai.platon.pulsar.common.browser.BrowserType
import ai.platon.pulsar.protocol.browser.resolver.BrowserBinaryResolver
import ai.platon.pulsar.protocol.browser.resolver.BrowserBinaryResolverRegistry
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test
import java.util.ServiceLoader

/** Verifies the Lightpanda resolver jar is discoverable through ServiceLoader. */
class LightpandaServiceLoaderTest {

    @Test
    @DisplayName("ServiceLoader discovers LightpandaBinaryResolver from this jar")
    fun serviceLoaderDiscoversLightpandaResolver() {
        val found = ServiceLoader.load(BrowserBinaryResolver::class.java)
            .filter { it.id == "lightpanda" }.toList()

        assertEquals(1, found.size, "Expected exactly one lightpanda resolver, found: $found")
        assertEquals("lightpanda", found.first().id)
        assertEquals(setOf("lightpanda", "lp", "light-panda", "light panda"), found.first().channelAliases)
        assertTrue(found.first().stealthInjectable)
        assertTrue(!found.first().isChromiumBased, "Lightpanda is not Chromium-based")
    }

    @Test
    @DisplayName("Registry all() includes Lightpanda via ServiceLoader discovery")
    fun registryAllIncludesLightpanda() {
        val lp = BrowserBinaryResolverRegistry.all().firstOrNull { it.id == "lightpanda" }
        assertNotNull(lp, "lightpanda resolver should appear in Registry.all() via ServiceLoader")
        assertTrue(lp is LightpandaBinaryResolver, "Expected LightpandaBinaryResolver, got ${lp!!::class.qualifiedName}")
    }

    @Test
    @DisplayName("connectCdp returns a browser driven over lightpanda's root WebSocket")
    fun connectCdpUsesRootWebSocketTransport() {
        val resolver = LightpandaBinaryResolver()
        val browser = resolver.connectCdp(
            BrowserId(java.nio.file.Files.createTempDirectory("lp-cdp-test"), BrowserType.DEFAULT),
            "127.0.0.1",
            9444,
            BrowserSettings(),
        )

        assertTrue(browser is PulsarBrowser, "Expected PulsarBrowser, got ${browser::class.qualifiedName}")
        assertEquals(9444, browser.port)
        assertEquals("127.0.0.1", browser.host)
        val chrome = (browser as PulsarBrowser).chrome
        assertTrue(
            chrome is LightpandaChromeService,
            "Expected the lightpanda ChromeService, got ${chrome::class.qualifiedName}",
        )
    }
}
