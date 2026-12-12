package ai.platon.pulsar.agentic.tools.advanced.crawl

import ai.platon.browser4.common.B4Constants.PAGE_STATUS_UNKNOWN
import ai.platon.pulsar.common.ResourceStatus
import ai.platon.pulsar.common.sql.SQLTemplate
import ai.platon.pulsar.skeleton.common.options.LoadOptions
import ai.platon.pulsar.skeleton.event.ServerSideEventHandlers
import com.fasterxml.jackson.annotation.JsonCreator
import com.fasterxml.jackson.annotation.JsonIgnore
import com.fasterxml.jackson.annotation.JsonInclude
import com.fasterxml.jackson.annotation.JsonProperty
import java.time.Instant
import java.util.*

data class ScrapeRequest(
    var sql: String,
    /** Optional id shared by every task of one batch submission. */
    var batchId: String? = null,
) {
    /**
     * The caller's LoadOptions, when they did **not** travel inside [sql].
     *
     * A `@url` placeholder can only carry the url: the statement's url is one string, and a `#` in
     * an option value there is dropped by the url parser together with every option after it.  A
     * caller that has structured options (a `QueryRequest`) hands them over here instead, and the
     * hyperlink passes them on as the load's own args — where `#` is a literal.
     *
     * Declared in the class body, **not** in the primary constructor, on purpose: this class is
     * resolved by the independently versioned `browser4-swarm` plugin, and adding a constructor
     * parameter would change the synthetic default-argument constructor signature that an already
     * released plugin links against (`NoSuchMethodError` at `submit(query)` for every older
     * plugin).  A body property leaves the constructor ABI alone.
     * */
    var args: String? = null
}

/**
 * An X-SQL based query request.
 *
 * The query is an X-SQL with an `@url` variable that stands for the **url** of the request, e.g.
 * `select dom_first_text(dom, '#title') as title from load_and_select('@url', ':root')`.  The
 * `args` are not interpolated into that placeholder — see [toSQL].
 * */
data class QueryRequest @JsonCreator constructor(
    @param:JsonProperty("url") var url: String = "",
    @param:JsonProperty("args") var args: String = "",
    @param:JsonProperty("query") var query: String = "",
    @param:JsonProperty("batchId") var batchId: String? = null,
) {
    init {
        require(query.isNotBlank()) { "query must not be blank" }
    }

    /**
     * The statement with `@url` substituted by the url **only**.
     *
     * The LoadOptions do not belong in this placeholder: the url inside the statement is parsed as
     * a url, so a `#` in an option value is dropped along with every option after it — the
     * `-requireNotBlank '#productTitle'` case, which then never reaches the page-quality gate.
     * They travel as [ScrapeRequest.args] instead and are handed to the load as its own args
     * (`XSQLHyperlink`), where every option token is an ordinary argv word.
     */
    fun toSQL(): String {
        return SQLTemplate(query).createSQL(url.trim())
    }
}

