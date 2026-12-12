package ai.platon.pulsar.agentic.tools.advanced.agent

import ai.platon.browser4.common.B4Constants.PAGE_STATUS_UNKNOWN
import ai.platon.pulsar.agentic.model.AgentHistory
import ai.platon.pulsar.agentic.model.AgentState
import ai.platon.pulsar.agentic.tools.TaskEnvelopes
import ai.platon.pulsar.agentic.tools.advanced.crawl.PGInstructResult
import ai.platon.pulsar.agentic.tools.advanced.crawl.PageVisitRequest
import ai.platon.pulsar.common.ResourceStatus
import ai.platon.pulsar.skeleton.event.ServerSideEventHandlers
import com.fasterxml.jackson.annotation.JsonIgnore
import java.time.Instant
import java.util.*

/**
 * Command status
 *
 * @property id The unique identifier for the command status.
 * @property statusCode The HTTP status code representing the command status.
 * @property event The last event associated with the command status.
 * @property isDone Indicates whether the command has been completed.
 * @property message An optional message providing additional information about the command status.
 * @property request The original command request associated with this status.
 * @property instructResults A list of results from the instructions executed during the command.
 * */
data class AgentTaskStatus(
    val id: String = UUID.randomUUID().toString(),
    /**
     * The status code representing the agent task status.
     * */
    var statusCode: Int = ResourceStatus.SC_CREATED,
    /**
     * The last event associated with the agent task.
     * */
    var event: String = "",
    /**
     * The progress state of the agent task. Can be "created", "in_progress", or "done".
     * */
    var processState: String = "created",

    var message: String? = null, // human-readable status description

    /** Internal event trace for debugging — concatenated lifecycle event names. */
    var eventTrace: String? = null,

    var request: PageVisitRequest? = null,
    var instructResults: MutableList<PGInstructResult> = mutableListOf(),

    /**
     * The HTTP status of the page this task ended on, as
     * [DocumentHttpStatus] observed it, or [PAGE_STATUS_UNKNOWN] when no page
     * status was observed (a coding task, a task that never loaded a page, a
     * browser that does not report navigation timing).
     *
     * It describes the PAGE, not the task, so it must never default to a
     * task-lifecycle code: this field's absence used to surface as
     * `201 / SC_CREATED` — "created" — in every agent and loop record, while the
     * same record's message said the page had loaded with HTTP 200.
     */
    var pageStatusCode: Int = PAGE_STATUS_UNKNOWN,

    /**
     * The question the agent is currently waiting on (`system.askUser`), or `null` when it
     * is not waiting on one.
     *
     * Deliberately a field rather than a new status word: `statusWord()` and
     * [TaskEnvelopes.STATUSES] describe WHERE the task is in its lifecycle, and a run that
     * is waiting for an answer is still `running` — an operator surface must see
     * "running + pendingQuestion" and say "waiting for you", not invent a sixth status.
     *
     * Defaults to `null` so rows written before the field existed still deserialize.
     */
    var pendingQuestion: ai.platon.pulsar.agentic.tools.PendingQuestion? = null,
) {
    val status: String get() = ResourceStatus.getStatusText(statusCode)

    /** Set when the task is first created. */
    var createdTime: Instant = Instant.now()

    /** Set when a worker first picks up the task (first refresh away from CREATED). */
    var startedTime: Instant? = null

    /** Set on every status change. */
    var lastModifiedTime: Instant? = null

    /** Set when the task reaches a terminal state (done or failed). */
    var finishTime: Instant? = null

    /**
     * Live count of tool calls the current run has executed.
     *
     * Fed from the CLI engine's throttled progress events
     * (`onToolExecuted` → `metadata["toolExecutions"]`, every
     * `CLI_TOOL_PROGRESS_EVENT_INTERVAL` calls). The step history is only
     * written when a run completes, so without this a running CLI task reported
     * no progress at all and `agent status` could not tell a 50-minute run from
     * a hung one.
     */
    var toolExecutions: Int = 0

    /**
     * When the task last showed activity: [lastModifiedTime] once it started,
     * [createdTime] before that.
     *
     * The TTL/compaction decisions used `createdTime`, so a long-running task's
     * latest status row looked stale simply because the task had been created
     * hours earlier.
     */
    fun lastActivity(): Instant = lastModifiedTime ?: createdTime

    val isDone: Boolean get() = processState == "done"

    /**
     * Returns the latest agent state from the agent history.
     * This provides real-time access to the agent's execution state during async operations.
     */
    val agentState: AgentState?
        get() = agentHistory?.lastOrNull()

    val summary get() = agentState?.summary

    /**
     * The agent's state history for tracking agent execution progress.
     * This is set when executing agent commands and provides access to the latest agent state.
     *
     * It is serialized to the task persistence JSONL so task histories survive server
     * restarts (restored via [ai.platon.pulsar.agentic.tools.advanced.common.JsonlPersistence]).
     * [AgentState] only serializes lightweight fields — browser snapshots, action
     * descriptions and tool call results are JsonIgnore'd.
     */
    var agentHistory: AgentHistory? = null

    /**
     * The server-side event handlers reference for tracking server-side events during command execution.
     * This is set when executing commands and provides access to the event flow.
     * It is excluded from JSON serialization as it's only used for internal event streaming.
     */
    @get:JsonIgnore
    var serverSideEventHandlers: ServerSideEventHandlers? = null

    /**
     * The server-side agent event handlers reference for tracking agent events during agent execution.
     * This is set when executing agent commands and provides access to the agent event flow.
     * It is excluded from JSON serialization as it's only used for internal event streaming.
     */
    @get:JsonIgnore
    var serverSideAgentEventHandlers: ai.platon.pulsar.agentic.event.ServerSideAgentEventHandlers? = null

    /**
     * The original submitted task/command that triggered this agent execution.
     * Recorded so callers can verify they're getting results for the right task.
     */
    var submittedTask: String? = null

    /**
     * A short, model-written name for this task — what an operator surface (the web
     * console's task panel, a session list) shows in place of the often long
     * [submittedTask].
     *
     * Written once by the runner's titling job shortly after the task starts and
     * announced as a `task.titled` step. `null` when the model gave nothing usable or
     * the feature is off (`browser4.agent.title.enabled`). It is decoration: nothing
     * but a view reads it, and a missing title never fails a task.
     */
    var title: String? = null

    /**
     * The reason for failure when the agent task does not complete successfully.
     */
    var failureReason: String? = null

    /**
     * True when the task was cancelled (by an explicit user cancel, a runner
     * close, or server shutdown) rather than failing on its own.
     *
     * [ResourceStatus] has no HTTP-styled code for "cancelled", so the persisted
     * row keeps the `failed`/417 shape — this flag is what lets [toCommandStatus]
     * and the CLI's status word report `cancelled` on later polls, instead of
     * showing a user-requested cancel as an unexplained task failure.
     */
    var cancelled: Boolean = false

    /**
     * The transport session this task ran in (`command.run`'s `sessionId`) — the CLI's
     * `-s <name>`, the interactive session's own id, the web console's `web-<hex>`, or
     * `DEFAULT` for a session-less caller.
     *
     * Recorded so an operator surface (the web console's session sidebar,
     * `agent list`) can group the tasks of one conversation and restore it, instead of
     * guessing from timestamps. `null` on rows written before the field existed, which
     * therefore cannot be attributed to a session.
     */
    var sessionId: String? = null

    /**
     * Whether [workspace] was named by the caller (`agent run --workspace <dir>`) rather
     * than being the runner's own per-task scratch directory.
     *
     * The sidebar groups sessions by the directory their tasks used: an explicit
     * workspace is a durable place the operator named, while a per-task directory under
     * the agent data root is throw-away — "临时工作区".
     */
    var workspaceExplicit: Boolean = false

    /**
     * The directory this task's tools wrote into (the agent's isolated workspace).
     *
     * Recorded when the task starts so a finished task can hand its caller the place
     * its deliverables actually live — the extracted data of a "return X" task is
     * often a file, not a field of the summary.
     */
    var workspace: String? = null

    /**
     * The checkout this task's edits landed in, for a coding task.
     *
     * Isolation runs the task in a worktree but the **change belongs to the main
     * repository**: `agent result.workspace` reports this path, and
     * [isolatedWorkspace] carries the worktree as an extra fact. Keeping the two
     * separate is what stops a run from being reported as "delivered to
     * .browser4/worktrees/..." when the patch also reached the checkout.
     */
    var sourceRepo: String? = null

    /** The isolated worktree the coding tools wrote into (`null` without isolation). */
    var isolatedWorkspace: String? = null

    /** `worktree` | `mirror` | `none` — how the coding workspace was provided. */
    var isolationMode: String? = null

    /**
     * Whether the isolated change reached the main work tree:
     * `applied` | `refused` | `pending`. `refused` means the change exists **only**
     * in [isolatedWorkspace] (verify gate or a merge conflict).
     */
    var isolationMerge: String? = null

    /** Patch kept for `b4w recover --revert <taskId>` (when a merge was attempted). */
    var isolationPatch: String? = null

    /**
     * Files the run had already produced in [workspace] when it ended **without**
     * reporting them — a token-budget abort, the step cap, a cancellation.
     *
     * A run that wrote its CSV and then hit the budget was reported as a bare failure
     * with `filesChanged` empty, so the data looked lost although it was on disk
     * (2026-10-28: 20 rows × 75 fields, task `failed (417)`). [toCommandStatus] falls
     * back to this list when the agent left no completion report.
     */
    var deliverables: List<String>? = null

    /**
     * Coding mode this task ran with (null for rows written before the field
     * existed). Needed by `agent run --resume <id>`: a resumed coding task must
     * stay a coding task.
     */
    var codingMode: Boolean? = null

    /** Access preset id this task ran under (null when unknown), reused on resume. */
    var accessPreset: String? = null

    /**
     * Whether this task ran with the current OS user's own permissions (`agent run --unrestricted`),
     * null for rows written before the field existed. Persisted so `agent run --resume <id>` keeps
     * the grant the interrupted instruction was written against.
     */
    var unrestricted: Boolean? = null

    /**
     * Extra folders granted to this task besides its workspace (`agent run --add-dir`),
     * as absolute paths (null when none were granted).
     *
     * Recorded for two reasons: `coding.permissions` and the status envelope can say where the
     * run was allowed to work, and `agent run --resume <id>` inherits the grant — a resumed run
     * that silently lost it would fail on exactly the folders its instruction tells it to
     * continue with.
     */
    var addedDirs: List<String>? = null

    /** The interrupted task this run resumes, when started with `agent run --resume <id>`. */
    var resumedFrom: String? = null

    /**
     * The token budget this run actually enforced (`0` = unlimited, `null` = never
     * reported by the engine).
     *
     * A budget abort used to surface as a bare `TokenBudgetExceededException` with no
     * number attached, so a caller could not tell whether the configured 5M default
     * was too small or the run was runaway. Filled from the agent's own budget at the
     * end of the run (see `RobustBrowserAgent.lastRunTokenBudget`).
     *
     * The cap is counted in **cache-miss** tokens: uncached prompt + output, with
     * prompt-cache reads excluded (they cost ~10% of the input price). A CLI client
     * uses it to offer "continue with a doubled budget" after a `TOKEN_BUDGET` abort.
     */
    var effectiveTokenBudget: Long? = null

    /**
     * Four-bucket attribution of this run (plan N3): rounds, build/tool/callback/model
     * milliseconds and token counts, accumulated by the agent
     * (`RobustBrowserAgent.lastRunTimings`) and carried to `agent result`.
     */
    var timings: Map<String, Any?>? = null

    /**
     * Structured failure evidence: which finish-gate rule objected
     * (`finishGate.violations` / `unlistedFiles`), which verification check was red
     * (`verdict.checks`), how many repair rounds were spent (`repair`), and what the
     * isolation gate decided (`isolation`).
     *
     * Assembled by [StatefulAgentRunner.attachFailureDetail] from the task's own
     * decision events and persisted with the terminal row, so `GET /api/commands/{id}/result`
     * answers "why did this fail, what is missing, can it resume" **without reading the
     * backend log** — the log a remote supervisor cannot reach (issue #652, P0-C).
     * `null` for a successful task and for rows written before the field existed.
     */
    var failureDetail: Map<String, Any?>? = null

    /**
     * The verbatim full-length natural-language conclusion the model wrote last
     * (`model.text`). Unlike the engine-composed `summary` / `agentHistory.last.summary`,
     * this is the raw model answer including Markdown; set live while the run is in
     * flight so `GET /api/commands/{id}/result` can return it even after the in-memory
     * event log evicts the tail of older steps.
     *
     * Populated by [ai.platon.pulsar.agentic.tools.advanced.agent.StatefulAgentRunner]
     * in its `runEventListener` on every [ai.platon.pulsar.agentic.agents.AgentRunEvent.MODEL_TEXT]
     * event, so later model answers overwrite earlier ones — the last text is what the
     * run ends with. `null` when the model never produced a text-only answer.
     */
    var finalModelText: String? = null

    /**
     * Live progress gauge: the run's cumulative file-mutation count as of its newest
     * round (`null` = never reported, e.g. a browsing task).
     *
     * The engine already maintains this number — it drives the "stop surveying, start
     * editing" nudge — but it was invisible outside the run. With [readOnlyRounds] it
     * makes "175 tool calls / 0 files changed" readable from a 2-second
     * `command.status` poll, instead of comparing workspace mtimes by hand
     * (issue #652, P0-B).
     */
    var mutations: Long? = null

    /**
     * Live progress gauge: consecutive coding rounds that ran tools but recorded no file
     * mutation (`null` = not reported). This is the streak the engine nudges on.
     */
    var readOnlyRounds: Int? = null

    /**
     * The goal this task is being run toward, plus the plan the run committed to
     * (`docs-dev/copilot/agent-goal-mode.md`).
     *
     * Every task has one: the goal is the instruction it was submitted with, pinned by
     * the engine into every request so compaction and elapsed time cannot dilute it, and
     * replaceable only by an explicit operator call (`command.goal` / `/goal`), never by
     * the model. A supervisor reads it here — `/goal`, `agent supervise`, a
     * `command.status` poll — to answer "is this run still working on what it was asked
     * to", which no amount of prose in the step log can.
     *
     * Published by the agent as the plan progresses (`goal.pinned` / `plan.update` /
     * `goal.changed`) and kept after the run ends, so a finished task's goal survives in
     * the persisted row.
     */
    var goal: ai.platon.pulsar.agentic.agents.AgentGoalStatus? = null

    /**
     * Machine-readable failure reason (`TOKEN_BUDGET`, `NOOP_LIMIT`, `CANCELLED`,
     * `TOOL_ERROR`), derived from [failureReason] by [failureCodeOf].
     *
     * Clients branch on this instead of matching prose: `agent result` uses it for a
     * resume hint, and the CLI maps it onto `task.failed.errorCode`.
     */
    var errorCode: String? = null

    /**
     * Whether this failed/cancelled task can be continued with
     * `agent run --resume <id>`: a budget/step/no-op abort is resumable (the
     * workspace and its files survive), an infrastructure failure may not be.
     */
    var resumable: Boolean? = null

    companion object {
        /** Machine-readable failure codes carried on a failed/cancelled task. */
        const val ERROR_TOKEN_BUDGET = "TOKEN_BUDGET"
        const val ERROR_NOOP_LIMIT = "NOOP_LIMIT"
        const val ERROR_CANCELLED = "CANCELLED"
        const val ERROR_TOOL_ERROR = "TOOL_ERROR"
        const val ERROR_INFRASTRUCTURE = "INFRASTRUCTURE"

        /** Failure reasons produced by the token-budget guard. */
        private val TOKEN_BUDGET_PATTERN = Regex("""(?i)token ?budget|tokenbudget""")

        /** Failure reasons produced by the consecutive no-op guard. */
        private val NOOP_PATTERN = Regex("""(?i)\bno[- ]?op|nooplimit""")

        /** Failure reasons that mean the runtime, not the task, was unusable. */
        private val INFRA_PATTERN = Regex(
            """(?i)server restart|runner closed|backend|unreachable|no checkpoint"""
        )

        /**
         * Derive the machine-readable code of a failed run from its reason.
         *
         * Codes, not prose: the CLI's `task.failed` line, `agent result` and any
         * supervisory script must agree on WHY a run stopped. A budget abort used to
         * surface only as `TokenBudgetExceededException: …`, which no client could
         * branch on (2026-10-28 baseline).
         */
        fun errorCodeOf(failureReason: String?, cancelled: Boolean): String? = when {
            cancelled -> ERROR_CANCELLED
            failureReason.isNullOrBlank() -> null
            TOKEN_BUDGET_PATTERN.containsMatchIn(failureReason) -> ERROR_TOKEN_BUDGET
            NOOP_PATTERN.containsMatchIn(failureReason) -> ERROR_NOOP_LIMIT
            INFRA_PATTERN.containsMatchIn(failureReason) -> ERROR_INFRASTRUCTURE
            else -> ERROR_TOOL_ERROR
        }

        /**
         * Whether a failed task can be continued with `agent run --resume <id>`.
         *
         * Everything the runner can resume has an instruction and a workspace; only a
         * failure whose cause is the runtime (no live backend, no checkpoint) cannot
         * be resumed in place. `null` for an unknown code.
         */
        fun isResumable(errorCode: String?): Boolean? = when (errorCode) {
            null -> null
            ERROR_INFRASTRUCTURE -> false
            else -> true
        }

        /**
         * The internal event trace is a debugging aid but ends up in the JSONL
         * persistence rows and in every status poll response; a long agent run
         * emits hundreds of events, so it is capped (kept from the tail — the
         * most recent events are at the end).
         */
        const val EVENT_TRACE_MAX_LENGTH = 512

        fun notFound(id: String) = AgentTaskStatus(
            id,
            ResourceStatus.SC_NOT_FOUND,
            processState = "done",
            message = "No task found with id '$id'. It may have expired, been cleared, or the backend may have restarted.",
        )

        fun failed(id: String) = AgentTaskStatus(id, ResourceStatus.SC_EXPECTATION_FAILED, processState = "done")

        fun failed(id: String, e: Exception): AgentTaskStatus {
            return AgentTaskStatus(
                id,
                statusCode = ResourceStatus.SC_EXPECTATION_FAILED,
                processState = "done",
                message = e.message,
            )
        }
    }
}

