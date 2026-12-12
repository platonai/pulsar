package ai.platon.pulsar.agentic.agents

import ai.platon.pulsar.agentic.AgenticSession
import ai.platon.pulsar.agentic.memory.AgentMemory
import ai.platon.pulsar.agentic.memory.AgentMemoryProvider
import ai.platon.pulsar.agentic.memory.AgentMemoryProviders
import ai.platon.pulsar.agentic.memory.AgentMemorySink
import ai.platon.pulsar.agentic.memory.AgentMemoryTool
import ai.platon.pulsar.agentic.memory.EmptyMemoryQueryService
import ai.platon.pulsar.agentic.memory.MemoryEventStore
import ai.platon.pulsar.agentic.memory.MemoryProfile
import ai.platon.pulsar.agentic.memory.MemoryQueryService
import ai.platon.pulsar.agentic.memory.MemoryRecallService
import ai.platon.pulsar.agentic.memory.MemoryScope
import ai.platon.pulsar.agentic.memory.NoopMemoryProfile
import ai.platon.pulsar.agentic.memory.TaskScratchpad
import ai.platon.pulsar.agentic.tools.CustomToolRegistry
import ai.platon.pulsar.agentic.tools.builtin.AbstractToolExecutor
import io.mockk.mockk
import org.junit.jupiter.api.AfterEach
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Tag
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import java.nio.file.Path
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertTrue

/**
 * Engine wiring: touching `agentMemory` must register the tool domains the
 * backend contributes (global executor) and bind its per-agent dispatch target.
 *
 * The backend itself lives in the `browser4-memory` plugin, so this test installs
 * a stub provider: the point here is the engine contract, not the memory
 * implementation (whose tests live in the plugin module).
 */
@DisplayName("RobustBrowserAgent memory wiring")
class RobustBrowserAgentMemoryWiringTest {

    @TempDir
    lateinit var tempDir: Path

    private var registered = false

    @AfterEach
    fun tearDown() {
        AgentMemoryProviders.uninstall()
        // If the test registered the memory domain, leave the JVM-global
        // registry clean for other tests.
        if (registered) CustomToolRegistry.instance.unregister("memory")
    }

    @Test
    @Tag("Slow")
    @DisplayName("agentMemory initialization registers the contributed tools and binds the target")
    fun testAgentMemoryWiring() {
        val session = mockk<AgenticSession>(relaxed = true)
        val agent = TestAgent(session)
        AgentMemoryProviders.install(StubProvider())
        try {
            val memory = agent.agentMemory
            assertEquals(agent.uuid.toString(), memory.scope.agentUuid)

            // Global executor registered for the contributed domain.
            val executor = CustomToolRegistry.instance.get("memory")
            assertNotNull(executor, "the contributed executor must be registered in CustomToolRegistry")
            assertEquals("memory", executor.domain)
            registered = true

            // Per-agent dispatch target bound.
            assertTrue(agent.agentToolManager.hasCustomTarget("memory"))
            assertTrue(agent.agentToolManager.customTargets["memory"] is StubTarget)
        } finally {
            agent.close()
        }
    }

    @Test
    @DisplayName("agentMemory is lazy — untouched agents create nothing")
    fun testAgentMemoryLazy() {
        val session = mockk<AgenticSession>(relaxed = true)
        val agent = TestAgent(session)
        AgentMemoryProviders.uninstall()
        try {
            // Never touch agentMemory; nothing must have been created/registered.
            assertTrue(!agent.isAgentMemoryInitialized)
            assertEquals(null, CustomToolRegistry.instance.get("memory"))
        } finally {
            agent.close()
        }
    }

    private class StubTarget

    private class StubExecutor : AbstractToolExecutor() {
        override val domain: String = "memory"

        override val receiverClass = StubTarget::class

        override suspend fun callFunctionOn(
            domain: String,
            functionName: String,
            args: Map<String, Any?>,
            receiver: Any,
        ): Any? = null
    }

    /**
     * Enabled backend that contributes exactly one domain, so the wiring (and not
     * the storage) is what the assertions observe.
     */
    private class StubMemory(override val scope: MemoryScope) : AgentMemory {
        override val enabled: Boolean = true

        @Volatile
        override var currentTaskId: String? = null

        private val target = StubTarget()

        override val queryService: MemoryQueryService = EmptyMemoryQueryService

        override val sink: AgentMemorySink = AgentMemorySink(MemoryEventStore.NOOP, enabled = false)

        override val recall: MemoryRecallService = MemoryRecallService(queryService, enabled = false)

        override val scratchpad: TaskScratchpad = TaskScratchpad()

        override val profile: MemoryProfile = NoopMemoryProfile

        override val toolContributions: List<AgentMemoryTool> =
            listOf(AgentMemoryTool("memory", StubExecutor(), target))

        override fun beginTaskScratchpad(taskId: String?) {}

        override fun note(key: String, value: String, taskId: String?): String = ""

        override fun recordTaskDomain(urlCandidate: String?) {}

        override fun applyUserPreferences(text: String?) {}

        override fun scheduleConsolidation(taskId: String) {}
    }

    private class StubProvider : AgentMemoryProvider {
        override fun create(scope: MemoryScope, rootDir: Path, knowledgeDir: Path?): AgentMemory =
            StubMemory(scope)
    }

    private class TestAgent(session: AgenticSession) : RobustBrowserAgent(session)
}