data class ScrapeResponse(
    var id: String? = null,
    var statusCode: Int = ResourceStatus.SC_CREATED,
    /**
     * The HTTP status of the PAGE this task loaded, or [PAGE_STATUS_UNKNOWN] when
     * no page status was observed.
     *
     * Deliberately not a task-lifecycle code: this field used to default to
     * `201 / SC_CREATED` ("created"), which every task that never set it reported
     * as the page's HTTP status — contradicting the same record's message. A real
     * `201` returned by a page is still representable and distinguishable.
     */
    var pageStatusCode: Int = PAGE_STATUS_UNKNOWN,
    var pageContentBytes: Int = 0,

    /**
     * True once the task reached a terminal state.
     *
     * The JSON name is pinned to `isDone` on purpose: the Spring REST mapper
     * applies the Java Bean convention and would otherwise emit `done`, while
     * every client (CLI, MCP tools, tests) and the docs read `isDone`.
     */
    @field:JsonInclude(JsonInclude.Include.ALWAYS)
    @field:Volatile
    @get:JsonProperty("isDone")
    @set:JsonProperty("isDone")
    var isDone: Boolean = false,

    var resultSet: List<Map<String, Any?>>? = null,

    var event: String = "",

    /** Diagnostic message for failed tasks (e.g. X-SQL type mismatch, syntax error). */
    var message: String? = null,

    /**
     * Identifier shared by every task of one batch submission (e.g. a single
     * `swarm submit --seed-file urls.txt` call).  Null for tasks submitted
     * without a batch id.
     */
    var batchId: String? = null,
) {
    val status: String get() = ResourceStatus.getStatusText(statusCode)

    /** Set when the task is first created (submitted). */
    var createdTime: Instant? = Instant.now()

    /** Set when a worker first picks up the task (first PROCESSING transition). */
    var startedTime: Instant? = null

    /** Set on every status change. */
    @Volatile
    var lastModifiedTime: Instant? = null

    /** Set when the task reaches a terminal state (done or failed). */
    var finishTime: Instant? = null

    /**
     * Wall-clock duration of the task in milliseconds: `startedTime -> finishTime`
     * for a task that ran to completion, `createdTime -> finishTime` for one that
     * never started, and null while the task is still running.
     *
     * This is *processing* time only — the queue wait is
     * [`queuedMillis`][queuedMillis], and the total time to result is
     * `createdTime -> finishTime`.
     */
    val durationMillis: Long?
        get() {
            val end = finishTime ?: return null
            val start = startedTime ?: createdTime ?: return null
            return java.time.Duration.between(start, end).toMillis().coerceAtLeast(0)
        }

    /**
     * How long the task waited in the queue before a worker picked it up
     * (`createdTime -> startedTime`), or null while it is still queued.
     *
     * Reported separately from [durationMillis] because that split is the whole
     * difference between "the work is slow" and "the pool is busy" — a distinction
     * a single duration number cannot make.
     */
    val queuedMillis: Long?
        get() {
            val start = startedTime ?: return null
            val created = createdTime ?: return null
            return java.time.Duration.between(created, start).toMillis().coerceAtLeast(0)
        }

    /**
     * Total time from submission to result (`createdTime -> finishTime`), or null
     * while the task is still running.
     */
    val elapsedMillis: Long?
        get() {
            val end = finishTime ?: return null
            val start = createdTime ?: return null
            return java.time.Duration.between(start, end).toMillis().coerceAtLeast(0)
        }

    companion object {
        fun notFound(id: String) = ScrapeResponse(
            id, ResourceStatus.SC_NOT_FOUND, ResourceStatus.SC_NOT_FOUND
        ).apply { createdTime = null }

        fun failed(id: String, statusCode: Int, pageStatusCode: Int, message: String? = null) =
            ScrapeResponse(id, statusCode = statusCode, pageStatusCode = pageStatusCode, message = message)

        fun failed(id: String, e: Exception) =
            ScrapeResponse(
                id,
                statusCode = ResourceStatus.SC_EXPECTATION_FAILED,
                pageStatusCode = ResourceStatus.SC_EXPECTATION_FAILED,
                message = e.message ?: e.toString()
            )
    }
}

fun ScrapeResponse.refresh(isDone: Boolean = false) {
    val now = Instant.now()
    lastModifiedTime = now
    // Terminal is a one-way transition: a stale-task reaper or a session-close
    // abort may already have finished this task while the worker is still
    // unwinding.  A later non-terminal refresh must not resurrect it, otherwise
    // a client polling `isDone` sees true -> false -> true and the batch
    // counters flap between pending and settled.
    if (isDone || !this.isDone) {
        this.isDone = isDone
    }
    // Record the first time a worker touches this task.
    if (startedTime == null) {
        startedTime = now
    }
}

fun ScrapeResponse.refresh(statusCode: Int) = refresh(statusCode, this.pageStatusCode, false)

fun ScrapeResponse.refresh(statusCode: Int, pageStatusCode: Int, isDone: Boolean) {
    val now = Instant.now()
    lastModifiedTime = now
    this.statusCode = statusCode
    this.pageStatusCode = pageStatusCode
    if (isDone || !this.isDone) {
        this.isDone = isDone
    }
    if (startedTime == null) {
        startedTime = now
    }
}

