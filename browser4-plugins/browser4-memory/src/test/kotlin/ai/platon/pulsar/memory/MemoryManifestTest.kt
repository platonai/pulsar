package ai.platon.pulsar.memory

import ai.platon.pulsar.common.serialize.json.pulsarObjectMapper
import ai.platon.pulsar.skeleton.plugin.Browser4Version
import ai.platon.pulsar.skeleton.plugin.PluginManifest
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test

/**
 * Tests for `META-INF/browser4-plugin.json`: the manifest `plugin list` renders
 * and `PluginManager` reads the mount points from.
 */
class MemoryManifestTest {

    @Test
    @DisplayName("the manifest keeps the plugin identity, dependencies and mount points")
    fun testManifestIdentity() {
        val manifest = classpathManifest()
        assertNotNull(manifest, "the plugin manifest must be on the classpath")

        assertEquals("browser4-memory", manifest!!.name)
        assertEquals(listOf("browser4-skeleton", "browser4-agentic"), manifest.dependsOn)
        assertEquals(
            listOf(
                "ai.platon.pulsar.memory.config.MemoryAutoConfiguration",
                "ai.platon.pulsar.memory.config.MemoryExternalAutoConfiguration",
            ),
            manifest.autoConfigurationClasses,
        )
    }

    @Test
    @DisplayName("the manifest sdkVersion matches the host SDK")
    fun testManifestSdkVersion() {
        val manifest = classpathManifest()
        assertNotNull(manifest, "the plugin manifest must be on the classpath")

        if (!manifest!!.sdkVersion.startsWith("\${")) {
            assertEquals(Browser4Version.version, manifest.sdkVersion)
        }
    }

    private fun classpathManifest(): PluginManifest? =
        MemoryManifestTest::class.java.classLoader.getResourceAsStream("META-INF/browser4-plugin.json")
            ?.use { pulsarObjectMapper().readValue(it, PluginManifest::class.java) }
}