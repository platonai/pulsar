package ai.platon.pulsar.agentic.tools.advanced.agent

import ai.platon.browser4.common.B4Constants.PAGE_STATUS_UNKNOWN
import ai.platon.browser4.common.DataDirResolver
import ai.platon.pulsar.agentic.AgenticSession
import ai.platon.pulsar.agentic.PerceptiveAgent
import ai.platon.pulsar.agentic.agents.AgentRunEvent
import ai.platon.pulsar.agentic.agents.BasicBrowserAgent
import ai.platon.pulsar.agentic.agents.PendingGoalAmendment
import ai.platon.pulsar.agentic.agents.PendingUserMessage
import ai.platon.pulsar.agentic.agents.RobustBrowserAgent
import ai.platon.pulsar.agentic.agents.RunPhase
import ai.platon.pulsar.agentic.agents.RunPhaseClock
import ai.platon.pulsar.agentic.common.AgentPaths
import ai.platon.pulsar.agentic.event.AgentEventBus
import ai.platon.pulsar.agentic.event.detail.DefaultServerSideAgentEventHandlers
import ai.platon.pulsar.agentic.inference.InferenceEngine
import ai.platon.pulsar.agentic.model.AgentHistory
import ai.platon.pulsar.agentic.tools.PendingQuestion
import ai.platon.pulsar.agentic.tools.UserQuestionEvent
import ai.platon.pulsar.agentic.tools.UserQuestionEventType
import ai.platon.pulsar.agentic.tools.UserQuestions
import ai.platon.pulsar.agentic.tools.advanced.agent.skillsummary.SkillSummarizer
import ai.platon.pulsar.agentic.tools.advanced.agent.skillsummary.SkillSummaryConfig
import ai.platon.pulsar.agentic.tools.advanced.common.JsonlPersistence
import ai.platon.pulsar.agentic.context.ChannelRunToken
import ai.platon.pulsar.agentic.tools.builtin.ChannelSelection
import ai.platon.pulsar.api.AbstractWebDriver
import ai.platon.pulsar.api.Browser
import ai.platon.pulsar.coding.AccessDecision
import ai.platon.pulsar.coding.AccessPreset
import ai.platon.pulsar.coding.AccessApprovalEvent
import ai.platon.pulsar.coding.AgentAccessPolicy
import ai.platon.pulsar.coding.CodingWorkspace
import ai.platon.pulsar.coding.IsolationGate
import ai.platon.pulsar.coding.MavenBuildSupport
import ai.platon.pulsar.coding.RepoLock
import ai.platon.pulsar.coding.SessionWorktree
import ai.platon.pulsar.coding.ShadowBoot
import ai.platon.pulsar.coding.WorkspaceIsolation
import ai.platon.pulsar.coding.WorkspaceManifestStore
import ai.platon.pulsar.coding.WorktreeRetention
import ai.platon.pulsar.common.ResourceStatus
import ai.platon.pulsar.common.getLogger
import ai.platon.pulsar.common.serialize.json.pulsarObjectMapper
import com.github.benmanes.caffeine.cache.Cache
import com.github.benmanes.caffeine.cache.Caffeine
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import java.io.Closeable
import java.nio.file.Files
import java.nio.file.Path
import java.time.Duration
import java.time.Instant
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.ConcurrentLinkedQueue
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