/**
 * Refresh the activity timestamp without touching the status or emitting an event.
 *
 * A page waiting for a free engine slot is progressing, not hung, but the wait is
 * reported by the fetch layer (see `FetchWaitListener`), not by a crawl event.
 * The swarm stale-task reaper decides "hung" from `lastModifiedTime`, so the
 * heartbeat has to land here.
 * */
fun ScrapeResponse.touch() {
    lastModifiedTime = Instant.now()
}

fun ScrapeResponse.failed(statusCode: Int): ScrapeResponse {
    // do not change pageStatusCode
    refresh(statusCode, pageStatusCode, isDone = true)
    return this
}

fun ScrapeResponse.emitEvent(event: String) {
    this.event = event
    val now = Instant.now()
    this.lastModifiedTime = now
    // The FIRST event of a task is emitted when a worker actually starts the work
    // (the load pipeline's `onWillLoad`), which is exactly when the task leaves the
    // queue — so this is where `startedTime` belongs.
    //
    // Leaving it to `refresh()`/`complete()` instead stamped the task's start at the
    // moment it *finished* for every worker that reported only terminal updates
    // (swarm query tasks): `startedTime == finishTime` made the reported duration a
    // handful of milliseconds and hid the queue wait completely.
    if (startedTime == null) {
        startedTime = now
    }
}

fun ScrapeResponse.failed(statusCode: Int, pageStatusCode: Int): ScrapeResponse {
    refresh(statusCode, pageStatusCode, isDone = true)
    return this
}

/**
 * Marks a task that could not be handed to the session as terminal.
 *
 * Submission happens after the task is cached and persisted, so an exception
 * from `submit` used to leave the task queued with no worker — nothing would
 * ever complete it and the HTTP 201 lied to the caller.  The page status stays
 * untouched: the page was never loaded.
 * */
fun ScrapeResponse.failedToSubmit(e: Throwable) {
    statusCode = ResourceStatus.SC_INTERNAL_SERVER_ERROR
    message = "Failed to submit the task: ${e.message ?: e.javaClass.simpleName}"
    isDone = true
    val now = Instant.now()
    lastModifiedTime = now
    finishTime = now
}

fun ScrapeResponse.done() {
    refresh(isDone = true)
    finishTime = Instant.now()
}

fun ScrapeResponse.refreshed(lastModifiedTime: Instant): Boolean {
    val time = this.lastModifiedTime ?: return false
    return time > lastModifiedTime
}

/**
 * Request for web page interactions with structured data extraction capabilities.
 *
 * @property url The target page URL to process.
 * @property args Optional load arguments to customize page loading behavior.
 * @property onBrowserLaunchedActions Actions to perform when the browser is launched (e.g., "clearBrowserCookies", "navigate").
 * @property onPageReadyActions Actions to perform when the document is fully loaded (e.g., "scroll down", "click button").
 * @property pageSummaryPrompt A prompt to analyze or discuss the HTML structure of the page.
 * @property dataExtractionRules Specifications for extracting structured fields from the HTML content.
 * @property uriExtractionRules A regex pattern to extract specific URIs from the page, e.g. "links containing /dp/".
 * @property xsql An X-SQL query for structured data extraction, e.g. "select dom_first_text(dom, '#title') as title, llm_extract(dom, 'price') as price".
 * @property richText Whether to retain rich text formatting in the extracted content.
 * @property async If true, the command is executed asynchronous; otherwise, it's synchronously.
 */
