package ai.platon.pulsar.agentic.memory

import ai.platon.pulsar.agentic.tools.builtin.ToolExecutor
import ai.platon.pulsar.common.AppContext
import java.nio.file.Path

/**
 * One tool domain an [AgentMemory] contributes to the engine.
 *
 * The engine registers [executor] globally (once per domain) and binds [target]
 * as the per-agent dispatch receiver, exactly as it does for its own tools. The
 * memory plugin returns the `memory` domain plus any external MCP domains it
 * bridged, so the engine never has to know which implementations exist.
 */
data class AgentMemoryTool(
    val domain: String,
    val executor: ToolExecutor,
    val target: Any,
)

/**
 * Facade of the agent memory system, consumed by the engine
 * ([ai.platon.pulsar.agentic.agents.RobustBrowserAgent]).
 *
 * The contract is provider-agnostic: the L0 storage, the SQLite search index,
 * the L1 knowledge provider, the L2 external MCP bridge and the `memory.*` tools
 * live in the `browser4-memory` plugin (see [AgentMemoryProviders]). The engine
 * only knows this interface, so dropping the plugin degrades memory to
 * [NoopAgentMemory] instead of breaking a run.
 *
 * Design: docs-dev/copilot/robust-browser-agent-memory-system-design.md (§4).
 */
interface AgentMemory : AutoCloseable {

    /** False when memory is disabled or no provider is installed. */
    val enabled: Boolean

    /** Scope this facade reads/writes; a null [MemoryScope.agentUuid] means "all agents". */
    val scope: MemoryScope

    /** The task id of the run currently being observed (set by the engine). */
    var currentTaskId: String?

    /** Unified query facade (exact reads + search). */
    val queryService: MemoryQueryService

    /** Unified write path of the engine observation points. */
    val sink: AgentMemorySink

    /** Run-start recall section renderer. */
    val recall: MemoryRecallService

    /** Working-memory write board rendered as the tail message of every round. */
    val scratchpad: TaskScratchpad

    /** User preference memory. */
    val profile: MemoryProfile

    /**
     * Tool domains this backend wants exposed to the model. Empty when memory is
     * disabled or the implementation contributes no tools.
     */
    val toolContributions: List<AgentMemoryTool> get() = emptyList()

    /**
     * Start the working memory of [taskId]: a NEW task begins with an empty board.
     * A retry of the same task (same id) keeps its notes.
     */
    fun beginTaskScratchpad(taskId: String?)

    /** Write a scratchpad note and record the corresponding memory event. */
    fun note(key: String, value: String, taskId: String? = null): String

    /** Count one visited domain (called by the engine after task start). */
    fun recordTaskDomain(urlCandidate: String?)

    /** Extract explicit user preferences from a completion summary (conservative). */
    fun applyUserPreferences(text: String?)

    /** Schedule the L0 → L1 knowledge deposit for a finished task. */
    fun scheduleConsolidation(taskId: String)

    override fun close() {}

    companion object {
        /** `<APP_DATA>/memory` — the durable home of events + index. */
        fun defaultRootDir(): Path = AppContext.APP_DATA_DIR.resolve("memory")
    }
}