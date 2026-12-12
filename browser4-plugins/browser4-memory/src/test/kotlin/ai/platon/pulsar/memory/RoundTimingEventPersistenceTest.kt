package ai.platon.pulsar.memory

import ai.platon.pulsar.agentic.memory.AgentMemorySink
import ai.platon.pulsar.agentic.memory.RoundTimed
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Tag
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import java.nio.file.Path

/**
 * P0-0 round timing through the memory store: the engine writes a
 * `round_timing` event and the plugin's L0 log keeps it readable.
 */
@Tag("Fast")
@DisplayName("Round timing memory event persistence")
class RoundTimingEventPersistenceTest {

    @Test
    @DisplayName("AgentMemorySink.roundTimed appends a readable round_timing event")
    fun sinkPersistsRoundTiming(@TempDir tmp: Path) {
        val log = AgentEventLog(tmp)
        val sink = AgentMemorySink(memoryEventStore(log, EventBuffer(64)), enabled = true)

        sink.taskStarted("task-9", "agent-9", "do something", "cli-agent")
        sink.roundTimed("task-9", "agent-9", round = 1, calls = 3, modelMs = 500, toolsMs = 120, callbacksMs = 30)

        val events = log.readTask("agent-9", "task-9")
        val timing = events.filterIsInstance<RoundTimed>().singleOrNull()
        assertNotNull(timing, "expected one round_timing event, got: ${events.map { it::class.simpleName }}")
        assertEquals(3, timing!!.calls)
        assertEquals(650, timing.totalMs)
    }
}