data class PageVisitRequest @JsonCreator constructor(
    @param:JsonProperty("url") var url: String,
    @param:JsonProperty("args") var args: String? = null,
    @param:JsonProperty("onBrowserLaunchedActions") var onBrowserLaunchedActions: List<String>? = null,
    @param:JsonProperty("onPageReadyActions") var onPageReadyActions: List<String>? = null,
    @param:JsonProperty("pageSummaryPrompt") var pageSummaryPrompt: String? = null,
    @param:JsonProperty("dataExtractionRules") var dataExtractionRules: String? = null,
    @param:JsonProperty("uriExtractionRules") var uriExtractionRules: String? = null,
    /**
     * Whether to infer/convert [uriExtractionRules] from natural language into a `Regex:` pattern using LLM.
     *
     * Some LLMs are very slow or unstable when asked to produce regex; set this set to be false to require callers
     * to provide a `Regex:` pattern directly.
     *
     * Defaults to true for backward compatibility.
     */
    @param:JsonProperty("inferUriExtractionRegex") var inferUriExtractionRegex: Boolean? = null,
    @param:JsonProperty("xsql") var xsql: String? = null,
    @param:JsonProperty("richText") var richText: Boolean? = null,
    @param:JsonProperty("async") var async: Boolean? = null,
    @param:JsonProperty("id") var id: String? = null,
    @param:JsonProperty("sessionId") var sessionId: String? = null,
) {
    fun hasAction(): Boolean {
        return !onBrowserLaunchedActions.isNullOrEmpty() || !onPageReadyActions.isNullOrEmpty()
    }

    fun isAsync(): Boolean {
        return when {
            async == true -> true
            else -> false
        }
    }

    fun enhanceArgs(): String {
        val minimalSize = 100 // minimal page size required
        val args = if (hasAction()) {
            LoadOptions.mergeArgs(this.args, "-refresh -requireSize $minimalSize")
        } else {
            // TODO: always add -refresh, will review this behavior later when we have more understanding of the impact of -refresh
            LoadOptions.mergeArgs(this.args, "-requireSize $minimalSize", "-refresh")
        }

        this.args = args
        return args
    }
}

/**
 * Command result
 *
 * @property pageSummary The summary of the page.
 * @property fields The extracted fields from the page.
 * @property links The extracted links from the page.
 * @property xsqlResultSet The result set from the X-SQL query.
 */
data class PageVisitResult(
    var summary: String? = null,
    var pageSummary: String? = null,
//    var fields: String? = null,
//    var links: String? = null,
    var fields: Map<String, String>? = null,
    var links: List<String>? = null,
    var xsqlResultSet: List<Map<String, Any?>>? = null,
)

/**
 * Instruct result
 *
 * @property name The name of the instruction.
 * @property statusCode The status code of the instruction result.
 * @property result The result of the instruction.
 * @property resultType The json type of the result, e.g. "string", "number", "boolean", "array", "object".
 * @property instruct The instruction text.
 * */
data class PGInstructResult @JsonCreator constructor(
    @param:JsonProperty("name") var name: String,
    @param:JsonProperty("statusCode") var statusCode: Int = ResourceStatus.SC_CREATED,
    @param:JsonProperty("result") var result: Any? = null,
    @param:JsonProperty("resultType") var resultType: String? = null,
    @param:JsonProperty("instruct") var instruct: String? = null,
) {
    companion object {

        fun ok(name: String, result: Any, resultType: String = "string"): PGInstructResult {
            return PGInstructResult(name, ResourceStatus.SC_OK, result = result, resultType = resultType)
        }

        fun failed(name: String, statusCode: Int = ResourceStatus.SC_EXPECTATION_FAILED): PGInstructResult {
            return PGInstructResult(name, statusCode)
        }
    }
}

/**
 * Command status
 *
 * @property id The unique identifier for the command status.
 * @property statusCode The HTTP status code representing the command status.
 * @property event The last event associated with the command status.
 * @property isDone Indicates whether the command has been completed.
 * @property pageStatusCode The HTTP status code representing the page status.
 * @property pageContentBytes The size of the page content in bytes.
 * @property message An optional message providing additional information about the command status.
 * @property request The original command request associated with this status.
 * @property pageVisitResult The result of the command execution.
 * @property instructResults A list of results from the instructions executed during the command.
 * */
