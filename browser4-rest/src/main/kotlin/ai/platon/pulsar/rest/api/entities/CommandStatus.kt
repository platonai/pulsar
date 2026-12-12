package ai.platon.pulsar.rest.api.entities

import ai.platon.browser4.common.B4Constants.PAGE_STATUS_UNKNOWN
import ai.platon.pulsar.agentic.agents.AgentGoalStatus
import ai.platon.pulsar.agentic.tools.TaskEnvelopes
import ai.platon.pulsar.agentic.tools.advanced.agent.AgentTaskStatus
import ai.platon.pulsar.agentic.tools.advanced.crawl.PageVisitRequest
import ai.platon.pulsar.agentic.tools.advanced.crawl.PageVisitStatus
import ai.platon.pulsar.common.ResourceStatus
import ai.platon.pulsar.persist.metadata.ProtocolStatusCodes
import ai.platon.pulsar.skeleton.event.ServerSideEventHandlers
import com.fasterxml.jackson.annotation.JsonIgnore
import com.fasterxml.jackson.annotation.JsonInclude
import java.time.Instant
import java.util.*

/**
 * Command status
 *
 * @property id The unique identifier for the command status.
 * @property statusCode The HTTP status code representing the command status.
 * @property event The last event associated with the command status.
 * @property isDone Indicates whether the command has been completed.
 * @property pageStatusCode The HTTP status of the page the command ended on, or
 *   `B4Constants.PAGE_STATUS_UNKNOWN` (`0`) when no page status was observed — it
 *   is never a task-lifecycle code such as `201 / SC_CREATED`.
 * @property pageContentBytes The size of the page content in bytes.
 * @property message An optional message providing additional information about the command status.
 * @property request The original command request associated with this status.
 * @property commandResult The result of the command execution.
 * @property instructResults A list of results from the instructions executed during the command.
 * */
