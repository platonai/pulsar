package ai.platon.pulsar.agentic.tools

/**
 * The async contract every long-running domain shares (requirement 11).
 *
 * A submit tool returns the **submit envelope** immediately; the client then polls
 * the `statusTool` from it and reads the payload from the `resultTool`, or stops
 * the work through the `cancelTool`. The status tools answer with the **status
 * envelope**, which is the same shape for every domain so a generic client needs
 * no per-domain knowledge:
 *
 * ```json
 * {"taskId": "…", "status": "running", "progress": null,
 *  "processed": 3, "elapsedMs": 1204, "statusTool": "crawl_status"}
 * ```
 *
 * `progress` is only present when the total is known; otherwise `processed` is the
 * monotonic counter a client can watch. Both vocabularies live here rather than in
 * each executor, because the whole point of the contract is that it is shared —
 * the specs and their `outputSchema`s are generated from these strings.
 */
object TaskEnvelopes {

    /** The closed status vocabulary. `queued` covers "submitted, not started yet". */
    val STATUSES = listOf("queued", "running", "done", "failed", "cancelled")

    /** Statuses after which a client must stop polling. */
    val TERMINAL_STATUSES = setOf("done", "failed", "cancelled")

    /**
     * The enum body shared by both schemas.
     *
     * Built in its own property rather than inline in the schema templates: a
     * `joinToString` lambda inside a raw-string `${…}` template is easy to get
     * wrong (an unbalanced brace silently truncates the schema), and a truncated
     * schema disables validation instead of failing loudly.
     */
    private val STATUS_ENUM: String = STATUSES.joinToString(", ") { "\"$it\"" }

    /** JSON Schema of the envelope a submit tool returns; also its text contract. */
    val SUBMIT_SCHEMA = """
        {
          "type": "object",
          "required": ["taskId", "status", "statusTool"],
          "properties": {
            "taskId": {"type": "string"},
            "status": {"type": "string", "enum": [$STATUS_ENUM]},
            "pollAfterMs": {"type": "integer"},
            "statusTool": {"type": "string"},
            "resultTool": {"type": "string"},
            "cancelTool": {"type": "string"},
            "eventsTool": {"type": "string"},
            "statsTool": {"type": "string"}
          }
        }
    """.trimIndent()

    /** JSON Schema of the envelope a status/result/cancel tool returns. */
    val STATUS_SCHEMA = """
        {
          "type": "object",
          "required": ["taskId", "status"],
          "properties": {
            "taskId": {"type": "string"},
            "status": {"type": "string", "enum": [$STATUS_ENUM]},
            "progress": {"type": "number"},
            "processed": {"type": "integer"},
            "total": {"type": "integer"},
            "elapsedMs": {"type": "integer"},
            "statusCode": {"type": "integer"},
            "message": {"type": "string"},
            "error": {"type": "string"},
            "errorCode": {"type": "string"},
            "resumable": {"type": "boolean"},
            "effectiveTokenBudget": {"type": "integer"},
            "mutations": {"type": "integer"},
            "readOnlyRounds": {"type": "integer"},
            "failureDetail": {"type": "object"},
            "goal": {"type": "object"},
            "pendingQuestion": {"type": "object"},
            "statusTool": {"type": "string"},
            "resultTool": {"type": "string"},
            "cancelTool": {"type": "string"},
            "eventsTool": {"type": "string"},
            "statsTool": {"type": "string"},
            "goalTool": {"type": "string"}
          }
        }
    """.trimIndent()

    /**
     * JSON Schema of the supervision tool that pages a task's step log
     * (`command.events`).
     *
     * It is the status envelope plus the cursor-honesty fields, so a client that
     * already understands the envelope only has to learn `events` / `nextSeq`.
     *
     * `status` is deliberately **not** constrained to [STATUSES]: a task whose status row
     * expired while its event log survived (the row is write-TTL, the log read-TTL) answers
     * `unknown`, which is the honest word — calling it `failed` would invent a failure.
     */
    val EVENTS_SCHEMA = """
        {
          "type": "object",
          "required": ["taskId", "status", "nextSeq"],
          "properties": {
            "taskId": {"type": "string"},
            "status": {"type": "string"},
            "done": {"type": "boolean"},
            "nextSeq": {"type": "integer"},
            "firstRetainedSeq": {"type": "integer"},
            "dropped": {"type": "integer"},
            "resynced": {"type": "boolean"},
            "events": {"type": "array", "items": {"type": "object"}},
            "statusTool": {"type": "string"},
            "resultTool": {"type": "string"},
            "cancelTool": {"type": "string"},
            "eventsTool": {"type": "string"},
            "statsTool": {"type": "string"}
          }
        }
    """.trimIndent()