open class StatefulAgentRunner(
    val session: AgenticSession,
    /**
     * Optional dispatcher the agent run itself is confined to. Waiting for the
     * [runMutex] happens on [taskScope] regardless — a queued task does not
     * occupy one of the bounded dispatcher's slots, only the actually RUNNING
     * task does.
     */
    private val runDispatcher: CoroutineDispatcher? = null,
    /**
     * The transport session id this runner serves (`command.run`'s `sessionId`):
     * the CLI's `-s <name>`, the attached browser's session, or the interactive
     * session's own id.
     *
     * It is the key the cross-task conversation is persisted under, so a backend
     * restart does not silently wipe the context of a live session. `null` keeps the
     * conversation in memory only, and so does the backend's anonymous DEFAULT pool
     * (no durable home: [SessionConversationStore.open] returns `null` for it).
     */
    private val contextKey: String? = null,
) : Closeable {
    private val logger = getLogger(StatefulAgentRunner::class)

    /**
     * Size-bounded, time-expiring cache of agent task statuses.
     *
     * - Entries live at most 2 hours after their last write. An in-progress task
     *   now refreshes its entry on every progress event ([persistProgress]), so a
     *   run longer than the TTL is no longer evicted while it is still running.
     * - At most [STATUS_CACHE_SIZE] entries; Window TinyLFU eviction beyond that.
     *   The previous 100 was too small for a long-lived server: a single coding
     *   session submitted more than twenty tasks in an hour, so an older
     *   still-running task could be evicted and `agent status` answered
     *   "no such task" mid-run.
     * - Persisted to JSONL so task statuses survive restarts.
     *
     * Note: the cache's `expireAfterWrite` clock starts at `create()` (the single
     * cache write), while restore/compaction TTLs are measured from
     * [AgentTaskStatus.finishTime] — see [compactPersistence] and [restoreFromDisk]
     * for the on-disk TTL handling.
     * */
    private val statusCache: Cache<String, AgentTaskStatus> = Caffeine.newBuilder()
        .maximumSize(STATUS_CACHE_SIZE)
        .expireAfterWrite(2, TimeUnit.HOURS)
        .recordStats()
        .build()

    /**
     * Serializes agent task execution for this session. The companion agent and its
     * AgentStateManager are shared session resources — concurrent tasks would interleave
     * their contexts and histories, so only one run may be active at a time. Tasks
     * submitted while another is running are queued here.
     */
    private val runMutex = Mutex()

    private val taskSupervisor = SupervisorJob()

    /**
     * Scope for agent task execution jobs. Cancelling the job of a task stops
     * its agent loop (see [cancel]). Cancelling this scope in [close] stops all
     * of them — otherwise tasks kept running against a closed runner (and a
     * possibly closed session) after a rebuild.
     */
    private val taskScope = CoroutineScope(
        Dispatchers.IO + taskSupervisor + CoroutineName("agent-tasks")
    )

    /** Currently queued/running task jobs by task id (for [cancel]). */
    private val runningJobs = ConcurrentHashMap<String, Job>()

    /**
     * Bounded per-task step logs: what the task actually DID, as opposed to
     * [statusCache]'s coarse `processState`.
     *
     * Served by `GET /api/commands/{id}/events` (the CLI's `agent run --follow`
     * and the interactive `agent run -i` REPL). In memory only — the JSONL row
     * set is a task registry, and persisting a thousand events per task would
     * dwarf it. A task evicted from this cache still answers `agent status` /
     * `agent result`; its live event tail is simply gone.
     */
    private val eventLogs: Cache<String, AgentTaskEventLog> = Caffeine.newBuilder()
        .maximumSize(EVENT_LOG_CACHE_SIZE)
        .expireAfterAccess(EVENT_LOG_TTL_MINUTES, TimeUnit.MINUTES)
        .build()

    /**
     * Write-behind persistence of the step logs: what makes a task's PROCESS survive a backend
     * restart instead of dying with the in-memory ring.
     *
     * It cannot change what a run does — appends are queued and written by one daemon thread,
     * the queue drops lines rather than blocking a run, and every failure is logged at debug —
     * so a slow or full disk costs history, never work (issue #652 §4).
     */
    private val eventStore: AgentTaskEventStore = AgentTaskEventStore(agentEventDir())

    /**
     * Steering messages the interactive session typed while its task runs,
     * keyed by task id. Drained at every model round-trip by
     * [RobustBrowserAgent.steeringSource] and removed when the task ends.
     *
     * Each entry carries the correlation id the client was told when the line was
     * accepted, so the delivered `steer` step can prove which message it is
     * (issue #652, P1-5).
     *
     * Only messages for a *live* task are accepted ([enqueueInput]); a task id
     * that already finished is rejected so a stale terminal id cannot grow the
     * map forever.
     */
    private val pendingInputs = ConcurrentHashMap<String, ConcurrentLinkedQueue<PendingUserMessage>>()

    /**
     * Follow-up messages queued for a running task, keyed by task id.
     *
     * Unlike [pendingInputs] (steering: injected at the next model round-trip, mid-run),
     * a follow-up is delivered when the agent would otherwise STOP — the model answered
     * in plain text and the loop was about to return. It is appended as a real user
     * message to the same conversation and the loop continues, so it neither interrupts
     * the running step nor becomes a second task (pi's `followUp` queue).
     *
     * A follow-up that arrives after the task really ended can no longer be delivered;
     * [drainUndeliveredSteering] reports it and keeps it for the next task.
     */
    private val pendingFollowUps = ConcurrentHashMap<String, ConcurrentLinkedQueue<PendingUserMessage>>()

    /**
     * Operator goal changes queued for a running task, keyed by task id.
     *
     * The **only** way a running task's goal can move (`command.goal`,
     * `/goal <text>`). The model cannot reach this queue; neither can any tool. Drained
     * at the run's round boundary by
     * [RobustBrowserAgent.goalAmendmentSource], and removed when the task ends.
     *
     * A one-shot `agent run` simply never receives one, which is why its goal is stable
     * for the whole run — not a policy gate, just the absence of an operator.
     */
    private val pendingGoalAmendments = ConcurrentHashMap<String, ConcurrentLinkedQueue<PendingGoalAmendment>>()

    /** Guards [pendingInputs] so an enqueue can never race a drain (see [enqueueInput]). */
    private val inputLock = Any()

    /**
     * The session's cross-task conversation: a compacted record of the tasks this
     * runner already finished, prepended to the next task's instruction.
     *
     * Every task used to start from zero, so a session of ten related tasks had the
     * user restating the same background ten times. This is the memory that fixes
     * it; [SessionConversation] also owns its budget-driven compression, which is
     * what keeps a long session's prompt from growing without bound.
     *
     * `null` when `browser4.agent.session.contextEnabled=false`.
     */
    private val conversation: SessionConversation? =
        runCatching { SessionConversation.fromConf(session.sessionConfig, contextKey) }
            .onFailure { logger.warn("session conversation disabled: {}", it.message) }
            .getOrNull()

    /**
     * Shared per process: all runners write the same global JSONL file, so they
     * must share ONE persistence instance — separate instances would interleave
     * unsynchronized appends and each compaction would drop the other runners'
     * rows when clearing the common file.
     */
    internal val persistence: JsonlPersistence<AgentTaskStatus> = sharedAgentPersistence()

    /** Dedicated dispatcher for cleanup operations. */
    private val cleanupDispatcher = Dispatchers.IO.limitedParallelism(2)

    private val cleanupScope = CoroutineScope(
        cleanupDispatcher + SupervisorJob() + CoroutineName("agent-cleanup")
    )

    /** How long to keep terminal tasks before compacting them out of the JSONL file. */
    @Volatile
    var taskTtlMinutes: Int = 120

    /** Wall-clock time of the last in-progress snapshot (see [persistProgress]). */
    @Volatile
    private var lastProgressPersistedAt = 0L

    init {
        liveInstances.add(this)
        restoreFromDisk()
        // Periodically compact the JSONL file so evicted entries don't accumulate forever.
        cleanupScope.launch {
            while (isActive) {
                delay(5 * 60 * 1000L) // every 5 minutes
                compactPersistence()
            }
        }
    }

    /**
     * Entries whose finish (or creation for non-terminal rows) is this long ago are
     * eligible for compaction.
     */
    private fun ttlCutoff(): Instant = Instant.now().minusSeconds(taskTtlMinutes * 60L)

    fun restoreFromDisk() {
        val ttlCutoff = ttlCutoff()
        val terminalState = TERMINAL_PROCESS_STATE

        // Fold the append-only file down to ONE row per task *before* writing any
        // correction. The previous streaming version appended an "interrupted" row the
        // first time it met a non-terminal row — the submit-time `created` row — and that
        // correction became the LAST row for the id, shadowing the real terminal row on
        // every later read. `agent run --resume` then saw no `workspace`, reported
        // "previous workspace is no longer available", and the resumed task re-collected
        // everything from scratch (2026-10-28). Terminal states still never regress.
        val latest = LinkedHashMap<String, AgentTaskStatus>()
        persistence.readAll().forEach { entry ->
            val known = latest[entry.id]
            if (known != null) {
                // A generic restart correction is *derived* from an older row by an
                // earlier restore, so it must never shadow a specific terminal outcome
                // (budget exceeded, cancelled, completed). Files written before the fold
                // fix still carry such a correction as their last row; without this
                // guard it keeps winning and the task's workspace stays lost.
                val genericCorrection = entry.failureReason == INTERRUPTED_REASON
                if (genericCorrection && known.processState == terminalState &&
                    known.failureReason != INTERRUPTED_REASON
                ) {
                    logger.debug("Skipping generic interruption row for agent task {} — a specific terminal row is known", entry.id)
                    return@forEach
                }
                if (known.processState == terminalState && entry.processState != terminalState) {
                    logger.debug("Skipping non-terminal row for agent task {} — terminal status already read", entry.id)
                    return@forEach
                }
            }
            latest[entry.id] = entry
        }

        latest.values.forEach { entry ->
            // TTL is measured from the row's LAST activity, not its creation: a
            // run that has been going for hours keeps writing progress rows, and
            // judging those rows by createdTime threw the newest state away.
            val lastActivity = entry.lastActivity()
            // Skip expired rows: terminal ones were evicted from the cache before
            // shutdown, and created/queued tasks are never auto-resumed after a
            // restart — restoring them only pollutes the caches with zombie records.
            if (lastActivity.isBefore(ttlCutoff)) {
                logger.debug(
                    "Skipping stale agent task {} during restore (state={}, lastActivity={})",
                    entry.id, entry.processState, lastActivity
                )
                return@forEach
            }
            if (entry.processState != terminalState) {
                // A non-terminal LAST row means the process died mid-task (or the task was
                // queued and never started): nobody will ever resume it. Restoring it as
                // in_progress produced a zombie status that looked alive for the rest of
                // the cache TTL — restore it as an interrupted failure instead. A task
                // still owned by a live runner in this process is authoritative and must
                // not be clobbered from the file snapshot.
                val liveOwner = liveInstances.firstOrNull { it !== this && it.getStatus(entry.id)?.isDone == false }
                if (liveOwner != null) {
                    statusCache.put(entry.id, entry)
                    return@forEach
                }
                entry.failed(ResourceStatus.SC_EXPECTATION_FAILED)
                entry.failureReason = INTERRUPTED_REASON
                entry.message = "Agent task did not complete before the server restarted"
                // Nobody can answer a question asked by a process that is gone: clear the
                // live field and leave an `question.expired` step behind, so the restored
                // row does not advertise a question as still waiting.
                expireRestoredQuestion(entry)
                statusCache.put(entry.id, entry)
                // Persist the correction so subsequent restores see a terminal row.
                persistence.append(entry)
                logger.debug("Restored interrupted agent task {} as failed", entry.id)
                return@forEach
            }
            expireRestoredQuestion(entry)
            statusCache.put(entry.id, entry)
            logger.debug("Restored agent task {}", entry.id)
        }
        logger.info("Restored {} agent task(s) from disk", latest.size)
    }

    /**
     * Clear a restored row's [AgentTaskStatus.pendingQuestion]: the asker died with the
     * previous process, so no answer can ever resume it.
     */
    private fun expireRestoredQuestion(entry: AgentTaskStatus) {
        val question = entry.pendingQuestion ?: return
        entry.pendingQuestion = null
        entry.lastModifiedTime = Instant.now()
        runCatching {
            recordStructuredEvent(
                entry,
                AgentTaskEvent.TYPE_QUESTION_EXPIRED,
                detail = linkedMapOf(
                    "questionId" to question.questionId,
                    "question" to question.question,
                    "reason" to UserQuestions.REASON_SERVER_RESTART,
                ),
                text = "question not answered: ${UserQuestions.REASON_SERVER_RESTART}",
            )
        }.onFailure { error ->
            logger.warn("Recording a restored question expiry failed: {}", error.message)
        }
    }

    /**
     * Age out the run traces (`<data>/logs/agent/<time>/<uuid>/`) of the tasks this backend
     * no longer keeps.
     *
     * `browser4.agent.trace.retentionDays` (default [DEFAULT_TRACE_RETENTION_DAYS], `0` = keep
     * everything) is read from the session config on every run, so an operator can change it
     * without a restart. The pruning itself tolerates a missing or unreadable trace root.
     */
    private fun pruneTraceRuns() {
        val days = runCatching {
            session.sessionConfig.getInt("browser4.agent.trace.retentionDays", DEFAULT_TRACE_RETENTION_DAYS)
        }.getOrDefault(DEFAULT_TRACE_RETENTION_DAYS)
        if (days <= 0) return
        runCatching { AgentPaths.pruneTraceRuns(Instant.now().minus(Duration.ofDays(days.toLong()))) }
            .onFailure { logger.debug("pruning agent trace dirs failed: {}", it.message) }
    }

    /**
     * Compact the JSONL persistence file.
     *
     * Two triggers: terminal entries past the TTL, and a file larger than
     * [COMPACTION_SIZE_THRESHOLD_BYTES] — periodic progress snapshots keep
     * appending rows, so staleness alone can no longer be the trigger.
     *
     * The rewrite **merges** the rows already in the file with the live caches
     * instead of writing only this runner's cache: the file is shared by every
     * session (one row set under `<data>/agent/`), and rewriting just one
     * session's view dropped tasks created by other sessions after this runner
     * started. Sessions may also hold rows not yet flushed to disk, so every
     * live runner's cache is unioned in as well.
     */
    internal fun compactPersistence() {
        val ttlCutoff = ttlCutoff()
        val terminalState = TERMINAL_PROCESS_STATE
        // Trace retention runs on the same clock as the status rows: every task's run dir
        // (full prompt, complete tool payloads, page timeline) is far more disk than a row,
        // and nothing used to remove it (issue #652, gap 5). This is independent of the
        // status compaction below, so it runs before the early return.
        pruneTraceRuns()

        val stale = statusCache.asMap().entries.filter {
            it.value.processState == terminalState && it.value.lastActivity().isBefore(ttlCutoff)
        }
        val oversized = persistence.sizeInBytes() > COMPACTION_SIZE_THRESHOLD_BYTES
        if (stale.isEmpty() && !oversized) return

        stale.forEach { statusCache.invalidate(it.key) }

        // Merge + replace in ONE locked section (see JsonlPersistence#rewrite): a
        // row another session appends mid-compaction lands in the replacement
        // instead of vanishing between an unlocked read and the atomic move.
        // Snapshots are detached: an in-progress status holds the agent's live
        // history reference, which mutates concurrently with this rewrite.
        var kept = emptyList<AgentTaskStatus>()
        persistence.rewrite {
            val merged = LinkedHashMap<String, AgentTaskStatus>()
            // Append order: a later row for the same id supersedes the earlier one.
            persistence.readAll().forEach { merged[it.id] = it }
            // The live caches are newer than anything on disk — union every
            // runner's, not only this runner's.
            for (runner in liveInstances) {
                for ((id, status) in runner.statusCache.asMap()) {
                    merged[id] = status
                }
            }
            // Drop what restore would drop as well: anything with no activity for TTL.
            kept = merged.values.filter { !it.lastActivity().isBefore(ttlCutoff) }
            kept.map { it.detachedSnapshot() }
        }
        logger.info(
            "Compacting agent task persistence ({} stale, {} rows kept, {} bytes, TTL {} min)",
            stale.size, kept.size, persistence.sizeInBytes(), taskTtlMinutes
        )
        // The persisted step logs share the task TTL: a task whose row was just dropped has no
        // reader left for its steps, and leaving them would grow the data dir without bound.
        runCatching { eventStore.prune(ttlCutoff) }
            .onFailure { logger.debug("pruning the persisted step logs failed: {}", it.message) }
    }

    fun create(): AgentTaskStatus {
        val status = AgentTaskStatus()
        statusCache.put(status.id, status)
        persistence.append(status)
        status.emitEvent("StatefulAgentRunner.created")
        // The live step log starts here, not when the run starts: a follower may
        // attach while the task is still queued (behind another task of the
        // session) and must see that it exists.
        recordLifecycle(status, AgentTaskEvent.TYPE_CREATED)
        logger.debug("Created agent task status {} (agentSession={})", status.id, session.uuid)
        return status
    }

    /**
     * The task's live step log; created on first use and kept bounded by
     * [eventLogs] (capacity + idle TTL).
     *
     * A log rebuilt after a restart adopts the steps persisted for the task, so a follower
     * that reconnects still sees where the run had got to instead of an empty process next
     * to a terminal status row. Each log is wired to [eventStore] so the tail keeps being
     * persisted (issue #652 §4).
     */
    private fun eventLog(taskId: String): AgentTaskEventLog =
        eventLogs.get(taskId) { builtEventLog(taskId) }

    /**
     * Build a log for [taskId], restoring whatever the store holds for it.
     *
     * Called from the Caffeine loader, so one task's log is built exactly once per process.
     */
    private fun builtEventLog(taskId: String): AgentTaskEventLog = AgentTaskEventLog().apply {
        // The restored events may be older than anything this process wrote; `restore`
        // keeps their seq, so a client's cursor stays meaningful across the restart.
        runCatching { restore(eventStore.load(taskId)) }
            .onFailure { logger.warn("restoring the step log of {} failed: {}", taskId, it.message) }
        onAdopt = { event -> eventStore.append(taskId, event) }
    }

    /**
     * The log of [id] if this runner has one in memory **or** on disk, else `null`.
     *
     * The distinction matters: `null` is what the REST layer turns into `404`, so an unknown
     * task must not create an empty log — only a task with a persisted shard is restored.
     */
    private fun persistedEventLog(id: String): AgentTaskEventLog? {
        eventLogs.getIfPresent(id)?.let { return it }
        if (!eventStore.hasShard(id)) return null
        return eventLogs.get(id) { builtEventLog(id) }
    }

    /** Append one of the runner's own lifecycle steps for [status]. */
    private fun recordLifecycle(status: AgentTaskStatus, type: String, text: String? = null) {
        eventLog(status.id).append(type, text = AgentTaskEventSanitizer.preview(text))
    }

    /**
     * Give the task a short, model-written title (see [AgentTaskStatus.title]).
     *
     * Best-effort by construction: it runs in [taskScope] beside the task, never blocks it,
     * gives up after [TITLE_TIMEOUT_MS] and swallows every failure at debug — a name is
     * decoration, so an unavailable model costs the run nothing but the missing title. The
     * title lands on the row (so `agent status` and the session list carry it) and as a
     * `task.titled` step, which is how a view already following the task learns it.
     *
     * The row is re-persisted only while the task is still running: the terminal row is
     * written once, at the end, and already carries whatever title the task has by then.
     * A row written after it would have to be a history-less snapshot, and a later
     * `statusFromDisk` keeps the newest row — the finished task would lose its result.
     */
    private fun titleTaskAsync(status: AgentTaskStatus, instruction: String) {
        val text = instruction.trim()
        if (text.isEmpty()) return
        val enabled = runCatching { session.sessionConfig.getBoolean(TITLE_ENABLED_KEY, true) }
            .getOrDefault(true)
        if (!enabled) return
        taskScope.launch {
            val title = runCatching {
                withTimeoutOrNull(TITLE_TIMEOUT_MS) {
                    session.chat(buildTaskTitlePrompt(text)).content
                }?.let(::normalizeTaskTitle)
            }.onFailure { logger.debug("task {}: titling failed: {}", status.id, it.message) }
                .getOrNull()
            if (title == null || status.title != null) return@launch
            status.title = title
            if (!status.isDone) {
                runCatching { persistProgress(status, force = true) }
                    .onFailure { logger.debug("task {}: persisting the title failed: {}", status.id, it.message) }
            }
            eventLog(status.id).append(AgentTaskEvent.TYPE_TITLED, text = title)
            logger.info("Agent task {} titled: {}", status.id, title)
        }
    }

    /**
     * Post-success side effect: asynchronously trigger the auto skill summary.
     *
     * Only called from the success branch (failed/cancelled runs go through
     * [recordFailure] and never reach here). Fully async + best-effort: any
     * exception is logged and swallowed, never touching the task's success state
     * or verdict (AC-3/AC-4, NFR-1). Disabled by default via [SkillSummaryConfig].
     */
    private fun triggerAutoSkillSummary(status: AgentTaskStatus) {
        val config = SkillSummaryConfig.load()
        if (!SkillSummarizer.shouldRun(config)) return
        taskScope.launch {
            try {
                // Prefer the in-memory log: it is authoritative. The on-disk shard keeps only
                // its tail and drops rows under back pressure, so a truncated head loses
                // `round.start` and makes a long run look like it had zero rounds.
                val events = runCatching { eventLog(status.id).eventsAfter(0, Int.MAX_VALUE) }
                    .getOrNull()
                    ?.takeIf { it.isNotEmpty() }
                    ?: eventStore.load(status.id, 1000)
                // Reuse the session's companion agent for the LLM call (same provider / config as
                // the task just run). If the agent is not a BasicBrowserAgent or the call fails,
                // the generator degrades to writing context.json only — never blocks the main
                // flow or affects the task's success (NFR-1).
                val agent = session.companionAgent as? BasicBrowserAgent
                val llmCall: (suspend (instruction: String, contextText: String) -> String?)? =
                    if (agent == null) null else { instruction, context ->
                        try {
                            InferenceEngine(agent).summarize(instruction, context)
                        } catch (e: java.util.concurrent.CancellationException) {
                            throw e
                        } catch (e: Exception) {
                            logger.debug("skill summary LLM call failed: {}", e.message)
                            null
                        }
                    }
                SkillSummarizer.maybeSummarize(
                    status,
                    events,
                    { type, detail, text -> recordStructuredEvent(status, type, detail, text) },
                    config,
                    llmCall,
                )
            } catch (e: java.util.concurrent.CancellationException) {
                // Cancellation must keep propagating: swallowing it here would break close().
                throw e
            } catch (e: Exception) {
                logger.warn("auto skill summary trigger failed for {}: {}", status.id, e.message)
            }
        }
    }

    /**
     * Append one of the runner's own structured decision steps for [status].
     *
     * The runner itself makes exactly one decision worth exporting — the isolation
     * merge — and it happens outside the agent, so it cannot arrive through
     * [recordRunEvent]. Every other decision event is emitted by the agent.
     *
     * @param status the task the decision belongs to
     * @param type one of the `AgentTaskEvent.TYPE_*` constants
     * @param detail bounded structured payload (redacted/previewed on the way in)
     * @param text bounded human-readable rendering
     */
    internal fun recordStructuredEvent(
        status: AgentTaskStatus,
        type: String,
        detail: Map<String, Any?>? = null,
        text: String? = null,
    ): AgentTaskEvent = eventLog(status.id).append(
        type = type,
        text = AgentTaskEventSanitizer.preview(text),
        detail = detail,
    )

    /**
     * Put one successful browser-channel selection on this task's step log.
     *
     * The executor hands the decision over through `armChannelSelection`'s callback, because it
     * cannot reach this runner's log: the step then sits next to the browser commands it
     * explains, and `agent trace` / `GET /api/agent/{taskId}/events` expose it per task. Only a
     * successful `b4.selectChannel` reaches here, so the step means "the gate opened", and
     * `reason` is already redacted at the source.
     *
     * @param status the task the decision belongs to
     * @param selection the channel the model selected
     */
    private fun recordChannelSelectionEvent(status: AgentTaskStatus, selection: ChannelSelection) {
        val target = selection.target?.let { " $it" }.orEmpty()
        recordStructuredEvent(
            status,
            AgentTaskEvent.TYPE_CHANNEL_SELECTED,
            detail = linkedMapOf(
                "policyVersion" to selection.policyVersion,
                "action" to selection.action,
                "target" to selection.target,
                "command" to selection.command,
                "reason" to selection.reason,
                "at" to selection.at.toString(),
                // Measured, not reported by the model: the selecting command's wall time and
                // what the task paid for the environment preflight (0 on a cache hit). The
                // backend JSON line carries the same two facts for cross-session analysis.
                "durationMs" to selection.durationMs,
                "discoverMs" to (selection.discoverMs ?: 0L),
                // Present only when the task declared requireLogin; the step log then carries the
                // same login evidence as the backend JSON line (no cookie values).
                "login" to selection.login?.let { login ->
                    linkedMapOf(
                        "host" to login.host,
                        "verdict" to login.verdict,
                        "confidence" to login.confidence,
                        "level" to login.level,
                    )
                },
            ),
            text = "browser channel: ${selection.action}$target — ${selection.reason}",
        )
    }

    /**
     * Translate one approval-queue change into a step of this task's log.
     *
     * Two steps, not one: "waiting for an operator" is the state a supervisor must notice — an
     * unattended run parked on an approval looks exactly like a slow tool otherwise — and the
     * decision is what unblocks it.
     *
     * @param status the task the request belongs to
     * @param event the queue change reported by [ai.platon.pulsar.coding.AccessApprovals]
     */
    internal fun recordAccessEvent(status: AgentTaskStatus, event: AccessApprovalEvent) {
        val request = event.request
        val base = mapOf(
            "requestId" to request.id,
            "effect" to request.effect.id,
            "target" to request.target.describe(),
        )
        when (event.decision) {
            AccessDecision.REQUESTED -> recordStructuredEvent(
                status,
                AgentTaskEvent.TYPE_ACCESS_REQUESTED,
                detail = base + mapOf(
                    "reason" to request.reason,
                    "requestedBy" to request.requestedBy.id,
                ),
                text = "waiting for approval: ${request.effect.id} ${request.target.describe()}" +
                    (request.reason?.let { " — $it" } ?: ""),
            )

            AccessDecision.APPROVED, AccessDecision.DENIED -> recordStructuredEvent(
                status,
                AgentTaskEvent.TYPE_ACCESS_RESOLVED,
                detail = base + mapOf(
                    "decision" to event.decision.name.lowercase(),
                    "reason" to event.reason,
                    "expiresAt" to request.expiresAt?.toString(),
                ),
                text = "${event.decision.name.lowercase()}: ${request.effect.id} ${request.target.describe()}" +
                    (event.reason?.let { " — $it" } ?: ""),
            )
        }
    }

    /**
     * Translate one question-queue change into a step of this task's log, and mirror the
     * live question onto [AgentTaskStatus.pendingQuestion].
     *
     * `statusWord()` deliberately stays `running`: a waiting run is running, and the field
     * is what tells an operator it is blocked on them. The step is what survives the status
     * TTL, so `agent events` still shows which question was asked and how it ended.
     *
     * @param status the task the question belongs to
     * @param event the queue change reported by [ai.platon.pulsar.agentic.tools.UserQuestions]
     */
    internal fun recordUserQuestionEvent(status: AgentTaskStatus, event: UserQuestionEvent) {
        when (event.type) {
            UserQuestionEventType.ASKED -> {
                status.pendingQuestion = PendingQuestion(
                    questionId = event.questionId,
                    question = event.question.orEmpty(),
                    options = event.options,
                    allowFreeText = event.allowFreeText,
                    askedAt = event.askedAt,
                    expiresAt = event.expiresAt,
                )
                status.lastModifiedTime = Instant.now()
                recordStructuredEvent(
                    status,
                    AgentTaskEvent.TYPE_QUESTION_ASKED,
                    detail = linkedMapOf(
                        "questionId" to event.questionId,
                        "question" to event.question,
                        "options" to event.options,
                        "allowFreeText" to event.allowFreeText,
                        "expiresAt" to event.expiresAt?.toString(),
                    ),
                    text = "waiting for an answer: ${event.question.orEmpty()}",
                )
            }

            UserQuestionEventType.ANSWERED -> {
                // Only the question this step names may clear the live field: a resumed
                // model can ask again before this step is recorded, and clearing
                // unconditionally would hide the newer question.
                if (status.pendingQuestion?.questionId == event.questionId) {
                    status.pendingQuestion = null
                }
                status.lastModifiedTime = Instant.now()
                recordStructuredEvent(
                    status,
                    AgentTaskEvent.TYPE_QUESTION_ANSWERED,
                    detail = linkedMapOf(
                        "questionId" to event.questionId,
                        "answer" to event.answer,
                        "source" to event.source?.name?.lowercase(),
                    ),
                    text = "answered: ${event.answer.orEmpty()}",
                )
            }

            UserQuestionEventType.EXPIRED -> {
                if (status.pendingQuestion?.questionId == event.questionId) {
                    status.pendingQuestion = null
                }
                status.lastModifiedTime = Instant.now()
                recordStructuredEvent(
                    status,
                    AgentTaskEvent.TYPE_QUESTION_EXPIRED,
                    detail = linkedMapOf(
                        "questionId" to event.questionId,
                        "question" to event.question,
                        "reason" to event.reason,
                    ),
                    text = "question not answered: ${event.reason ?: "expired"}",
                )
            }
        }
    }

    /**
     * Append the terminal failure step, carrying the machine-readable reason.
     *
     * `task.failed` used to be prose only ("TokenBudgetExceededException: …"), so a
     * follower could not branch on the cause and `agent result` had no code to map
     * onto an exit reason.
     */
    private fun recordFailure(status: AgentTaskStatus) {
        val code = status.errorCode ?: AgentTaskStatus.errorCodeOf(status.failureReason, status.cancelled)
        val reason = status.failureReason ?: status.message
        eventLog(status.id).append(
            type = if (status.cancelled) AgentTaskEvent.TYPE_CANCELLED else AgentTaskEvent.TYPE_FAILED,
            text = AgentTaskEventSanitizer.preview(reason),
            errorCode = code,
            resumable = AgentTaskStatus.isResumable(code),
        )
    }

    /**
     * Fill [AgentTaskStatus.failureDetail] from the decision events the run recorded.
     *
     * Deliberately a separate step, run BEFORE the terminal row is persisted: the
     * evidence has to travel with the row, or a `/result` read after a restart answers
     * with prose only — which is exactly the gap issue #652 is about. Assembling it
     * from the task's own event log keeps the producer of the evidence (the agent) from
     * having to thread a map through the terminal path: a rejected completion emitted
     * `gate.evaluated`, a failing verification emitted `verify.verdict`, and both are
     * still in the retained tail when the task ends.
     */
    internal fun attachFailureDetail(status: AgentTaskStatus) {
        if (!status.cancelled && status.failureReason == null) return
        val code = status.errorCode ?: AgentTaskStatus.errorCodeOf(status.failureReason, status.cancelled)
        status.failureDetail = failureDetailOf(status, code, eventLog(status.id))
    }

    /**
     * Structured failure evidence: which gate rule objected, which check was red, and
     * how many repair rounds were spent.
     *
     * Keys are present only when the corresponding decision was recorded — an absent
     * `finishGate` means the gate was never consulted, not that it passed.
     */
    private fun failureDetailOf(
        status: AgentTaskStatus,
        errorCode: String?,
        log: AgentTaskEventLog,
    ): Map<String, Any?>? {
        val detail = LinkedHashMap<String, Any?>()
        errorCode?.let { detail["errorCode"] = it }
        status.resumable?.let { detail["resumable"] = it }
        log.lastOfType(AgentTaskEvent.TYPE_VERIFY_VERDICT)?.detail?.let { detail["verdict"] = it }
        log.lastOfType(AgentTaskEvent.TYPE_GATE_EVALUATED)?.detail?.let { detail["finishGate"] = it }
        // `repair.exhausted` is the terminal decision; a trailing `repair.round` is the
        // fallback when the run failed for an unrelated reason after one repair.
        (log.lastOfType(AgentTaskEvent.TYPE_REPAIR_EXHAUSTED)?.detail
            ?: log.lastOfType(AgentTaskEvent.TYPE_REPAIR_ROUND)?.detail)?.let { detail["repair"] = it }
        log.lastOfType(AgentTaskEvent.TYPE_ISOLATION_MERGE)?.detail?.let { detail["isolation"] = it }
        status.failureReason?.let { detail["reason"] = AgentTaskEventSanitizer.preview(it) }
        return detail.takeIf { it.isNotEmpty() }
    }

    /**
     * Translate one agent-reported step into the task's event log.
     *
     * `internal` (not private) so the runner's tests can exercise the
     * sanitize-on-the-way-in wiring without a real agent run.
     *
     * A `round.start` step also refreshes the task's live progress gauges, so the
     * 2-second `command.status` poll shows "tool calls vs files changed" without
     * fetching `/stats` — and the throttled JSONL row carries them too.
     *
     * A `tool.result` step keeps the TAIL of its text when it has to truncate: the
     * compiler error or the failing `Tests run:` line lives at the end, and the
     * head-only preview cut away exactly what a supervisor needed (issue #652, P1-1).
     */
    internal fun recordRunEvent(taskId: String, event: AgentRunEvent) {
        val text = if (event.type == AgentRunEvent.TOOL_RESULT) {
            AgentTaskEventSanitizer.previewKeepingTail(event.text)
        } else {
            AgentTaskEventSanitizer.preview(event.text)
        }
        eventLog(taskId).append(
            type = event.type,
            tool = event.tool,
            arguments = AgentTaskEventSanitizer.arguments(event.tool, event.arguments),
            ok = event.ok,
            durationMs = event.durationMs,
            text = text,
            turn = event.turn,
            inputTokens = event.inputTokens,
            outputTokens = event.outputTokens,
            totalTokens = event.totalTokens,
            cachedInputTokens = event.cachedInputTokens,
            cacheWriteInputTokens = event.cacheWriteInputTokens,
            budgetTokens = event.budgetTokens,
            cumulativeTokens = event.cumulativeTokens,
            callId = event.callId,
            detail = event.detail,
            mutations = event.mutations,
            readOnlyRounds = event.readOnlyRounds,
        )
        if (event.type == AgentRunEvent.ROUND_START &&
            (event.mutations != null || event.readOnlyRounds != null)
        ) {
            statusCache.getIfPresent(taskId)?.let { status ->
                event.mutations?.let { status.mutations = it }
                event.readOnlyRounds?.let { status.readOnlyRounds = it }
            }
        }
    }

    /**
     * The run's aggregate counters for [id]: rounds, LLM requests, tool calls,
     * failures, steering messages and token usage.
     *
     * Counted by the task's event log rather than derived from the steps a client
     * happens to have seen, so the numbers stay exact after steps are evicted
     * from the bounded buffer. `null` when this runner has no log for [id]
     * (unknown task, a page visit, or the log's idle TTL expired).
     *
     * @param id task id
     * */
    fun stats(id: String): AgentTaskRunStats? = persistedEventLog(id)?.stats()

    /**
     * The steps of [id] after [afterSeq], oldest first.
     *
     * Empty when the task is unknown, has not emitted anything after the cursor,
     * or its log has been evicted — the caller distinguishes those cases with
     * the task status, which outlives the log.
     *
     * @param afterSeq cursor: return events with a strictly greater sequence
     * @param limit maximum events in this page
     */
    fun events(
        id: String,
        afterSeq: Long = 0L,
        limit: Int = AgentTaskEventLog.DEFAULT_PAGE_LIMIT,
    ): List<AgentTaskEvent> = persistedEventLog(id)?.eventsAfter(afterSeq, limit) ?: emptyList()

    /**
     * One page of the live step log of [id], with the cursor-honesty facts a follower
     * needs ([AgentTaskEventPage.resynced] / [AgentTaskEventPage.dropped]).
     *
     * `null` — distinct from an empty page — means this runner holds no log for the id:
     * the task is unknown here, has another owner, or its log's idle TTL expired. That
     * distinction is what lets the REST layer answer `404` and a follower answer
     * "nothing new" without conflating them.
     *
     * @param id task id
     * @param afterSeq cursor: return events with a strictly greater sequence
     * @param limit maximum events in this page
     */
    fun eventsPage(
        id: String,
        afterSeq: Long = 0L,
        limit: Int = AgentTaskEventLog.DEFAULT_PAGE_LIMIT,
    ): AgentTaskEventPage? = persistedEventLog(id)?.page(afterSeq, limit)

    /**
     * Queue a steering [text] for the running task [id].
     *
     * The message is injected into the agent at its next model round-trip (see
     * [RobustBrowserAgent.steeringSource]); a task that already finished is
     * rejected, because nothing will ever drain its queue.
     *
     * @return the correlation id of the queued message (repeated in the delivered
     *   `steer` step's `detail.inputIds`), or `null` when the task is unknown, already
     *   finished, or the text is blank — "accepted" used to be all a caller got, which
     *   proved nothing about the step it later observed (issue #652, P1-5)
     */
    fun enqueueInput(id: String, text: String, deliverAs: String = DELIVER_STEER): String? {
        val message = text.trim()
        if (message.isEmpty()) return null
        val followUp = deliverAs.trim().lowercase().replace("_", "").replace("-", "") == "followup"
        val status = statusCache.getIfPresent(id) ?: return null
        if (status.isDone) return null
        val inputId = UUID.randomUUID().toString()
        // Enqueue and drain take the same lock: an `add` racing a drain could land
        // on a queue the drain had already detached, losing the message.
        synchronized(inputLock) {
            // Re-checked INSIDE the lock: the task may have ended between the check
            // above and this add, in which case the terminal drain already ran and
            // `pendingInputs` has no entry — adding one here would leak a queue that
            // nobody ever drains (and silently swallow the line). The terminal path
            // sets `isDone` before it drains, so one of the two orderings always wins.
            if (status.isDone) return null
            val queue = if (followUp) pendingFollowUps else pendingInputs
            queue.computeIfAbsent(id) { ConcurrentLinkedQueue() }.add(PendingUserMessage(inputId, message))
        }
        logger.info(
            "Queued {} message for agent task {} (agentSession={}, {} chars, inputId={})",
            if (followUp) "follow-up" else "steering",
            id, session.uuid, message.length, inputId
        )
        return inputId
    }

    /**
     * Drain the steering messages queued for [id].
     *
     * Called by the agent on every model round-trip. Draining is destructive —
     * the agent reports the returned lines as one injected message, and an empty
     * list means "nothing new".
     */
    fun drainInputs(id: String): List<PendingUserMessage> = drainQueue(pendingInputs, id)

    /**
     * Drain the follow-up messages queued for [id].
     *
     * Called by the agent when the loop is about to stop (the model answered without
     * tool calls). A non-empty result makes the loop continue the SAME conversation
     * with the new user message, exactly like steering arriving mid-run — the
     * difference is only the delivery point.
     */
    fun drainFollowUps(id: String): List<PendingUserMessage> = drainQueue(pendingFollowUps, id)

    /**
     * Replace the goal of the running task [id] with [text].
     *
     * The operator's channel and nothing else: `POST /api/commands/{id}/goal`,
     * `command.goal`, `/goal <text>` in an interactive session. The agent applies it at
     * its next round boundary, announces it to the model as a user turn, and records a
     * [AgentTaskEvents.TYPE_GOAL_CHANGED] step, so a redefined target is never silent
     * (docs-dev/copilot/agent-goal-mode.md §8).
     *
     * The run's plan is kept: what moved is the target, not the work in flight.
     *
     * @return the correlation id of the queued change, or `null` when the task is
     *   unknown, already finished, or the text is blank — the three cases where a 202
     *   would be a lie
     */
    fun amendGoal(id: String, text: String, reason: String? = null): String? {
        val goal = text.trim()
        if (goal.isEmpty()) return null
        val status = statusCache.getIfPresent(id) ?: return null
        if (status.isDone) return null
        val amendmentId = UUID.randomUUID().toString()
        synchronized(inputLock) {
            // Re-checked inside the lock for the same reason as [enqueueInput]: the task
            // may have ended between the check above and the add, and the terminal path
            // already drained (so an entry added here would never be delivered).
            if (status.isDone) return null
            pendingGoalAmendments.computeIfAbsent(id) { ConcurrentLinkedQueue() }
                .add(PendingGoalAmendment(amendmentId, goal, reason?.trim()?.takeIf { it.isNotEmpty() }))
        }
        logger.info(
            "Queued goal change for agent task {} (agentSession={}, {} chars, amendmentId={})",
            id, session.uuid, goal.length, amendmentId
        )
        return amendmentId
    }

    /**
     * Drain the goal changes queued for [id].
     *
     * Called by the agent at each round boundary; destructive, like
     * [drainInputs] — the agent reports the returned change as one announcement.
     */
    fun drainGoalAmendments(id: String): List<PendingGoalAmendment> = synchronized(inputLock) {
        val queue = pendingGoalAmendments[id] ?: return emptyList()
        val drained = ArrayList<PendingGoalAmendment>(1)
        while (true) {
            val next = queue.poll() ?: break
            drained += next
        }
        if (queue.isEmpty()) pendingGoalAmendments.remove(id, queue)
        drained
    }

    /** Poll one task's queue to empty, under [inputLock]. */
    private fun drainQueue(
        queues: ConcurrentHashMap<String, ConcurrentLinkedQueue<PendingUserMessage>>,
        id: String,
    ): List<PendingUserMessage> {
        val drained = ArrayList<PendingUserMessage>(1)
        synchronized(inputLock) {
            val queue = queues[id] ?: return emptyList()
            while (true) {
                val next = queue.poll() ?: break
                drained += next
            }
            if (queue.isEmpty()) queues.remove(id, queue)
        }
        return drained
    }

    /**
     * Drain the steering and follow-up lines that arrived after the task's LAST model
     * round.
     *
     * The agent loop is over, so these lines can never be delivered. Dropping them is
     * what the runner used to do (the CLI had already printed "steering queued" — a
     * success report for a message nobody read). Instead:
     *
     * 1. they are remembered in the session's conversation, so the next task carries
     *    the instruction the user typed;
     * 2. each one (bounded by [MAX_UNDELIVERED_EVENTS]) is recorded as a
     *    [AgentTaskEvent.TYPE_STEER_UNDELIVERED] / [AgentTaskEvent.TYPE_FOLLOW_UP_UNDELIVERED]
     *    step, so a follower can say it out loud;
     * 3. both queues are removed under the same lock [enqueueInput] uses, so a racing
     *    enqueue either lands before this drain (and is kept) or is rejected by the
     *    `isDone` check — it can never leave an orphaned queue behind.
     *
     * Must run AFTER the status is terminal (no new line passes the `isDone` check)
     * and BEFORE `conversation.endTask(status)`, so the undelivered line lands inside
     * the task's turns, where the next task reads it.
     */
    private fun drainUndeliveredSteering(status: AgentTaskStatus) {
        val (leftover, followUps) = synchronized(inputLock) {
            // The goal queue is dropped rather than reported: an undelivered goal change
            // cannot be "kept for the next task" (the next task has its own goal), and a
            // caller who queued it sees the task end before the change took effect.
            pendingGoalAmendments.remove(status.id)
            pendingInputs.remove(status.id) to pendingFollowUps.remove(status.id)
        }.let { (steeringQueue, followUpQueue) ->
            steeringQueue?.drainAll().orEmpty() to followUpQueue?.drainAll().orEmpty()
        }
        if (leftover.isEmpty() && followUps.isEmpty()) return
        if (leftover.isNotEmpty()) {
            logger.info(
                "Agent task {}: {} steering message(s) arrived after the last model round — kept for the next task",
                status.id, leftover.size
            )
            leftover.take(MAX_UNDELIVERED_EVENTS).forEach {
                // The undelivered step names the same input id the client was told, so
                // "accepted" and "delivered" can be told apart from one message (#652).
                recordStructuredEvent(
                    status,
                    AgentTaskEvent.TYPE_STEER_UNDELIVERED,
                    detail = mapOf("inputId" to it.id),
                    text = it.text,
                )
            }
            conversation?.noteUserInput(leftover.map { it.text })
        }
        if (followUps.isNotEmpty()) {
            logger.info(
                "Agent task {}: {} follow-up message(s) arrived after the task ended — kept for the next task",
                status.id, followUps.size
            )
            followUps.take(MAX_UNDELIVERED_EVENTS).forEach {
                recordStructuredEvent(
                    status,
                    AgentTaskEvent.TYPE_FOLLOW_UP_UNDELIVERED,
                    detail = mapOf("inputId" to it.id),
                    text = it.text,
                )
            }
            conversation?.noteUserInput(followUps.map { it.text }, "follow-up")
        }
    }

    /** Poll a queue to empty, preserving order. */
    private fun ConcurrentLinkedQueue<PendingUserMessage>.drainAll(): List<PendingUserMessage> {
        val pending = ArrayList<PendingUserMessage>(1)
        while (true) {
            val next = poll() ?: break
            pending += next
        }
        return pending
    }

    /**
     * The `## Session context` block for this task, compacting the transcript first when
     * it crossed the budget.
     *
     * The compaction is a model call with the session-memory instruction
     * ([SessionConversation.compressionSystemInstruction]). It runs at TASK START rather
     * than in the terminal path for two reasons: it needs a normal suspend context (a
     * cancellation mid-task must never have to run it), and the next task's first model
     * request already sees the compacted memory. A failed compaction is logged and the
     * transcript is sent as it is — losing the session's memory is worse than a long
     * prompt, and the failure has to be visible to an operator.
     */
    private suspend fun sessionBlockFor(agent: PerceptiveAgent, status: AgentTaskStatus): String {
        val conversation = conversation ?: return ""
        // Continuous conversation (pi's model): while the session still carries its
        // real message list, the next task continues it instead of being told about it
        // in a text block. Nothing is compressed here — the tool loop's compressor owns
        // that list and now sees real rounds (tool-call/result pairs), so it can fold
        // them at round boundaries under its own window-aware pressure.
        val continuous = runCatching {
            session.sessionConfig.getBoolean("browser4.agent.session.continuousMessages", true)
        }.getOrDefault(true)
        if (continuous && conversation.hasConversationMessages()) {
            (agent as? RobustBrowserAgent)?.sessionMessages = conversation.messageHistory()
            return ""
        }
        // First task, a session restored from disk, or the feature switched off: the
        // compacted transcript is the continuation.
        if (conversation.needsCompression()) {
            val memory = (agent as? RobustBrowserAgent)?.compressSessionMemory(
                conversation.compressionSystemInstruction(),
                conversation.compressionInput(),
            )
            if (memory != null) {
                logger.info(
                    "Agent task {} (session={}): session transcript compacted into {} chars",
                    status.id, session.uuid, memory.length
                )
                conversation.adoptCompressed(memory)
            } else {
                logger.warn(
                    "Agent task {}: session transcript over budget and the compaction call failed — sending it uncompressed",
                    status.id
                )
            }
        }
        return conversation.renderForPrompt()
    }

    private fun onStatusChanged(status: AgentTaskStatus) {
        persistence.append(status)
    }

    /**
     * Persist the running task's latest status (throttled to
     * [PROGRESS_PERSIST_INTERVAL_MS]) and refresh its cache entry.
     *
     * Previously a task only wrote its status when it finished. Two consequences
     * were visible on real runs:
     * - a backend restart revived the submit-time row (`created`, no message, no
     *   startedTime) for a task that had been running for an hour;
     * - the cache entry was written once at submit, and Caffeine's
     *   `expireAfterWrite(2h)` evicted it while the task was still running, so
     *   `agent status` answered "no task found" for a live task.
     *
     * The snapshot drops the agent history (huge for the legacy engine, empty for
     * a running CLI task); the terminal write keeps it.
     */
    private fun persistProgress(status: AgentTaskStatus, force: Boolean = false) {
        val now = System.currentTimeMillis()
        if (!force && now - lastProgressPersistedAt < PROGRESS_PERSIST_INTERVAL_MS) return
        lastProgressPersistedAt = now
        // put() counts as a write: it resets expireAfterWrite and keeps a long
        // run's entry (and everything restored from disk) alive.
        statusCache.put(status.id, status)
        persistence.append(status.detachedSnapshot(includeHistory = false))
    }

    /**
     * Execute a plain command using the agent's run method.
     *
     * This method creates a cached status, executes the agent's run method, and updates
     * the status with the result.
     *
     * @param plainCommand The plain text command for the agent to execute.
     * @return AgentStatus containing the execution result.
     */
    suspend fun execute(
        plainCommand: String,
        noopLimit: Int? = null,
        coding: Boolean? = null,
        freshWorkspace: Boolean? = null,
        sharedWorkspace: Boolean? = null,
        access: AccessPreset? = null,
        unattended: Boolean = true,
        resumeTaskId: String? = null,
        tokenBudget: Long? = null,
        addDirs: List<Path> = emptyList(),
        unrestricted: Boolean? = null,
        rewindTaskId: String? = null,
        workspace: Path? = null,
        intent: Boolean? = null,
        providerName: String? = null,
        modelName: String? = null,
        reasoningEffort: String? = null,
        requireLogin: String? = null,
        strictLogin: Boolean = false,
    ): AgentTaskStatus {
        val status = create()
        execute(
            plainCommand, status, noopLimit, coding, freshWorkspace, sharedWorkspace, access, unattended, resumeTaskId,
            tokenBudget, addDirs, unrestricted, rewindTaskId, workspace, intent,
            providerName, modelName, reasoningEffort, requireLogin, strictLogin,
        )
        return status
    }

    /**
     * Submit [plainCommand] for background execution and return the tracked [Job].
     *
     * The job is registered BEFORE it starts ([CoroutineStart.LAZY]), so a cancel
     * racing the scheduler always finds it in [runningJobs]. Cancelling a task that
     * never gets to run (still queued on [runMutex], or cancelled before start)
     * marks its status terminal here or in [execute] — the status can never stay
     * `created` on a dead task.
     */
    fun submit(
        plainCommand: String,
        status: AgentTaskStatus,
        noopLimit: Int? = null,
        coding: Boolean? = null,
        freshWorkspace: Boolean? = null,
        sharedWorkspace: Boolean? = null,
        access: AccessPreset? = null,
        unattended: Boolean = true,
        resumeTaskId: String? = null,
        tokenBudget: Long? = null,
        addDirs: List<Path> = emptyList(),
        unrestricted: Boolean? = null,
        rewindTaskId: String? = null,
        workspace: Path? = null,
        intent: Boolean? = null,
        providerName: String? = null,
        modelName: String? = null,
        reasoningEffort: String? = null,
        requireLogin: String? = null,
        strictLogin: Boolean = false,
    ): Job {
        val job = taskScope.launch(start = CoroutineStart.LAZY) {
            execute(
                plainCommand, status, noopLimit, coding, freshWorkspace, sharedWorkspace, access, unattended,
                resumeTaskId, tokenBudget, addDirs, unrestricted, rewindTaskId, workspace, intent,
                providerName, modelName, reasoningEffort, requireLogin, strictLogin,
            )
        }
        runningJobs[status.id] = job
        job.start()
        job.invokeOnCompletion { cause ->
            runningJobs.remove(status.id, job)
            // A job cancelled before its coroutine ever ran (scope cancelled racing
            // this registration, submit against an already-closed runner) leaves no
            // coroutine behind to mark the status — the completion cause is the last
            // chance. When the coroutine did run, execute()'s own marking already
            // made it terminal before this fires.
            if (cause is CancellationException && !status.isDone) {
                status.failed(ResourceStatus.SC_EXPECTATION_FAILED)
                status.cancelled = true
                status.failureReason = status.failureReason ?: CANCELLED_MESSAGE
                status.message = status.message ?: CANCELLED_MESSAGE
                persistence.append(status)
                // A follower attached to this task must see it end, even though
                // its coroutine never ran (the finally of executeSerialized did
                // not fire).
                pendingInputs.remove(status.id)
                recordLifecycle(status, AgentTaskEvent.TYPE_CANCELLED, status.failureReason)
            }
        }
        return job
    }

    /**
     * Cancel a queued/running task by id.
     *
     * @return true when a live job was found and cancelled; false when the task
     *   is unknown, already finished, or its job is no longer tracked.
     */
    fun cancel(id: String): Boolean {
        val job = runningJobs.remove(id) ?: return false
        logger.info("Cancelling agent task {} (agentSession={})", id, session.uuid)
        // Mark the status BEFORE cancelling the job: the coroutine may be waiting on
        // [runMutex] or not yet scheduled, in which case nothing inside it can mark
        // the status terminal. Idempotent with executeSerialized's own marking.
        statusCache.getIfPresent(id)?.takeIf { !it.isDone }?.let { status ->
            status.failed(ResourceStatus.SC_EXPECTATION_FAILED)
            status.cancelled = true
            status.failureReason = CANCELLED_MESSAGE
            status.message = CANCELLED_MESSAGE
            persistence.append(status)
        }
        job.cancel()
        return true
    }

    /**
     * Internal method to execute agent command with a pre-created status.
     *
     * Execution is serialized per session through [runMutex] so concurrent tasks cannot
     * interleave the shared companion agent's execution contexts and history.
     *
     * This method creates and wires up ServerSideAgentEventHandlers for event collection,
     * following the pattern from StatefulPageVisitor#doVisit. A [supervisorScope] ensures
     * the event collector is structured within this call — it is launched as a child,
     * cancelled in the finally block, and the scope suspends until it terminates.
     */
    suspend fun execute(
        plainCommand: String,
        status: AgentTaskStatus,
        noopLimit: Int? = null,
        coding: Boolean? = null,
        freshWorkspace: Boolean? = null,
        sharedWorkspace: Boolean? = null,
        access: AccessPreset? = null,
        unattended: Boolean = true,
        resumeTaskId: String? = null,
        tokenBudget: Long? = null,
        addDirs: List<Path> = emptyList(),
        unrestricted: Boolean? = null,
        rewindTaskId: String? = null,
        workspace: Path? = null,
        intent: Boolean? = null,
        providerName: String? = null,
        modelName: String? = null,
        reasoningEffort: String? = null,
        requireLogin: String? = null,
        strictLogin: Boolean = false,
    ) {
        // Attribute the row to its session before the task is queued: the console's
        // sidebar must show a freshly submitted task under its conversation (and under the
        // workspace it named) instead of filing it under "temporary" for as long as it waits
        // behind another run of the same session.
        status.sessionId = contextKey ?: session.uuid.toString()
        status.workspaceExplicit = workspace != null
        try {
            runMutex.withLock {
                executeSerialized(
                    plainCommand, status, noopLimit, coding, freshWorkspace, sharedWorkspace, access, unattended,
                    resumeTaskId, tokenBudget, addDirs, unrestricted, rewindTaskId, workspace, intent,
                    providerName, modelName, reasoningEffort, requireLogin, strictLogin,
                )
            }
        } catch (e: CancellationException) {
            // A task cancelled while queued never reaches executeSerialized — without
            // this, its status would stay `created` forever and every poll would look
            // queue-healthy (CLI --wait spins until its timeout, agent list shows
            // it alive).
            if (!status.isDone) {
                status.failed(ResourceStatus.SC_EXPECTATION_FAILED)
                status.cancelled = true
                status.failureReason = status.failureReason ?: CANCELLED_MESSAGE
                status.message = status.message ?: CANCELLED_MESSAGE
                onStatusChanged(status)
            }
            throw e
        }
    }

    /**
     * Start the isolated worktree for a coding task (self-development isolation
     * plan §D1), or null when the task must run in its per-task directory.
     *
     * Resume re-attaches to the interrupted task's worktree, so the files it
     * already changed are what the new run continues from. That tree is the **only**
     * copy of those files until a merge, so a resume that cannot reopen it fails the
     * task instead of quietly starting a fresh tree (which would look successful and
     * leave the interrupted work behind). A workspace that cannot be isolated at all
     * (no git work tree) fails the task too: the mirror fallback would write the
     * user's checkout with no merge step to apply.
     */
    private suspend fun startIsolation(
        taskId: String,
        sessionId: String,
        resumeWorkspace: Path?,
        sharedWorkspace: Boolean?,
    ): IsolationStart {
        val isolationEnabled = CodingWorkspace.isIsolationEnabled()
        // Throws when the resume names a managed worktree but isolation is off: no
        // merge step would run, so the change could never reach the checkout.
        val resumable = resumeWorktreeOf(taskId, resumeWorkspace, isolationEnabled)
        if (!isolationEnabled) {
            return IsolationStart(null, null)
        }
        if (sharedWorkspace == true) {
            // A shared directory is not a worktree, and reusing another task's tree is
            // exactly the attribution problem isolation removes. Refuse instead of
            // silently running the coding task in the legacy mirror.
            throw IllegalArgumentException(
                "--shared-workspace cannot be combined with --coding: a coding task runs in its " +
                    "own git worktree and merges the change into the checkout. Drop the flag, or " +
                    "set -Dbrowser4.agent.workspace.isolation=off to run in place."
            )
        }
        if (resumable != null) {
            val reopened = runCatching { WorkspaceIsolation.reopen(resumable, taskId) }
                .onFailure { logger.warn("Agent task {}: could not reopen worktree {}: {}", taskId, resumable, it.message) }
                .getOrNull()
                ?: throw IllegalStateException(
                    "task $taskId: the isolated worktree of the resumed task is gone ($resumable). Its " +
                        "unmerged changes are the only copy and cannot be recovered, so the task was not " +
                        "started. Re-run without --resume to start from the current checkout, or run " +
                        "`b4w recover --status` to see what is left."
                )
            // The lock is acquired on the MAIN checkout, not on the worktree.
            val lock = RepoLock.acquire(reopened.repoRoot, taskId)
            sweepWorktrees(reopened.repoRoot, exclude = resumable, taskId = taskId)
            logger.info("Agent task {}: resuming the isolated worktree at {}", taskId, resumable)
            return IsolationStart(reopened, lock)
        }
        val source = runCatching { CodingWorkspace.workspaceRoot }.getOrNull()
            ?: return IsolationStart(null, null)
        // Isolation was requested but cannot be provided: fail instead of silently
        // degrading. The per-task workspace is a mirror of the checkout (its module
        // entries link back into the real tree), so "no isolation" would write the user's
        // checkout with no merge step and no `merge`/`isolatedWorkspace` in the result.
        WorkspaceIsolation.isolationUnavailableReason(source)?.let { reason ->
            throw IllegalStateException("task $taskId: $reason")
        }
        // Throws when another coding task holds the checkout: running this one
        // unisolated would collide at merge time and in the Maven build cache.
        val lock = RepoLock.acquire(source, taskId)

        // Session-scoped reuse (plan S4-3): only when the previous task merged, and
        // only when the operator opted in. A refused/interrupted task keeps its tree
        // and the new task gets its own — unmerged work must stay inspectable.
        val sessionDir = if (CodingWorkspace.isSessionReuseEnabled()) {
            SessionWorktree.dirFor(source, sessionId)
        } else null
        sweepWorktrees(source, exclude = sessionDir, taskId = taskId)
        if (sessionDir != null && Files.isDirectory(sessionDir)) {
            val reusable = SessionWorktree.isReusable(
                runCatching { WorkspaceManifestStore().read(sessionDir) }.getOrNull()
            )
            if (reusable) {
                val reused = runCatching { WorkspaceIsolation.reopen(sessionDir, taskId) }.getOrNull()
                if (reused != null && reused.rebase()) {
                    logger.info("Agent task {}: reusing the session worktree {}", taskId, sessionDir)
                    return IsolationStart(reused, lock)
                }
                logger.info(
                    "Agent task {}: session worktree {} could not be reset; starting a task worktree",
                    taskId, sessionDir
                )
            } else {
                logger.info(
                    "Agent task {}: the session worktree {} has unmerged work; starting a task worktree",
                    taskId, sessionDir
                )
            }
        }
        val runId = sessionDir?.let { SessionWorktree.runIdFor(sessionId) } ?: taskId
        return runCatching { WorkspaceIsolation.begin(source, runId) }.fold(
            onSuccess = { IsolationStart(it, lock) },
            onFailure = { e ->
                logger.warn(
                    "Agent task {}: workspace isolation could not start ({}); running in the per-task workspace",
                    taskId, e.message
                )
                lock.release()
                IsolationStart(null, null)
            },
        )
    }

    /**
     * Reclaim stale worktrees (isolation plan S4). Runs while this task holds the
     * checkout lock, so nothing else can be using a worktree being removed.
     * Best-effort: a GC failure is logged and must never fail the task.
     */
    private fun sweepWorktrees(repoRoot: Path, exclude: Path?, taskId: String) {
        if (!WorktreeRetention.isEnabled()) return
        runCatching { WorktreeRetention.sweep(repoRoot, exclude = exclude) }
            .onSuccess { if (it.changed) logger.info("Agent task {}: {}", taskId, it.summary()) }
            .onFailure { logger.warn("Agent task {}: worktree gc failed: {}", taskId, it.message) }
    }

    /** One task's isolation handles: the worktree and the checkout lock guarding it. */
    private data class IsolationStart(
        val isolation: WorkspaceIsolation?,
        val lock: RepoLock?,
    )

    /**
     * Gate the isolated change and apply it to the main work tree (§D3/D4).
     *
     * A refused merge fails the task: reporting success while the change exists only
     * in a hidden worktree is exactly the "where did my work go?" failure this design
     * exists to prevent.
     */
    private suspend fun finishIsolation(
        agent: PerceptiveAgent,
        status: AgentTaskStatus,
        isolation: WorkspaceIsolation,
    ) {
        status.sourceRepo = isolation.repoRoot.toString()
        status.isolatedWorkspace = isolation.isolatedRoot.toString()
        status.isolationMode = "worktree"
        val changed = isolation.changedFiles()
        // Every verdict this run recorded: a change spanning ecosystems is covered by
        // more than one, and no single module covers both.
        val verdicts = (agent as? BasicBrowserAgent)?.let { a ->
            a.innerVerdictJsonList.ifEmpty { listOfNotNull(a.lastInnerVerdictJson) }
        }.orEmpty()
        val decision = IsolationGate.evaluate(changed, verdicts, worktree = isolation.isolatedRoot)
        if (!decision.allow) {
            markIsolationRefused(status, isolation, decision.reason, changed)
            return
        }
        // Boot probe (plan §D9): a change that compiles can still fail to start.
        // Opt-in (`browser4.agent.isolation.shadowBoot`); `auto` probes boot-chain
        // changes only. An unavailable probe is skipped, a failed one refuses the merge.
        val shadow = withContext(Dispatchers.IO) {
            runCatching { ShadowBoot.verify(isolation.repoRoot, isolation.isolatedRoot, changed) }
                .getOrElse { e -> ShadowBoot.Outcome(false, false, "shadow boot failed: ${e.message}") }
        }
        if (!shadow.ok) {
            val reason = if (shadow.logTail.isBlank()) shadow.reason else "${shadow.reason}\n${shadow.logTail}"
            markIsolationRefused(status, isolation, reason, changed)
            return
        }
        if (!shadow.skipped) {
            logger.info("Agent task {}: {}", status.id, shadow.reason)
        }
        val outcome = isolation.applyToMain(status.id)
        status.isolationPatch = outcome.patchPath
        if (!outcome.ok) {
            markIsolationRefused(status, isolation, outcome.message, outcome.changedFiles.ifEmpty { changed })
            return
        }
        status.isolationMerge = "applied"
        logger.info(
            "Agent task {}: merged {} file(s) into {} (patch: {})",
            status.id, outcome.changedFiles.size, isolation.repoRoot, outcome.patchPath
        )
        // The gate's decision used to reach an observer only after the task ended, as
        // `status.isolationMerge`. Exporting it as a step (issue #652) means a supervisor
        // sees "the change was accepted into the checkout" while the run is finalizing —
        // and, on a refusal, why, before the failure lands.
        recordStructuredEvent(
            status,
            AgentTaskEvent.TYPE_ISOLATION_MERGE,
            detail = mapOf(
                "decision" to "applied",
                "changedFiles" to outcome.changedFiles.size,
                "patch" to outcome.patchPath,
            ),
            text = "merged ${outcome.changedFiles.size} file(s) into ${isolation.repoRoot}",
        )
    }

    /** Fail the task and name where the unmerged change lives. */
    private fun markIsolationRefused(
        status: AgentTaskStatus,
        isolation: WorkspaceIsolation,
        reason: String,
        changedFiles: List<String>,
    ) {
        status.isolationMerge = "refused"
        val detail = "Changes were NOT applied to ${isolation.repoRoot}: $reason. " +
            "The isolated worktree is kept at ${isolation.isolatedRoot}."
        logger.warn("Agent task {}: {}", status.id, detail)
        status.failed(ResourceStatus.SC_EXPECTATION_FAILED)
        status.failureReason = detail
        status.message = detail
        status.deliverables = changedFiles.takeIf { it.isNotEmpty() } ?: status.deliverables
        recordStructuredEvent(
            status,
            AgentTaskEvent.TYPE_ISOLATION_MERGE,
            detail = mapOf(
                "decision" to "refused",
                "changedFiles" to changedFiles.size,
                "reason" to reason,
                "isolatedWorkspace" to isolation.isolatedRoot.toString(),
            ),
            text = "refused: $reason",
        )
    }

    /**
     * The files THIS run wrote, for a run that ended without a completion report.
     *
     * Reads the run's mutation log (the authoritative record, already free of
     * scratch/agent-state paths) and falls back to files modified since the task
     * started. The previous version listed every file in the workspace, so a reused
     * workspace reported earlier tasks' CSVs and reports as this run's deliverables
     * (2026-10-28 baseline).
     */
    private fun currentRunDeliverables(agent: PerceptiveAgent, status: AgentTaskStatus): List<String> {
        val mutations = runCatching {
            (agent as? BasicBrowserAgent)?.agentToolManager?.codingFs?.mutationsSnapshot()
                ?.map { it.path }
                .orEmpty()
        }.getOrDefault(emptyList())
        return deliverableFilesOf(status.workspace, status.startedTime, mutations)
    }

    private suspend fun executeSerialized(
        plainCommand: String,
        status: AgentTaskStatus,
        noopLimit: Int? = null,
        coding: Boolean? = null,
        freshWorkspace: Boolean? = null,
        sharedWorkspace: Boolean? = null,
        access: AccessPreset? = null,
        unattended: Boolean = true,
        resumeTaskId: String? = null,
        tokenBudget: Long? = null,
        addDirs: List<Path> = emptyList(),
        unrestricted: Boolean? = null,
        rewindTaskId: String? = null,
        workspace: Path? = null,
        intent: Boolean? = null,
        providerName: String? = null,
        modelName: String? = null,
        reasoningEffort: String? = null,
        requireLogin: String? = null,
        strictLogin: Boolean = false,
    ) {
        val agent = session.companionAgent

        // `agent run --resume <id>`: seed this NEW run from the interrupted task's
        // checkpoint — its instruction, workspace and files. The old conversation
        // died with the process, so this is the only continuity there is. Resolved
        // before the per-task flags so an omitted --coding / --access inherits what
        // the interrupted task ran with.
        val resume = resumeTaskId?.trim()?.takeIf { it.isNotEmpty() }?.let { id ->
            // The cache holds this runner's restored rows; the shared JSONL is the
            // fallback for a checkpoint that belongs to another session's runner
            // (the CLI resumes through whichever session it is attached to).
            val prior = getStatus(id)
                ?: runCatching { persistence.readAll().lastOrNull { it.id == id } }.getOrNull()
                ?: throw IllegalArgumentException(
                    "No checkpoint for task '$id': this backend does not know it " +
                        "(it may have run on another backend, or the row expired)."
                )
            resumeCheckpointOf(prior).also {
                logger.info(
                    "Agent task {} (session={}): resuming {} (workspace={}, files={})",
                    status.id, session.uuid, id, it.workspace, it.files.size
                )
            }
        }
        val instruction = resume?.let { resumeInstruction(plainCommand, it) } ?: plainCommand
        // What this session already did, as the ACTUAL conversation of its earlier
        // tasks (`## Session context`): what was asked, the model's messages, every
        // tool call with its result, and the steering lines typed into them. Empty for
        // the first task of a session (so a one-shot `agent run` is byte-identical to
        // before) and whenever the feature is switched off. Over budget the older turns
        // are first compacted by the model with the session-memory instruction, so the
        // next prompt inherits the context without growing without bound.
        // `agent run --rewind <task-id>`: continue from an earlier point of THIS session's
        // conversation (pi's navigateTree). The abandoned tail is folded into a branch
        // summary so what the branch tried survives the rewind, and the rewound base is
        // installed before the prompt/messages are built.
        rewindTaskId?.trim()?.takeIf { it.isNotEmpty() }?.let { targetId ->
            require(resumeTaskId.isNullOrBlank()) {
                "rewindTaskId and resumeTaskId cannot be combined: rewind continues this session's " +
                    "conversation, resume starts a new run from another task's workspace"
            }
            val conversation = conversation ?: throw IllegalArgumentException(
                "agent run --rewind needs the session conversation, which is disabled " +
                    "(browser4.agent.session.contextEnabled=false)"
            )
            val checkpoint = conversation.rewindStartOf(targetId) ?: throw IllegalArgumentException(
                "No conversation checkpoint for task '$targetId': this backend does not know it, or it " +
                    "was created before the process restarted (rewind needs the live session; use " +
                    "--resume <task-id> to start a new run from that task's workspace instead)"
            )
            val current = conversation.messageHistory()
            val abandoned = if (current.size > checkpoint.size && current.take(checkpoint.size) == checkpoint) {
                current.drop(checkpoint.size)
            } else {
                emptyList()
            }
            val rewound = if (abandoned.isEmpty()) {
                checkpoint
            } else {
                val summary = (agent as? RobustBrowserAgent)?.compressSessionMemory(
                    conversation.branchSummaryInstruction(),
                    conversation.renderMessagesForSummary(abandoned),
                )
                val note = if (!summary.isNullOrBlank()) {
                    "## Branch summary (the session was rewound to task $targetId; that branch is abandoned)\n\n" +
                        summary.trim()
                } else {
                    "## Branch summary\n\nThe session was rewound to task $targetId. The abandoned branch " +
                        "could not be summarized; do not repeat it blindly."
                }
                checkpoint + dev.langchain4j.data.message.UserMessage.from(note)
            }
            conversation.replaceConversationMessages(rewound)
            (agent as? RobustBrowserAgent)?.sessionMessages = rewound
            logger.info(
                "Agent task {} (session={}): rewound to before task {} — {} message(s), {} abandoned summarized={}",
                status.id, session.uuid, targetId, rewound.size, abandoned.size, abandoned.isNotEmpty(),
            )
        }
        val sessionBlock = sessionBlockFor(agent, status)
        val effectiveInstruction =
            if (sessionBlock.isEmpty()) instruction else "$instruction\n\n$sessionBlock"
        // Record the task boundary only now: the block above must contain the earlier
        // tasks, not this one. The user's own text is what the transcript carries — the
        // appended `## Session context` block (and a `## Resume context` block) are ours,
        // and recording them would nest blocks in the next task's prompt.
        conversation?.beginTask(
            plainCommand.ifBlank { resume?.let { "resume ${it.taskId}" }.orEmpty() },
            status.id,
        )
        val codingMode = coding ?: resume?.codingMode ?: false
        val accessPreset = access ?: resume?.accessPreset?.let { AccessPreset.parse(it) }
        // Extra folders granted to THIS task (`agent run --add-dir`). Explicit values win; an
        // omitted flag on a resumed run inherits the interrupted task's grant, the same way the
        // preset and the workspace do — a resume that silently lost its folders would fail on the
        // exact paths the new instruction tells it to continue with.
        val addedDirs: List<Path> = addDirs.ifEmpty {
            resume?.additionalDirs.orEmpty().mapNotNull { runCatching { Path.of(it) }.getOrNull() }
        }
        // `agent run --unrestricted`: an explicit per-task opt-in to run with the current OS user's
        // own permissions. Inherited on resume exactly like the preset and the added folders, and
        // never widened for another task: the policy is applied and restored per task below.
        val effectiveUnrestricted: Boolean = unrestricted ?: resume?.unrestricted ?: false

        // The companion agent keeps ONE cumulative stateHistory across every task
        // executed in the session. Remember where this task's states begin so the
        // published history never leaks states from earlier tasks (a running
        // status must not serialize other tasks' states either — its history is
        // refreshed as a task-scoped snapshot below, never the live list).
        val startIndex = agent.stateHistory.size

        // Set once agent.run() has returned. Events the collector drains after that
        // point are stale: they must not overwrite the final result message or the
        // detached final snapshot taken in the finally block below.
        val runHasReturned = AtomicBoolean(false)

        // The task's isolated worktree (coding tasks only). Declared here because the
        // catch/finally paths must still report where the unmerged change lives.
        var isolation: WorkspaceIsolation? = null
        // The checkout lock taken for this task, released in the finally.
        var repoLock: RepoLock? = null

        // B2: names the phases around the tool loop. The four buckets only cover the loop,
        // so without this the setup/isolation/merge/finalize time stays anonymous — on the
        // four measured tasks that was 9% of the wall clock, and any "do more work while
        // waiting" decision needs those seconds to have names.
        val phaseClock = RunPhaseClock()

        // C1: the speculative-build counters are process-wide. The task reports the delta
        // between entry and exit, otherwise the second task in a JVM inherits the first one's
        // numbers and an A/B cannot tell the arms apart.
        val speculativeAtStart = MavenBuildSupport().speculativeStats()

        try {
            // `agent run --workspace <dir>` names the task workspace itself, so it cannot be
            // combined with the two flags that also name one. Refused here (inside the task's
            // error handling) so the row ends as a failed task carrying the repair hint instead
            // of a cancelled/queued row nobody can explain.
            requireCompatibleWorkspaceFlags(workspace, resumeTaskId, sharedWorkspace)
            status.refresh(ResourceStatus.SC_PROCESSING)
            // Record the submitted instruction HERE, before anything can fail: the
            // terminal path remembers cancelled and failed runs (they are exactly the
            // context the next task needs), and it skips a task whose instruction is
            // unknown. Set only in `executeAgentCommand` it was still null when a setup
            // step threw (access policy, workspace rebind), so those attempts vanished
            // from the session instead of being remembered. Neither appended block is
            // part of what the user submitted.
            status.submittedTask = stripResumeBlock(stripSessionBlock(effectiveInstruction))
            // Record what this run is: the effective flags decide a later resume's
            // inheritance, and `resumedFrom` links the two task ids.
            status.codingMode = codingMode
            status.accessPreset = accessPreset?.id
            status.unrestricted = effectiveUnrestricted
            status.addedDirs = addedDirs.map { it.toString() }.takeIf { it.isNotEmpty() }
            status.resumedFrom = resume?.taskId
            // Which conversation this task belongs to (the operator surfaces group by it)
            // and whether the caller named the directory it runs in (`--workspace`) or the
            // runner chose a per-task one. Recorded before the workspace is computed below
            // because the sidebar needs both even for a task that never starts.
            status.sessionId = contextKey ?: session.uuid.toString()
            status.workspaceExplicit = workspace != null
            // The submit-time row says "created"; record the transition to
            // "in progress" immediately so a restart cannot revive a task that had
            // already started as if it were still queued.
            persistProgress(status, force = true)
            val taskText = plainCommand.ifBlank { resume?.instruction.orEmpty() }.ifBlank { instruction }
            recordLifecycle(status, AgentTaskEvent.TYPE_STARTED, taskText)
            // Name the run while it is still warming up (browser start, first model round):
            // one small request of its own, never on the task's critical path.
            titleTaskAsync(status, taskText)

            // Per-task flags. Explicit values win; a null resets any stale
            // override left over from a previous task (the companion agent is
            // shared across tasks).
            (agent as? RobustBrowserAgent)?.let {
                it.noopLimitOverride = noopLimit
                // Per-task "next step intent" switch (`command.run(intent=…)`,
                // `?intent=` on the REST command endpoint): the live views render the
                // one-line purpose the model states with each tool call, and asking for
                // that line costs tokens — so a caller that hides it must also stop
                // paying for it.
                it.stepIntentOverride = intent
                if (intent != null) {
                    logger.info("Agent task {} (session={}): step intent {}", status.id, session.uuid, intent)
                }
                // Per-task token budget (`agent run --token-budget`): a per-run
                // override, NOT a process-wide config write — the next task in this
                // session (or another session) must keep the configured default. The
                // runner clears it in its finally.
                it.tokenBudgetOverride = tokenBudget
                if (tokenBudget != null) {
                    logger.info("Agent task {} (session={}): token budget overridden to {}", status.id, session.uuid, tokenBudget)
                }
                if (noopLimit != null) {
                    logger.info("Agent task {} (agentSession={}): noop limit overridden to {}", status.id, session.uuid, noopLimit)
                }
                // Per-task workspace isolation (P1-1): EVERY task gets its own
                // workspace, so files from earlier runs can never be mistaken for this
                // run's deliverables (the 2026-10-28 baseline reported a CSV written 36
                // minutes earlier) and `coding_listDir` no longer shows a previous
                // task's 125 scratch scripts. The docs have promised this since
                // agent.md/agent-workspace.md were written; the code only did it for
                // --fresh-workspace.
                //
                //   --resume <id>       → the interrupted task's workspace (its files
                //                         are what the new run continues from)
                //   --shared-workspace  → the old `<baseDir>/workspace` (explicit opt-in;
                //                         that is the agent's initial/restored root)
                //   otherwise           → `<baseDir>/workspace.<taskId>`
                //
                // --fresh-workspace is still accepted and is now the default behaviour;
                // its old `workspace.fresh.*` directory is no longer created.
                //
                // Coding tasks run in a git worktree (self-development isolation plan
                // §D1): the worktree IS the task workspace, so it must be created
                // BEFORE the rebind. Failure to start isolation is logged and falls
                // back to the per-task directory — never to "write straight into the
                // user's checkout".
                //
                // The rebind happens BEFORE the access policy is applied below:
                // `applyAccessPolicy` loads `<workspace>/.browser4/access-policy.json` and
                // rebuilds the coding components from the *current* workspace root, so
                // applying it first read the previous (usually shared) workspace's file.
                // No tool can run between the two calls — the task thread starts after
                // this block — so the components rebuilt here with the previous policy
                // are never dispatched.
                // The worktree creation is often seconds (git + checkout) and used to be
                // part of the anonymous residue: mark it as its own share of setup.
                phaseClock.mark(RunPhase.ISOLATION)
                // `--workspace <dir>` is used in place: the caller named the tree, so there is no
                // task-owned copy to isolate and no merge to apply (`--coding` included — a
                // non-git corpus is a legitimate coding target). The backend checkout is refused
                // earlier by TaskWorkspaceOverride, so this can never silently disable the
                // self-development worktree.
                val started = if (codingMode && workspace == null) {
                    startIsolation(status.id, session.uuid.toString(), resume?.workspace, sharedWorkspace)
                } else IsolationStart(null, null)
                repoLock = started.lock
                // Back to SETUP: the rebind/policy work below is setup, not isolation.
                phaseClock.mark(RunPhase.SETUP)
                val startedIsolation = started.isolation
                isolation = startedIsolation
                it.workspaceIsolation = startedIsolation
                // Publish the live isolation facts BEFORE the run: `agent status` used to
                // learn the worktree only when the merge decided its fate, so an operator
                // watching a long coding task could not tell where its files were, and a
                // client could not tell "not applicable" from "in progress".
                startedIsolation?.let { iso ->
                    status.sourceRepo = iso.repoRoot.toString()
                    status.isolatedWorkspace = iso.isolatedRoot.toString()
                    status.isolationMode = "worktree"
                    status.isolationMerge = "pending"
                    runCatching { persistProgress(status, force = true) }
                        .onFailure { e ->
                            logger.warn("Agent task {}: persisting the pending isolation row failed: {}", status.id, e.message)
                        }
                }
                val taskWorkspace = startedIsolation?.isolatedRoot
                    ?: taskWorkspaceFor(it.baseDir, status.id, resume?.workspace, sharedWorkspace, workspace)
                if (taskWorkspace != null) {
                    java.nio.file.Files.createDirectories(taskWorkspace)
                    it.workspaceDirOverride = taskWorkspace
                    // Publish the directory NOW, not only once the agent loop starts: a task
                    // that fails during setup (policy, sandbox) must still be attributable to
                    // the workspace it was about to write, and the session sidebar groups by
                    // exactly this field.
                    status.workspace = taskWorkspace.toString()
                    // The explicit flag suppresses the coding workspace mirror: linking the
                    // checkout's modules into a caller-named directory would put the repo's
                    // reactor entries into (for example) a data corpus.
                    it.agentToolManager.rebindWorkspace(taskWorkspace, explicit = workspace != null)
                    logger.info(
                        "Agent task {} (session={}): workspace at {} (resume={}, shared={}, explicit={}, isolation={})",
                        status.id, session.uuid, taskWorkspace, resume != null, sharedWorkspace == true,
                        workspace != null, startedIsolation?.let { "worktree" } ?: "none"
                    )
                } else {
                    // `--shared-workspace` keeps the agent's initial/restored root. Every finished
                    // task already rebinds back to `<baseDir>/workspace` in the finally below (with
                    // `explicit=false`), so no rebind is needed here.
                    status.workspace = it.agentToolManager.workspaceRoot.toString()
                    logger.info(
                        "Agent task {} (session={}): shared workspace at {} (--shared-workspace)",
                        status.id, session.uuid, it.agentToolManager.workspaceRoot
                    )
                }
                // Per-task access policy (`command.run(access=…, unattended=…)`). Applied
                // before any tool call and after the workspace rebind above, so the policy
                // file and the rebuilt coding components both point at the workspace this
                // task actually runs in. An explicit preset wins; otherwise an unattended
                // job derives the documented default (`full` with network) and a watched
                // TTY run keeps the server-wide policy. The finally below restores the
                // server default either way, so a companion agent shared across tasks
                // never inherits the previous task's grant.
                val basePolicy = when {
                    accessPreset != null -> AgentAccessPolicy.serverDefault.withTaskOverrides(accessPreset)
                    unattended -> AgentAccessPolicy.unattendedDefault
                    else -> AgentAccessPolicy.serverDefault
                }
                // Extra folders (`agent run --add-dir`) join the boundary for THIS task only: the
                // grant is scope, not power — the preset above still decides whether a write there
                // is possible. Applied here, after the workspace rebind, so the boundary is built
                // once for the workspace this task really runs in.
                val effectivePolicy = basePolicy.withAdditionalDirs(addedDirs)
                if (accessPreset == null && unattended) {
                    ai.platon.pulsar.coding.PermissionAudit.writeEvent(
                        tool = "coding.access",
                        code = ai.platon.pulsar.coding.PermissionAudit.CODE_ACCESS_APPROVED,
                        detail = "unattended default: preset=${effectivePolicy.preset.id} " +
                            "allowNetwork=${effectivePolicy.allowNetwork} source=default task=${status.id}",
                    )
                }
                // `--unrestricted` is the last word: the pass-through policy (full preset, no
                // protected/sensitive rails, external access, network and destructive commands
                // allowed; the coding shell's command allow-list lifted) is applied
                // on top of the preset and the added folders. It is audited, because "run with the
                // operator's own permissions" is exactly the grant a reviewer must be able to find
                // later.
                val taskPolicy = if (effectiveUnrestricted) {
                    ai.platon.pulsar.coding.PermissionAudit.writeEvent(
                        tool = "coding.access",
                        code = ai.platon.pulsar.coding.PermissionAudit.CODE_ACCESS_APPROVED,
                        detail = "unrestricted: task=${status.id} source=flag " +
                            "basePreset=${effectivePolicy.preset.id}",
                    )
                    effectivePolicy.withUnrestricted()
                } else {
                    effectivePolicy
                }
                // The task type is a permission input, not just a prompt hint: `--coding` selects the
                // coding isolation profile (read like the user, write only the workspace plus build
                // caches), browse keeps the minimal profile. `applyAccessPolicy` rebuilds the shell,
                // so the backend is chosen from the mode on the very next tool call.
                val policyWithMode = if (codingMode) {
                    taskPolicy.copy(mode = ai.platon.pulsar.coding.AgentMode.CODING)
                } else {
                    taskPolicy.copy(mode = ai.platon.pulsar.coding.AgentMode.BROWSE)
                }
                it.agentToolManager.applyAccessPolicy(policyWithMode, status.id)
                // Browser channel selection: a browsing task chooses the browser channel it
                // drives (b4.selectChannel) before b4.run may drive one, so the first `goto`
                // no longer launches a fresh headless Chrome by default. Armed here — after the
                // policy, which decides whether the task may use the `b4` tools at all — and
                // cleared in the finally, so a companion agent shared across tasks never
                // inherits a previous task's choice. Coding tasks are exempt; so is a backend
                // with the switch off (`browser4.agent.channelSelection.enabled=false`).
                val channelSelectionEnabled = runCatching {
                    session.sessionConfig.getBoolean(CHANNEL_SELECTION_ENABLED_KEY, true)
                }.getOrDefault(true)
                if (!codingMode && channelSelectionEnabled &&
                    policyWithMode.allowsTool("b4", "run") &&
                    policyWithMode.allowsTool("b4", "selectChannel")
                ) {
                    // The second argument puts the decision on THIS task's step log: the
                    // executor cannot reach the runner's log, and the log is where a supervisor
                    // or `agent trace` reads the channel next to the commands it explains.
                    it.agentToolManager.armChannelSelection(
                        status.id,
                        { selection -> recordChannelSelectionEvent(status, selection) },
                        requiredLoginUrl = requireLogin,
                        strictLogin = strictLogin,
                    )
                } else {
                    it.agentToolManager.clearChannelSelection(status.id)
                }
                // Point the trace at the task: the run dir is keyed by the agent's uuid and
                // start time, so without this row a reviewer holding the task id cannot find
                // the process behind it (issue #652, gap 5).
                runCatching { it.traceRunDir?.let { dir -> AgentTraceIndex.shared().record(status.id, dir) } }
                    .onFailure { error -> logger.debug("indexing the trace of {} failed: {}", status.id, error.message) }
                // The approval queue is per task (applyAccessPolicy builds a fresh one), so the
                // observer is installed here and cleared in the finally: a `coding.requestAccess`
                // that waits for an operator becomes a step of THIS task's stream instead of a
                // fact only a poller of `GET /api/agent/{taskId}/access` can find (#652, P1-6).
                it.agentToolManager.accessApprovals?.observer = { event ->
                    runCatching { recordAccessEvent(status, event) }
                        .onFailure { error -> logger.warn("recording an access decision failed: {}", error.message) }
                }
                // The question queue is per task too (`system.askUser`): the observer turns
                // "waiting for an answer" into a step and mirrors the live question onto the
                // status row, so `agent status` / `command.status` can say the run is blocked
                // on the operator instead of merely slow. Cleared in the finally, which also
                // cancels a question still waiting when the task ends.
                val askUserEnabled = runCatching {
                    session.sessionConfig.getBoolean(ASK_USER_ENABLED_KEY, true)
                }.getOrDefault(true)
                if (askUserEnabled) {
                    it.agentToolManager.beginUserQuestions(status.id).observer = { event ->
                        runCatching { recordUserQuestionEvent(status, event) }
                            .onFailure { error ->
                                logger.warn("recording a question event failed: {}", error.message)
                            }
                    }
                }
                // Explicit coding flag, never auto-detected: the coding flag is
                // opt-in per call (`command_run`'s coding argument, e.g. the CLI's
                // agent run --coding). A resumed run inherits it from its checkpoint.
                it.codingMode = codingMode
                if (codingMode) {
                    logger.info("Agent task {} (agentSession={}): coding mode (explicit) — skipping driver health check and page navigation", status.id, session.uuid)
                }
                // Live step feed and steering for THIS task. Cleared in the finally
                // below: the companion agent outlives the task and is shared by
                // every other caller of the session.
                it.runEventListener = { event ->
                    recordRunEvent(status.id, event)
                    // Stash the last model.text verbatim on the live status so the
                    // terminal `/api/commands/{id}/result` response can carry it even
                    // if the bounded event log (1000-event ring) later evicts it —
                    // the model's full Markdown conclusion must not disappear just
                    // because a long coding run happened afterwards.
                    if (event.type == AgentRunEvent.MODEL_TEXT && !event.text.isNullOrBlank()) {
                        status.finalModelText = event.text
                    }
                    // The same events are the session's conversation: every model
                    // message, tool call and tool result is remembered for the next
                    // task. Steering arrives as a STEER event, so it is recorded once.
                    runCatching { conversation?.noteEvent(event) }
                        .onFailure { error -> logger.warn("Recording a session turn failed: {}", error.message) }
                }
                it.steeringSource = { drainInputs(status.id) }
                // Follow-ups are delivered only when the loop would stop, so the run
                // continues the same conversation instead of starting a second task.
                it.followUpSource = { drainFollowUps(status.id) }
                // Goal mode: the operator's goal changes (there is no other channel), and
                // the live goal view the agent publishes as the plan progresses — so
                // `command.status`, `/goal` and `agent supervise` can answer "what is this
                // run for, and is it still on it" without reading its steps.
                it.goalAmendmentSource = { drainGoalAmendments(status.id) }
                it.goalListener = { view -> status.goal = view }
            }

            // Create and wire up ServerSideAgentEventHandlers for this command
            val serverSideAgentEventHandlers = DefaultServerSideAgentEventHandlers()
            status.serverSideAgentEventHandlers = serverSideAgentEventHandlers

            // Start with an empty task-scoped snapshot (never the live cumulative list).
            status.agentHistory = taskScopedHistory(agent.stateHistory, startIndex)

            phaseClock.mark(RunPhase.RUN)
            supervisorScope {
                // Start a child coroutine to collect events and update status
                val eventCollectorJob = launch {
                    try {
                        serverSideAgentEventHandlers.eventFlow.collect { event ->
                            status.emitEvent(event.eventType)
                            if (!runHasReturned.get()) {
                                status.agentHistory = taskScopedHistory(agent.stateHistory, startIndex)
                            }
                            // The CLI engine reports its executed-tool count with the
                            // throttled progress events (every 5 calls): surface it as
                            // live progress and persist the snapshot, so a long run is
                            // observable and survivable.
                            (event.metadata["toolExecutions"] as? Number)?.let {
                                status.toolExecutions = it.toInt()
                            }
                            persistProgress(status)
                            logger.debug("Collected event {} for agent task {} (agentSession={})", event.eventType, status.id, session.uuid)
                        }
                    } catch (e: CancellationException) {
                        logger.debug("Event collector cancelled for agent task {}", status.id)
                        throw e
                    } catch (e: Exception) {
                        logger.error("Error collecting events for agent task {} (agentSession={})", status.id, session.uuid, e)
                    }
                }

                try {
                    // Bind server-side agent event handlers to THIS coroutine so multiple commands can run concurrently.
                    AgentEventBus.withServerSideAgentEventHandlers(serverSideAgentEventHandlers) {
                        if (runDispatcher != null) {
                            withContext(runDispatcher) {
                                executeAgentCommand(effectiveInstruction, status, agent, runHasReturned, startIndex, codingMode, freshWorkspace, providerName, modelName, reasoningEffort)
                            }
                        } else {
                            executeAgentCommand(effectiveInstruction, status, agent, runHasReturned, startIndex, codingMode, freshWorkspace, providerName, modelName, reasoningEffort)
                        }
                    }
                } finally {
                    // Cancel event collector when command completes
                    eventCollectorJob.cancel()
                }
            }

            // Isolation merge (plan S1). Reaching this line means the run itself
            // finished without throwing — the only point at which a patch may reach
            // the main work tree. A refused merge fails the task here, before the
            // finally block publishes the terminal state.
            phaseClock.mark(RunPhase.MERGE)
            isolation?.let { iso ->
                runCatching { finishIsolation(agent, status, iso) }
                    .onFailure { e ->
                        logger.warn("Agent task {}: isolation merge failed: {}", status.id, e.message)
                        val changed = runCatching { iso.changedFiles() }.getOrDefault(emptyList())
                        markIsolationRefused(status, iso, "isolation merge failed: ${e.message}", changed)
                    }
            }
        } catch (e: CancellationException) {
            logger.warn("Agent task {} cancelled: {}", status.id, e.message)
            status.failed(ResourceStatus.SC_EXPECTATION_FAILED)
            // The CancellationException message is the coroutine's own name
            // ("StandaloneCoroutine was cancelled") — internal noise that told
            // the CLI user nothing about why the task ended. Report the fact,
            // and mark the row as user-facing "cancelled" so `agent status`
            // word and `failed` stay distinguishable.
            status.cancelled = true
            status.failureReason = CANCELLED_MESSAGE
            status.message = CANCELLED_MESSAGE
            // Keep what the run already produced: a cancel is not a reason to lose
            // the deliverables that are already on disk. Attributed to THIS task —
            // files from earlier runs in a shared workspace are not ours to claim.
            status.deliverables = currentRunDeliverables(agent, status).takeIf { it.isNotEmpty() }
            // The change exists only in the isolated tree: say so, or the caller reads
            // "workspace: <repo>" and finds nothing there.
            isolation?.let { iso ->
                status.sourceRepo = iso.repoRoot.toString()
                status.isolatedWorkspace = iso.isolatedRoot.toString()
                status.isolationMode = "worktree"
                status.isolationMerge = "refused"
            }
            throw e
        } catch (e: Throwable) {
            logger.error("Failed to execute agent command: {} (agentSession={})", plainCommand, session.uuid, e)
            status.failed(ResourceStatus.SC_EXPECTATION_FAILED)
            status.failureReason = "${e.javaClass.simpleName}: ${e.message}"
            status.message = e.message
            // A budget/step abort used to report a bare failure with `filesChanged`
            // empty although the data was already written (2026-10-28: a complete
            // 20×75 CSV, task reported as `failed (417)` with no artifacts).
            status.deliverables = currentRunDeliverables(agent, status).takeIf { it.isNotEmpty() }
            isolation?.let { iso ->
                status.sourceRepo = iso.repoRoot.toString()
                status.isolatedWorkspace = iso.isolatedRoot.toString()
                status.isolationMode = "worktree"
                status.isolationMerge = "refused"
            }
            // Persist the terminal row NOW. The finally block below runs task bookkeeping
            // (endTask, workspace reset, policy reset) before it appends again, and a
            // status poll landing in that window used to read the last RUNNING row from
            // disk — reporting the generic interruption message instead of this reason
            // (observed 2026-10-28: a NOOP_LIMIT abort reported as a server restart).
            runCatching { onStatusChanged(status) }
                .onFailure { logger.warn("persisting failed status for {} failed: {}", status.id, it.message) }
        } finally {
            // Everything from here to the status persist is the run's tail: manifest
            // endTask, history strip, result assembly. Measured, because it is the last
            // anonymous block between the loop and the answer.
            phaseClock.mark(RunPhase.FINALIZE)
            // Release the checkout lock first: a slow manifest/persistence write must
            // not keep the next coding task blocked on a finished one.
            runCatching { repoLock?.release() }
                .onFailure { logger.warn("could not release the coding lock: {}", it.message) }
            // Reset the per-task overrides: the companion agent is shared with callers
            // outside this runner's mutex (chat, direct agent tools), and a stale
            // --noop-limit override would silently change those runs too.
            (agent as? RobustBrowserAgent)?.let {
                // Hand the conversation this task produced back to the session (pi's
                // continuous conversation): the next task continues it. Done before the
                // per-task state is detached, and a run that produced nothing leaves the
                // previous conversation in place.
                runCatching { conversation?.adoptConversationMessages(it.takeCapturedMessages()) }
                    .onFailure { error -> logger.warn("Recording the session conversation failed: {}", error.message) }
                it.sessionMessages = null
                it.noopLimitOverride = null
                // Per-task budget: cleared so the next task in this session goes back
                // to the configured default (a task-level choice must not leak).
                it.tokenBudgetOverride = null
                it.codingMode = false
                // Per-task intent switch: cleared like the other overrides, so a task
                // that hid the intent line does not hide it for the next one.
                it.stepIntentOverride = null
                // Detach this task's live feed and steering queue: the companion
                // agent is shared, and a stale listener would keep reporting into
                // a finished task's log (and a stale steering source would drain
                // another task's messages).
                it.runEventListener = null
                it.steeringSource = null
                it.followUpSource = null
                // The approval queue is dropped by resetAccessPolicy below; clear the
                // observer first so nothing reports into a finished task's log.
                it.agentToolManager.accessApprovals?.observer = null
                // Cancel a question the task was still waiting on and drop the queue: the
                // tool returns `not answered: task cancelled` instead of leaving the run
                // parked, and the next task starts with no stale question.
                runCatching { it.agentToolManager.resetUserQuestions() }
                    .onFailure { w -> logger.warn("reset user questions failed: {}", w.message) }
                // Write point 3 (§6.1): record the terminal task state in the
                // workspace manifest. Done from finally so cancelled/failed runs
                // are still recorded.
                val taskStatus = when {
                    status.cancelled -> ai.platon.pulsar.coding.TaskStatus.CANCELLED
                    status.failureReason != null -> ai.platon.pulsar.coding.TaskStatus.FAILED
                    else -> ai.platon.pulsar.coding.TaskStatus.COMPLETE
                }
                // A row that still says "pending" means no merge decision was recorded:
                // nothing reached the checkout, and a terminal row must never claim a merge
                // was still in flight.
                if (status.isolationMerge == "pending") {
                    status.isolationMerge = if (isolation != null) "refused" else null
                }
                runCatching {
                    it.agentToolManager.endTask(
                        status.id,
                        taskStatus,
                        merge = status.isolationMerge,
                        patch = status.isolationPatch,
                        preRef = isolation?.let { iso -> ai.platon.pulsar.coding.WorkspaceIsolation.preRef(status.id) },
                    )
                }.onFailure { logger.warn("endTask failed for {}: {}", status.id, it.message) }
                // Drop the isolation handle: the companion agent is shared, and a stale
                // worktree reference would make the next task write into this one's tree.
                it.workspaceIsolation = null
                // Reset the fresh-workspace override (if any) back to the default
                // workspace so subsequent tasks in this session don't inherit it.
                if (it.workspaceDirOverride != null) {
                    val default = it.baseDir.resolve("workspace")
                    java.nio.file.Files.createDirectories(default)
                    it.workspaceDirOverride = null
                    runCatching { it.agentToolManager.rebindWorkspace(default) }
                        .onFailure { w -> logger.warn("reset workspace failed: {}", w.message) }
                }
                // Restore the server-wide policy: the next task decides its own grant.
                runCatching { it.agentToolManager.resetAccessPolicy() }
                    .onFailure { w -> logger.warn("reset access policy failed: {}", w.message) }
                // Drop the channel-selection gate the same way: the next task selects afresh.
                runCatching { it.agentToolManager.clearChannelSelection(status.id) }
                    .onFailure { w -> logger.warn("clearing channel selection failed: {}", w.message) }
            }
            // Machine-readable failure semantics (P0-6): the code and the resume
            // affordance are derived from the terminal state while it is still in
            // hand, so `agent result` can exit non-zero with a reason instead of prose
            // only, and the `task.failed` step carries the same code.
            // Assigned unconditionally: a `null` must CLEAR the field instead of
            // leaving the value of an earlier task in place. The agent is shared by
            // every task of an interactive session, and a run that was cancelled (or
            // failed) before it installed its budget reports `null` - a supervisor
            // must see "unknown", never the previous task's limit.
            status.effectiveTokenBudget = (agent as? RobustBrowserAgent)?.lastRunTokenBudget
            // N3 + B2: the run's attribution travels with the result, so "where did the
            // six minutes go" is answerable from `agent result` alone. The four buckets
            // say where the tool loop spent its time; `phases` says what surrounded the
            // loop (setup / worktree / merge / finalize), which is where the remaining 9%
            // of wall clock on the measured tasks lived.
            // `runOverheadMs` is the part of agent.run() that happened OUTSIDE the tool
            // loop (prompt build, memory recall, state writes) — the number a plan that
            // wants to hide work inside the model window needs to size the window.
            val loopTimings = (agent as? RobustBrowserAgent)?.lastRunTimings
            val phases = phaseClock.snapshot()
            status.timings = (loopTimings?.toMap() ?: emptyMap<String, Any?>()).toMutableMap().apply {
                put("phases", phases.toMap())
                put("runOverheadMs", (phases.runMs - (loopTimings?.totalMs ?: 0L)).coerceAtLeast(0L))
                // C1: what the speculative builds cost and whether the requests used them.
                // `reuseRatio` is the keep-or-drop metric; `speculativeMs` is the CPU bill.
                put("speculative", MavenBuildSupport().speculativeStats().deltaSince(speculativeAtStart).toMap())
            }
            status.errorCode = AgentTaskStatus.errorCodeOf(status.failureReason, status.cancelled)
            status.resumable = if (status.cancelled || status.failureReason != null) {
                AgentTaskStatus.isResumable(status.errorCode)
            } else {
                null
            }
            // Structured failure evidence (issue #652, P0-C): assembled BEFORE the
            // terminal row is written, so `/result` can answer "which rule, which
            // files, which check" from the persisted row alone — no backend log needed.
            runCatching { attachFailureDetail(status) }
                .onFailure { logger.warn("assembling failure detail failed for {}: {}", status.id, it.message) }
            status.done()
            // Close the live feed: the terminal step is what makes a follower
            // stop. Steering that arrived after the last model round is drained HERE,
            // immediately after `done()` (so no new line passes `enqueueInput`'s
            // `isDone` check) and before the rest of the terminal bookkeeping: the
            // follower must still be able to read the warning step of a task that just
            // finished. A line the CLI already answered with "steering queued" must not
            // disappear silently.
            drainUndeliveredSteering(status)
            // The record must not carry the prompt prelude: the session block that ran
            // is a few KB and would otherwise multiply into every published snapshot.
            runCatching { stripSessionBlockFromHistory(status.agentHistory) }
                .onFailure { logger.debug("stripping the session block failed for {}: {}", status.id, it.message) }
            onStatusChanged(status)
            if (status.cancelled || status.failureReason != null) {
                recordFailure(status)
            } else {
                recordLifecycle(status, AgentTaskEvent.TYPE_DONE, status.message)
                // Post-success side effect: summarize the run into a reusable SKILL.
                // Async + best-effort — never changes this task's success/verdict (AC-3/4, NFR-1).
                triggerAutoSkillSummary(status)
            }
            // Close the task in the session's conversation: the next instruction
            // inherits its transcript (see [SessionConversation]), so a multi-task
            // session builds on what it already did instead of restarting from zero.
            // Recorded here, in the terminal path, so cancelled and failed runs are
            // remembered too — "that attempt failed this way" is exactly the context
            // the next task needs.
            runCatching { conversation?.endTask(status) }
                .onFailure { logger.warn("Recording the session conversation failed for {}: {}", status.id, it.message) }
        }
    }

    /**
     * Ensure the session's bound driver is usable before an agent task runs.
     *
     * [ai.platon.pulsar.skeleton.session.PulsarSession.getOrCreateBoundDriver]
     * returns the existing bound driver without a health check, so a driver whose
     * browser was torn down keeps being reused across tasks. When the health check
     * fails, unbind and close the dead driver (and its browser) so the next
     * [ai.platon.pulsar.skeleton.session.PulsarSession.getOrCreateBoundDriver]
     * launches a fresh browser.
     */
    private suspend fun ensureSessionDriverHealthy() {
        val driver = runCatching { session.boundDriver }.getOrNull() as? AbstractWebDriver
            ?: return // no bound driver yet — a fresh one is created on first use

        val healthy = runCatching { driver.quickCheckHealthy().isOK }.getOrDefault(false)
        if (healthy) {
            return
        }

        logger.warn("Agent task: session driver is unhealthy; resetting bound driver and browser")
        runCatching { session.unbindDriver(driver) }
            .onFailure { logger.warn("Failed to unbind unhealthy driver", it) }
        runCatching { driver.close() }
            .onFailure { logger.warn("Failed to close unhealthy driver", it) }

        val browser = runCatching { session.boundBrowser }.getOrNull()
        if (browser != null) {
            runCatching { session.unbindBrowser(browser) }
                .onFailure { logger.warn("Failed to unbind dead browser", it) }
            runCatching { browser.close() }
                .onFailure { logger.warn("Failed to close dead browser", it) }
        }
    }

    /**
     * Executes the agent command logic.
     *
     * This method is extracted to allow the event handlers to be properly bound
     * to the execution context via PulsarEventBus.withServerSideEventHandlers.
     */
    private suspend fun executeAgentCommand(
        plainCommand: String,
        status: AgentTaskStatus,
        agent: PerceptiveAgent,
        runHasReturned: AtomicBoolean,
        startIndex: Int,
        coding: Boolean? = null,
        freshWorkspace: Boolean? = null,
        providerName: String? = null,
        modelName: String? = null,
        reasoningEffort: String? = null,
    ) {
        // `status.submittedTask` is already set by `executeSerialized` (the terminal
        // path needs it even when this method never runs).

        // Apply task-scoped LLM overrides (provider/model/reasoningEffort) through
        // system properties that the LLM configuration layer reads. Properties are
        // scoped to THIS task — they are saved before applying and restored in a
        // finally block, so concurrent tasks with different overrides do not leak
        // into each other and a failed task does not leave overrides behind.
        val llmOverrides = buildLlmOverrideProperties(providerName, modelName, reasoningEffort)
        val savedProps = applyAndSaveProperties(llmOverrides)
        try {

        // Record where this task's tools may write, so a finished task can point its
        // caller at the deliverables instead of leaving them to search app-data.
        status.workspace = (agent as? BasicBrowserAgent)?.workspaceRoot?.toString()

        // Coding vs browser is an EXPLICIT per-task choice (browser is the product
        // default; coding is auxiliary): the keyword-based CodingTaskDetector was
        // removed. `executeSerialized` already applied the coding flag to the agent
        // (`codingMode = coding == true`); here only the browser branch resets a
        // possibly stale bound driver so this task gets a fresh browser.
        if (coding != true) {
            // A session reuses its bound driver across tasks. If a previous task (or a
            // close-all) shut the browser down, the driver points at a dead browser and
            // the agent would fail every step (DOM settle timeout, browserUseState
            // degradation, zero-step runs). Reset the bound driver/browser so a fresh
            // browser is created for this task.
            ensureSessionDriverHealthy()
        }

        // Save the user's current page URL so we can restore it after the agent
        // runs, preventing the agent from polluting the shared browser session.
        val savedUrl = runCatching { session.boundDriver?.currentUrl() }.getOrNull()
        logger.debug("Agent task {}: saved user page URL before agent run: {}", status.id, savedUrl)

        val history = try {
            // The token makes the shared manager resolve THIS task's channel gate; a chat or
            // another run sharing the companion agent has no token and therefore no gate.
            withContext(ChannelRunToken(status.id)) {
                agent.run(plainCommand)
            }.also { runHasReturned.set(true) }
        } finally {
            // Scope the status history to THIS task's execution session and detach it
            // from the agent's live (accumulating/trimming) history list. Without this,
            // a status could expose other tasks' states, and later history trims could
            // retroactively shrink a completed task's history.
            //
            // `lastRunSessionId` is only published once `run()` returns, so a run that
            // fails early leaves it null and `snapshotFor` empty; the history size
            // captured before the run is then the remaining evidence of this task's
            // own states.
            val sessionSnapshot = agent.stateHistory.snapshotFor(agent.lastRunSessionId)
            status.agentHistory = if (sessionSnapshot.isNotEmpty()) sessionSnapshot
            else taskScopedHistory(agent.stateHistory, startIndex)
        }
        status.agentHistory = history

        // The page the task ended on: its HTTP status is the honest value for the
        // record's `pageStatusCode`. Read BEFORE the user page is restored below —
        // afterwards the session is back on the user's page and the status would
        // describe a page the task never touched. Unobservable ⇒ PAGE_STATUS_UNKNOWN,
        // never the model's old 201/"created" default.
        status.pageStatusCode = DocumentHttpStatus.of(session.boundDriver) ?: PAGE_STATUS_UNKNOWN

        // Restore the user's page if the agent navigated away from it
        try {
            if (savedUrl != null && savedUrl.isNotBlank()) {
                val currentUrl = session.boundDriver?.currentUrl()
                if (currentUrl != savedUrl && currentUrl != "about:blank") {
                    logger.info(
                        "Agent task {}: restoring user page from '{}' back to '{}'",
                        status.id, currentUrl, savedUrl
                    )
                    session.boundDriver?.navigateTo(savedUrl)
                }
            }
        } catch (e: Exception) {
            logger.warn("Agent task {}: failed to restore user page: {}", status.id, e.message)
        }

        // status.agentHistory was set above and is not touched again: on success it is
        // `history`, the detached task-scoped snapshot `run()` itself returned, and on
        // failure it is the snapshot the `finally` block took. Reassigning it to the
        // agent's live cumulative `stateHistory` here would undo that scoping.
        val finalState = history.finalResult

        if (finalState == null) {
            // The agent produced no result. Distinguish "empty page" (the agent
            // navigated somewhere with no useful content) from a genuine failure
            // (the agent didn't navigate at all or crashed).
            val lastState = history.states.lastOrNull()
            val hasPageContent = lastState?.currentPageContentSummary != null
            if (!hasPageContent) {
                status.refresh(ResourceStatus.SC_EXPECTATION_FAILED)
                status.message = "Agent produced no results (no page content). " +
                    "The task may not have navigated to a valid page or the agent encountered an error."
                status.failureReason = "Agent produced no results (no page content)"
            } else {
                status.refresh(ResourceStatus.SC_OK)
                status.message = "Agent completed but produced no summary (page content loaded)"
            }
        } else {
            // AgentState has 'summary' for the final result message
            status.message = finalState.summary ?: finalState.description ?: ""
            status.refresh(ResourceStatus.SC_OK)
        }
        } finally {
            restoreProperties(savedProps)
        }
    }

    // -----------------------------------------------------------------------
    // Task-scoped LLM overrides (provider / model / reasoningEffort)
    // -----------------------------------------------------------------------

    /**
     * Build a map of system properties that override the default LLM selection for
     * one task. Empty when the caller left all three knobs unset — the caller must
     * not pay a property round-trip for a task that needs no override.
     *
     * Property keys are the ones [ai.platon.pulsar.external.ChatModelFactory] actually
     * reads — not Browser4-prefixed keys. ChatModelFactory honours:
     *  - `llm.provider` — explicit provider selection (canonical name, e.g. "deepseek",
     *    "openrouter", "anthropic"). Auto-detection order is otherwise taken from
     *    `providers.json` (first provider with a configured API key wins).
     *  - `{provider}.model.name` — model name for that provider (dotted form, e.g.
     *    "deepseek.model.name", "openrouter.model.name").
     *  - `{provider}.reasoning.effort` / `llm.reasoning.effort` — reasoning intensity;
     *    base library support varies (see docs-dev/copilot/langchain4j-usage-assessment.md).
     *
     * A request that sets only `providerName` therefore writes both `llm.provider`
     * (so ChatModelFactory switches provider) and clears the previous task's model
     * override (no stale `{prevProvider}.model.name` left behind).  A request that
     * sets `modelName` without `providerName` is less precise: we also write the
     * generic `llm.model.name` so a factory that supports a fallback can pick it
     * up, but the provider-prefixed variant is what most ChatModelFactory versions
     * actually read.
     */
    private fun buildLlmOverrideProperties(
        providerName: String?,
        modelName: String?,
        reasoningEffort: String?,
    ): Map<String, String> {
        val overrides: LinkedHashMap<String, String> = LinkedHashMap()
        providerName?.trim()?.takeIf { it.isNotEmpty() }?.lowercase()?.let { provider ->
            overrides["llm.provider"] = provider
            // Provider-specific model-name override — ChatModelFactory's documented
            // dotted form (`{provider}.model.name`).  When we also have a model name
            // we write it here; when we only switch provider we explicitly clear any
            // previous task's stale `{prev}.model.name` by NOT writing anything
            // (StatefulAgentRunner's finally block restores everything the caller
            // had before this task).
            modelName?.trim()?.takeIf { it.isNotEmpty() }?.let {
                overrides["$provider.model.name"] = it
            }
            reasoningEffort?.trim()?.takeIf { it.isNotEmpty() }?.lowercase()?.let {
                overrides["$provider.reasoning.effort"] = it
                overrides["llm.reasoning.effort"] = it
            }
        } ?: run {
            // No providerName — provider stays on whatever llm.provider or auto-detect
            // chose.  Write model/reasoning overrides via both the generic fallback
            // key and all known provider-specific keys... actually we can't do that.
            // The cleanest workaround is to also set `llm.model.name` (ChatModelFactory
            // may or may not honour it, depending on its version) and warn in apply.
            modelName?.trim()?.takeIf { it.isNotEmpty() }?.let {
                overrides["llm.model.name"] = it
            }
            reasoningEffort?.trim()?.takeIf { it.isNotEmpty() }?.lowercase()?.let {
                overrides["llm.reasoning.effort"] = it
            }
        }
        return overrides
    }

    /**
     * Snapshot the current values of every property we are about to change, then
     * set the new ones. Returns the snapshot so [restoreProperties] can undo them
     * after the task finishes (success or failure).
     *
     * A missing key is explicitly recorded as `null` so the restore step knows to
     * call `System.clearProperty` instead of writing back `null`.
     */
    private fun applyAndSaveProperties(overrides: Map<String, String>): Map<String, String?> {
        if (overrides.isEmpty()) return emptyMap()
        val saved = LinkedHashMap<String, String?>()
        for ((key, value) in overrides) {
            saved[key] = System.getProperty(key)
            System.setProperty(key, value)
        }
        logger.info("Agent task {}: applied LLM overrides: {}", session.uuid, overrides)
        return saved
    }

    /**
     * Restore the system properties [applyAndSaveProperties] saved before the task.
     *
     * A snapshot value of `null` means the property did not exist before — clear
     * it now so a later task does not inherit this task's override.
     */
    private fun restoreProperties(saved: Map<String, String?>) {
        if (saved.isEmpty()) return
        for ((key, value) in saved) {
            if (value == null) {
                System.clearProperty(key)
            } else {
                System.setProperty(key, value)
            }
        }
    }

    fun getStatus(id: String) = statusCache.getIfPresent(id)

    /**
     * Every task status this runner currently holds (running and restored terminal rows).
     *
     * Used by operator surfaces that group tasks by session (`agent list`, the web
     * console's session sidebar): the live cache is authoritative for a task that is
     * still running, while the shared JSONL row is the only thing left after a restart.
     * Returned as an immutable copy so a caller iterating it cannot see the cache mutate
     * under it.
     */
    fun statuses(): List<AgentTaskStatus> = statusCache.asMap().values.toList()

    /**
     * Returns the latest agent state for the given task ID, or null if the task
     * is not found.  The returned state may be an intermediate state if the agent
     * is still executing.
     */
    fun getLatestState(id: String) = statusCache.getIfPresent(id)?.agentState

    /**
     * Returns IDs of all statuses that are still in progress.
     */
    fun activeStatusIds(): List<String> = statusCache.asMap()
        .filterValues { !it.isDone }
        .keys.toList()

    /**
     * Return cache statistics for observability.
     * */
    fun cacheStats(): Map<String, Any> {
        val stats = statusCache.stats()
        return mapOf(
            "estimatedSize" to statusCache.estimatedSize(),
            "hitCount" to stats.hitCount(),
            "missCount" to stats.missCount(),
            "hitRate" to "%.2f".format(stats.hitRate()),
            "evictionCount" to stats.evictionCount(),
        )
    }

    override fun close() {
        cleanupScope.cancel()

        // Cancel every task job: agents must not keep running against a closed
        // runner (and possibly a closed session) after a rebuild.
        taskScope.cancel()

        // Jobs that never got to run (queued on the mutex, or cancelled before
        // start) have no coroutine inside to mark their status terminal — do it
        // here so no task dies leaving a healthy-looking `created` status.
        runningJobs.keys.forEach { id ->
            statusCache.getIfPresent(id)?.takeIf { !it.isDone }?.let { status ->
                status.failed(ResourceStatus.SC_EXPECTATION_FAILED)
                status.cancelled = true
                status.failureReason = "Runner closed"
                status.message = "Agent task aborted: runner closed"
                persistence.append(status)
                pendingInputs.remove(id)
                pendingFollowUps.remove(id)
                recordLifecycle(status, AgentTaskEvent.TYPE_CANCELLED, status.failureReason)
            }
        }
        runningJobs.clear()
        pendingInputs.clear()
        pendingFollowUps.clear()

        // Best-effort wait for in-flight coroutines to finish marking their
        // statuses; a non-cooperative coroutine cannot block shutdown forever.
        runCatching {
            runBlocking { withTimeoutOrNull(5_000) { taskSupervisor.join() } }
        }

        statusCache.invalidateAll()
        eventLogs.invalidateAll()
        // Write the queued step lines before dropping the logs: a shutdown must not lose the
        // process of tasks that just finished.
        runCatching { eventStore.close() }
            .onFailure { logger.debug("closing the agent event store failed: {}", it.message) }
        liveInstances.remove(this)
        logger.info("StatefulAgentRunner closed (agentSession={})", session.uuid)
    }

    companion object {
        private const val TERMINAL_PROCESS_STATE = "done"
        private const val INTERRUPTED_REASON = "Interrupted by server restart"

        /**
         * Reason for a non-terminal row with **no live owner** and no evidence of what
         * ended it. Deliberately does not claim a restart: during a live run the only
         * thing known is that the task stopped reporting (`statusFromDisk` used to answer
         * "server restarted" for a NOOP_LIMIT abort whose JVM never restarted).
         */
        private const val UNREPORTED_REASON = "Interrupted before the task reported completion"

        /**
         * Runners are per session, but the JSONL file is global — keep the list of
         * live runners so a compaction can rewrite the union of everyone's statuses
         * instead of clobbering the other runners' rows.
         */
        private val liveInstances = CopyOnWriteArrayList<StatefulAgentRunner>()

        private val sharedPersistences = ConcurrentHashMap<Path, JsonlPersistence<AgentTaskStatus>>()

        /** The ONE persistence instance for [agentPersistencePath] in this process. */
        fun sharedAgentPersistence(): JsonlPersistence<AgentTaskStatus> = sharedPersistences.computeIfAbsent(agentPersistencePath()) { path ->
            JsonlPersistence(
                file = path,
                clazz = AgentTaskStatus::class,
                objectMapper = pulsarObjectMapper()
            )
        }

        /** User-facing reason recorded when a task is cancelled (see [cancel]). */
        const val CANCELLED_MESSAGE = "Task cancelled"

        /**
         * Delivery modes of `POST /api/commands/{id}/input` (also `command.run` clients):
         * inject at the next model round-trip ([DELIVER_STEER], the default) or when the
         * loop is about to stop ([DELIVER_FOLLOW_UP]).
         */
        const val DELIVER_STEER = "steer"
        const val DELIVER_FOLLOW_UP = "followUp"

        /** Max cached task statuses per runner (see the status cache's KDoc). */
        const val STATUS_CACHE_SIZE = 1_000L

        /**
         * How long one agent run's trace directory is kept by default.
         *
         * A run's trace is the full audit trail (exact prompts, complete tool payloads), which
         * is exactly why it cannot live forever: `browser4.agent.trace.retentionDays=0` keeps
         * everything, and an operator who needs a long-lived audit should move it out of the
         * data dir rather than turn this off.
         */
        const val DEFAULT_TRACE_RETENTION_DAYS = 7

        /** Min spacing between in-progress status snapshots (see [persistProgress]). */
        const val PROGRESS_PERSIST_INTERVAL_MS = 10_000L

        /**
         * Server-side switch of the task title (`browser4.agent.title.enabled`).
         *
         * `false` skips the titling request altogether — the same "nobody renders it, nobody
         * pays for it" rule as the step intent's switch.
         */
        const val TITLE_ENABLED_KEY = "browser4.agent.title.enabled"

        /** How long the titling request may take before the task stays unnamed. */
        const val TITLE_TIMEOUT_MS = 20_000L

        /**
         * Server-side switch of the browser channel-selection gate
         * (`browser4.agent.channelSelection.enabled`, default `true`).
         *
         * `false` restores the old behaviour: a browsing task is not asked to pick its browser
         * channel before `b4.run`, and no environment is collected for it.
         */
        const val CHANNEL_SELECTION_ENABLED_KEY = "browser4.agent.channelSelection.enabled"

        /** `system.askUser` switch: off keeps the tool defined but returns `rejected`. */
        const val ASK_USER_ENABLED_KEY = "browser4.agent.askUser.enabled"

        /**
         * Max tasks whose live step logs stay in memory (see the `eventLogs`
         * field): 128 × at most 1000 events is a few tens of MB worst case, and
         * the whole point of the log is the task the user is WATCHING.
         */
        const val EVENT_LOG_CACHE_SIZE = 128L

        /** Idle minutes after which a task's step log is dropped. */
        const val EVENT_LOG_TTL_MINUTES = 120L

        /**
         * How many undelivered steering lines get a live step of their own.
         *
         * The corrections themselves are bounded by the conversation
         * ([SessionConversation.CORRECTION_ENTRIES]); this only bounds the warning
         * lines a follower prints, and a human types one or two at most.
         */
        const val MAX_UNDELIVERED_EVENTS = 3

        /**
         * Persistence file size above which the 5-minute maintenance pass rewrites
         * it even when no task has expired. Periodic progress snapshots grow the
         * file without producing stale entries, so staleness alone can no longer
         * be the trigger.
         */
        const val COMPACTION_SIZE_THRESHOLD_BYTES = 4L * 1024 * 1024

        fun agentPersistencePath(): Path =
            DataDirResolver.agentDir().resolve("agent-tasks.jsonl")

        /**
         * Where one task's persisted step log lives: `<data>/agent/events/<taskId>.jsonl`.
         *
         * Next to the task registry on purpose — both are aged out by the same TTL, and both
         * are per-task rows a reviewer may be handed.
         */
        fun agentEventDir(): Path = agentPersistencePath().parent.resolve("events")

        /**
         * Look up a task status straight from the disk persistence, without
         * constructing a runner (and therefore a session). Used as the last
         * fallback of status lookups after a restart: `getStatus` used to build a
         * full agent runner — a running status poll for an unknown id with an
         * arbitrary session id created session+runner objects as a side effect.
         *
         * Returns the LAST row for the id. A non-terminal row is reported as an
         * interrupted failure: the file cannot tell if the task later completed
         * in another process, but in this one nobody will ever resume it.
         *
         * The whole file is scanned at most once per file version; the rows are
         * kept in a companion-level snapshot keyed by the file's size+mtime
         * fingerprint. Without it every status poll for an unknown id re-parsed
         * the whole JSONL. The fingerprint is taken BEFORE the scan, so a row
         * appended during a scan cannot be swallowed by a fingerprint that
         * already covers it — the next poll sees a different fingerprint and
         * rescans.
         */
        fun statusFromDisk(id: String): AgentTaskStatus? {
            if (id.isBlank()) return null
            // A live runner's in-memory status is authoritative. The caller is often a
            // DIFFERENT session's runner (the CLI polls `command_status` with no session),
            // and the owner may not have flushed its terminal row yet. Reading the file
            // first turned a live task into a phantom failure: on 2026-10-28 a NOOP_LIMIT
            // abort was reported as "did not complete before the server restarted" 263 ms
            // after the runner had recorded the real reason, and no restart had happened.
            liveInstances.firstNotNullOfOrNull { runCatching { it.getStatus(id) }.getOrNull() }
                ?.let { return it }
            val rows = synchronized(diskScanLock) {
                val fingerprint = diskFileFingerprint()
                val cached = diskScan
                if (cached != null && cached.fingerprint == fingerprint) {
                    cached.rows
                } else {
                    val scanned = HashMap<String, AgentTaskStatus>()
                    sharedAgentPersistence().restore { entry -> scanned[entry.id] = entry }
                    // Last row per id wins (the consumer above overwrites).
                    diskScan = DiskScan(fingerprint, scanned)
                    scanned
                }
            }
            return rows[id]?.let { entry ->
                if (entry.processState == TERMINAL_PROCESS_STATE) entry
                else entry.failed(ResourceStatus.SC_EXPECTATION_FAILED).apply {
                    failureReason = UNREPORTED_REASON
                    message = "Agent task ended before it reported completion — no live runner " +
                        "owns it, and its last written state was still running. The backend may " +
                        "have stopped mid-task; check the backend log for the cause."
                }
            }
        }

        private data class DiskScan(val fingerprint: String?, val rows: Map<String, AgentTaskStatus>)

        @Volatile
        private var diskScan: DiskScan? = null

        private val diskScanLock = Any()

        private fun diskFileFingerprint(): String? = runCatching {
            val file = agentPersistencePath()
            if (!Files.exists(file)) return@runCatching null
            // The path is part of the fingerprint: several persistence files can be
            // active at once (tests use one per temp dir), and two files with equal
            // size and mtime-to-the-millisecond would otherwise share one snapshot.
            "${file.toAbsolutePath()}:${Files.getLastModifiedTime(file).toMillis()}:${Files.size(file)}"
        }.getOrNull()

        /**
         * Returns an independent [AgentHistory] containing only the states produced
         * by the current task.
         *
         * The companion agent's history is cumulative for the whole session and is
         * shared by every task, so handing it out directly leaks prior tasks' steps
         * into a fresh task's status payload. [startIndex] is the history size
         * captured before this task's `agent.run()` call.
         */
        internal fun taskScopedHistory(history: AgentHistory, startIndex: Int): AgentHistory {
            val safeStart = startIndex.coerceIn(0, history.size)
            val states = history.states
                .subList(safeStart, history.size)
                .toMutableList() // detached copy: immune to later appends/trimming
            return AgentHistory(states)
        }
    }
}