data class CommandStatus(
    /**
     * The unique identifier for the page visit status.
     * */
    val id: String = UUID.randomUUID().toString(),
    /**
     * The status code representing the task status.
     * */
    var statusCode: Int = ResourceStatus.SC_CREATED,
    /**
     * The last event associated with the task.
     * */
    var event: String = "",
    /**
     * The progress state of the agent task. Can be "created", "in_progress", or "done".
     * */
    var processState: String = "created", // created, in_progress, done

    /**
     * The HTTP status of the PAGE this command ended on, or
     * [PAGE_STATUS_UNKNOWN] when no page status was observed.
     *
     * It describes the page, not the task, so it must never default to a
     * task-lifecycle code: `201 / SC_CREATED` ("created") was exactly that
     * mistake — a command that never observed a page reported
     * `"pageStatusCode": 201` next to a message saying the page had loaded with
     * HTTP 200. Producers set it from an observation (`DocumentHttpStatus`,
     * `StatefulPageVisitor`); the default means "not observed", and a real `201`
     * from a page stays distinguishable from it.
     */
    var pageStatusCode: Int = PAGE_STATUS_UNKNOWN,
    var pageContentBytes: Int = 0,

    var message: String? = null, // human-readable status description

    /**
     * True when the task was cancelled (explicit cancel, runner close, server
     * shutdown) rather than failing on its own. Kept as an explicit flag because
     * the persisted row's HTTP-styled code stays `failed`/417 — see
     * [AgentTaskStatus.cancelled]. [`statusWord`](CommandToolExecutor) maps it
     * onto the shared `cancelled` vocabulary word on subsequent polls.
     */
    var cancelled: Boolean = false,

    /** Internal event trace for debugging — concatenated lifecycle event names. */
    var eventTrace: String? = null,

    var request: CommandRequest? = null,
    var commandResult: CommandResult? = null,
    var instructResults: MutableList<InstructResult> = mutableListOf(),

    /**
     * The directory the agent's change landed in (agent-backed tasks only, see
     * [AgentTaskStatus.workspace]). For a coding task this is the **main
     * repository**; the isolated worktree travels in [isolatedWorkspace].
     * Surfaced through [commandResult] so a caller can reach a deliverable the
     * agent left on disk.
     */
    var workspace: String? = null,

    /** The isolated git worktree a coding task ran in, when isolation was active. */
    var isolatedWorkspace: String? = null,

    /** `worktree` | `mirror` | `none` — how the coding workspace was provided. */
    var isolation: String? = null,

    /**
     * Whether the isolated change reached the main work tree:
     * `applied` / `refused` / `pending`.
     *
     * `refused` means nothing was applied — the run's files exist only in
     * [isolatedWorkspace] — so a client must not present [workspace] as containing
     * the work.
     */
    var merge: String? = null,

    /** Patch kept for `b4w recover --revert <taskId>`. */
    var patch: String? = null,

    /**
     * Machine-readable failure reason (`TOKEN_BUDGET`, `NOOP_LIMIT`, `CANCELLED`,
     * `TOOL_ERROR`, `INFRASTRUCTURE`), `null` for a run that has not failed.
     *
     * Mirrored on the envelope as well as [commandResult] because every client reads
     * the envelope first; `statusCode` alone (417 for every kind of failure) cannot
     * tell a budget abort from a broken browser.
     */
    var errorCode: String? = null,

    /** Whether `agent run --resume <id>` can continue this task (`null` when it succeeded). */
    var resumable: Boolean? = null,

    /**
     * The **cache-miss** token budget the run actually enforced (`0` = unlimited,
     * `null` = unknown): uncached prompt + output, prompt-cache reads excluded.
     *
     * A budget abort without the number is unactionable: "5M was not enough" and
     * "the configured limit was 20k by mistake" look identical — and the CLI cannot
     * offer "continue with a doubled budget" without the cap it just hit.
     */
    var effectiveTokenBudget: Long? = null,

    /**
     * Whether this task ran with the current OS user's own permissions
     * (`agent run --unrestricted`), `null` when unknown (a non-agent row, or a row written before
     * the flag existed).
     *
     * A power grant that removes every rail must be visible from `agent status`, not only in the
     * backend log: a reviewer reading a finished task has to be able to see that it ran unrestricted.
     */
    var unrestricted: Boolean? = null,

    /**
     * Four-bucket attribution of the run (plan N3): `rounds`, `totalMs`,
     * `buildMs` / `toolMs` / `callbackMs` / `modelMs`, and `tokens{in,cachedIn,out}`.
     *
     * Accumulated by the agent itself and carried through the status/result path, so a
     * caller reads "where the time went" from the task result instead of re-deriving it
     * from the memory event log.
     */
    var timings: Map<String, Any?>? = null,

    /**
     * Structured failure evidence (issue #652): the finish gate's violations and
     * unlisted files, the failing verification checks, the repair rounds spent and the
     * isolation decision — assembled from the run's decision events.
     *
     * This is what makes a failed task answer "which rule, which files, which check"
     * from `/result` alone instead of pointing at a backend log only the machine can
     * read. `null` for a successful task.
     */
    var failureDetail: Map<String, Any?>? = null,

    /**
     * Live progress gauge: the run's cumulative file-mutation count as of its newest
     * round (`null` = never reported). Paired with [readOnlyRounds], a 2-second status
     * poll can spot "hundreds of tool calls, zero files changed".
     */
    var mutations: Long? = null,

    /** Live progress gauge: consecutive coding rounds without a file mutation. */
    var readOnlyRounds: Int? = null,

    /**
     * The goal this task is running toward, plus the plan the run committed to
     * (`docs-dev/copilot/agent-goal-mode.md`).
     *
     * Every agent task has one — the instruction it was submitted with, pinned by the
     * engine into every request and replaceable only by an explicit operator call
     * (`POST /api/commands/{id}/goal`, `command.goal`, `/goal`), never by the model.
     * A supervisor reads the target and the plan's progress here instead of inferring
     * them from hundreds of steps, and a run that quietly walked away from its goal
     * becomes visible as an unfinished plan rather than as plausible prose.
     * `null` for page visits and for rows written before the field existed.
     */
    var goal: AgentGoalStatus? = null,

    /**
     * A short, model-written name for the task (see
     * `AgentTaskStatus.title`), or `null` when the model gave none or the feature is off.
     *
     * On the envelope because the web console's task panel titles a run from its status
     * poll — a view that attaches late (a `?task=` link, a refresh) must not have to
     * replay the step log to learn the name.
     */
    var title: String? = null,

    /**
     * The question the run is waiting on (`system.askUser`), or `null` when it is not
     * waiting on one.
     *
     * Carried on the envelope because every client polls the status: "running" alone
     * cannot tell a blocked-on-the-operator run from a slow one. The status word stays
     * `running`, deliberately — waiting is not a lifecycle state.
     */
    var pendingQuestion: ai.platon.pulsar.agentic.tools.PendingQuestion? = null,
) {
    val status: String get() = ResourceStatus.getStatusText(statusCode)
    var lastModifiedTime: Instant? = null
    var finishTime: Instant? = null
    /**
     * When a worker first picked the task up (agent tasks only; null for page
     * visits and unknown ids).
     *
     * Exposed so the status envelope can report `elapsedMs`: a caller polling a
     * 50-minute agent run previously had no way to tell it apart from a task
     * that had been running for two seconds.
     */
    var startedTime: Instant? = null

    /**
     * Live count of tool calls the agent has executed, reported by the engine's
     * throttled progress events (0 when it reports none).
     *
     * It is the only progress signal available while a CLI tool-loop run is in
     * flight: the step history is written when the run completes, so `processed`
     * used to stay null for the whole (possibly hour-long) run.
     */
    var toolExecutions: Int = 0

    /**
     * Indicates whether the task has completed.
     * Serialized as "isDone" in JSON — the Jackson Kotlin module preserves the Kotlin
     * property name directly, unlike the Java Bean convention which would strip "is".
     */
    /** True when the task has reached a terminal state. Accepts the legacy "done" and the
     * user-facing "completed" (mapped by [AgentTaskStatus.toCommandStatus]). */
    val isDone: Boolean get() = processState == "done" || processState == "completed"

    @get:JsonIgnore
    private var agentStateSnapshot: CommandAgentState? = null

    /**
     * Returns the latest agent state from the agent history.
     * When no action state was recorded, a fallback snapshot can still be serialized and deserialized for API clients.
     */
    @get:JsonInclude(JsonInclude.Include.NON_NULL)
    var agentState: CommandAgentState?
        get() = agentHistory?.lastOrNull() ?: agentStateSnapshot
        set(value) {
            agentStateSnapshot = value
        }

    /**
     * The agent's state history reference for tracking agent execution progress.
     * This is set when executing agent commands and returned to API clients for agent-backed commands.
     */
    var agentHistory: CommandAgentHistory? = null

    /**
     * The server-side event handlers reference for tracking server-side events during command execution.
     * This is set when executing commands and provides access to the event flow.
     * It is excluded from JSON serialization as it's only used for internal event streaming.
     */
    @get:JsonIgnore
    var serverSideEventHandlers: ServerSideEventHandlers? = null

    companion object {
        /**
         * The status of a task id the backend has no record of.
         *
         * The message is not decoration: the shared envelope drops a blank error, so
         * without it an unknown id was indistinguishable from a genuine task failure
         * (`status=failed` with no reason) and the CLI's friendly not-found message
         * could never fire.
         */
        fun notFound(id: String) = CommandStatus(
            id,
            ResourceStatus.SC_NOT_FOUND,
            processState = "done",
            message = "No task found with id '$id'. It may have expired, been cleared, or the backend may have restarted.",
        )

        fun failed(id: String) = CommandStatus(id, ResourceStatus.SC_EXPECTATION_FAILED, processState = "done")

        fun failed(id: String, statusCode: Int, pageStatusCode: Int = statusCode) =
            CommandStatus(id, statusCode = statusCode, pageStatusCode = pageStatusCode, processState = "done")

        fun failed(statusCode: Int, pageStatusCode: Int = statusCode) = failed("", statusCode, pageStatusCode)

        fun failed(id: String, e: Exception): CommandStatus {
            return CommandStatus(id, statusCode = ResourceStatus.SC_EXPECTATION_FAILED, processState = "done")
        }
    }
}

