package ai.platon.pulsar.memory.config

import ai.platon.pulsar.agentic.memory.AgentMemory
import ai.platon.pulsar.agentic.memory.AgentMemoryProviders
import ai.platon.pulsar.agentic.tools.ToolMount
import ai.platon.pulsar.memory.DefaultAgentMemory
import ai.platon.pulsar.memory.MemoryToolExecutor
import org.junit.jupiter.api.AfterEach
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.BeforeEach
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import java.nio.file.Path
import java.util.ServiceLoader
import kotlin.test.assertIs

/**
 * Plugin wiring: the auto-configuration must expose `memory.*` tools and install
 * the [ai.platon.pulsar.agentic.memory.AgentMemoryProvider] the engine resolves.
 */
@DisplayName("MemoryAutoConfiguration")
class MemoryAutoConfigurationTest {

    @TempDir
    lateinit var tempDir: Path

    @BeforeEach
    fun setUp() {
        System.setProperty("app.data.dir", tempDir.resolve("data").toString())
        System.setProperty("knowledge.dir", tempDir.resolve("knowledge").toString())
    }

    @AfterEach
    fun tearDown() {
        AgentMemoryProviders.uninstall()
        System.clearProperty("app.data.dir")
        System.clearProperty("knowledge.dir")
        runCatching { tempDir.toFile().deleteRecursively() }
    }

    @Test
    @DisplayName("ToolMount exposes the memory executor and installs the provider")
    fun testToolMount() {
        val config = MemoryAutoConfiguration()
        assertTrue(config is ToolMount, "the plugin must mount tools through ToolMount")

        val executors = config.getToolExecutors()
        assertEquals(1, executors.size)
        assertEquals("memory", executors[0].domain)
        assertIs<MemoryToolExecutor>(executors[0])
        assertNotNull(AgentMemoryProviders.current(), "the provider must be installed for the engine")
    }

    @Test
    @DisplayName("the provider is discoverable through META-INF/services (non-Spring hosts)")
    fun testServiceLoaderDiscovery() {
        val loader = ServiceLoader.load(ai.platon.pulsar.agentic.memory.AgentMemoryProvider::class.java)
        assertEquals(
            "ai.platon.pulsar.memory.MemoryAgentMemoryProvider",
            loader.single().javaClass.name,
        )
    }

    @Test
    @DisplayName("the shared backend is scoped to all agents")
    fun testSharedMemoryIsBackendScoped() {
        val config = MemoryAutoConfiguration()
        val memory: AgentMemory = config.sharedMemory()
        try {
            assertEquals(null, memory.scope.agentUuid)
            assertTrue(memory is DefaultAgentMemory)
        } finally {
            memory.close()
        }
    }
}