/** Longest task title the runner keeps; anything longer is cut and ends with an ellipsis. */
internal const val TASK_TITLE_MAX_CHARS = 40

/** Instruction characters the titling request may see — a name rarely needs the tail. */
private const val TASK_TITLE_PROMPT_CHARS = 2_000

/** The label some models put in front of the answer despite being told not to. */
private val TASK_TITLE_LABEL =
    Regex("^(?:title|task title|标题|任务标题)\\s*(?:[:：]\\s*|-\\s+)", RegexOption.IGNORE_CASE)

/** Characters a model wraps a title in: quotes, CJK corner brackets, markdown emphasis. */
private const val TASK_TITLE_WRAPPERS = "*_`~「」『』“”‘’\"'《》〈〉【】"

/** A markdown heading mark some models put in front of the answer. */
private val TASK_TITLE_HEADING = Regex("^#+\\s*")

/** Sentence punctuation that ends a title but is not part of its name. */
private val TASK_TITLE_TAIL = Regex("[\\s.。!！?？,，;；:：]+$")

/** Whitespace inside a title: collapsed so a title is always one line. */
private val TASK_TITLE_SPACE = Regex("\\s+")

/**
 * The request that names a task: one short prompt, answered with the title only.
 *
 * Kept free of the task's own context on purpose — it is not part of the conversation, so
 * the instruction is cut to [TASK_TITLE_PROMPT_CHARS] and nothing of the session leaks in.
 *
 * @param instruction the task as the user wrote it (already trimmed)
 */
