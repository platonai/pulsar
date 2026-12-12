package ai.platon.pulsar.memory

import ai.platon.pulsar.agentic.memory.*

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import org.junit.jupiter.api.AfterEach
import org.junit.jupiter.api.BeforeEach
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import java.nio.file.Path
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * Engine-level two-run closed-loop verification: what an agent run leaves in
 * memory (L0 events + PEM deposit) must make the NEXT run's recall section
 * contain both fact hits (L0) and knowledge (L1) — the design's §11 e2e
 * acceptance at the engine level, without a live LLM/backend.
 */
@DisplayName("AgentMemory two-run closed loop")
class AgentMemoryTwoRunIntegrationTest {

    @TempDir
    lateinit var tempDir: Path

    private lateinit var memory: DefaultAgentMemory
    private lateinit var background: CoroutineScope

    @BeforeEach
    fun setUp() {
        memory = DefaultAgentMemory(MemoryScope(agentUuid = "a1"), rootDir = tempDir, knowledgeDir = tempDir.resolve("knowledge"))
        background = CoroutineScope(Dispatchers.Default + SupervisorJob())
    }

    @AfterEach
    fun tearDown() {
        runCatching { memory.close() }
        runCatching { background.cancel() }
        try { tempDir.toFile().deleteRecursively() } catch (_: Exception) {}
    }

    /** Consolidator wired exactly like AgentMemory does, but with a short delay. */
    private fun quickConsolidator() = MemoryConsolidator(
        memory.knowledgeProvider!!, memory.scope, background, delayMs = 50,
    )

    /**
     * Wait until [condition] holds, up to [timeoutMs].
     *
     * The consolidator sleeps before depositing, so a fixed `delay(300)` is a race:
     * on a loaded machine the deposit legitimately lands later, which made these
     * assertions fail roughly every other run. Polling the state the test actually
     * asserts keeps the failure mode real (knowledge that never arrives still fails)
     * without depending on machine speed.
     */
    private suspend fun awaitTrue(timeoutMs: Long = 10_000, condition: suspend () -> Boolean): Boolean {
        val deadline = System.nanoTime() + timeoutMs * 1_000_000
        while (System.nanoTime() < deadline) {
            if (condition()) return true
            delay(25)
        }
        return condition()
    }

    @Test
    @DisplayName("run1 deposits knowledge; run2 recall fuses L0 facts + L1 knowledge")
    fun testTwoRunClosedLoop() = runBlocking {
        // ── Run 1: the engine's observation points of a successful task ──
        val run1 = "run1"
        memory.currentTaskId = run1
        memory.sink.taskStarted(run1, "a1", "extract the product title from https://example.com/dp/12345", "cli", "https://example.com/dp/12345")
        memory.sink.toolExecuted(run1, "a1", "htmlsnapshot.get", """{"url":"https://example.com/dp/12345"}""", true, "title=Awesome Product", 42)
        memory.sink.toolExecuted(run1, "a1", "tab.extract", """{"instruction":"title"}""", true, "Awesome Product", 15)
        memory.sink.completed(run1, "a1", "extracted product title", listOf("title"), durationMs = 1200)
        // The engine's completion hook schedules the consolidation (short delay).
        quickConsolidator().schedule(run1)

        // 4 events on disk (started / 2 tools / completed) + task list visible.
        assertEquals(4, memory.eventLog.readTask("a1", run1).size)
        assertEquals(1, memory.queryService.listTasks(memory.scope).size)

        // ── Run 2: a NEW task on the same site — recall must fuse L0 + L1 ──
        val recallUrl = "extract the product title from https://example.com/dp/67890"
        assertTrue(
            awaitTrue { memory.recall.recall(recallUrl, memory.scope).contains("[L1]") },
            "the knowledge deposit never reached the recall section",
        )
        val section = memory.recall.recall(recallUrl, memory.scope)
        assertTrue(section.contains("## Memory"), "recall section must be injected on run 2")
        assertTrue(section.contains("[L0]"), "L0 fact hits must be present: $section")
        assertTrue(section.contains("[L1]"), "L1 PEM knowledge must be present: $section")
        assertTrue(section.contains("置信度"), "confidence must be rendered: $section")
        assertTrue(section.contains("example.com"), "domain context must be visible: $section")
    }

    @Test
    @DisplayName("failed runs deposit failure traces with categories (blocker awareness)")
    fun testFailureRunDeposits() = runBlocking {
        val runF = "runF"
        memory.sink.taskStarted(runF, "a1", "extract the product title from https://example.com/dp/77777", "cli", "https://example.com/dp/77777")
        memory.sink.toolExecuted(runF, "a1", "htmlsnapshot.get", """{"url":"https://example.com/dp/77777"}""", false, "[fail] selector not found", 30)
        memory.sink.failed(runF, "a1", "selector #title not found", "SELECTOR_DRIFT", step = 1)
        // The engine's completion hook schedules the consolidation (short delay).
        quickConsolidator().schedule(runF)

        val tasks = memory.queryService.listTasks(memory.scope)
        assertEquals("failure", tasks.first { it.taskId == runF }.outcome)
        // The failure category lands in the PEM trace (visible to later queries).
        assertTrue(
            awaitTrue {
                memory.knowledgeProvider!!.query(
                    "extract the product title", "https://example.com/dp/88888", memory.scope,
                ).hits.isNotEmpty()
            },
            "the failure deposit never became queryable",
        )
        val hits = memory.knowledgeProvider!!.query(
            "extract the product title", "https://example.com/dp/88888", memory.scope,
        )
        assertTrue(hits.hits.isNotEmpty(), "later queries must surface the failure knowledge")
    }

    @Test
    @DisplayName("the scratchpad is scoped to one task: a retry keeps it, a new task starts empty")
    fun testScratchpadIsScopedToOneTask() {
        memory.beginTaskScratchpad("taskA")
        memory.note("selector", ".price", "taskA")
        assertTrue(memory.scratchpad.render()!!.contains("selector: .price"))

        // A retry of the SAME task keeps its working memory.
        memory.beginTaskScratchpad("taskA")
        assertTrue(memory.scratchpad.render()!!.contains("selector: .price"))

        // The user moved on to another job: the next task must not inherit the board,
        // which is re-injected as the LAST message of every round (the strongest slot).
        memory.beginTaskScratchpad("taskB")
        assertNull(memory.scratchpad.render())
    }

    @Test
    @DisplayName("scratchpad notes survive into the tail message and the note event log")
    fun testScratchpadThroughEngine() = runBlocking {
        memory.currentTaskId = "runN"
        memory.sink.taskStarted("runN", "a1", "fill login form on https://example.com/login", "cli", "https://example.com/login")

        // The model calls memory.note through the tool; the engine re-injects
        // the render as the tail message every round.
        memory.note("assumption", "form uses shadow DOM", "runN")
        val tail = memory.scratchpad.render()
        assertTrue(tail!!.contains("assumption: form uses shadow DOM"))

        // The note is also an L0 event (searchable across sessions).
        val page = memory.queryService.searchEvents("shadow DOM", SearchFilters(agentUuid = "a1"))
        assertTrue(page.hits.isNotEmpty(), "notes must be searchable")
    }
}