    /**
     * JSON Schema of the supervision tool that reads a task's run counters
     * (`command.stats`).
     *
     * `status` is unconstrained for the same reason as in [EVENTS_SCHEMA]: the counters
     * can outlive the status row, and `unknown` is then the truthful word.
     */
    val STATS_SCHEMA = """
        {
          "type": "object",
          "required": ["taskId", "status", "stats"],
          "properties": {
            "taskId": {"type": "string"},
            "status": {"type": "string"},
            "processState": {"type": "string"},
            "isDone": {"type": "boolean"},
            "done": {"type": "boolean"},
            "elapsedMs": {"type": "integer"},
            "stats": {"type": "object"},
            "statusTool": {"type": "string"},
            "resultTool": {"type": "string"},
            "cancelTool": {"type": "string"},
            "eventsTool": {"type": "string"},
            "statsTool": {"type": "string"}
          }
        }
    """.trimIndent()

    /** Whether [status] means "do not poll again". */
    fun isTerminal(status: String?): Boolean = status?.lowercase() in TERMINAL_STATUSES

    /**
     * The status envelope as an ordered map.
     *
     * Keys with a `null` value are dropped before serialisation, so a client never
     * has to distinguish "unknown" from a placeholder zero — and a `progress` of
     * `0` (which is meaningful) is never confused with "unknown".
     *
     * @param status one of [STATUSES]; unknown values are reported as `failed`
     *   rather than silently passed through, so a new backend state cannot look
     *   like a healthy one
     * @param statusCode the domain's own status code (HTTP-style), when it has one.
     *   Callers key on it to tell "not found" (404) from a genuine task failure
     *   without parsing English error text.
     * @param message human-readable status description, e.g. the agent's current
     *   step. Unlike [error] it is present while the task is still healthy.
     * @param errorCode machine-readable failure reason (`TOKEN_BUDGET`, `NOOP_LIMIT`,
     *   `CANCELLED`, `TOOL_ERROR`, `INFRASTRUCTURE`) — a client branches on this
     *   instead of parsing [error], and `statusCode` (417 for every failure) cannot
     *   tell the cases apart.
     * @param resumable whether the task can be continued (agent tasks only)
     * @param effectiveTokenBudget the **cache-miss** token budget the run enforced
     *   (`0` = unlimited): uncached prompt + output, prompt-cache reads excluded
     * @param mutations live progress gauge: the run's cumulative file-mutation count
     *   as of its newest round (`null` = never reported). With
     *   [readOnlyRounds] this answers "tool calls vs files changed" while the run is
     *   in flight — a run with hundreds of calls and zero mutations will not converge
     * @param readOnlyRounds live progress gauge: consecutive rounds that ran tools
     *   without changing a file
     * @param eventsTool name of the tool that pages this task's step log, so an
     *   MCP-only client can discover the supervision surface instead of having to know
     *   the REST endpoints exist
     * @param statsTool name of the tool that reads this task's run counters
     * @param failureDetail structured failure evidence of a failed task (gate violations,
     *   verification checks, repair rounds, isolation decision); absent for a healthy one
     */
    fun of(
        taskId: String,
        status: String,
        progress: Double? = null,
        processed: Int? = null,
        total: Int? = null,
        elapsedMs: Long? = null,
        statusCode: Int? = null,
        message: String? = null,
        error: String? = null,
        errorCode: String? = null,
        resumable: Boolean? = null,
        effectiveTokenBudget: Long? = null,
        mutations: Long? = null,
        readOnlyRounds: Int? = null,
        failureDetail: Map<String, Any?>? = null,
        /** The task's goal and plan (`docs-dev/copilot/agent-goal-mode.md`), when it has one. */
        goal: Any? = null,
        /** The question the run is waiting on (`system.askUser`), when it is waiting. */
        pendingQuestion: Any? = null,
        statusTool: String? = null,
        resultTool: String? = null,
        cancelTool: String? = null,
        eventsTool: String? = null,
        statsTool: String? = null,
        goalTool: String? = null,
    ): Map<String, Any> {
        val envelope = linkedMapOf<String, Any>(
            "taskId" to taskId,
            "status" to normalise(status),
        )
        progress?.let { envelope["progress"] = it.coerceIn(0.0, 1.0) }
        processed?.let { envelope["processed"] = it }
        total?.let { envelope["total"] = it }
        elapsedMs?.let { envelope["elapsedMs"] = it }
        statusCode?.let { envelope["statusCode"] = it }
        message?.takeIf { it.isNotBlank() }?.let { envelope["message"] = it }
        error?.takeIf { it.isNotBlank() }?.let { envelope["error"] = it }
        errorCode?.takeIf { it.isNotBlank() }?.let { envelope["errorCode"] = it }
        resumable?.let { envelope["resumable"] = it }
        effectiveTokenBudget?.let { envelope["effectiveTokenBudget"] = it }
        mutations?.let { envelope["mutations"] = it }
        readOnlyRounds?.let { envelope["readOnlyRounds"] = it }
        // The failure evidence rides the envelope too: `agent status` / `command_status`
        // is what a supervisor polls, and "which rule, which check" must not require a
        // second call to `/events` (issue #652, P0-C).
        failureDetail?.takeIf { it.isNotEmpty() }?.let { envelope["failureDetail"] = it }
        // The goal travels with the status for the same reason: "what is this run for, and
        // is it still on it" must be answerable from the poll a supervisor already makes.
        goal?.let { envelope["goal"] = it }
        // A waiting run is `running` + a question: one poll then tells an operator that the
        // run is blocked on THEM rather than slow, without adding a sixth status word.
        pendingQuestion?.let { envelope["pendingQuestion"] = it }
        statusTool?.let { envelope["statusTool"] = it }
        resultTool?.let { envelope["resultTool"] = it }
        cancelTool?.let { envelope["cancelTool"] = it }
        eventsTool?.let { envelope["eventsTool"] = it }
        statsTool?.let { envelope["statsTool"] = it }
        goalTool?.let { envelope["goalTool"] = it }
        return envelope
    }

