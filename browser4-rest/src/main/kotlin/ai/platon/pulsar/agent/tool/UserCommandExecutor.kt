package ai.platon.pulsar.agent.tool

import ai.platon.pulsar.agentic.AgenticSession
import ai.platon.pulsar.agentic.agents.AgentGoalStatus
import ai.platon.pulsar.agentic.agents.BasicBrowserAgent
import ai.platon.pulsar.agentic.tools.advanced.agent.AgentTaskEvent
import ai.platon.pulsar.agentic.tools.advanced.agent.AgentTaskEventLog
import ai.platon.pulsar.agentic.tools.advanced.agent.AgentTaskEventPage
import ai.platon.pulsar.agentic.tools.advanced.agent.AgentTaskRunStats
import ai.platon.pulsar.agentic.tools.advanced.agent.AgentTaskStatus
import ai.platon.pulsar.agentic.tools.advanced.agent.AgentTraceIndex
import ai.platon.pulsar.agentic.tools.advanced.agent.StatefulAgentRunner
import ai.platon.pulsar.agentic.tools.AnswerAttempt
import ai.platon.pulsar.agentic.tools.AnswerSource
import ai.platon.pulsar.agentic.tools.UserQuestions
import ai.platon.pulsar.agentic.common.SecretRedactor
import ai.platon.pulsar.agentic.tools.advanced.crawl.PageVisitRequest
import ai.platon.pulsar.agentic.tools.advanced.crawl.PageVisitStatus
import ai.platon.pulsar.agentic.tools.advanced.crawl.StatefulPageVisitor
import ai.platon.pulsar.agentic.tools.advanced.crawl.failed
import ai.platon.pulsar.rest.session.PulsarSessionManager
import ai.platon.pulsar.coding.AccessApprovals
import ai.platon.pulsar.coding.AccessApprovalsSnapshot
import ai.platon.pulsar.coding.AccessApprovalsView
import ai.platon.pulsar.coding.AccessPreset
import ai.platon.pulsar.coding.AccessRequest
import ai.platon.pulsar.coding.AccessSource
import ai.platon.pulsar.common.ResourceStatus
import ai.platon.pulsar.common.getLogger
import ai.platon.pulsar.rest.api.entities.CommandResult
import ai.platon.pulsar.rest.api.entities.CommandStatus
import ai.platon.pulsar.rest.api.entities.CommandTraceFile
import ai.platon.pulsar.rest.api.entities.CommandTraceFileResponse
import ai.platon.pulsar.rest.api.entities.CommandTraceResponse
import ai.platon.pulsar.rest.api.entities.refreshed
import ai.platon.pulsar.rest.api.entities.toCommandStatus
import ai.platon.pulsar.rest.config.CommandNormalizer
import ai.platon.pulsar.skeleton.event.PageEventHandlers
import ai.platon.pulsar.skeleton.event.impl.PageEventHandlersFactory
import com.github.benmanes.caffeine.cache.Cache
import com.github.benmanes.caffeine.cache.Caffeine
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow
import java.io.Closeable
import java.nio.file.Files
import java.nio.file.Path
import java.time.Instant
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.TimeUnit
import kotlin.time.Duration.Companion.milliseconds

/**
 * General-purpose command execution service for page visit and agent commands.
 *
 * This service orchestrates command execution through [StatefulPageVisitor] for page visits
 * and [StatefulAgentRunner] for agent-based commands.  It tracks task ownership so that
 * status lookups hit the correct executor without creating unnecessary objects.
 *
 * @param commandNormalizer Optional normalizer that converts plain text commands into
 *        structured [PageVisitRequest] objects. If not provided, plain text commands
 *        without URLs will be executed as agent commands.
 */