fun AgentTaskStatus.refresh(isDone: Boolean = false) {
    val now = Instant.now()
    lastModifiedTime = now
    if (startedTime == null) { startedTime = now }
    processState = "done".takeIf { isDone } ?: "in_progress"
}

fun AgentTaskStatus.refresh(statusCode: Int) = refresh(statusCode, false)

fun AgentTaskStatus.refresh(statusCode: Int, isDone: Boolean) {
    val now = Instant.now()
    lastModifiedTime = now
    this.statusCode = statusCode
    if (startedTime == null) { startedTime = now }
    processState = "done".takeIf { isDone } ?: "in_progress"
}

fun AgentTaskStatus.failed(statusCode: Int): AgentTaskStatus {
    refresh(statusCode, isDone = true)
    return this
}

fun AgentTaskStatus.emitEvent(event: String) {
    this.event = event
    // Progress events are status changes: without this bump the SSE status
    // stream (CommandStatus.refreshed) stayed silent for a whole CLI-agent run —
    // the message changed but lastModifiedTime did not.
    lastModifiedTime = Instant.now()
    // Keep the internal event trace for debugging separate from the user-facing message,
    // capped so a long run cannot grow the JSONL rows and poll payloads without bound.
    val newTrace = if (eventTrace != null) "$eventTrace,$event" else event
    eventTrace = if (newTrace.length > AgentTaskStatus.EVENT_TRACE_MAX_LENGTH) {
        "...(truncated)" + newTrace.takeLast(AgentTaskStatus.EVENT_TRACE_MAX_LENGTH)
    } else {
        newTrace
    }
    // Generate a concise human-readable status description instead of the raw event chain:
    // exact event-name lookup, shared with CommandStatus so the two copies cannot drift.
    message = TaskEnvelopes.progressMessage(event)
}