    /** Maps a domain-specific status word onto the shared vocabulary. */
    fun normalise(status: String?): String {
        val value = status?.trim()?.lowercase().orEmpty()
        return when (value) {
            "queued", "created", "pending", "submitted" -> "queued"
            "running", "started", "in_progress", "in-progress", "processing", "accepted" -> "running"
            "done", "ok", "success", "succeeded", "finished", "completed" -> "done"
            "cancelled", "canceled", "aborted" -> "cancelled"
            "failed", "error", "timeout", "timed_out", "timedout", "" -> "failed"
            else -> "failed"
        }
    }

    // -----------------------------------------------------------------
    // Progress message vocabulary
    // -----------------------------------------------------------------

    /**
     * The exact event name (after the last '.') mapped onto the human-readable
     * progress copy shown while a task is running.
     *
     * `AgentTaskStatus.emitEvent` and `CommandStatus.emitEvent` both route
     * through [progressMessage] so their copies cannot drift apart again — they
     * already had: the rest-side copy had lost its `onToolExecuted` branch, and
     * the two fallback sentences differed. Suffix keys are matched exactly on
     * purpose: event types are namespace-qualified, open-ended strings
     * (`PerceptiveAgent.onWillRun`, `skill.onSkillError`), and the previous
     * substring matching would have mis-mapped any future event type that
     * happens to contain an existing branch's text.
     */
    private val EVENT_MESSAGES: Map<String, String> = mapOf(
        "created" to "Task created, waiting to start",
        "queued" to "Task queued, waiting to start",
        "onWillRun" to "Agent starting up",
        "onDidRun" to "Agent run completed, finalizing",
        "onWillAct" to "Agent planning next action",
        "onDidAct" to "Agent completed an action",
        "onToolExecuted" to "Agent is working",
        "onWillExtract" to "Agent extracting page data",
        "onDidExtract" to "Agent extracted page data",
        "onWillSummarize" to "Agent summarizing the page",
        "onDidSummarize" to "Agent summarized the page",
        "onError" to "Agent encountered an error",
        "onWillFail" to "Agent task failing",
        "onDidFail" to "Agent task failed",
    )

    /**
     * The human-readable progress copy for an event, or [fallback] for event
     * names that are not yet mapped. `skill.onSkillError` intentionally falls
     * back: "onError" is not its exact name, and guessing would mislabel skill
     * lifecycle events as agent failures.
     *
     * @param eventType a bare or namespace-qualified event type
     * @param fallback the caller's generic copy ("Agent is working" for agent
     *   tasks, "Task is in progress" for command tasks)
     */
    fun progressMessage(eventType: String, fallback: String = "Agent is working"): String =
        EVENT_MESSAGES[eventType.substringAfterLast('.')] ?: fallback
}
