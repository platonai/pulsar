package ai.platon.pulsar.rest.api.controller

import ai.platon.pulsar.browser.privacy.PrivacyManager
import ai.platon.pulsar.common.config.CapabilityTypes
import ai.platon.pulsar.common.config.MutableConfig
import ai.platon.pulsar.protocol.browser.driver.WebDriverPoolManager
import ai.platon.pulsar.skeleton.session.PulsarSession
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test
import org.mockito.Mockito
import org.springframework.core.env.Environment

/**
 * Tests for the read-only configuration view of [SystemController].
 *
 * The endpoint backs the "read-only configuration" block of `config.html`: values that
 * describe the running process and cannot be overridden at runtime, unlike the keys of
 * `/api/config`.
 */
class SystemControllerTest {

    @Test
    @DisplayName("read-only config reports the process defaults")
    fun readOnlyConfigReportsProcessDefaults() {
        val configuration = MutableConfig().apply {
            set(CapabilityTypes.BROWSER_DISPLAY_MODE, "HEADLESS")
            set(CapabilityTypes.BROWSER_PROFILE_MODE, "TEMPORARY")
        }
        val controller = controller(configuration, "local.server.port" to "18182")

        val items = readOnlyItems(controller)
        assertEquals("18182", items["server.port"])
        assertEquals("HEADLESS", items["browser.display.mode"])
        assertEquals("TEMPORARY", items["browser.profile.mode"])
        assertFalse(items["data.dir"].isNullOrEmpty(), "the data directory is always resolvable")
        assertFalse(items["java.version"].isNullOrEmpty(), "the JVM version is always present")
        assertFalse(items["os"].isNullOrEmpty(), "the OS description is always present")
        assertFalse(items["browser.channels"].isNullOrEmpty(), "the resolver registry always reports channels")
        assertFalse(
            items["browser.behavior.stealth.provider"].isNullOrEmpty(),
            "the effective stealth provider is always resolved"
        )
        assertFalse(
            items["browser.behavior.humanization.provider"].isNullOrEmpty(),
            "the effective humanizer is always resolved"
        )
        assertEquals(
            listOf("service", "browser", "agent", "storage", "runtime"),
            readOnlyEntries(controller).map { it["group"] }.distinct()
        )
    }

    @Test
    @DisplayName("read-only config falls back to the configured port")
    fun readOnlyConfigFallsBackToConfiguredPort() {
        val controller = controller(MutableConfig(), "server.port" to "8182")

        val items = readOnlyItems(controller)
        assertEquals("8182", items["server.port"])
    }

    private fun controller(configuration: MutableConfig, port: Pair<String, String>): SystemController {
        val session = Mockito.mock(PulsarSession::class.java)
        Mockito.`when`(session.configuration).thenReturn(configuration)
        val environment = Mockito.mock(Environment::class.java)
        Mockito.`when`(environment.getProperty(port.first)).thenReturn(port.second)
        return SystemController(
            session,
            Mockito.mock(WebDriverPoolManager::class.java),
            Mockito.mock(PrivacyManager::class.java),
            environment,
        )
    }

    @Suppress("UNCHECKED_CAST")
    private fun readOnlyEntries(controller: SystemController): List<Map<String, String>> =
        controller.config()["items"] as List<Map<String, String>>

    private fun readOnlyItems(controller: SystemController): Map<String, String> =
        readOnlyEntries(controller).associate { it["key"]!! to it["value"]!! }
}