fun CommandStatus.ensureCommandResult(): CommandResult {
    val r = commandResult ?: CommandResult()
    commandResult = r
    return r
}

fun CommandStatus.refresh(isDone: Boolean = false) {
    lastModifiedTime = Instant.now()
    processState = "done".takeIf { isDone } ?: "in_progress"
}

fun CommandStatus.refresh(statusCode: Int) = refresh(statusCode, this.pageStatusCode, false)

fun CommandStatus.refresh(statusCode: Int, pageStatusCode: Int, isDone: Boolean) {
    lastModifiedTime = Instant.now()
    this.statusCode = statusCode
    this.pageStatusCode = pageStatusCode
    processState = "done".takeIf { isDone } ?: "in_progress"
}

fun CommandStatus.failed(statusCode: Int): CommandStatus {
    // do not change pageStatusCode
    refresh(statusCode, pageStatusCode, isDone = true)
    return this
}

fun CommandStatus.emitEvent(event: String) {
    this.event = event
    // A progress event is a status change: refresh the timestamp so
    // commandStatusFlow/SSE observers actually see it.
    lastModifiedTime = Instant.now()
    // Keep the internal event trace for debugging separate from the user-facing message.
    eventTrace = if (eventTrace != null) "$eventTrace,$event" else event
    // Generate a concise human-readable status description; the exact event-name
    // mapping is shared with AgentTaskStatus so the two copies cannot drift apart.
    message = TaskEnvelopes.progressMessage(event, fallback = "Task is in progress")
}