fun AgentTaskStatus.done() {
    val now = Instant.now()
    if (startedTime == null) { startedTime = now }
    refresh(isDone = true)
    finishTime = now
}

fun AgentTaskStatus.refreshed(lastModifiedTime: Instant): Boolean {
    val modifiedTime = this.lastModifiedTime ?: return false
    return modifiedTime > lastModifiedTime
}

/**
 * A detached copy of this status, safe to serialize while the run keeps mutating
 * the original.
 *
 * `data class copy()` only carries the CONSTRUCTOR properties, so the body-declared
 * timestamps, submitted task, failure reason and workspace were silently reset by
 * the plain `status.copy()` the compactor used — a compacted task lost its
 * `startedTime` (and therefore its elapsed time) and its `createdTime` jumped to
 * "now", extending its TTL. They are copied explicitly here.
 *
 * @param includeHistory false for the periodic in-progress snapshots: they only
 *   need the message/step/counter, and the CLI engine's history is empty until
 *   completion anyway. The terminal snapshot keeps the history.
 */
fun AgentTaskStatus.detachedSnapshot(includeHistory: Boolean = true): AgentTaskStatus {
    val snapshot = copy()
    snapshot.agentHistory = if (includeHistory) {
        agentHistory?.let { AgentHistory(it.states.toMutableList()) }
    } else {
        null
    }
    snapshot.createdTime = createdTime
    snapshot.startedTime = startedTime
    snapshot.lastModifiedTime = lastModifiedTime
    snapshot.finishTime = finishTime
    snapshot.submittedTask = submittedTask
    snapshot.title = title
    snapshot.failureReason = failureReason
    // The session the row belongs to and whether its workspace was named by the caller:
    // `copy()` resets body-declared fields, and without these the persisted row can no
    // longer be attributed to a session or to a durable workspace.
    snapshot.sessionId = sessionId
    snapshot.workspaceExplicit = workspaceExplicit
    snapshot.workspace = workspace
    snapshot.sourceRepo = sourceRepo
    snapshot.isolatedWorkspace = isolatedWorkspace
    snapshot.isolationMode = isolationMode
    snapshot.isolationMerge = isolationMerge
    snapshot.isolationPatch = isolationPatch
    snapshot.toolExecutions = toolExecutions
    // Body-declared fields the resume/finish paths read back from disk: `copy()`
    // resets every one of them, so a progress row used to lose the flags a later
    // `agent run --resume` inherits and the artifacts an aborted run produced.
    snapshot.codingMode = codingMode
    snapshot.accessPreset = accessPreset
    snapshot.unrestricted = unrestricted
    snapshot.addedDirs = addedDirs
    snapshot.resumedFrom = resumedFrom
    snapshot.deliverables = deliverables
    snapshot.effectiveTokenBudget = effectiveTokenBudget
    snapshot.timings = timings
    snapshot.errorCode = errorCode
    snapshot.resumable = resumable
    // Failure evidence (P0-C) and the live progress gauges (P0-B): `copy()` resets every
    // body-declared field, so without these three the persisted terminal row — the only
    // thing left after a restart — would answer "failed" with no rule, no check and no
    // "0 files changed".
    snapshot.failureDetail = failureDetail
    snapshot.mutations = mutations
    snapshot.readOnlyRounds = readOnlyRounds
    snapshot.goal = goal
    snapshot.pendingQuestion = pendingQuestion
    return snapshot
}