data class PageVisitStatus(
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

    var pageStatusCode: Int = PAGE_STATUS_UNKNOWN,
    var pageContentBytes: Int = 0,

    var message: String? = null, // additional message, e.g. the action flow

    var request: PageVisitRequest? = null,
    var pageVisitResult: PageVisitResult? = null,
    var instructResults: MutableList<PGInstructResult> = mutableListOf()
) {
    val status: String get() = ResourceStatus.getStatusText(statusCode)

    /** Set when a worker first picks up the task (first refresh away from CREATED). */
    var startedTime: Instant? = null

    /** Set on every status change. */
    var lastModifiedTime: Instant? = null

    /** Set when the task reaches a terminal state (done or failed). */
    var finishTime: Instant? = null

    /**
     * Indicates whether the task has completed.
     * Serialized as "isDone" in JSON — the Jackson Kotlin module preserves the Kotlin
     * property name directly, unlike the Java Bean convention which would strip "is".
     */
    val isDone: Boolean get() = processState == "done"

    /**
     * The server-side event handlers reference for tracking server-side events during command execution.
     * This is set when executing commands and provides access to the event flow.
     * It is excluded from JSON serialization as it's only used for internal event streaming.
     */
    @get:JsonIgnore
    var serverSideEventHandlers: ServerSideEventHandlers? = null

    companion object {
        fun notFound(id: String) = PageVisitStatus(id, ResourceStatus.SC_NOT_FOUND, processState = "done")

        fun failed(id: String) = PageVisitStatus(id, ResourceStatus.SC_EXPECTATION_FAILED, processState = "done")

        fun failed(id: String, statusCode: Int, pageStatusCode: Int = statusCode) =
            PageVisitStatus(id, statusCode = statusCode, pageStatusCode = pageStatusCode, processState = "done")

        fun failed(statusCode: Int, pageStatusCode: Int = statusCode) = failed("", statusCode, pageStatusCode)

        fun failed(id: String, e: Exception): PageVisitStatus {
            return PageVisitStatus(id, statusCode = ResourceStatus.SC_EXPECTATION_FAILED, processState = "done")
        }
    }
}

fun PageVisitStatus.ensurePageVisitResult(): PageVisitResult {
    val r = pageVisitResult ?: PageVisitResult()
    pageVisitResult = r
    return r
}

fun PageVisitStatus.refresh(isDone: Boolean = false) {
    val now = Instant.now()
    lastModifiedTime = now
    if (startedTime == null) { startedTime = now }
    processState = "done".takeIf { isDone } ?: "in_progress"
}

fun PageVisitStatus.refresh(statusCode: Int) = refresh(statusCode, this.pageStatusCode, false)

fun PageVisitStatus.refresh(statusCode: Int, pageStatusCode: Int, isDone: Boolean) {
    val now = Instant.now()
    lastModifiedTime = now
    this.statusCode = statusCode
    this.pageStatusCode = pageStatusCode
    if (startedTime == null) { startedTime = now }
    processState = "done".takeIf { isDone } ?: "in_progress"
}

fun PageVisitStatus.failed(statusCode: Int): PageVisitStatus {
    // do not change pageStatusCode
    refresh(statusCode, pageStatusCode, isDone = true)
    return this
}

fun PageVisitStatus.emitEvent(event: String) {
    this.event = event
    message = if (message != null) "$message,$event" else event
    lastModifiedTime = Instant.now()
}

fun PageVisitStatus.failed(statusCode: Int, pageStatusCode: Int): PageVisitStatus {
    refresh(statusCode, pageStatusCode, isDone = true)
    return this
}

fun PageVisitStatus.addInstructResult(result: PGInstructResult) {
    instructResults.add(result)

    val name = result.name
    val visitResult = ensurePageVisitResult()
    when (name) {
        "pageSummary" -> {
            visitResult.pageSummary = result.result?.toString()
        }

        "fields" -> {
            @Suppress("UNCHECKED_CAST")
            visitResult.fields = result.result as? Map<String, String>?
        }

        "links" -> {
            @Suppress("UNCHECKED_CAST")
            visitResult.links = result.result as? List<String>?
        }
    }
    emitEvent(result.name)
}

fun PageVisitStatus.done() {
    val now = Instant.now()
    if (startedTime == null) { startedTime = now }
    refresh(isDone = true)
    finishTime = now
}

fun PageVisitStatus.refreshed(lastModifiedTime: Instant): Boolean {
    val modifiedTime = this.lastModifiedTime ?: return false
    return modifiedTime > lastModifiedTime
}
