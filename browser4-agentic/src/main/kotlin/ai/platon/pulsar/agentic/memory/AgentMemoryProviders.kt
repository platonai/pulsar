package ai.platon.pulsar.agentic.memory

import java.nio.file.Path
import java.util.ServiceLoader

/**
 * Factory of [AgentMemory] backends.
 *
 * The default implementation lives in the `browser4-memory` plugin
 * (`ai.platon.pulsar.memory.MemoryAgentMemoryProvider`), registered through
 * `META-INF/services` and installed eagerly by the plugin's Spring
 * auto-configuration. Nothing in this module depends on it at compile time:
 * without a provider the engine gets a [NoopAgentMemory].
 */
interface AgentMemoryProvider {

    /** Create the memory facade of one agent (or the shared backend when [scope] has no agentUuid). */
    fun create(
        scope: MemoryScope,
        rootDir: Path = AgentMemory.defaultRootDir(),
        knowledgeDir: Path? = null,
    ): AgentMemory
}

/**
 * Resolution order of [AgentMemoryProvider]:
 *
 * 1. explicitly installed provider (the Spring auto-configuration of the
 *    memory plugin installs it during plugin wiring);
 * 2. `ServiceLoader` over the thread context classloader (non-Spring hosts, and
 *    plugin JARs added to `plugins/`);
 * 3. no provider → [NoopAgentMemory].
 */
object AgentMemoryProviders {

    @Volatile
    private var installed: AgentMemoryProvider? = null

    /** Install the provider (idempotent; the last one wins). */
    fun install(provider: AgentMemoryProvider) {
        installed = provider
    }

    /** Remove the installed provider (tests / shutdown). */
    fun uninstall() {
        installed = null
    }

    /** The provider that will serve [create], or null when none is available. */
    fun current(): AgentMemoryProvider? =
        installed ?: runCatching {
            val loader = Thread.currentThread().contextClassLoader ?: AgentMemoryProviders::class.java.classLoader
            ServiceLoader.load(AgentMemoryProvider::class.java, loader).firstOrNull()
        }.getOrNull()

    /** Create the memory facade, falling back to [NoopAgentMemory]. */
    fun create(
        scope: MemoryScope,
        rootDir: Path = AgentMemory.defaultRootDir(),
        knowledgeDir: Path? = null,
    ): AgentMemory = current()?.create(scope, rootDir, knowledgeDir) ?: NoopAgentMemory(scope)
}

/**
 * Memory facade used when no provider is installed (plugin absent/disabled).
 *
 * Everything succeeds and records nothing: memory must never become a failure
 * point of an agent run.
 */
class NoopAgentMemory(override val scope: MemoryScope) : AgentMemory {

    override val enabled: Boolean = false

    @Volatile
    override var currentTaskId: String? = null

    override val queryService: MemoryQueryService = EmptyMemoryQueryService

    override val sink: AgentMemorySink = AgentMemorySink(MemoryEventStore.NOOP, enabled = false)

    override val recall: MemoryRecallService = MemoryRecallService(queryService, enabled = false, profile = null)

    override val scratchpad: TaskScratchpad = TaskScratchpad()

    override val profile: MemoryProfile = NoopMemoryProfile

    override fun beginTaskScratchpad(taskId: String?) {
        currentTaskId = taskId
    }

    override fun note(key: String, value: String, taskId: String?): String = "Note saved: $key"

    override fun recordTaskDomain(urlCandidate: String?) {}

    override fun applyUserPreferences(text: String?) {}

    override fun scheduleConsolidation(taskId: String) {}
}

/** Query facade of [NoopAgentMemory]: every read is empty. */
object EmptyMemoryQueryService : MemoryQueryService {

    override suspend fun listTasks(scope: MemoryScope, limit: Int): List<TaskRecord> = emptyList()

    override suspend fun listEvents(taskId: String, cursor: Long?, limit: Int): List<MemoryEvent> = emptyList()

    override suspend fun readEvent(taskId: String, seq: Long, before: Int, after: Int): EventWindow =
        EventWindow(taskId, emptyList())

    override suspend fun traceTask(taskId: String): List<MemoryEvent> = emptyList()

    override suspend fun searchEvents(
        query: String,
        filters: SearchFilters,
        cursor: Cursor?,
        limit: Int,
    ): SearchPage = SearchPage(emptyList())

    override suspend fun searchTasks(
        query: String,
        filters: SearchFilters,
        cursor: Cursor?,
        limit: Int,
    ): SearchPage = SearchPage(emptyList())

    override suspend fun forget(taskId: String) {}
}

/** Profile of [NoopAgentMemory]: nothing is persisted. */
object NoopMemoryProfile : MemoryProfile {

    override fun get(key: String): String? = null

    override fun increment(key: String): Long = 0

    override fun applyExplicitPrefs(text: String?) {}

    override fun render(maxChars: Int): String? = null
}