fun CommandStatus.failed(statusCode: Int, pageStatusCode: Int): CommandStatus {
    refresh(statusCode, pageStatusCode, isDone = true)
    return this
}

/**
 * The task's status mapped onto the shared, user-facing vocabulary
 * (`queued|running|done|failed|cancelled`).
 *
 * One implementation for every consumer: the MCP `command_status` envelope and
 * the REST `GET /api/commands/{id}/events` answer must agree, or a follower
 * would stop polling on a word the poller never shows.
 * */
fun CommandStatus.statusWord(): String = when {
    // A cancelled task is done and non-OK, but calling it "failed" turns a
    // user-requested cancel into an unexplained failure on every later poll —
    // the flag (set only by explicit cancel/close paths) wins over the code.
    isDone && cancelled -> "cancelled"
    isDone -> if (statusCode == ResourceStatus.SC_OK) "done" else "failed"
    processState == "created" -> "queued"
    else -> "running"
}

fun CommandStatus.addInstructResult(result: InstructResult) {
    instructResults.add(result)

    val name = result.name
    val commandResult = ensureCommandResult()
    when (name) {
        "pageSummary" -> {
            commandResult.pageSummary = result.result?.toString()
        }

        "fields" -> {
            @Suppress("UNCHECKED_CAST")
            commandResult.fields = result.result as? Map<String, String>?
        }

        "links" -> {
            @Suppress("UNCHECKED_CAST")
            commandResult.links = result.result as? List<String>?
        }
    }
    emitEvent(result.name)
}

fun CommandStatus.done() {
    refresh(isDone = true)
    finishTime = Instant.now()
}

fun CommandStatus.refreshed(lastModifiedTime: Instant): Boolean {
    val modifiedTime = this.lastModifiedTime ?: return false
    return modifiedTime > lastModifiedTime
}

