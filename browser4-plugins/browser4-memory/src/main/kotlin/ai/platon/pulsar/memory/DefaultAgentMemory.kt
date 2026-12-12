package ai.platon.pulsar.memory

import ai.platon.pulsar.agentic.memory.AgentMemory
import ai.platon.pulsar.agentic.memory.AgentMemorySink
import ai.platon.pulsar.agentic.memory.AgentMemoryTool
import ai.platon.pulsar.agentic.memory.MemoryConfig
import ai.platon.pulsar.agentic.memory.MemoryEvent
import ai.platon.pulsar.agentic.memory.MemoryEventStore
import ai.platon.pulsar.agentic.memory.MemoryKnowledgeProvider
import ai.platon.pulsar.agentic.memory.MemoryQueryIndex
import ai.platon.pulsar.agentic.memory.MemoryQueryService
import ai.platon.pulsar.agentic.memory.MemoryRecallService
import ai.platon.pulsar.agentic.memory.MemoryScope
import ai.platon.pulsar.agentic.memory.TaskScratchpad
import ai.platon.pulsar.common.getLogger
import ai.platon.pulsar.memory.external.ExternalMemoryConfig
import ai.platon.pulsar.memory.external.MemoryExternalBridge
import ai.platon.pulsar.memory.external.MemoryExternalToolExecutor
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import java.nio.file.Path

/**
 * Default [AgentMemory] backend of the `browser4-memory` plugin.
 *
 * - [sink] — unified write path (engine observation points);
 * - [queryService] — exact reads + search (live-preferred, SQLite FTS index);
 * - [scratchpad] — working-memory write board;
 * - [recall] — run-start injection section (L0 facts + L1 knowledge);
 * - [knowledgeProvider] / [consolidator] — L1 PEM fusion (M3);
 * - [externalBridge] — L2 external memory MCP bridge (M4, default off).
 *
 * Design: docs-dev/copilot/robust-browser-agent-memory-system-design.md (§4).
 */