class UserCommandExecutor(
    val sessionManager: PulsarSessionManager,
    private val commandNormalizer: CommandNormalizer? = null,
) : Closeable {
    companion object {
        const val FLOW_POLLING_INTERVAL = 1000L

        /**
         * The line-oriented audit streams (top level of a run dir).
         *
         * These are written with their credentials already redacted, so they are served by name.
         */
        private val TRACE_STREAM_NAME = Regex("^[A-Za-z0-9._-]+\\.jsonl$")

        /**
         * The per-round prompt dumps: `cli-prompt/<ts>.<seq>.request.json`.
         *
         * Served now that each message is redacted when the dump is written
         * ([ai.platon.pulsar.agentic.agents.promptMessagePayload]). The pattern still pins them to
         * that one directory, so the trace API cannot be pointed at the dev symlink or a rotated
         * log sitting next to it.
         */
        private val TRACE_PROMPT_NAME = Regex("^cli-prompt/[0-9A-Za-z._-]+\\.request\\.json$")

        /** Default page size of one trace stream. */
        const val TRACE_PAGE_DEFAULT = 500

        /** Upper bound of one trace page (a 500-line page of 240-char previews is ~120 KB). */
        const val TRACE_PAGE_MAX = 2_000

        /**
         * How many commands may run at the same time.
         *
         * Background submissions and synchronous page visits share this bound. A page
         * visit blocks a thread for its whole duration — the load itself runs inside
         * `Dispatchers.Default` (see `LoadComponent.loadDeferred`), which is sized to the
         * CPU count — so an unbounded number of visits, each started from its own request
         * thread, starves every other coroutine in the JVM that shares that pool.
         * */
        const val MAX_CONCURRENT_COMMANDS = 10
    }

    private val logger = getLogger(UserCommandExecutor::class)

    // Create a dedicated dispatcher for long-running command operations
    private val commandDispatcher = Dispatchers.IO.limitedParallelism(MAX_CONCURRENT_COMMANDS)

    private val commanderScope: CoroutineScope = CoroutineScope(
        commandDispatcher + SupervisorJob() + CoroutineName("commander")
    )

    private val pageVisitors = ConcurrentHashMap<String, StatefulPageVisitor>()
    private val agentRunners = ConcurrentHashMap<String, StatefulAgentRunner>()

    /**
     * Tracks which executor owns each task ID so that [getStatus] can route
     * directly to the right executor without probing both maps.
     *
     * Values: "page" or "agent".
     * */
    private val taskOwner = ConcurrentHashMap<String, String>()

    /**
     * Lightweight cache for immediately-rejected commands (e.g. blank input)
     * that don't need a full page visitor or agent runner.
     *
     * Bounded: entries expire after 1 hour of being written and the cache caps
     * at 1 000 — this used to be an unbounded ConcurrentHashMap that persisted
     * until [close], so repeatedly submitting rejected commands grew it forever.
     * */
    private val rejectedStatuses: Cache<String, CommandStatus> = Caffeine.newBuilder()
        .maximumSize(1_000)
        .expireAfterWrite(1, TimeUnit.HOURS)
        .build()

    fun ensurePageVisitor(sessionId: String): StatefulPageVisitor {
        val existing = pageVisitors[sessionId]
        if (existing != null && existing.session.isActive) {
            return existing
        }
        // The cached visitor may hold a session that was deleted/closed (e.g. by
        // close_all_sessions) while this executor survived. Rebuild it against a
        // fresh session instead of running page visits against a closed session.
        if (existing != null) {
            pageVisitors.remove(sessionId)
            runCatching { existing.close() }
        }
        return pageVisitors.getOrPut(sessionId) {
            StatefulPageVisitor(sessionManager.getOrCreateSession(sessionId).agenticSession)
        }
    }

    fun ensureAgentRunner(sessionId: String): StatefulAgentRunner {
        val existing = agentRunners[sessionId]
        if (existing != null && existing.session.isActive) {
            return existing
        }
        // The cached runner may hold a session whose agent was closed (e.g. by
        // close_all_sessions) while this executor survived. Rebuild it against a
        // fresh session — otherwise agent tasks run against a closed agent and
        // finish in zero steps with no result.
        if (existing != null) {
            agentRunners.remove(sessionId)
            runCatching { existing.close() }
        }
        return agentRunners.getOrPut(sessionId) {
            StatefulAgentRunner(
                sessionManager.getOrCreateSession(sessionId).agenticSession,
                // Confine the agent run to the bounded dispatcher: MAX_CONCURRENT_COMMANDS
                // only gated page visits before — agent tasks ran on unbounded
                // Dispatchers.IO, so "10 concurrent commands" silently did not cover them.
                runDispatcher = commandDispatcher,
                // The cross-task conversation is persisted under this id, so a backend
                // restart does not silently wipe the context of a live session. The
                // runner itself keeps the anonymous DEFAULT pool in memory (see its
                // `persistableContextKey`).
                contextKey = sessionId,
            )
        }
    }

    /**
     * Run a page visit synchronously and return its command status.
     *
     * The visit runs on [commandDispatcher]: the requesting thread (a servlet worker under
     * Spring MVC) is released immediately instead of being held for the whole visit, and the
     * number of visits in flight stays bounded — see [MAX_CONCURRENT_COMMANDS]. Callers that
     * want the visit to run in their own context should use [ensurePageVisitor] directly.
     * */
    suspend fun executePageVisitCommand(
        sessionId: String,
        request: PageVisitRequest, eventHandlers: PageEventHandlers
    ): CommandStatus {
        return withContext(commandDispatcher) {
            ensurePageVisitor(sessionId).visit(request, eventHandlers).toCommandStatus()
        }
    }

    fun submitPageVisitCommand(
        sessionId: String,
        request: PageVisitRequest, eventHandlers: PageEventHandlers
    ): String {
        val status = ensurePageVisitor(sessionId).create()
        taskOwner[status.id] = "page"
        logger.info("Submitting page visit task {} (session={}, url={})", status.id, sessionId, request.url)
        commanderScope.launch { ensurePageVisitor(sessionId).visit(request, status, eventHandlers) }
        return status.id
    }

    /**
     * Execute a plain command synchronously as an agent task.
     *
     * There is no URL/normalizer shortcut: the CLI tool-loop engine is the only
     * engine, and it always runs the command as an agent task (see
     * [submitPlainCommand]).
     *
     * @param plainCommand The plain text command to execute.
     * @return CommandStatus containing the execution result.
     */
    suspend fun executePlainCommand(
        sessionId: String,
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
    ): CommandStatus {
        // A resume may omit the task text entirely: the instruction comes from the
        // interrupted task's checkpoint on the backend.
        if (plainCommand.isBlank() && resumeTaskId.isNullOrBlank()) {
            return CommandStatus.failed(ResourceStatus.SC_BAD_REQUEST)
        }

        return ensureAgentRunner(sessionId)
            .execute(
                plainCommand, noopLimit = noopLimit, coding = coding,
                freshWorkspace = freshWorkspace, sharedWorkspace = sharedWorkspace,
                access = access, unattended = unattended,
                resumeTaskId = resumeTaskId, tokenBudget = tokenBudget, addDirs = addDirs,
                unrestricted = unrestricted, rewindTaskId = rewindTaskId, workspace = workspace,
                intent = intent,
                providerName = providerName, modelName = modelName, reasoningEffort = reasoningEffort,
                requireLogin = requireLogin, strictLogin = strictLogin,
            )
            .toCommandStatus()
    }

    /**
     * Submit a plain command for asynchronous execution.
     *
     * Every command is submitted as an agent task: the CLI tool-loop engine is the
     * only engine, and a bare URL must not silently bypass the agent (and its
     * access policy, supervision and completion gates). The agent decides how to
     * reach the page via `b4.run`.
     *
     * @param plainCommand The plain text command to execute.
     * @return The command status ID for tracking execution progress.
     */
    suspend fun submitPlainCommand(
        sessionId: String,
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
    ): String {
        val command = plainCommand.trim()

        // Bad command — reject immediately without creating a page visitor.
        // Exception: a resume may carry no task text at all (the checkpoint's
        // instruction is the base), so a blank command is legal there.
        if (command.isBlank() && resumeTaskId.isNullOrBlank()) {
            val status = CommandStatus(statusCode = ResourceStatus.SC_BAD_REQUEST, processState = "done")
            rejectedStatuses.put(status.id, status)
            return status.id
        }

        return submitAgentTask(
            sessionId, command, noopLimit, coding, freshWorkspace, sharedWorkspace, access, unattended, resumeTaskId,
            tokenBudget, addDirs, unrestricted, rewindTaskId, workspace, intent,
            providerName, modelName, reasoningEffort,
            requireLogin = requireLogin, strictLogin = strictLogin,
        )
    }

    /**
     * Execute a plain command using the agent's run method.
     *
     * This delegates to [StatefulAgentRunner] so the execution logic (history tracking,
     * error handling, status transitions) is shared across modules.
     *
     * @param plainCommand The plain text command for the agent to execute.
     * @return CommandStatus containing the execution result.
     */
    suspend fun executeAgentTask(
        sessionId: String,
        plainCommand: String
    ): CommandStatus {
        val status = ensureAgentRunner(sessionId).execute(plainCommand)
        return status.toCommandStatus()
    }

    fun submitAgentTask(
        sessionId: String,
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
    ): String {
        val runner = ensureAgentRunner(sessionId)
        val status = runner.create()
        taskOwner[status.id] = "agent"
        logger.info(
            "Submitting agent task {} (session={}, noopLimit={}, coding={}, freshWorkspace={}, access={}, unattended={}, resume={}, tokenBudget={}, addDirs={}, workspace={}, intent={}, provider={}, model={}, reasoningEffort={})",
            status.id, sessionId, noopLimit, coding ?: false, freshWorkspace ?: false,
            access?.id ?: "default", unattended, resumeTaskId ?: "none",
            tokenBudget ?: "default",
            addDirs.map { it.toString() }.ifEmpty { listOf("none") }.joinToString(","),
            workspace?.toString() ?: "default",
            intent?.toString() ?: "default",
            providerName ?: "default",
            modelName ?: "default",
            reasoningEffort ?: "default",
        )
        runner.submit(
            plainCommand, status, noopLimit, coding, freshWorkspace, sharedWorkspace, access, unattended, resumeTaskId,
            tokenBudget, addDirs, unrestricted, rewindTaskId, workspace, intent,
            providerName, modelName, reasoningEffort,
            requireLogin = requireLogin, strictLogin = strictLogin,
        )
        return status.id
    }

    /**
     * Cancel a running/queued agent task by id.
     *
     * Probes every session's agent runner — the [taskOwner] map may be stale
     * after restarts, and the id itself is globally unique.
     *
     * Page visits submitted through [submitPageVisitCommand] are **not** cancellable:
     * the in-flight page load cannot be interrupted, so this deliberately reports
     * `false` rather than pretending (see [isPageVisitTask] for the explanation
     * callers surface to their clients).
     *
     * @return true when a live job was found and cancelled
     */
    fun cancelAgentTask(id: String): Boolean {
        val cancelled = agentRunners.values.any { it.cancel(id) }
        if (cancelled) {
            taskOwner.remove(id)
            logger.info("Cancelled agent task {}", id)
        } else {
            logger.debug("Agent task {} not running — nothing to cancel", id)
        }
        return cancelled
    }

    /**
     * Whether [id] belongs to a page visit submitted through [submitPageVisitCommand].
     *
     * Cancel endpoints use this to say *why* nothing was cancelled: for a live page
     * visit, "task not running or unknown" would be a lie. Page visits stay
     * non-cancellable by design — the page load already dispatched to the browser
     * cannot be interrupted, so the honest answer is "it runs to completion".
     *
     * Only tasks submitted in this process are tracked; after a restart the id is
     * genuinely unknown.
     * */
    fun isPageVisitTask(id: String): Boolean = taskOwner[id] == "page"

    /**
     * The operator approval view of agent task [taskId]: the live queue while the task runs, or
     * the snapshot of the most recently finished task (plan P4-1).
     *
     * Probes every session's runner, like [cancelAgentTask]: the queue belongs to the task's
     * runner and the REST channel only knows the task id.
     */
    fun accessApprovals(taskId: String): AccessApprovalsView? =
        liveAccessApprovals(taskId) ?: completedApprovals(taskId)

    /**
     * The live approval queue of [taskId], ignoring finished-task snapshots.
     *
     * Decisions go through this one only: a finished task keeps its snapshot for reading but must
     * not accept approve/deny — the capability it would issue can no longer be used by anyone.
     */
    private fun liveAccessApprovals(taskId: String): AccessApprovals? =
        agentRunners.values.firstNotNullOfOrNull { runner ->
            (runner.session.companionAgent as? BasicBrowserAgent)
                ?.agentToolManager?.accessApprovals
                ?.takeIf { it.taskId == taskId }
        }

    /** The snapshot of the last finished task when [taskId] matches it, otherwise `null`. */
    private fun completedApprovals(taskId: String): AccessApprovalsSnapshot? =
        agentRunners.values.firstNotNullOfOrNull { runner ->
            (runner.session.companionAgent as? BasicBrowserAgent)
                ?.agentToolManager?.lastCompletedApprovals
                ?.takeIf { it.taskId == taskId }
        }

    /** Approves [requestId] for [taskId] through the REST channel. `null` when the task is unknown or finished. */
    fun approveAccess(taskId: String, requestId: String): AccessRequest? =
        liveAccessApprovals(taskId)?.approve(requestId, AccessSource.REST)

    /** Denies [requestId] for [taskId] through the REST channel. `null` when the task is unknown or finished. */
    fun denyAccess(taskId: String, requestId: String, reason: String? = null): AccessRequest? =
        liveAccessApprovals(taskId)?.deny(requestId, AccessSource.REST, reason)

    /** The `coding.permissions`-style approval report of [taskId], or `null` when unknown. */
    fun describeAccess(taskId: String): String? = accessApprovals(taskId)?.describe()

    /**
     * The live step log of agent task [id] after [afterSeq], oldest first.
     *
     * Probes every session's runner by id, like [cancelAgentTask]: the event log
     * is in memory and only the runner that owns the task has it. An empty list
     * means "no new steps" or "this task never had a log" (unknown id, a page
     * visit, or a backend restart) — [getStatus] is what distinguishes them.
     *
     * @param afterSeq cursor: return events with a strictly greater sequence
     * @param limit maximum events in this page
     */
    fun events(
        id: String,
        afterSeq: Long = 0L,
        limit: Int = AgentTaskEventLog.DEFAULT_PAGE_LIMIT,
    ): List<AgentTaskEvent> = eventsPage(id, afterSeq, limit)?.events.orEmpty()

    /**
     * The live step log page of agent task [id], or `null` when no runner holds a log
     * for it.
     *
     * The page adds the cursor-honesty facts (`resynced` / `dropped` /
     * `firstRetainedSeq`) a follower needs; `null` is what lets the REST layer answer
     * `404` and a follower distinguish "no task" from "nothing new yet" (issue #652).
     *
     * @param afterSeq cursor: return events with a strictly greater sequence
     * @param limit maximum events in this page
     */
    fun eventsPage(
        id: String,
        afterSeq: Long = 0L,
        limit: Int = AgentTaskEventLog.DEFAULT_PAGE_LIMIT,
    ): AgentTaskEventPage? = agentRunners.values
        .firstNotNullOfOrNull { runner -> runner.eventsPage(id, afterSeq, limit) }

    /**
     * True when this backend holds a step log for [id] — in memory or restored from disk.
     *
     * Distinct from "has new events": the SSE endpoint uses it to answer `404` for an id no
     * runner knows, while a task with an empty log is still a real stream to attach to.
     *
     * @param id task id
     */
    fun hasEvents(id: String): Boolean = agentRunners.values.any { runner -> runner.eventsPage(id, 0L, 1) != null }

    /**
     * The run statistics of agent task [id], or `null` when no runner holds a log
     * for it.
     *
     * Probes every session's runner by id, like [events]: the counters live next
     * to the runner's in-memory event log and only the owning runner has them.
     * Unlike [events] a stats row with zero steps is meaningful (a task that was
     * created but never started), so the probe accepts any non-null snapshot.
     *
     * @param id task id
     */
    fun stats(id: String): AgentTaskRunStats? = agentRunners.values
        .firstNotNullOfOrNull { runner -> runner.stats(id) }

    /**
     * The full run trace of agent task [id], or `null` when nothing is indexed for it.
     *
     * The trace directory is keyed by the agent's own uuid and start time; the runner records
     * `taskId -> dir` when the task starts ([ai.platon.pulsar.agentic.tools.advanced.agent.AgentTraceIndex]),
     * so this lookup needs no live runner — a finished task's trace stays readable until the
     * retention policy ages it out. Both the line-oriented audit streams and the per-round prompt
     * dumps are listed: both are redacted when they are written.
     *
     * @param id task id
     */
    fun trace(id: String): CommandTraceResponse? {
        val dir = AgentTraceIndex.shared().runDirOf(id) ?: return null
        val files = runCatching {
            Files.walk(dir, 2).use { stream ->
                stream.filter { Files.isRegularFile(it) && isServableTraceFile(dir, it) }
                    .map { path ->
                        CommandTraceFile(
                            name = dir.relativize(path).toString().replace('\\', '/'),
                            bytes = runCatching { Files.size(path) }.getOrDefault(0L),
                            modifiedAt = runCatching {
                                Files.getLastModifiedTime(path).toInstant().toString()
                            }.getOrNull(),
                        )
                    }
                    .toList()
            }
        }.getOrElse {
            logger.debug("listing the trace dir of {} failed: {}", id, it.message)
            emptyList()
        }.sortedByDescending { it.modifiedAt ?: "" }
        return CommandTraceResponse(taskId = id, runDir = dir.toString(), files = files)
    }

    /**
     * One page of one trace stream: `GET /api/commands/{id}/trace/{file}`.
     *
     * Every line is redacted again on the way out — a trace written by an older build in the same
     * data dir predates the write-side redaction, and serving it verbatim over HTTP would move an
     * unredacted copy off the machine.
     *
     * @param id task id
     * @param file stream name; anything but a trace file inside the run dir is rejected
     * @param offset first line to return (0-based)
     * @param limit page size (clamped to [TRACE_PAGE_MAX])
     * @return the page, or `null` when the task/file is unknown or the name is not a trace file
     */
    fun traceFile(id: String, file: String, offset: Int = 0, limit: Int = TRACE_PAGE_DEFAULT): CommandTraceFileResponse? {
        val dir = AgentTraceIndex.shared().runDirOf(id) ?: return null
        val path = runCatching { dir.resolve(file).normalize() }.getOrNull() ?: return null
        if (!isServableTraceFile(dir, path)) return null
        val name = dir.relativize(path).toString().replace('\\', '/')
        val from = offset.coerceAtLeast(0)
        val size = limit.coerceIn(1, TRACE_PAGE_MAX)
        val total = runCatching {
            Files.lines(path).use { it.count() }
        }.getOrElse {
            logger.debug("reading the trace {} of {} failed: {}", file, id, it.message)
            return null
        }.toInt()
        val lines = runCatching {
            Files.lines(path).use { stream ->
                stream.skip(from.toLong()).limit(size.toLong())
                    .map { line -> SecretRedactor.redactText(line) }
                    .toList()
            }
        }.getOrElse {
            logger.debug("reading the trace page {} of {} failed: {}", name, id, it.message)
            return null
        }
        return CommandTraceFileResponse(
            taskId = id,
            file = name,
            offset = from,
            limit = size,
            totalLines = total,
            lines = lines,
        )
    }

    /**
     * The directories task [id]'s deliverables can live in, or an empty list when this backend
     * cannot describe the task.
     *
     * The console's result panel names "写出的文件" and "工作区" as paths; opening either one
     * means reading the backend's disk, and the only safe boundary for that is the task itself:
     * its own workspace, plus the checkout and the isolated worktree a coding task may have used
     * ([AgentTaskStatus.workspace] / [AgentTaskStatus.sourceRepo] /
     * [AgentTaskStatus.isolatedWorkspace]). Nothing here widens that boundary — the reads that
     * follow are confined to these roots by [ai.platon.pulsar.rest.api.support.TaskFileBrowser].
     *
     * An empty result is what the endpoints turn into `404`: the id is unknown, not "the task
     * has no files".
     *
     * @param id task id (`agent run` prints this)
     */
    fun taskWorkspaceRoots(id: String): List<Path> {
        val status = agentTaskStatuses().firstOrNull { it.id == id } ?: return emptyList()
        return listOfNotNull(status.workspace, status.sourceRepo, status.isolatedWorkspace)
            .mapNotNull { raw -> runCatching { Path.of(raw).toAbsolutePath().normalize() }.getOrNull() }
            .distinct()
    }

    /**
     * True when [path] is a trace artifact the API serves.
     *
     * Two shapes: the line-oriented audit streams at the top level (`*.jsonl`) and the per-round
     * prompt dumps under `cli-prompt/` (`<ts>.<seq>.request.json`). Anything else — the dev
     * symlink, a rotated log, a directory, anything that resolves outside [runDir] — is not part
     * of the surface, so a trace id can never be used as a file browser.
     */
    private fun isServableTraceFile(runDir: Path, path: Path): Boolean {
        if (!Files.isRegularFile(path)) return false
        val normalized = path.normalize()
        if (!normalized.startsWith(runDir.normalize())) return false
        val name = runDir.normalize().relativize(normalized).toString().replace('\\', '/')
        return TRACE_STREAM_NAME.matches(name) || TRACE_PROMPT_NAME.matches(name)
    }

    /**
     * Queue a user message for the running agent task [id].
     *
     * Two delivery modes: `steer` (the default) reaches the agent at its next model
     * round-trip and is meant to redirect the current step; `followUp` is delivered only
     * when the agent would stop, and continues the same conversation with the new
     * instruction instead of starting a second task. A task that already finished, a
     * page visit, or an unknown id is rejected — nothing would ever drain its queue.
     *
     * @return the correlation id of the queued message, or `null` when nothing accepted
     *   it. The same id appears in the delivered `steer` / `follow_up` step's
     *   `detail.inputIds`, so a caller can prove the step it sees is its own message
     *   (issue #652, P1-5)
     */
    fun sendInput(id: String, text: String, deliverAs: String = StatefulAgentRunner.DELIVER_STEER): String? {
        val inputId = agentRunners.values.firstNotNullOfOrNull { runner ->
            runner.enqueueInput(id, text, deliverAs)
        }
        if (inputId != null) {
            logger.info("Queued {} message for agent task {} (inputId={})", deliverAs, id, inputId)
        } else {
            logger.debug("Agent task {} is not accepting input", id)
        }
        return inputId
    }

    /**
     * Replace the goal of the running agent task [id].
     *
     * The operator's channel (`POST /api/commands/{id}/goal`, `command.goal`,
     * `/goal <text>`). The change reaches the agent at its next round boundary, is
     * announced to the model as a user turn and recorded as a `goal.changed` step — the
     * model itself has no way to redefine the goal
     * (`docs-dev/copilot/agent-goal-mode.md` §8).
     *
     * @return the correlation id of the queued change, or `null` when nothing accepted
     *   it (unknown task, page visit, or a task that already finished)
     */
    fun amendGoal(id: String, text: String, reason: String? = null): String? {
        val amendmentId = agentRunners.values.firstNotNullOfOrNull { runner ->
            runner.amendGoal(id, text, reason)
        }
        if (amendmentId != null) {
            logger.info("Queued goal change for agent task {} (amendmentId={})", id, amendmentId)
        } else {
            logger.debug("Agent task {} is not accepting a goal change", id)
        }
        return amendmentId
    }

    /**
     * The goal of [id] as its status carries it, or null when the task is unknown.
     *
     * Read from the status row (not from the live agent), so it still answers after the
     * run ended and after a restart rebuilt the row: "what was this task for" is a fact
     * about the task, not about the process that ran it.
     */
    fun goal(sessionId: String, id: String): AgentGoalStatus? = getStatus(sessionId, id)?.goal

    /**
     * Deliver an answer to the question agent task [id] is waiting on (`system.askUser`).
     *
     * Probes every session's runner, like [cancelAgentTask]: the REST/MCP channel only knows
     * the task id. A finished task keeps no queue — the question is expired with the task —
     * so there is deliberately no snapshot path here: an answer must reach a live waiter or
     * be refused.
     *
     * @return the answer attempt, or `null` when no live task owns [id]
     */
    fun answerQuestion(
        id: String,
        questionId: String?,
        text: String,
        source: AnswerSource,
    ): AnswerAttempt? {
        val questions = liveUserQuestions(id) ?: return null
        val attempt = questions.answer(questionId, text, source)
        logger.info(
            "Answer for agent task {} (question={}, source={}): {}",
            id, questionId ?: "current", source, attempt.status
        )
        return attempt
    }

    /** The live question queue of [taskId], or `null` when no running task owns it. */
    private fun liveUserQuestions(taskId: String): UserQuestions? =
        agentRunners.values.firstNotNullOfOrNull { runner ->
            (runner.session.companionAgent as? BasicBrowserAgent)
                ?.agentToolManager?.userQuestions
                ?.takeIf { it.taskId == taskId }
        }

    /**
     * Look up a command status by task ID.
     *
     * Uses [taskOwner] to route directly to the right executor.  Falls back to
     * probing both page visitor and agent runner if the task isn't tracked
     * (e.g. after a server restart).
     *
     * When a previously-tracked task ID is no longer present in any status cache
     * (evicted due to TTL or capacity), the stale [taskOwner] entry is removed
     * to prevent unbounded map growth.
     *
     * @return [CommandStatus] or null if the task ID is unknown.
     */
    fun getStatus(sessionId: String, id: String): CommandStatus? {
        // Check the lightweight rejected-statuses cache first — these are terminal
        // statuses that were never registered with a page visitor or agent runner.
        rejectedStatuses.getIfPresent(id)?.let { return it }

        val owner = taskOwner[id]
        val status = when (owner) {
            "page" -> ensurePageVisitor(sessionId).getStatus(id)?.toCommandStatus()
                ?: fallbackAgentStatus(sessionId, id)
                ?: probeAllRunners(id)
            "agent" -> {
                // Probe the EXISTING runners first, then the page visitors, then
                // disk. Deliberately no `ensureAgentRunner(sessionId)` here: that
                // call creates a session (and its runner plus compaction job) as a
                // side effect, so a follower polling a `-s work` task without
                // repeating the session used to materialize a DEFAULT session.
                probeAllRunners(id)
                    ?: fallbackPageStatus(sessionId, id)
                    ?: StatefulAgentRunner.statusFromDisk(id)?.toCommandStatus()
            }
            else -> {
                // Unknown owner (stale taskOwner after a restart, or a task created by a
                // previous instance): probe every existing runner and visitor, then fall
                // back to a disk-only restore. This used to build a full agent runner
                // (and therefore a session) as a side effect of a status poll — polling
                // a just-unknown id with an arbitrary session id grew the session and
                // runner maps (each runner also spawns a periodic compaction job).
                probeAllRunners(id)
                    ?: pageVisitors.values.firstNotNullOfOrNull { it.getStatus(id)?.toCommandStatus() }
                    ?: StatefulAgentRunner.statusFromDisk(id)?.toCommandStatus()
            }
        }

        if (status == null && owner != null) {
            logger.debug("Task {} (owner={}) not found in any status cache — evicting stale owner entry", id, owner)
            taskOwner.remove(id)
        }

        return status
    }

    /** The task's status from whichever runner owns it, whatever session was named. */
    private fun probeAllRunners(id: String): CommandStatus? =
        agentRunners.values.firstNotNullOfOrNull { it.getStatus(id)?.toCommandStatus() }

    /**
     * Every agent task this backend can still describe, newest row per task id.
     *
     * Two sources, because each answers a question the other cannot:
     *
     * - the live runners' caches are authoritative for a task that is **running** (or that
     *   this process just finished), including its current progress;
     * - the shared JSONL registry is the only thing left after a restart, and it also holds
     *   the tasks of a session whose runner was rebuilt or closed.
     *
     * A row read from disk never overwrites a newer in-memory one, and an older duplicate
     * (the registry appends one row per status change) is dropped, so a caller sees one row
     * per task.
     *
     * Used by the web console's session sidebar and by `agent list`-style surfaces: both
     * need to group tasks by session, which is why [ai.platon.pulsar.agentic.tools.advanced.agent.AgentTaskStatus.sessionId]
     * is persisted with every row.
     */
    fun agentTaskStatuses(): List<AgentTaskStatus> {
        val newest = LinkedHashMap<String, AgentTaskStatus>()
        agentRunners.values.forEach { runner ->
            runCatching { runner.statuses() }.getOrDefault(emptyList()).forEach { newest[it.id] = it }
        }
        runCatching { StatefulAgentRunner.sharedAgentPersistence().readAll() }
            .getOrDefault(emptyList())
            .forEach { row ->
                val current = newest[row.id]
                if (current == null || row.lastActivity().isAfter(current.lastActivity())) {
                    newest[row.id] = row
                }
            }
        return newest.values.toList()
    }

    /**
     * The sessions that have a live runner in this process.
     *
     * A session listed by the sidebar but missing from this set is remembered history
     * only: switching to it still works (the next task rebuilds the runner), but nothing
     * of it is currently running.
     */
    fun liveAgentSessionIds(): Set<String> = agentRunners.keys.toSet()

    private fun fallbackPageStatus(sessionId: String, id: String): CommandStatus? {
        if (!pageVisitors.containsKey(sessionId)) return null
        return pageVisitors[sessionId]?.getStatus(id)?.toCommandStatus()
    }

    private fun fallbackAgentStatus(sessionId: String, id: String): CommandStatus? {
        if (!agentRunners.containsKey(sessionId)) return null
        return agentRunners[sessionId]?.getStatus(id)?.toCommandStatus()
    }

    fun getResult(sessionId: String, id: String): CommandResult? = getStatus(sessionId, id)?.commandResult

    fun commandStatusFlow(sessionId: String, id: String): Flow<CommandStatus> = flow {
        var lastModifiedTime = Instant.EPOCH
        do {
            delay(FLOW_POLLING_INTERVAL.milliseconds)

            val status = getStatus(sessionId, id)
                ?: CommandStatus.notFound(id).also { lastModifiedTime = Instant.EPOCH }

            var emitted = false
            if (status.refreshed(lastModifiedTime)) {
                emit(status)
                lastModifiedTime = status.lastModifiedTime ?: Instant.EPOCH
                emitted = true
            }

            if (status.isDone && !emitted) {
                emit(status)
            }
        } while (!status.isDone)
    }

    /**
     * Executes a command based on the provided request string.
     *
     * This method first attempts to convert the request string into a PageVisitRequest object
     * using the configured [CommandNormalizer].
     * If successful, it calls the command method with the PageVisitRequest object.
     * If not, it returns a failed status with a status code indicating a bad request.
     *
     * @param request The request string containing a URL and other parameters.
     * @return A PageVisitStatus object containing the result of the command execution.
     * */
    suspend fun executePageVisitCommand(sessionId: String, request: String): PageVisitStatus {
        if (request.isBlank()) {
            return PageVisitStatus.failed(ResourceStatus.SC_BAD_REQUEST)
        }

        val request2 = commandNormalizer?.normalize(request) ?: return PageVisitStatus.failed(
            ResourceStatus.SC_EXPECTATION_FAILED
        )

        val eventHandlers = PageEventHandlersFactory.create()
        return withContext(commandDispatcher) {
            ensurePageVisitor(sessionId).visit(request2, eventHandlers)
        }
    }

    /**
     * Run a page visit synchronously on the bounded command dispatcher (see
     * [executePageVisitCommand] and [MAX_CONCURRENT_COMMANDS]).
     * */
    suspend fun executePageVisitCommand(sessionId: String, request: PageVisitRequest): PageVisitStatus {
        return withContext(commandDispatcher) {
            ensurePageVisitor(sessionId).visit(request)
        }
    }

    /**
     * Returns the command service's coroutine scope.
     *
     * This is useful for external callers that need to launch coroutines
     * tied to the command service's lifecycle.
     */
    fun launchScope(): CoroutineScope = commanderScope

    override fun close() {
        commanderScope.cancel()

        // Best-effort wait for in-flight coroutines to finish cleanly.
        // A non-cooperative coroutine won't block shutdown — join() is wrapped.
        runCatching {
            runBlocking { commanderScope.coroutineContext[Job]?.join() }
        }

        val pageCount = pageVisitors.size
        val agentCount = agentRunners.size
        val taskCount = taskOwner.size

        pageVisitors.values.forEach { runCatching { it.close() } }
        agentRunners.values.forEach { runCatching { it.close() } }
        pageVisitors.clear()
        agentRunners.clear()
        taskOwner.clear()
        rejectedStatuses.invalidateAll()
        logger.info("UserCommandExecutor closed ({} page visitors, {} agent runners, {} tracked tasks)",
            pageCount, agentCount, taskCount)
    }
}