fun AgentTaskStatus.toCommandStatus(): CommandStatus {
    val status = CommandStatus(this.id)
    // Transfer all status fields
    status.statusCode = this.statusCode
    status.event = this.event
    // Map internal "done" processState to user-facing "completed" in the JSON output.
    status.processState = if (this.processState == "done") "completed" else this.processState
    status.message = this.message
    status.cancelled = this.cancelled
    status.eventTrace = this.eventTrace
    status.lastModifiedTime = this.lastModifiedTime
    status.finishTime = this.finishTime
    status.startedTime = this.startedTime
    status.toolExecutions = this.toolExecutions
    // Coding isolation (plan §D2): the change belongs to the MAIN repository, so
    // `workspace` reports the checkout the patch reached; the worktree is an extra
    // field. Non-coding tasks have no sourceRepo and keep the per-task directory.
    status.workspace = this.sourceRepo ?: this.workspace
    status.isolatedWorkspace = this.isolatedWorkspace
    status.isolation = this.isolationMode
    status.merge = this.isolationMerge
    status.patch = this.isolationPatch
    status.errorCode = this.errorCode
    status.resumable = this.resumable
    status.effectiveTokenBudget = this.effectiveTokenBudget
    // The per-task power grant: `agent status` has to show that a task ran with the OS user's own
    // permissions, because every other rail (preset, paths, sandbox) is off for it.
    status.unrestricted = this.unrestricted
    status.timings = this.timings
    // Structured failure evidence (P0-C) and the live progress gauges (P0-B). Both
    // travel on the envelope as well as the result: `agent status` is polled every
    // couple of seconds while a run is in flight, and "which rule rejected it / how
    // many files changed" must be readable from that poll.
    status.failureDetail = this.failureDetail
    status.mutations = this.mutations
    status.readOnlyRounds = this.readOnlyRounds
    // The goal and the plan the run committed to (goal mode): part of the envelope for
    // the same reason as the gauges above — a supervisor polls `agent status`/`/goal`
    // while the run is in flight, and "what is this run for, is it still on it" must be
    // answerable from that poll.
    status.goal = this.goal
    status.title = this.title
    // The question the run is blocked on, so a status poll answers "is it waiting for me".
    status.pendingQuestion = this.pendingQuestion
    // The page this task ended on. AgentTaskStatus now carries it (observed from
    // the live page, see DocumentHttpStatus); before that the conversion dropped
    // it and every agent/loop record shipped the model's 201/"created" default.
    status.pageStatusCode = this.pageStatusCode

    // Transfer agent-specific data
    status.agentHistory = this.agentHistory?.toCommandAgentHistory()
    status.agentState = status.agentHistory?.lastOrNull()

    // Transfer instruct results so agent-extracted data (fields/links/pageSummary)
    // flows into commandResult — mirrors PageVisitStatus.toCommandStatus().
    // Without this, `agent result` returned {} even though instructResults held
    // the extracted data (critical data loss).
    this.instructResults.map { it.toInstructResult() }.forEach { result ->
        status.addInstructResult(result)
    }

    // Populate commandResult from available sources so that callers
    // (including `command_result`) always have at least a status message,
    // even when the agent produced no summary.
    //
    // When the task failed, prefer failureReason over message because
    // message may only contain unhelpful event-flow concatenation
    // (e.g. "StatefulAgentRunner.created,PerceptiveAgent.onWillRun,...").
    val failed = this.isDone && this.statusCode != ResourceStatus.SC_OK
    val summary = this.agentHistory?.lastOrNull()?.summary
        ?: if (failed) this.failureReason else null
        ?: this.message
        ?: this.failureReason
    if (!summary.isNullOrBlank()) {
        status.ensureCommandResult().summary = summary
    } else if (failed) {
        status.ensureCommandResult().summary =
            "Task finished with status: ${ResourceStatus.getStatusText(this.statusCode)}"
    }

    // The rest of the agent's own completion report. `agent result` used to return a
    // one-sentence summary for a task whose whole point was returning data, leaving
    // the deliverable discoverable only by searching the backend's app-data tree.
    val lastState = status.agentState
    val result = status.ensureCommandResult()
    result.keyFindings = lastState?.keyFindings?.takeIf { it.isNotEmpty() }
    // What the agent proposes NEXT. The interactive CLI shows it as the numbered
    // "likely next steps" block: the model just finished the work, so its own view
    // of what is left beats anything inferred from the payload.
    result.nextSuggestions = lastState?.nextSuggestions?.takeIf { it.isNotEmpty() }
    // A run that aborted before `system.taskComplete` (token budget, step cap,
    // cancellation) still wrote its artifacts; the runner snapshots them into
    // `deliverables`. Without this fallback the data looked lost although it was on
    // disk (2026-10-28: a complete 20×75 CSV reported as a bare failure).
    result.filesChanged = lastState?.filesChanged?.takeIf { it.isNotEmpty() }
        ?: this.deliverables?.takeIf { it.isNotEmpty() }
    result.problems = lastState?.problems?.takeIf { it.isNotEmpty() }
    // The result points at the main repository for a coding task (see the envelope
    // mapping above) and carries the isolation facts next to it.
    result.workspace = this.sourceRepo ?: this.workspace
    result.isolatedWorkspace = this.isolatedWorkspace
    result.isolation = this.isolationMode
    result.merge = this.isolationMerge
    result.patch = this.isolationPatch
    // Failure semantics travel with the payload too: a client that only reads
    // `result` (the CLI's `agent result --json`) must still see why the run failed
    // and whether resuming it is possible.
    result.errorCode = this.errorCode
    result.resumable = this.resumable
    result.effectiveTokenBudget = this.effectiveTokenBudget
    result.timings = this.timings
    // A client that only reads `result` (the CLI's `agent result --json`) must get the
    // same structured failure evidence: that is where "which rule / which check" lives.
    result.failureDetail = this.failureDetail
    // The model's own closing words, verbatim. Unlike `summary` (engine-composed), this
    // is the Markdown the model intended to be readable — headings, lists, code fences
    // included. Set live in the runner's MODEL_TEXT event handler so the result endpoint
    // always carries it, even after the 1000-event ring buffer evicts older steps.
    result.finalModelText = this.finalModelText
    // An aborted run's summary must carry what it DID produce, not only the
    // exception text: "wrote top20.csv, resume with …" is what tells the operator
    // whether the work is lost. The files were already there; the summary just did
    // not say so.
    if (failed) {
        val taskId = this.id
        val suffix = buildString {
            val files = result.filesChanged.orEmpty()
            if (files.isNotEmpty()) {
                append(" · wrote ").append(files.size).append(" file(s): ")
                append(files.take(5).joinToString(", "))
                if (files.size > 5) append(", …")
            } else {
                append(" · files: (none this run)")
            }
            if (result.resumable == true) append(" · resume: agent run --resume $taskId")
        }
        val current = result.summary
        result.summary = if (current.isNullOrBlank()) suffix.trimStart(' ', '·') else current + suffix
    }

    if (status.agentState == null) {
        status.agentState = createFallbackAgentState(status)
    }
    if (status.agentHistory == null && status.agentState != null) {
        status.agentHistory = CommandAgentHistory(mutableListOf(requireNotNull(status.agentState)))
    }

    return status
}

