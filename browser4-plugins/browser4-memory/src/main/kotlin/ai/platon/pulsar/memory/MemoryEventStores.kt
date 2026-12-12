package ai.platon.pulsar.memory

import ai.platon.pulsar.agentic.memory.MemoryEvent
import ai.platon.pulsar.agentic.memory.MemoryEventStore

/**
 * The L0 store as the engine writes it: the live buffer (so in-flight events are
 * queryable before they hit disk) followed by the append-only log.
 */
fun memoryEventStore(eventLog: AgentEventLog, buffer: EventBuffer): MemoryEventStore =
    MemoryEventStore { event: MemoryEvent ->
        buffer.add(event)
        eventLog.append(event)
    }