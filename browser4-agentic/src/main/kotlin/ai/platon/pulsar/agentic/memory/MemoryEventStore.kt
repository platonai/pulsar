package ai.platon.pulsar.agentic.memory

/**
 * Write side of the L0 event log: the live buffer plus the durable append.
 *
 * The engine-side [AgentMemorySink] owns the event schema and the sanitizing
 * boundary; where events actually land (JSONL, rotation, retention) is the
 * provider's business — see the `browser4-memory` plugin.
 */
fun interface MemoryEventStore {

    /** Append one already-sanitized event. Must never throw. */
    fun append(event: MemoryEvent)

    companion object {
        /** Discards everything — the store of [NoopAgentMemory]. */
        val NOOP = MemoryEventStore { }
    }
}