fun PageVisitStatus.toCommandStatus(): CommandStatus {
    val status = CommandStatus(
        this.id,
        statusCode = this.statusCode,
        event = this.event,
        processState = this.processState,
        pageStatusCode = this.pageStatusCode,
        pageContentBytes = this.pageContentBytes,
        message = this.message,
        request = this.request
    )

    // Transfer all basic status fields
    status.statusCode = this.statusCode
    status.event = this.event
    // Map internal "done" processState to user-facing "completed" in the JSON output.
    status.processState = if (this.processState == "done") "completed" else this.processState
    status.pageStatusCode = this.pageStatusCode
    status.pageContentBytes = this.pageContentBytes
    status.message = this.message
    status.lastModifiedTime = this.lastModifiedTime
    status.finishTime = this.finishTime

    // Transfer request if present
    status.request = this.request

    // instruct results -> command instruct results
    val commandResults = instructResults.map { it.toInstructResult() }
    instructResults.forEachIndexed { index, _ ->
        val commandResult = commandResults.getOrNull(index)
        if (commandResult != null) {
            status.addInstructResult(commandResult)
        }
    }

    // best-effort summary mapping
    val visitResult = pageVisitResult
    if (visitResult != null) {
        val commandResult = status.ensureCommandResult()
        commandResult.pageSummary = visitResult.pageSummary
        commandResult.fields = visitResult.fields
        commandResult.xsqlResultSet = visitResult.xsqlResultSet
    }

    return status
}

internal fun createFallbackAgentState(status: CommandStatus): CommandAgentState? {
    val summary = status.commandResult?.summary ?: status.message ?: return null
    return CommandAgentState(
        step = 1,
        instruction = summary,
        description = status.message,
        event = status.event.takeIf { it.isNotBlank() },
        isComplete = status.isDone,
        summary = summary,
    )
}