open class DefaultAgentMemory(
    override val scope: MemoryScope,
    rootDir: Path = AgentMemory.defaultRootDir(),
    enabled: Boolean = MemoryConfig.enabled,
    /** PEM knowledge store root; defaults to the PEM `knowledge.dir` convention. */
    knowledgeDir: Path? = null,
) : AgentMemory {

    private val logger = getLogger(DefaultAgentMemory::class)
    private val memoryJob = SupervisorJob()
    private val memoryScope = CoroutineScope(Dispatchers.Default + memoryJob)

    override val enabled: Boolean = enabled

    val eventLog: AgentEventLog = AgentEventLog(rootDir, MemoryConfig.logTtlDays)
    val buffer: EventBuffer = EventBuffer(MemoryConfig.bufferSize)

    /** Live buffer first, then the append-only log — both sides of the L0 store. */
    private val eventStore: MemoryEventStore = memoryEventStore(eventLog, buffer)

    /**
     * Derived FTS search index (M2, SQLite FTS5). Disposable and lazily
     * aligned: a missing/corrupt index only degrades search. Creation failures
     * never propagate — memory must not break the agent.
     */
    val queryIndex: MemoryQueryIndex? = if (enabled && MemoryConfig.indexEnabled) {
        runCatching {
            val name = scope.agentUuid?.let { "memory-index-$it.sqlite" } ?: "memory-index.sqlite"
            SqliteMemoryQueryIndex(rootDir.resolve(name), eventLog, agentUuid = scope.agentUuid)
        }.onFailure {
            logger.warn("memory.index.init failed, search degraded to log scan: {}", it.message)
        }.getOrNull()
    } else null

    override val queryService: MemoryQueryService =
        DefaultMemoryQueryService(eventLog, buffer, enabled, index = queryIndex)

    /** [knowledgeDir] parameter, then the `knowledge.dir` system property, else null. */
    private val resolvedKnowledgeDir: Path? = knowledgeDir
        ?: System.getProperty("knowledge.dir")?.takeIf { it.isNotBlank() }?.let { Path.of(it) }

    /** L1 knowledge layer (PEM), created when consolidation is enabled (M3). */
    val knowledgeProvider: MemoryKnowledgeProvider? = if (enabled && MemoryConfig.consolidationEnabled) {
        runCatching {
            PemKnowledgeProvider(
                // Explicit param wins; otherwise honor the PEM `knowledge.dir`
                // system property (engine-side memory must not fall back to a
                // cwd-relative "knowledge" when the property is configured);
                // last resort keeps the PEM default (relative "knowledge").
                knowledgeStore = (resolvedKnowledgeDir?.let { ai.platon.pulsar.agentic.tools.experience.KnowledgeStore(it) }
                    ?: ai.platon.pulsar.agentic.tools.experience.KnowledgeStore())
                    .apply { initializeStore() },
                queryService = queryService,
            )
        }.onFailure {
            logger.warn("memory.pem.init failed, knowledge layer disabled: {}", it.message)
        }.getOrNull()
    } else null

    /** Background L0→L1 consolidator; schedules deposits after task completion. */
    val consolidator: MemoryConsolidator? = knowledgeProvider?.let {
        MemoryConsolidator(it, scope, memoryScope)
    }

    /**
     * L2 external memory MCP bridge (M4; default off). Connects asynchronously
     * on creation; the engine registers its discovered tools through
     * [toolContributions].
     */
    val externalBridge: MemoryExternalBridge? =
        if (enabled && MemoryConfig.externalEnabled) {
            runCatching {
                MemoryExternalBridge(ExternalMemoryConfig.fromSystem(), memoryScope)
            }.onFailure {
                logger.warn("memory.external.init failed, L2 bridge disabled: {}", it.message)
            }.getOrNull()
        } else null

    override val scratchpad: TaskScratchpad = TaskScratchpad()

    override val sink: AgentMemorySink = AgentMemorySink(eventStore, enabled)

    /** User preference memory (design §9): explicit preferences + visited domains. */
    override val profile: AgentProfile = AgentProfile(rootDir, principal = scope.agentUuid ?: "default")

    override val recall: MemoryRecallService =
        MemoryRecallService(queryService, knowledgeProvider = knowledgeProvider, profile = profile)

    /** The task id of the run currently being observed (set by the engine). */
    @Volatile
    override var currentTaskId: String? = null

    /**
     * Tool domains this backend exposes to the model.
     *
     * Built lazily: the external bridge waits (bounded) for its discovery
     * handshake, and the engine only reads this when a run starts.
     */
    override val toolContributions: List<AgentMemoryTool> by lazy {
        if (!enabled) {
            emptyList()
        } else {
            val contributions = mutableListOf<AgentMemoryTool>()
            // memory.* tools: the executor is stateless; the target carries this backend,
            // and the fallback keeps MCP-level dispatch (no per-agent receiver) working
            // even when this instance is the one registered in CustomToolRegistry.
            contributions += AgentMemoryTool(
                "memory",
                MemoryToolExecutor(fallbackMemory = this),
                MemoryToolTarget(this),
            )
            externalBridge?.let { bridge ->
                val external = ExternalMemoryConfig.fromSystem()
                runBlocking { bridge.awaitConnected(external.connectTimeoutMs) }
                val executor = MemoryExternalToolExecutor(bridge, external.toolPrefix)
                if (executor.getToolSpecs().isNotEmpty()) {
                    contributions += AgentMemoryTool(external.toolPrefix, executor, bridge)
                } else {
                    logger.warn(
                        "External memory bridge connected with no tools; registration skipped"
                    )
                }
            }
            contributions
        }
    }

    /**
     * The task whose working-memory board [scratchpad] currently holds.
     *
     * A note ("the price selector is .price", "todo: verify #qty") is working memory of
     * the task that wrote it, but this agent — and therefore its scratchpad — is shared
     * by every task of a session. Without a per-task reset the notes of task N were
     * re-injected as the tail message of every round of task N+1 (the strongest position
     * in the prompt), even when the user had moved on to an unrelated job.
     */
    @Volatile
    private var scratchpadTaskId: String? = null

    /**
     * Start the working memory of [taskId]: a NEW task begins with an empty board.
     *
     * A retry of the same task (same id) keeps its notes — it is the same job.
     */
    @Synchronized
    override fun beginTaskScratchpad(taskId: String?) {
        if (taskId != null && taskId != scratchpadTaskId) {
            scratchpad.clear()
            scratchpadTaskId = taskId
        }
    }

    /** Write a scratchpad note and record a NoteWritten event. */
    override fun note(key: String, value: String, taskId: String?): String {
        val result = scratchpad.note(key, value)
        val agentUuid = scope.agentUuid ?: "default"
        sink.noteWritten(taskId ?: currentTaskId ?: "unknown", agentUuid, key, value)
        return result
    }

    /**
     * Rolling hygiene on construction (engine-side counterpart of the Spring
     * shared backend's boot archive): move expired raw event files to
     * `.archive` so per-agent logs never grow without bound. Best-effort.
     */
    init {
        if (enabled) {
            runCatching { eventLog.archiveExpired() }
                .onFailure { logger.warn("memory.event.archive failed: {}", it.message) }
        }
    }

    /** Count one visited domain (called by the engine after task start). */
    override fun recordTaskDomain(urlCandidate: String?) {
        val domain = AgentProfile.extractDomain(urlCandidate) ?: return
        profile.increment("domain_count:$domain")
    }

    /** Extract explicit user preferences from a completion summary (conservative). */
    override fun applyUserPreferences(text: String?) {
        profile.applyExplicitPrefs(text)
    }

    /** Schedule the L0→L1 knowledge deposit of a finished task. */
    override fun scheduleConsolidation(taskId: String) {
        consolidator?.schedule(taskId)
    }

    override fun close() {
        runCatching { queryIndex?.close() }
            .onFailure { logger.warn("memory.index.close failed: {}", it.message) }
        runCatching { externalBridge?.close() }
        runCatching { memoryScope.cancel() }
    }
}