internal fun buildTaskTitlePrompt(instruction: String): String {
    val task = instruction.trim().take(TASK_TITLE_PROMPT_CHARS)
    return "Name the task below with a short title.\n" +
        "Rules:\n" +
        "- Write it in the same language as the task.\n" +
        "- At most 16 characters for Chinese/Japanese/Korean, at most 8 words otherwise.\n" +
        "- Start with a verb and name the goal; mention a site by its short domain name only" +
        " when the site is the subject.\n" +
        "- No quotes, no trailing punctuation, no markdown, no explanation. Output the title only.\n" +
        "\n" +
        "Task:\n$task"
}

/**
 * Turn a model's answer into a usable task title, or `null` when there is none.
 *
 * Only the first non-blank line counts (a model that explains itself still gets its title
 * from line one), a `Title:` label and the usual quote/markdown wrappers are removed, and
 * the result is capped at [maxChars]. Everything is read defensively: this feeds a heading,
 * so an unexpected answer degrades to "no title" instead of showing the model's chatter.
 *
 * @param raw the model's answer, verbatim
 * @param maxChars longest title kept
 */
internal fun normalizeTaskTitle(raw: String?, maxChars: Int = TASK_TITLE_MAX_CHARS): String? {
    var text = raw.orEmpty().lineSequence().map { it.trim() }.firstOrNull { it.isNotEmpty() }
        ?: return null
    text = text.replace(TASK_TITLE_HEADING, "").replace(TASK_TITLE_SPACE, " ")
    // Wrappers, a label and sentence punctuation can nest (`**标题：…**。`), so peel them
    // until nothing changes.
    repeat(3) {
        val peeled = text
            .trim { it in TASK_TITLE_WRAPPERS }
            .replace(TASK_TITLE_LABEL, "")
            .replace(TASK_TITLE_TAIL, "")
            .trim()
        if (peeled == text) return@repeat
        text = peeled
    }
    if (text.isEmpty()) return null
    return if (text.length <= maxChars) text else text.take(maxChars).trimEnd() + "…"
}
