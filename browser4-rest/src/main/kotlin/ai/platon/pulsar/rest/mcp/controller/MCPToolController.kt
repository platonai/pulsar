package ai.platon.pulsar.rest.mcp.controller

import ai.platon.pulsar.agentic.agents.BasicBrowserAgent
import ai.platon.pulsar.agentic.tools.advanced.agent.ChannelSelectionStatsReader
import ai.platon.pulsar.agentic.tools.advanced.agent.StatefulAgentRunner
import ai.platon.pulsar.agentic.mcp.CatalogSource
import ai.platon.pulsar.agentic.mcp.ExecutorGroup
import ai.platon.pulsar.agentic.mcp.McpToolNames
import ai.platon.pulsar.agentic.mcp.ToolCatalog
import ai.platon.pulsar.agentic.model.TcException
import ai.platon.pulsar.agentic.model.ToolCall
import ai.platon.pulsar.agentic.model.ToolSpec
import ai.platon.pulsar.agentic.observability.ToolMetrics
import ai.platon.pulsar.agentic.observability.ToolTracing
import ai.platon.pulsar.agentic.tools.BatchExecutor
import ai.platon.pulsar.agentic.tools.CustomToolRegistry
import ai.platon.pulsar.agentic.tools.ToolCachePolicy
import ai.platon.pulsar.agentic.tools.ToolErrorCode
import ai.platon.pulsar.agentic.tools.ToolErrorMapper
import ai.platon.pulsar.agentic.tools.ToolInvocationLogger
import ai.platon.pulsar.agentic.tools.ToolRateLimitPolicy
import ai.platon.pulsar.agentic.tools.ToolRateLimiter
import ai.platon.pulsar.agentic.tools.ToolResultCache
import ai.platon.pulsar.agentic.tools.ToolResultTextRenderer
import ai.platon.pulsar.agentic.tools.specs.ToolResultValidator
import ai.platon.pulsar.agentic.tools.specs.ToolSpecValidator
import ai.platon.pulsar.agentic.tools.builtin.ToolExecutor
import ai.platon.pulsar.agentic.tools.builtin.CodingToolExecutor
import ai.platon.pulsar.coding.CodingWorkspace
import ai.platon.pulsar.chrome.Browser4WebDriver
import ai.platon.pulsar.chrome.LoginCheckRequest
import ai.platon.pulsar.chrome.window.SessionWindowProbe
import ai.platon.pulsar.chrome.window.WindowObservation
import ai.platon.pulsar.chrome.window.WindowVisibilityPolicy
import ai.platon.pulsar.chrome.window.WindowVisibilityReport
import ai.platon.pulsar.rest.session.ManagedSession
import ai.platon.pulsar.rest.session.AuthCheckService
import ai.platon.pulsar.rest.session.PulsarSessionManager
import ai.platon.pulsar.rest.session.SessionCloseReport
import ai.platon.pulsar.rest.session.SessionKind
import ai.platon.pulsar.rest.session.SessionStatus
import ai.platon.pulsar.common.brief
import ai.platon.pulsar.common.serialize.json.pulsarObjectMapper
import ai.platon.pulsar.dom.FeaturedDocument
import ai.platon.pulsar.skeleton.PulsarSettings
import ai.platon.browser4.common.B4Constants.SWARM_SESSION_ID
import ai.platon.browser4.common.model.Box
import ai.platon.browser4.common.model.BoxContract
import ai.platon.browser4.common.model.BoxSpace
import ai.platon.pulsar.skeleton.workflow.parse.html.PageSummaryIndexService
import com.fasterxml.jackson.annotation.JsonInclude
import com.fasterxml.jackson.annotation.JsonProperty
import com.fasterxml.jackson.annotation.JsonSetter
import com.fasterxml.jackson.annotation.Nulls
import com.fasterxml.jackson.databind.node.ArrayNode
import jakarta.servlet.http.HttpServletResponse
import kotlinx.coroutines.withTimeoutOrNull
import org.slf4j.LoggerFactory
import org.springframework.beans.factory.annotation.Autowired
import org.springframework.boot.autoconfigure.condition.ConditionalOnBean
import org.springframework.context.ApplicationContext
import org.springframework.http.HttpStatus
import org.springframework.http.MediaType
import org.springframework.http.ResponseEntity
import org.springframework.web.bind.annotation.*
import java.nio.file.Paths
import java.util.*

// ---------------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------------

/**
 * Request body for calling an MCP tool.
 */
data class MCPToolCallRequest(
    @param:JsonProperty("tool") val tool: String,
    @param:JsonProperty("arguments") val arguments: Map<String, Any?>? = null
)

/**
 * Response from an MCP tool call.
 */
@JsonInclude(JsonInclude.Include.NON_NULL)
data class MCPToolCallResponse(
    @get:JsonProperty("content")
    @param:JsonProperty("content")
    val content: List<MCPContent>,
    @get:JsonProperty("isError")
    @param:JsonSetter(nulls = Nulls.SKIP)
    @param:JsonProperty("isError")
    val isError: Boolean = false,
    /**
     * Stable failure code (see `ToolErrorCode`); absent on success. Clients that
     * predate it simply ignore the field.
     */
    @get:JsonProperty("errorCode")
    @param:JsonSetter(nulls = Nulls.SKIP)
    @param:JsonProperty("errorCode")
    val errorCode: String? = null,
    /**
     * Typed form of a successful result — the shared task envelope for
     * long-running tools, or the JSON the tool already returns. Mirrors the MCP
     * `structuredContent` the standard server sends.
     */
    @get:JsonProperty("structuredContent")
    @param:JsonSetter(nulls = Nulls.SKIP)
    @param:JsonProperty("structuredContent")
    val structuredContent: Map<String, Any?>? = null,
    /**
     * Milliseconds until the call may be retried; set only on a `RATE_LIMITED`
     * rejection, and mirrors the `_meta.retryAfterMs` of the standard server.
     */
    @get:JsonProperty("retryAfterMs")
    @param:JsonSetter(nulls = Nulls.SKIP)
    @param:JsonProperty("retryAfterMs")
    val retryAfterMs: Long? = null,
    /**
     * `true` when the result was served from the result cache, mirroring
     * `_meta.cached` on the standard server.
     */
    @get:JsonProperty("cached")
    @param:JsonSetter(nulls = Nulls.SKIP)
    @param:JsonProperty("cached")
    val cached: Boolean? = null,
    /** Age of a cached result, in milliseconds. */
    @get:JsonProperty("cacheAgeMs")
    @param:JsonSetter(nulls = Nulls.SKIP)
    @param:JsonProperty("cacheAgeMs")
    val cacheAgeMs: Long? = null,
    @get:JsonProperty("_pagination")
    @param:JsonProperty("_pagination")
    val pagination: PaginationMeta? = null
)

@JsonInclude(JsonInclude.Include.NON_NULL)
data class MCPContent(
    @param:JsonProperty("type") val type: String = "text",
    @param:JsonProperty("text") val text: String
)

/**
 * Server-side pagination metadata attached to paginated MCP responses.
 * The CLI reads this to display a pagination footer without needing to
 * re-paginate locally.
 */
@JsonInclude(JsonInclude.Include.NON_NULL)
data class PaginationMeta(
    @param:JsonProperty("page") val page: Int,
    @param:JsonProperty("totalPages") val totalPages: Int,
    @param:JsonProperty("totalLines") val totalLines: Int,
    @param:JsonProperty("pageSize") val pageSize: Int,
    @param:JsonProperty("truncated") val truncated: Boolean = true
)

// ---------------------------------------------------------------------------
// Controller
// ---------------------------------------------------------------------------

/**
 * REST controller that exposes Browser4 MCP tools over HTTP.
 *
 * This allows the browser4-cli (and any HTTP client) to invoke MCP tools
 * through a simple REST endpoint instead of STDIO.
 *
 * Session management tools (open_session, close_session, list_sessions, etc.)
 * are handled directly by this controller.
 */
@RestController
@CrossOrigin
@RequestMapping(
    path = ["/mcp"],
    produces = [MediaType.APPLICATION_JSON_VALUE]
)
@ConditionalOnBean(PulsarSessionManager::class)
class MCPToolController(
    private val sessionManager: PulsarSessionManager,
    /**
     * Used only to look up the collaborating bean an executor declares as its
     * `receiverClass` (e.g. `UserCommandExecutor`). Optional so unit tests and
     * non-Spring embeddings keep working — the lookup then falls back to a
     * placeholder receiver, which is what those executors expect anyway.
     */
    private val applicationContext: ApplicationContext? = null,
    /**
     * Shared with the standard MCP server so both channels spend the same tokens
     * for the same session — a client cannot bypass the limit by switching
     * channel. Injectable for tests.
     */
    private val toolRateLimiter: ToolRateLimiter = ToolRateLimiter.shared,
    /**
     * Shared with the standard MCP server, so a read cached by one channel is not
     * recomputed by the other. Injectable for tests.
     */
    private val toolResultCache: ToolResultCache = ToolResultCache.shared,
) {
    /**
     * Session-scoped window verification (see [handleWindowState]). Stateless
     * apart from the process-table seam, so one instance serves every call.
     */
    private val windowProbe = SessionWindowProbe()

    /**
     * Read-only login-state checks. Resolves the session's already-bound driver only, so a
     * probe never launches a browser (see [AuthCheckService]).
     */
    private val authCheckService = AuthCheckService({ sessionId -> sessionManager.getSession(sessionId) })

    /**
     * Shared receiver resolution — the very same helper backs the standard MCP
     * server, so a custom-domain tool cannot behave differently per channel.
     */
    private val customToolTargets: CustomToolTargets by lazy {
        CustomToolTargets(
            sessionManager,
            beanResolver = { type ->
                applicationContext?.let { ctx -> runCatching { ctx.getBean(type) }.getOrNull() }
            },
        )
    }

    /** Same validation rules as the standard MCP server (see ToolSpecValidator). */
    private val validator = ToolSpecValidator.fromSystemProperties()

    /**
     * Session-scoped tools that read or manipulate the page over CDP and are
     * therefore blocked by an open native dialog.
     *
     * The tool layer guards the page-state reads and the eval family
     * (`BrowserTabToolExecutor.DIALOG_GUARDED_ACTIONS`); the tab and frame
     * handlers live in a different executor and were left out, so a pending
     * dialog made `tab-list` wait out the client's HTTP timeout and then report
     * a network error. Interactive actions (click/fill/type/press) stay out of
     * the guard: they are the calls that legitimately OPEN a dialog.
     */
    private val dialogGuardedSessionTools: Set<Pair<String, String>> = setOf(
        "browser" to "listTabs",
        "browser" to "newTab",
        "browser" to "switchTab",
        "browser" to "closeTab",
        "tab" to "frameList",
        "tab" to "frameSwitch",
        "tab" to "frameMain",
    )

    /**
     * The dialog-pending failure for [managed], or null when no native dialog is
     * open (or the session has no bound driver to ask).
     *
     * The message is the driver's own (`Browser4WebDriver.requireNoPendingDialog`),
     * so the CLI and the tool layer say the same thing and name the same two
     * commands.
     */
    private fun pendingDialogMessage(managed: ManagedSession): String? {
        val driver = managed.agenticSession.boundDriver as? Browser4WebDriver ?: return null
        return runCatching { driver.requireNoPendingDialog() }.exceptionOrNull()?.message
    }

    companion object {
        /** Log/metrics channel label for the private dispatcher. */
        internal const val CHANNEL = "B"

        /**
         * Response header carrying the backend's own handler time for one tool call.
         *
         * The CLI splits its round trip into "backend time" and "everything else"
         * (`[timing] server=… net=…`, evaluation E-4): without a server-side number
         * a 2–4 s `eval` cannot be attributed to the page or to the transport. It is
         * a header, not a body field, so no client's JSON parsing changes.
         */
        internal const val TOOL_DURATION_HEADER = "X-Browser4-Duration-Ms"

        /**
         * Arguments addressed to the transport rather than to the tool: they are
         * consumed here (`sessionId` routes the call, `cache` bypasses the result
         * cache) and must never reach an executor's argument validation.
         */
        internal val CONTROL_ARGS: Set<String> = setOf("cache")

        /** The client-supplied flag that bypasses the result cache for one call. */
        internal const val CACHE_FLAG = "cache"

        /**
         * How long the session listing waits for one driver to report its current
         * URL. A wedged page (a pending dialog, a dead transport) must not stall
         * `list`, which is the command a user runs to diagnose exactly that.
         */
        private const val SESSION_URL_PROBE_TIMEOUT_MS = 3_000L

        /**
         * Playwright-MCP style frontend tool name aliases: the names an agent
         * reaches for first, mapped to the internal tool they stand for.
         *
         * The key set equals [McpToolNames.dispatcherAliasNames] — the shared
         * [McpToolNames.frontendAliases] plus the few names only this dispatcher
         * resolves (see [McpToolNames.dispatcherOnlyAliasNames]) — and is asserted
         * by `McpToolAliasParityTest`; visibility is internal so that test can
         * read it.
         */
        internal val FRONTEND_TOOL_NAME_ALIASES: Map<String, String> = mapOf(
            "browser_navigate" to "navigate",
            "browser_snapshot" to "aria_snapshot",
            "browser_navigate_back" to "go_back",
            "browser_navigate_forward" to "go_forward",
            "browser_reload" to "reload",
            "browser_press_key" to "press",
            "browser_press_sequentially" to "type",
            "browser_keydown" to "keydown",
            "browser_keyup" to "keyup",
            "browser_mouse_move_xy" to "mousemove",
            "browser_mouse_down" to "mousedown",
            "browser_mouse_up" to "mouseup",
            "browser_mouse_wheel" to "mousewheel",
            "browser_drag" to "drag",
            "browser_type" to "fill",
            "browser_hover" to "hover",
            "browser_select_option" to "select_option",
            "browser_file_upload" to "upload",
            "browser_check" to "check",
            "browser_uncheck" to "uncheck",
            "browser_evaluate" to "evaluate_value",
            "browser_generate_locator" to "generate_locator",
            "browser_resize" to "resize",
            "browser_take_screenshot" to "screenshot",
            "browser_pdf_save" to "pdf",
            "browser_save_storage_state" to "save_storage_state",
            "browser_load_storage_state" to "load_storage_state",
            // Login state is a session-scoped, read-only probe with no tab method behind it;
            // the dispatcher handles it before generic resolution (see handleAuthCheck).
            "browser_auth_check" to "auth_check",
            "browser_console_messages" to "consoleMessages",
            "browser_console_clear" to "consoleClear",
            "browser_focus" to "focus",
            "browser_is_visible" to "is_visible",
            "browser_is_enabled" to "is_enabled",
            "browser_is_checked" to "is_checked",
            "browser_dialog_status" to "dialog_status",
            "browser_network_requests" to "network_requests",
            "browser_network_request" to "network_request",
            "browser_network_route" to "network_route",
            "browser_network_unroute" to "network_unroute",
            // Read-only counterpart of network_route/network_unroute: inspecting
            // the active routes must not require removing them first.
            "browser_network_routes" to "network_routes",
            "browser_har_start" to "har_start",
            "browser_har_stop" to "har_stop",
            "browser_frame_list" to "frame_list",
            "browser_frame_switch" to "frame_switch",
            "browser_frame_main" to "frame_main",
            // Session-scoped window verification: answers about THIS session's own
            // browser, instead of a machine-wide process scan that can only ever
            // describe other browsers (a session browser's temp context-group
            // profile carries no workspace token). Dispatcher-only — there is no
            // (domain, method) tool behind it, so it is listed in
            // McpToolNames.dispatcherOnlyAliasNames rather than in the shared
            // frontendAliases table.
            "browser_window_state" to "window_state",
        )

        /**
         * Legacy/special tool names the dispatcher resolves itself, mapped to the
         * canonical `(domain, method)` each one stands for.
         *
         * Two places read this table, which is what keeps them from drifting apart:
         *
         * - [resolveMcpToolCall] applies it explicitly, so these names resolve even
         *   when `ToolSpecGenerator` cannot read `WebDriver.kt` from the classpath
         *   (e.g. running from a JAR in CI);
         * - [dispatchToToolExecutor] refuses to hand them to a custom-domain
         *   executor. A registered domain only *looks* like it owns the name:
         *   `page_url` / `page_title` share their prefix with the registered `page`
         *   (formats) domain, whose executor never declared them and answered
         *   "Unsupported page method: url" — breaking `snapshot` and every other CLI
         *   read of the page URL.
         */
        private val LEGACY_TOOL_TARGETS: Map<String, Pair<String, String>> = mapOf(
            "navigate" to ("tab" to "navigate"),
            "reload" to ("tab" to "reload"),
            "go_back" to ("tab" to "goBack"),
            "go_forward" to ("tab" to "goForward"),
            "page_title" to ("tab" to "title"),
            "page_url" to ("tab" to "currentUrl"),
            "switch_tab" to ("browser" to "switchTab"),
            "tab_select" to ("browser" to "switchTab"),
            "tab_new" to ("browser" to "newTab"),
            "tab_list" to ("browser" to "listTabs"),
            "tab_close" to ("browser" to "closeTab"),
            "close_tab" to ("browser" to "closeTab"),
            "keydown" to ("tab" to "keyDown"),
            "keyup" to ("tab" to "keyUp"),
            "mousemove" to ("tab" to "mouseMove"),
            "mousedown" to ("tab" to "mouseDown"),
            "mouseup" to ("tab" to "mouseUp"),
            "mousewheel" to ("tab" to "mouseWheel"),
            "consoleMessages" to ("tab" to "consoleMessages"),
            "consoleClear" to ("tab" to "consoleClear"),
            "focus" to ("tab" to "focus"),
            "is_visible" to ("tab" to "isVisible"),
            "is_enabled" to ("tab" to "isEnabled"),
            "is_checked" to ("tab" to "isChecked"),
            "dialog_status" to ("tab" to "dialogStatus"),
            "network_requests" to ("tab" to "networkRequests"),
            "network_request" to ("tab" to "networkRequestDetail"),
            "network_route" to ("tab" to "networkRoute"),
            "network_unroute" to ("tab" to "networkUnroute"),
            "network_routes" to ("tab" to "networkRoutes"),
            "har_start" to ("tab" to "harStart"),
            "har_stop" to ("tab" to "harStop"),
            "frame_list" to ("tab" to "frameList"),
            "frame_switch" to ("tab" to "frameSwitch"),
            "frame_main" to ("tab" to "frameMain"),
        )

        private const val CLEAR_SESSION_STORAGE_SCRIPT = """
            (() => {
                const result = {
                    localStorageCleared: false,
                    sessionStorageCleared: false,
                    errors: []
                };
                try {
                    window.localStorage.clear();
                    result.localStorageCleared = true;
                } catch (error) {
                    result.errors.push("localStorage: " + error);
                }
                try {
                    window.sessionStorage.clear();
                    result.sessionStorageCleared = true;
                } catch (error) {
                    result.errors.push("sessionStorage: " + error);
                }
                return JSON.stringify(result);
            })()
        """

        /**
         * Build the JavaScript expression that restores focus to a selector
         * during batch execution.  Returns a self-invoking function that:
         *
         * 1. Queries the selector in the page
         * 2. Calls `.focus()` on the element if found
         * 3. Returns 'focused', 'missing', or 'invalid:<error>'
         *
         * The [selector] value is JSON-escaped via [pulsarObjectMapper] so
         * that special characters (quotes, backslashes) don't break the JS
         * string literal.
         */
        internal fun buildBatchFocusExpression(selector: String): String {
            if (selector.startsWith("backend:")) {
                return "''"
            }
            val selectorLiteral = pulsarObjectMapper().writeValueAsString(selector)
            return """
                (() => {
                    try {
                        const el = document.querySelector($selectorLiteral);
                        if (!el) return 'missing';
                        if (typeof el.focus === 'function') {
                            el.focus();
                        }
                        return document.activeElement === el ? 'focused' : 'unfocused';
                    } catch (error) {
                        return `invalid:${'$'}{error}`;
                    }
                })()
            """.trimIndent()
        }
    }

    private val logger = LoggerFactory.getLogger(MCPToolController::class.java)

    /**
     * Standalone CodingToolExecutor for session-independent code tools.
     *
     * When a `coding_*` tool is called WITHOUT a sessionId, the request is
     * dispatched through this executor — no browser session is required.
     * The workspace root defaults to the JVM working directory.
     *
     * Built through the shared factory (like the agent path), so the target carries the
     * server-wide [ai.platon.pulsar.coding.AgentAccessPolicy]: an MCP direct call is refused by
     * the same method gate as an in-task call rather than bypassing it.
     */
    private val standaloneCodingTarget: CodingToolExecutor.Target by lazy {
        CodingToolExecutor.target(CodingWorkspace.workspaceRoot, persistSnapshots = true)
    }
    private val standaloneCodingExecutor: CodingToolExecutor by lazy {
        CodingToolExecutor()
    }

    private fun requireSessionId(sessionId: String?): String {
        return sessionId ?: throw IllegalArgumentException(MCPConstants.ERROR_NO_ACTIVE_SESSION)
    }

    /**
     * Cached tool names for the /tools endpoint.
     * Tool specs are static (determined by executor classes, not session state),
     * so we cache after the first successful enumeration to avoid creating
     * a throwaway session on every probe request.
     */
    @Volatile
    private var cachedToolNames: List<String>? = null

    private data class NormalizedToolCall(
        val tool: String,
        val arguments: Map<String, Any?>
    )

    private data class BatchMousePosition(
        val x: Double,
        val y: Double,
    )

    /**
     * One step of a `command_batch` response.
     *
     * The first block of fields is what the Rust CLI has always parsed; the second
     * block is the shared per-step envelope (`batch_run` uses exactly these). Both
     * are present so legacy and new clients read the same payload.
     */
    private data class BatchExecutionResult(
        val index: Int,
        val ok: Boolean,
        val durationMillis: Long = 0,
        val sessionId: String? = null,
        val text: String? = null,
        val error: String? = null,
        val pageUrl: String? = null,
        val pageTitle: String? = null,
        val snapshot: String? = null,
        val screenshot: String? = null,
        val pdf: String? = null,
        // Shared envelope additions (requirement 12.2).
        val id: String? = null,
        val tool: String? = null,
        val errorCode: String? = null,
        val cached: Boolean? = null,
    )

    private data class BatchExecutionResponse(
        val sessionId: String?,
        val failureCount: Int,
        val stoppedOnError: Boolean,
        val results: List<BatchExecutionResult>,
        /** `true` only when every executed step was served from the result cache. */
        val cached: Boolean = false,
        val cachedSteps: Int = 0,
        val durationMs: Long = 0,
    )

    // =========================================================================
    // Tool call endpoint
    // =========================================================================

    /**
     * Call an MCP tool.
     *
     * Session management tools (`open_session`, `close_session`, `list_sessions`,
     * `close_all_sessions`, `kill_all_sessions`, `delete_session_data`) do not
     * require a sessionId.
     *
     * All other tools require the `sessionId` to be provided in the request body
     * or via the path variable.
     */
    @PostMapping("/call-tool", consumes = [MediaType.APPLICATION_JSON_VALUE])
    suspend fun callTool(
        @RequestBody request: MCPToolCallRequest,
        response: HttpServletResponse
    ): ResponseEntity<MCPToolCallResponse> {
        val requestId = addRequestId(response)
        val args = request.arguments ?: emptyMap()
        val sessionId = args["sessionId"]?.toString()

        // Same structured logging and metrics as the standard MCP server, so a
        // call can be followed across both channels by one request id.
        ToolInvocationLogger.logStart(requestId, CHANNEL, request.tool, sessionId, args)

        val startedAt = System.nanoTime()
        ToolMetrics.activeToolCallsCount.incrementAndGet()
        val entity = try {
            // One span per call, carrying the same facts as the log lines. Tracing is
            // optional: without the SDK this is a no-op span, never a failure.
            ToolTracing.withSpan(request.tool, CHANNEL, sessionId) { outcome ->
                val response = ToolInvocationLogger.withRequestContext(requestId) {
                    // A policy refusal comes back as a *value*, not an exception
                    // (`PermissionAudit`'s contract is "returned, never thrown"), so
                    // the envelope would otherwise still say "success" — see
                    // [withRefusalEnvelope].
                    withRefusalEnvelope(dispatchToolCall(request))
                }
                outcome.record(response.body?.errorCode?.takeIf { it.isNotBlank() } ?: "OK")
                response
            }
        } catch (e: Throwable) {
            val durationMs = (System.nanoTime() - startedAt) / 1_000_000
            ToolMetrics.activeToolCallsCount.decrementAndGet()
            ToolMetrics.recordToolCall(request.tool, false, durationMs, ToolErrorCode.INTERNAL.wire)
            ToolInvocationLogger.logFinished(
                requestId, CHANNEL, request.tool, durationMs, ToolErrorCode.INTERNAL, 0,
            )
            throw e
        }

        val body = entity.body
        val errorCode = body?.errorCode?.toErrorCode()
        val durationMs = (System.nanoTime() - startedAt) / 1_000_000
        ToolMetrics.activeToolCallsCount.decrementAndGet()
        // `isError` is the authoritative signal: a permission refusal carries a code that is
        // deliberately *not* one of the transport codes, so deriving success from
        // "no ToolErrorCode" would count it as a success (P0-3).
        val succeeded = body?.isError != true
        ToolMetrics.recordToolCall(request.tool, succeeded, durationMs, body?.errorCode?.takeIf { !succeeded })
        ToolInvocationLogger.logFinished(
            requestId, CHANNEL, request.tool, durationMs, errorCode,
            body?.content?.sumOf { it.text.length } ?: 0,
        )
        // E-4: let the caller split its own round trip into "backend time" and
        // "everything else". The CLI reads this header and reports
        // `server=<ms> net=<ms>`; a client that ignores it is unaffected.
        response.addHeader(TOOL_DURATION_HEADER, durationMs.toString())
        return entity
    }

    /** The wire code of a failed response, or `null` when it succeeded. */
    private fun String.toErrorCode(): ToolErrorCode? =
        takeIf { it.isNotBlank() }?.let { wire -> runCatching { ToolErrorCode.valueOf(wire) }.getOrNull() }

    /** The dispatch table, without the logging/metrics envelope. */
    private suspend fun dispatchToolCall(request: MCPToolCallRequest): ResponseEntity<MCPToolCallResponse> {
        return try {
            when (request.tool) {
                // Session lifecycle tools — remain inline (no session required to call these)
                "open_session" -> handleOpenSession(request)
                "close_session" -> handleCloseSession(request)
                "list_sessions" -> handleListSessions()
                "close_all_sessions" -> handleCloseAllSessions()
                "kill_all_sessions" -> handleKillAllSessions()
                "delete_session_data" -> handleDeleteSessionData(request)
                "attach_browser" -> handleAttachBrowser(request)
                "check_session_ready" -> handleCheckSessionReady(request)
                // Both the frontend alias and the internal name: the aliases are
                // applied *after* this switch (inside dispatchToToolExecutor), so an
                // inline tool has to accept the name the client actually sends.
                "window_state", "browser_window_state" -> handleWindowState(request)
                // Login state is not the `AUTH` (ownership) column of `discover`: this probe
                // answers whether the bound browser appears logged in on the target host.
                "auth_check", "browser_auth_check" -> handleAuthCheck(request)
                "channel_stats", "browser_channel_stats" -> handleChannelStats()
                // Read-only session/browser binding probe used by `b4.selectChannel(reuse)`.
                "session_info", "browser_session_info" -> handleSessionInfo(request)
                "command_batch" -> handleCommandBatch(request)
                // All other tools → dynamic dispatch through CustomToolRegistry or AgentToolManager
                else -> dispatchToToolExecutor(request)
            }
        } catch (e: Throwable) {
            logger.error("MCP tool call failed | tool={} | {}", request.tool, e.message, e)
            // Classify from the FAILURE, not only from its rendered text: a
            // CodedFailure (e.g. AttachFailureException with
            // ENDPOINT_WRONG_BROWSER) already knows its code, and re-inferring
            // it from prose let an unrelated "cdp" in a hint sentence turn a
            // wrong-browser refusal into a retryable-sounding CDP_ERROR.
            ResponseEntity.ok(errorResponse("${request.tool} failed: ${exceptionChainMessage(e)}", e))
        }
    }

    /**
     * Execute a session lifecycle tool through this controller's own handlers.
     *
     * The standard MCP server reaches the very same handlers through
     * [SessionToolExecutor]; keeping one implementation is what makes the two
     * channels answer a lifecycle call identically (the verified close/attach
     * payloads and the session-scoped window probe only exist here).
     *
     * @param toolName the public tool name (`open_session`, `attach_browser`, …)
     * @param arguments the call arguments, including the `sessionId` handle
     */
    internal suspend fun executeSessionTool(
        toolName: String,
        arguments: Map<String, Any?>,
    ): MCPToolCallResponse =
        dispatchToolCall(MCPToolCallRequest(tool = toolName, arguments = arguments)).body
            ?: throw IllegalStateException("Session tool '$toolName' produced no response")

    /**
     * List available MCP tools.
     *
     * Two segments, cached differently (finding G5):
     *
     * - the **static** segment (session lifecycle, frontend aliases, plugin domains)
     *   comes from executor class definitions, so it is enumerated once and cached —
     *   that avoided a create-session/launch-browser/close cycle on every CLI probe;
     * - the **session** segment (the per-agent tab/system tools) depends on a live
     *   session, so it is merged per request.
     *
     * Caching the two together meant the first probe — typically made before any
     * session existed — froze the list at the static set, and the browser tools
     * never appeared afterwards.
     */
    @GetMapping("/tools")
    fun listTools(
        response: HttpServletResponse
    ): ResponseEntity<Any> {
        addRequestId(response)

        val tools = linkedSetOf<String>()
        tools.addAll(staticToolNames())
        tools.addAll(sessionToolNames())
        return ResponseEntity.ok(mapOf("tools" to tools.toList()))
    }

    /**
     * Cheap readiness signal for the CLI's cold-start probe.
     *
     * `/mcp/tools` is the authoritative list, but building it enumerates every
     * executor class — a ~1.3 s first call on a cold JVM — and it is the first
     * request a starting CLI makes.  That enumeration was therefore part of the
     * cold-start wait even though the tool the CLI calls next (`open_session`)
     * does not need the catalog at all.
     *
     * This endpoint answers the probe's actual question — is the MCP dispatch
     * chain wired, i.e. did plugin wiring register the `session` domain — in
     * O(domains) and without building anything.
     */
    @GetMapping("/ready")
    fun ready(): ResponseEntity<Map<String, Any>> {
        val domains = CustomToolRegistry.instance.getAllExecutors().map { it.domain }
        val wired = McpToolNames.SESSION_DOMAIN in domains
        val body = mapOf<String, Any>("ready" to wired, "domains" to domains)
        return if (wired) {
            ResponseEntity.ok(body)
        } else {
            ResponseEntity.status(HttpStatus.SERVICE_UNAVAILABLE).body(body)
        }
    }

    /** The session-independent tool names, enumerated once. */
    private fun staticToolNames(): List<String> =
        cachedToolNames ?: synchronized(this) {
            cachedToolNames ?: buildStaticToolNames().also { cachedToolNames = it }
        }

    /**
     * The session-independent tool names, enumerated through the shared
     * [ToolCatalog] — the same class the standard MCP server builds its tool
     * list from, so the two channels cannot advertise different sets.
     */
    private fun buildStaticToolNames(): List<String> {
        val catalog = ToolCatalog.build(
            groups = listOf(
                ExecutorGroup(staticExecutors(), CatalogSource.CUSTOM),
            ),
            aliases = McpToolNames.dispatcherAliases,
            renames = McpToolNames.sessionRenames,
            // This segment is probed before any session exists — and therefore
            // before any tab tool is registered — so an alias is advertised as a
            // name even when its canonical tool is not there yet. That is what lets
            // the CLI readiness probe find "browser_navigate" without creating a
            // throwaway session that would launch Chrome.
            includeUnresolvedAliases = true,
        )
        return catalog.names
    }

    /**
     * The executors this channel enumerates.
     *
     * Plugin and business domains come from [CustomToolRegistry]; the `session`
     * lifecycle domain comes from [SessionToolExecutor], which is registered by
     * `PluginManager` in a running application. When it is missing (a non-Spring
     * embedding, or a unit test) the same specs are supplied here so the
     * lifecycle names stay advertised.
     */
    private fun staticExecutors(): List<ToolExecutor> {
        val registered = CustomToolRegistry.instance.getAllExecutors()
        if (registered.any { it.domain == McpToolNames.SESSION_DOMAIN }) return registered
        return registered + sessionToolExecutor
    }

    /** Local fallback for [staticExecutors] when nothing registered the domain. */
    private val sessionToolExecutor: SessionToolExecutor by lazy { SessionToolExecutor() }

    /**
     * The tools a live session adds.
     *
     * Read-only: [PulsarSessionManager.getAllSessions] never creates a session, so a
     * probe on an idle server costs nothing and still returns a complete answer once
     * the CLI has opened one.
     */
    private fun sessionToolNames(): List<String> {
        val activeSession = sessionManager.getAllSessions().firstOrNull() ?: return emptyList()
        return try {
            val agent = activeSession.agenticSession.companionAgent as? BasicBrowserAgent
                ?: return emptyList()
            collectAdvertisedToolNames(agent.agentToolManager.getAllToolSpecs()).toList()
        } catch (_: Exception) {
            // Session may be mid-initialisation; the static set is sufficient.
            emptyList()
        }
    }

    /**
     * List plugin tool specs that declare a named CLI command
     * (`ToolSpec.cliName`, spaced form like `"profile import"`).
     *
     * The CLI fetches this endpoint at startup to render declared plugin
     * commands as first-class named commands (argument parsing, help) with no
     * CLI code change — the plugin manifest/spec is the single source of truth.
     *
     * @param includeExamples also return built-in specs that declare usage
     *   examples (`ToolSpec.examples`) but no [ToolSpec.cliName]. The CLI's
     *   `--help --examples` path asks for them, so a built-in command can source
     *   its examples from the tool spec instead of a hand-written list. Default
     *   false keeps the startup discovery payload (plugin-declared commands only)
     *   unchanged.
     */
    @GetMapping("/tools/specs")
    fun listCliToolSpecs(
        @RequestParam(defaultValue = "false") includeExamples: Boolean,
    ): ResponseEntity<Any> {
        // The registry holds plugin/mounted executors; the builtin `coding`
        // domain is served by the standalone executor, and its specs are what
        // `code devtask`/`code verify` example lookups resolve against.
        val specs = (
            CustomToolRegistry.instance.getAllExecutors().flatMap { executor -> executor.getToolSpecs().values } +
                standaloneCodingExecutor.getToolSpecs().values
            )
            .distinctBy { "${it.domain}.${it.method}" }
            .filter { !it.cliName.isNullOrBlank() || (includeExamples && it.examples.isNotEmpty()) }
            .sortedWith(compareBy({ it.cliName ?: "" }, { it.domain }, { it.method }))
        return ResponseEntity.ok(mapOf("tools" to specs))
    }

    // =========================================================================
    // Session management handlers
    // =========================================================================

    private fun handleOpenSession(request: MCPToolCallRequest): ResponseEntity<MCPToolCallResponse> {
        val capabilities = request.arguments?.get("capabilities") as? Map<String, String?>
        val session = sessionManager.getOrCreateSession(capabilities)

        // Navigate to initial URL if provided
        val url = request.arguments?.get("url")?.toString()
        // Navigate operation is handled in the client side

        logger.info("MCP open_session: created session {}", session.sessionId)
        // Report the *effective* concurrency, not the requested one: a swarm session on an
        // engine that serves one page at a time (e.g. moli) is clamped by
        // `PulsarSessionManager`, and a client that echoed its own request would plan a
        // parallel batch that actually runs serially.
        val payload = linkedMapOf<String, Any?>("sessionId" to session.sessionId)
        if (session.kind == SessionKind.SWARM) {
            effectiveSwarmLimits(session.capabilities)?.let { payload["concurrency"] = it }
        }
        return ResponseEntity.ok(
            textResponse(pulsarObjectMapper().writeValueAsString(payload))
        )
    }

    /**
     * The swarm session's effective (post-clamp) concurrency limits, or null when the
     * session does not carry any — an ordinary browser session is not a swarm pool.
     * */
    private fun effectiveSwarmLimits(capabilities: Map<String, String?>?): Map<String, String?>? {
        if (capabilities == null) return null
        val keys = listOf("channel", "maxOpenTabs", "maxBrowserContexts")
        val limits = keys.mapNotNull { key -> capabilities[key]?.let { key to it } }.toMap()
        return limits.takeIf { it.isNotEmpty() }
    }

    private fun handleCloseSession(request: MCPToolCallRequest): ResponseEntity<MCPToolCallResponse> {
        val sessionId = requireSessionId(request)
        val report = sessionManager.closeSession(sessionId)
        return if (report != null) {
            // Whatever that session's reads returned is gone with its page.
            toolResultCache.invalidateSession(sessionId)
            // The text stays stable for existing clients; the structured payload
            // is where the honest outcome lives: whether the browser process is
            // VERIFIED gone (`browserTerminated` is null when it could not be
            // checked) and what profile space the close reclaimed. A client that
            // prints "Browser terminated" unconditionally is now able to stop.
            ResponseEntity.ok(
                textResponse(
                    "Session closed",
                    structuredContent = closeReportPayload(report),
                )
            )
        } else {
            // Closing the shared swarm session twice is success, not a failure: `swarm close`
            // first deletes it through `DELETE /api/swarm` (SwarmController deletes the managed
            // session so pending tasks stop), then sends this idempotent close for the same id.
            // Reporting SESSION_NOT_FOUND made every normal `swarm close` log a tool failure,
            // which reads like a defect in an otherwise correct shutdown.
            if (sessionId.equals(SWARM_SESSION_ID, ignoreCase = true)) {
                return ResponseEntity.ok(textResponse("Session already closed"))
            }
            ResponseEntity.ok(errorResponse("Session not found: $sessionId"))
        }
    }

    /**
     * The machine-readable form of [SessionCloseReport].
     *
     * `browserTerminated` is tri-state on purpose — `true`/`false`/absent-or-null
     * — because "we could not check" is a different answer from both "it is
     * gone" and "it is still running", and a client must be able to say so.
     */
    private fun closeReportPayload(report: SessionCloseReport): Map<String, Any?> = mapOf(
        "sessionId" to report.sessionId,
        "kind" to report.kind.name,
        "sessionClosed" to true,
        "browserTerminated" to report.browserTerminated,
        "browserTermination" to report.termination,
        "browserTerminationDetail" to report.processSummary,
        "browserPid" to (report.process?.pid ?: 0L),
        "profileCleanup" to report.profileCleanup,
        "profileCleanupDetail" to report.profileSummary,
        "profilePath" to (report.profile?.path?.toString() ?: ""),
        "reclaimedBytes" to report.reclaimedBytes,
        // A close that only detached from a browser other sessions still drive
        // says so: the browser object, its tabs and its process were left as they
        // were, which is not the same fact as "this session's browser is gone".
        "detachedOnly" to report.detachedOnly,
        "sharedWith" to report.sharedWith,
    )

    private suspend fun handleListSessions(): ResponseEntity<MCPToolCallResponse> {
        val sessions = sessionManager.getAllSessions().map { s ->
            // Report real health: the in-memory status may be stale (e.g. the
            // browser process died without an explicit close).  Clients
            // (CLI `session list`, open-reuse decisions) rely on `healthy` to
            // distinguish "reuse" from "refresh".  A failed check reports
            // unhealthy rather than failing the whole listing.
            val healthy = runCatching { sessionManager.checkHealthy(s).isOK }.getOrDefault(false)
            mapOf<String, Any>(
                "sessionId" to s.sessionId,
                "url" to sessionPageUrl(s, live = s.status == SessionStatus.ACTIVE),
                "status" to s.status.wire,
                "healthy" to healthy,
                "kind" to s.kind.name,
                "ownsBrowser" to s.ownsBrowser,
                "createdAt" to s.createdAt,
                "lastAccessedAt" to s.lastAccessedAt,
                // Display mode (GUI/HEADLESS/SUPERVISED) fixed at session
                // creation, derived from the same capabilities the launcher
                // used. Empty when the session capabilities never pinned a
                // mode (attached sessions, sessions on the server default).
                "displayMode" to (PulsarSettings.parse(s.capabilities).displayMode?.name ?: ""),
                // Attach identity: the REQUESTED channel vs the browser that
                // REALLY connected.  Clients (CLI list/status) use these to
                // surface wrong-browser attachments instead of showing only
                // the requested channel.
                "channel" to (s.attachChannel ?: ""),
                "browserFamily" to (s.browserIdentity?.family ?: ""),
                "browserName" to (s.browserIdentity?.name ?: ""),
                "browserVersion" to (s.browserIdentity?.version ?: ""),
                "browserUa" to (s.browserIdentity?.rawUa ?: ""),
                // Which browser this session is REALLY driving, for sessions that
                // attached to one: the verified endpoint/port and the session that
                // already owned it. Without these, `list` shows a session name and
                // a page but nothing that says where the page lives.
                "endpoint" to (s.attachEvidence?.endpoint ?: ""),
                "cdpPort" to (s.attachEvidence?.port ?: 0),
                "ownedBySessionId" to (s.attachEvidence?.ownedBySessionId ?: ""),
            )
        }
        val json = pulsarObjectMapper().writeValueAsString(sessions)
        return ResponseEntity.ok(textResponse(json))
    }

    /**
     * The current page URL of [managed], or `""` when it cannot be determined.
     *
     * `ManagedSession.url` is never written by any code path, so serializing it
     * directly reported every live session as unknown — and the CLI renders the
     * empty value as `-`, which its own docs define as "backend unreachable or
     * session stale". A live session therefore advertised a dead backend. Ask
     * the session's ALREADY-BOUND driver instead (the `boundDriver` accessor
     * never launches a browser, unlike `ManagedSession.driver`), falling back to
     * the stored value.
     *
     * Every failure path — no bound driver, a closed tab, a dead transport, a
     * driver that does not answer in time — yields `""`: `list` is the command a
     * user runs to find out what is wrong, so it must never be the thing that
     * hangs.
     */
    private suspend fun sessionPageUrl(managed: ManagedSession, live: Boolean): String {
        if (live) {
            val liveUrl = runCatching {
                withTimeoutOrNull(SESSION_URL_PROBE_TIMEOUT_MS) {
                    managed.agenticSession.boundDriver?.currentUrl()?.takeIf { it.isNotBlank() }
                }
            }.getOrNull()
            if (liveUrl != null) {
                return liveUrl
            }
        }
        return managed.url?.takeIf { it.isNotBlank() } ?: ""
    }

    /**
     * Answers whether the browser of THIS session has a visible window.
     *
     * The check is session-scoped on purpose. The CLI used to decide this from a
     * machine-wide `chrome.exe` scan narrowed by a workspace token, which cannot
     * see a session browser at all: those are launched under the shared temp
     * context-group root and carry no workspace identifier. The lookup therefore
     * only ever described *other* processes — producing a warning on a
     * demonstrably visible headed window whenever an orphan happened to be alive,
     * and silence (the very regression the check exists for) when none was.
     *
     * The response is a tri-state: `VISIBLE` / `HIDDEN` / `UNKNOWN`, with
     * `verified=false` exactly when the check could not be performed. `UNKNOWN`
     * is not a failure and must not be rendered as a warning.
     */
    private suspend fun handleWindowState(request: MCPToolCallRequest): ResponseEntity<MCPToolCallResponse> {
        val sessionId = requireSessionId(request)
        val session = sessionManager.getSession(sessionId)
            ?: return ResponseEntity.ok(errorResponse("Session not found: $sessionId"))

        val displayMode = runCatching { PulsarSettings.parse(session.capabilities).displayMode?.name }.getOrNull()
        val facts = sessionManager.sessionBrowserFacts(sessionId)
        if (facts == null) {
            // No bound browser: nothing can be observed, and saying so is the
            // honest answer — never a claim about a window that was not checked.
            val report = WindowVisibilityPolicy.classify(WindowObservation(requestedDisplayMode = displayMode))
            return ResponseEntity.ok(textResponse(pulsarObjectMapper().writeValueAsString(windowStatePayload(sessionId, report))))
        }

        // The page targets the endpoint advertises are part of the evidence: a
        // window check that says "visible" while the browser serves nothing would
        // be describing a browser the session cannot use.
        val targetUrls = if (facts.port > 0) {
            runCatching {
                PulsarSessionManager.verifyCdpEndpoint("http://127.0.0.1:${facts.port}").pageTargetUrls
            }.getOrDefault(emptyList())
        } else {
            emptyList()
        }

        val report = windowProbe.probe(
            driver = session.agenticSession.boundDriver,
            contextDir = facts.contextDir,
            debugPort = facts.port,
            requestedDisplayMode = displayMode,
            pageTargetUrls = targetUrls,
        )
        return ResponseEntity.ok(textResponse(pulsarObjectMapper().writeValueAsString(windowStatePayload(sessionId, report))))
    }

    /**
     * `auth check`: read-only login verification on the session's already-bound browser.
     *
     * Deliberately does not call `dispatchToToolExecutor`: that path resolves
     * `AgentToolManager.driver` / `getOrCreateBoundDriver()`, and a probe must never launch a
     * browser. [AuthCheckService] reads `agenticSession.boundDriver` instead; a session
     * without one answers `unknown / no-browser-bound`.
     */
    private suspend fun handleAuthCheck(request: MCPToolCallRequest): ResponseEntity<MCPToolCallResponse> {
        val sessionId = requireSessionId(request)
        val args = request.arguments ?: emptyMap()
        val url = args["url"]?.toString()?.trim().orEmpty()
        if (url.isEmpty()) {
            return ResponseEntity.ok(errorResponse("auth check requires --url <http(s)-url>"))
        }
        val level = args["level"]?.toString()?.trim()?.takeIf { it.isNotEmpty() }
        val probeUrl = (args["probe_url"] ?: args["probeUrl"])?.toString()?.trim()?.takeIf { it.isNotEmpty() }
        val refresh = when (val raw = args["refresh"]) {
            is Boolean -> raw
            null -> false
            else -> raw.toString().toBoolean()
        }
        val full = when (val raw = args["full"]) {
            is Boolean -> raw
            null -> false
            else -> raw.toString().toBoolean()
        }
        return try {
            val result = authCheckService.check(
                sessionId,
                LoginCheckRequest(url, level, refresh, probeUrl, full),
            )
            ResponseEntity.ok(textResponse(pulsarObjectMapper().writeValueAsString(result.toMap())))
        } catch (e: IllegalArgumentException) {
            ResponseEntity.ok(errorResponse(e.message ?: "auth check failed"))
        }
    }

    /**
     * Aggregate the persisted `browser.channel.selected` steps across every task shard.
     *
     * Read-only and session-free: the event directory is the durable home of the records the
     * runner already writes, so this neither needs a bound browser nor launches one.
     */
    private fun handleChannelStats(): ResponseEntity<MCPToolCallResponse> {
        val report = ChannelSelectionStatsReader.read(StatefulAgentRunner.agentEventDir())
        return ResponseEntity.ok(textResponse(pulsarObjectMapper().writeValueAsString(report.toMap())))
    }

    /**
     * Whether the active session already has a bound browser.
     *
     * Reads `agenticSession.boundDriver` only, never `getOrCreateBoundDriver()`: this is the
     * probe that lets `reuse` distinguish "keep this browser" from "no browser at all" without
     * starting one. A client that does not need this distinction can ignore the tool.
     */
    private fun handleSessionInfo(request: MCPToolCallRequest): ResponseEntity<MCPToolCallResponse> {
        val sessionId = requireSessionId(request)
        val session = sessionManager.getSession(sessionId)
            ?: return ResponseEntity.ok(errorResponse("Session not found: $sessionId"))
        val driver = session.agenticSession.boundDriver
        val payload = linkedMapOf<String, Any?>(
            "sessionId" to sessionId,
            "hasBoundDriver" to (driver != null),
            "driver" to driver?.javaClass?.simpleName,
        )
        return ResponseEntity.ok(textResponse(pulsarObjectMapper().writeValueAsString(payload)))
    }

    /** The JSON contract the CLI renders from: session id plus the full verdict. */
    private fun windowStatePayload(
        sessionId: String,
        report: WindowVisibilityReport,
    ): Map<String, Any?> = linkedMapOf<String, Any?>(
        "sessionId" to sessionId,
    ).apply {
        putAll(report.toMap())
    }

    private fun handleCloseAllSessions(): ResponseEntity<MCPToolCallResponse> {
        val reports = sessionManager.closeAllSessions()
        toolResultCache.clear()
        return ResponseEntity.ok(
            textResponse("Closed ${reports.size} session(s)", closeAllReportPayload(reports))
        )
    }

    private fun handleKillAllSessions(): ResponseEntity<MCPToolCallResponse> {
        val reports = sessionManager.closeAllSessions()
        toolResultCache.clear()
        return ResponseEntity.ok(
            textResponse("Killed ${reports.size} session(s)", closeAllReportPayload(reports))
        )
    }

    /**
     * The aggregate form of [closeReportPayload] for `close-all` / `kill-all`.
     *
     * The counts are separated on purpose: `browserTerminated` counts only the
     * browsers PROVEN gone, `browserUnverified` the sessions whose process could
     * not be checked, and `browserSurvived` the ones still running after the
     * kill. Summing them into "N browsers terminated" is how a leaked Chrome
     * stayed invisible.
     */
    private fun closeAllReportPayload(reports: List<SessionCloseReport>): Map<String, Any?> = mapOf(
        "closed" to reports.size,
        "browserTerminated" to reports.count { it.browserTerminated == true },
        "browserSurvived" to reports.count { it.browserTerminated == false },
        "browserUnverified" to reports.count { it.process != null && it.browserTerminated == null },
        "reclaimedBytes" to reports.sumOf { it.reclaimedBytes },
        "sessions" to reports.map { closeReportPayload(it) },
    )

    private suspend fun handleDeleteSessionData(request: MCPToolCallRequest): ResponseEntity<MCPToolCallResponse> {
        val sessionId = requireSessionId(request)
        val managed = sessionManager.getOrRecoverSession(sessionId)
            ?: return ResponseEntity.ok(errorResponse("Session not found: $sessionId"))

        managed.withLock {
            driver.clearBrowserCookies()
            val storageResult = driver.evaluate(CLEAR_SESSION_STORAGE_SCRIPT)?.toString().orEmpty()
            if (storageResult.isNotBlank() && !storageResult.contains("\"errors\":[]")) {
                logger.warn(
                    "delete_session_data completed with partial storage cleanup | sessionId={} | result={}",
                    sessionId,
                    storageResult
                )
            }
        }

        return ResponseEntity.ok(textResponse("User data deleted for session"))
    }

    private fun handleAttachBrowser(request: MCPToolCallRequest): ResponseEntity<MCPToolCallResponse> {
        val args = request.arguments ?: emptyMap()

        // `extension` selects the relay transport and nothing else. The previous
        // parse — `ext is Boolean && ext || ext.toString().let { it == "true" || it.isNotBlank() }`
        // — was true for `extension: false` (the string "false" is not "true" but
        // IS not-blank) and for `extension: "msedge"` (a channel name quietly
        // dropped, leaving the default chrome family). Both sent a client that
        // asked for something else down the extension path.
        val isExtension = isExtensionTransportFlag(args["extension"])

        // The caller's explicit classification of a WebSocket `cdpEndpoint`
        // (`attach --cdp-format`). Without it a hosted provider's browser-level
        // socket — no `/devtools/browser` path — is read as a page-level socket
        // and probed over HTTP, which only ever times out.
        val cdpFormat = parseAttachCdpFormat(args["cdpFormat"])

        // The caller's explicit authorization to open the first page tab on an
        // endpoint that advertises none. Parsed like `extension`: a boolean (or
        // its string spelling) only, so a typo cannot silently mean "false".
        val createTab = parseAttachCreateTabFlag(args["createTab"])

        require(!(isExtension && createTab)) {
            "attach_browser: 'createTab' applies to a CDP attach only — the extension transport " +
                "opens its own session tab (newTab=true), so there is nothing for it to create"
        }

        require(!(isExtension && cdpFormat != null)) {
            "attach_browser: 'cdpFormat' applies to a CDP endpoint only — the extension transport " +
                "has no CDP socket to classify"
        }

        if (isExtension) {
            // One transport per call: an extension relay session cannot also be
            // bound to a CDP endpoint, and silently preferring one of them is
            // how a session ended up driving a browser the caller never named.
            require(args["cdpEndpoint"] == null && args["cdpPort"] == null) {
                "attach_browser: 'extension' and 'cdpEndpoint'/'cdpPort' are different attachment " +
                    "modes and cannot be combined — pass one of them"
            }

            val channel = (args["channel"] as? String)?.takeIf { it.isNotBlank() }
            val info = sessionManager.createExtensionAttachedSession(
                channel = channel,
                capabilities = args.filterKeys {
                    it != "extension" && it != "channel" && it != "sessionId"
                }.mapValues { it.value?.toString() }
            )
            logger.info(
                "MCP attach_browser: created extension session {} | wsEndpoint={} | channel={}",
                info.sessionId, info.wsEndpoint, channel ?: "default"
            )
            return ResponseEntity.ok(
                textResponse("""{"sessionId":"${info.sessionId}","wsEndpoint":"${info.wsEndpoint}"}""")
            )
        }

        val cdpEndpoint = (args["cdpEndpoint"] as? String)?.takeIf { it.isNotBlank() }
        val cdpPort = (args["cdpPort"] as? Number)?.toInt()

        require(cdpEndpoint != null || cdpPort != null) {
            "attach_browser requires either 'cdpEndpoint' (URL), 'cdpPort' (number), or 'extension' (boolean)"
        }

        // `cdpFormat` refines a WebSocket endpoint only: an HTTP endpoint, a bare
        // port and a channel name are unambiguous, so accepting the switch there
        // would look like it changed something.
        if (cdpFormat != null) {
            require(cdpEndpoint != null) {
                "attach_browser: 'cdpFormat' requires 'cdpEndpoint' — it says how a WebSocket " +
                    "endpoint is classified (a port or the extension transport has nothing to classify)"
            }
            require(cdpEndpoint.startsWith("ws://") || cdpEndpoint.startsWith("wss://")) {
                "attach_browser: 'cdpFormat' applies to a ws:// or wss:// 'cdpEndpoint' only — " +
                    "received '$cdpEndpoint'"
            }
        }

        // The channel the caller named, if any (`--cdp msedge`). It is checked
        // against the product the endpoint reports BEFORE the session is bound,
        // so a channel that resolves another family is refused without creating
        // a session, a driver or a claimed tab.
        val requestedChannel = (args["channel"] as? String)?.takeIf { it.isNotBlank() }

        val session = sessionManager.createAttachedSession(
            cdpEndpoint = cdpEndpoint,
            cdpPort = cdpPort,
            // Keep `sessionId`: a named attach (browser4-cli -s name) must resolve
            // to its OWN session, exactly like open_session. Filtering it forced
            // every attach onto the single DEFAULT slot, so a second named attach
            // silently rebound the first name's browser.
            capabilities = args.filterKeys {
                it != "cdpEndpoint" && it != "cdpPort" && it != "channel" && it != "createTab" &&
                    it != "cdpFormat"
            }.mapValues { it.value?.toString() },
            expectedChannel = requestedChannel,
            createTab = createTab,
            cdpFormat = cdpFormat,
        )

        logger.info(
            "MCP attach_browser: created session {} attached to {}",
            session.sessionId,
            cdpEndpoint ?: "port $cdpPort"
        )
        // Surface the verified browser identity (from /json/version) so the
        // CLI can print which browser the endpoint really drives instead of
        // just the requested endpoint/channel. The attach evidence adds WHAT was
        // observed at the endpoint — the port, the page targets, and whether the
        // browser belongs to another live session — so a channel name that bound
        // a browser the caller never opened is reported instead of implied.
        val identity = session.browserIdentity
        val evidence = session.attachEvidence
        val payload = mutableMapOf<String, Any?>(
            "sessionId" to session.sessionId,
            "browser" to (identity?.name ?: ""),
            "browserFamily" to (identity?.family ?: ""),
            "browserVersion" to (identity?.version ?: ""),
            "browserUa" to (identity?.rawUa ?: ""),
            "verifiedBrowser" to (evidence?.verifiedBrowser ?: ""),
            "endpoint" to (evidence?.endpoint ?: cdpEndpoint ?: ""),
            "port" to (evidence?.port ?: cdpPort ?: 0),
            "pageTargets" to (evidence?.pageTargetCount ?: 0),
            "pageTargetUrls" to (evidence?.pageTargetUrls ?: emptyList<String>()),
            // The session whose browser this endpoint already is ("" when the
            // endpoint was unattached). A non-empty value means the bind was to a
            // browser another session opened — the client must say so, and can
            // point the user at `-s <owner>` or an explicit --cdp endpoint.
            "ownedBySessionId" to (evidence?.ownedBySessionId ?: ""),
            "reboundFromPort" to (evidence?.reboundFromPort ?: 0),
            // True when the endpoint had no page target and --create-tab opened
            // one. `pageTargets` above is the count OBSERVED at verification, so
            // this flag is what distinguishes "nothing was there, we created
            // one" from "the browser already had a page".
            "createdTab" to (evidence?.createdTab ?: false),
        )
        if (evidence?.ownedBySessionId != null) {
            payload["warning"] = "attached to the browser of session '${evidence.ownedBySessionId}' " +
                "(port ${evidence.port}, ${evidence.pageTargetCount} page target(s)) — not a browser this " +
                "session opened; pass an explicit --cdp http://127.0.0.1:${evidence.port} to pin the instance"
        }
        return ResponseEntity.ok(textResponse(pulsarObjectMapper().writeValueAsString(payload)))
    }

    /**
     * Checks whether an extension-attached session is ready (the extension has
     * connected via WebSocket). Used by the CLI to poll after launching the browser.
     */
    private fun handleCheckSessionReady(request: MCPToolCallRequest): ResponseEntity<MCPToolCallResponse> {
        val sessionId = request.arguments?.get("sessionId")?.toString()
            ?: throw IllegalArgumentException("Missing required parameter: sessionId")
        val ready = sessionManager.isExtensionSessionReady(sessionId)
        val session = sessionManager.getSession(sessionId)
        val healthy = if (session != null) {
            try {
                sessionManager.checkHealthyBlocking(session).isOK
            } catch (_: Exception) {
                false
            }
        } else {
            false
        }
        // Include attach identity so the CLI can report WHICH browser really
        // connected (and warn when it differs from the requested channel)
        // right at the ready/polling point.
        val identity = session?.browserIdentity
        val payload = mapOf(
            "ready" to ready,
            "healthy" to healthy,
            "channel" to (session?.attachChannel ?: ""),
            "browserFamily" to (identity?.family ?: ""),
            "browserName" to (identity?.name ?: ""),
            "browserVersion" to (identity?.version ?: ""),
            "browserUa" to (identity?.rawUa ?: ""),
        )
        return ResponseEntity.ok(textResponse(pulsarObjectMapper().writeValueAsString(payload)))
    }

    // =========================================================================
    // Batch command handler
    // =========================================================================

    /**
     * `command_batch` — the CLI's batch endpoint, now on the shared [BatchExecutor].
     *
     * The execution policy, the per-step envelope and the observability are the ones
     * `batch_run` uses, so a batch behaves identically whichever channel it came
     * through. The **response keeps the legacy fields** (`index`, `ok`,
     * `durationMillis`, `text`/`snapshot`/`screenshot`/`pdf`, `error`, plus
     * `failureCount`/`stoppedOnError`) and adds the shared ones (`id`, `tool`,
     * `durationMs`, `errorCode`, `cached`), because the Rust CLI parses this payload.
     */
    private suspend fun handleCommandBatch(request: MCPToolCallRequest): ResponseEntity<MCPToolCallResponse> {
        val args = request.arguments ?: emptyMap()
        val stepMaps = (args["steps"] as? List<*>)?.mapIndexed { index, step ->
            val stepMap = step.toAnyMap()
                ?: throw IllegalArgumentException("Batch step at index $index must be an object.")
            index to stepMap
        } ?: throw IllegalArgumentException("command_batch requires a 'steps' array.")

        val bail = args["bail"].toBooleanValue() ?: false
        val currentSessionId = args["sessionId"]?.toString()?.takeIf { it.isNotBlank() }
        val concurrency = (args["concurrency"] as? Number)?.toInt() ?: 1

        val steps = stepMaps.map { (index, step) ->
            val tool = step[MCPConstants.KEY_TOOL]?.toString()?.takeIf { it.isNotBlank() } ?: "unknown"
            BatchExecutor.BatchStep(index = index, id = tool, tool = tool, args = step)
        }

        val executor = BatchExecutor(
            stepRunner = { step -> executeBatchStep(step.index, step.args, currentSessionId) },
            readOnly = { tool -> isReadOnlyBatchTool(tool) },
        )
        val outcome = executor.run(steps, bail, concurrency)

        val results = outcome.steps.map { step ->
            BatchExecutionResult(
                index = step.index,
                ok = step.ok,
                durationMillis = step.durationMs,
                text = step.text,
                error = step.error,
                id = step.id,
                tool = step.tool,
                errorCode = step.errorCode,
                cached = step.cached.takeIf { it },
                pageUrl = step.extras["pageUrl"] as? String,
                pageTitle = step.extras["pageTitle"] as? String,
                snapshot = step.extras["snapshot"] as? String,
                screenshot = step.extras["screenshot"] as? String,
                pdf = step.extras["pdf"] as? String,
            )
        }

        val body = BatchExecutionResponse(
            sessionId = currentSessionId,
            failureCount = outcome.failureCount,
            stoppedOnError = outcome.stoppedOnError,
            results = results,
            cached = outcome.cached,
            cachedSteps = outcome.cachedSteps,
            durationMs = outcome.durationMs,
        )
        return ResponseEntity.ok(textResponse(pulsarObjectMapper().writeValueAsString(body)))
    }

    /** Whether a legacy batch step may run in parallel with its siblings. */
    private fun isReadOnlyBatchTool(tool: String): Boolean {
        val domain = extractDomain(tool)
        val spec = CustomToolRegistry.instance.get(domain)?.getToolSpecs()?.get(tool.removePrefix("${domain}_"))
        val method = spec?.method ?: tool
        return ToolRateLimitPolicy.isReadOnly(method) && spec != null && ToolCachePolicy.ttlMs(spec) != null
    }

    private suspend fun executeBatchStep(
        index: Int,
        step: Map<String, Any?>,
        currentSessionId: String?,
    ): BatchExecutor.BatchStepResult {
        val op = step[MCPConstants.KEY_OP]?.toString()
            ?: throw IllegalArgumentException(MCPConstants.ERROR_MISSING_OP)

        when (op) {
            MCPConstants.OP_OPEN, MCPConstants.OP_CLOSE -> {
                throw IllegalArgumentException(String.format(MCPConstants.ERROR_BATCH_NON_DOM_OP, op))
            }
        }

        return when (op) {
            MCPConstants.OP_TOOL -> handleBatchTool(index, step, currentSessionId)
            MCPConstants.OP_SNAPSHOT -> handleBatchSnapshot(index, step, currentSessionId)
            MCPConstants.OP_SCREENSHOT -> handleBatchScreenshot(index, step, currentSessionId)
            MCPConstants.OP_PDF -> handleBatchPdf(index, step, currentSessionId)
            else -> throw IllegalArgumentException("${MCPConstants.ERROR_UNSUPPORTED_OP}$op")
        }
    }

    private suspend fun handleBatchTool(
        index: Int,
        step: Map<String, Any?>,
        currentSessionId: String?
    ): BatchExecutor.BatchStepResult {
        val sessionId = requireSessionId(currentSessionId)

        step[MCPConstants.KEY_PRE_FOCUS_SELECTOR]?.toString()?.takeIf { it.isNotBlank() }?.let {
            restoreBatchFocus(sessionId, it)
        }
        step[MCPConstants.KEY_PRE_MOUSE_POSITION].toBatchMousePosition()?.let {
            restoreBatchMousePosition(sessionId, it)
        }

        val tool = step[MCPConstants.KEY_TOOL]?.toString()
            ?: throw IllegalArgumentException(MCPConstants.ERROR_MISSING_TOOL)
        val arguments =
            step[MCPConstants.KEY_ARGUMENTS].toAnyMap().orEmpty() + (MCPConstants.KEY_SESSION_ID to sessionId)

        // `batch.step` (BatchExecutor) already logs index/tool/ok/cached/durationMs,
        // so this line exists only for argument context — and it must therefore go
        // through the redacting renderer. The previous `--key=value` interpolation
        // wrote argument bodies into INFO logs, the exact leak requirement 7
        // forbids (cookies, storage state, file paths).
        if (logger.isDebugEnabled) {
            logger.debug(
                "batch.step args index={} tool={} args=[{}]",
                index, tool, ToolInvocationLogger.renderArgs(arguments),
            )
        }

        val text = executeAgentToolText(tool, arguments)

        // Same rule as the single-call envelope ([withRefusalEnvelope]): a leading policy refusal is
        // a failed step even though the executor returned it as a value.
        val permissionCode = permissionRefusalCode(text)
        return if (permissionCode != null) {
            BatchExecutor.BatchStepResult(
                ok = false,
                text = text.ifBlank { null },
                errorCode = ToolErrorCode.PERMISSION_DENIED.wire,
            )
        } else {
            BatchExecutor.BatchStepResult(ok = true, text = text.ifBlank { null })
        }
    }

    private suspend fun handleBatchSnapshot(
        index: Int,
        step: Map<String, Any?>,
        currentSessionId: String?
    ): BatchExecutor.BatchStepResult {
        val sessionId = requireSessionId(currentSessionId)
        val tool = step[MCPConstants.KEY_TOOL]?.toString()
            ?: throw IllegalArgumentException(MCPConstants.ERROR_MISSING_TOOL)
        val arguments =
            step[MCPConstants.KEY_ARGUMENTS].toAnyMap().orEmpty() + (MCPConstants.KEY_SESSION_ID to sessionId)

        val pageUrl = executeAgentToolText(MCPConstants.TOOL_PAGE_URL, mapOf(MCPConstants.KEY_SESSION_ID to sessionId))
        val pageTitle =
            executeAgentToolText(MCPConstants.TOOL_PAGE_TITLE, mapOf(MCPConstants.KEY_SESSION_ID to sessionId))
        val snapshot = executeAgentToolText(tool, arguments)

        return BatchExecutor.BatchStepResult(
            ok = true,
            extras = mapOf("pageUrl" to pageUrl, "pageTitle" to pageTitle, "snapshot" to snapshot),
        )
    }

    private suspend fun handleBatchScreenshot(
        index: Int,
        step: Map<String, Any?>,
        currentSessionId: String?
    ): BatchExecutor.BatchStepResult {
        val sessionId = requireSessionId(currentSessionId)
        val tool = step[MCPConstants.KEY_TOOL]?.toString()
            ?: throw IllegalArgumentException(MCPConstants.ERROR_MISSING_TOOL)
        val arguments =
            step[MCPConstants.KEY_ARGUMENTS].toAnyMap().orEmpty() + (MCPConstants.KEY_SESSION_ID to sessionId)
        val screenshot = executeAgentToolText(tool, arguments)

        return BatchExecutor.BatchStepResult(ok = true, extras = mapOf("screenshot" to screenshot))
    }

    private suspend fun handleBatchPdf(
        index: Int,
        step: Map<String, Any?>,
        currentSessionId: String?
    ): BatchExecutor.BatchStepResult {
        val sessionId = requireSessionId(currentSessionId)
        val tool = step[MCPConstants.KEY_TOOL]?.toString()
            ?: throw IllegalArgumentException(MCPConstants.ERROR_MISSING_TOOL)
        val arguments =
            step[MCPConstants.KEY_ARGUMENTS].toAnyMap().orEmpty() + (MCPConstants.KEY_SESSION_ID to sessionId)
        val pdf = executeAgentToolText(tool, arguments)

        return BatchExecutor.BatchStepResult(ok = true, extras = mapOf("pdf" to pdf))
    }

    // =========================================================================
    // Batch focus / mouse position restoration
    // =========================================================================

    private suspend fun restoreBatchFocus(sessionId: String, selector: String) {
        if (selector.startsWith("backend:")) {
            return
        }

        val focusExpression = buildBatchFocusExpression(selector)

        when (val result = executeAgentToolText(
            MCPConstants.TOOL_BROWSER_EVALUATE,
            mapOf(MCPConstants.KEY_SESSION_ID to sessionId, "expression" to focusExpression),
        ).trim()) {
            "focused" -> return
            "missing" -> throw IllegalArgumentException(
                "Saved active selector '$selector' no longer exists on the page."
            )
            "unfocused" -> throw IllegalArgumentException(
                "Failed to focus saved active selector '$selector' before keyboard command."
            )
            else -> {
                if (result.startsWith("invalid:")) {
                    throw IllegalArgumentException(
                        "Saved active selector '$selector' is not a valid query selector: $result"
                    )
                }
                throw IllegalArgumentException(
                    "Unexpected focus result for saved active selector '$selector': $result"
                )
            }
        }
    }

    private suspend fun restoreBatchMousePosition(sessionId: String, position: BatchMousePosition) {
        executeAgentToolText(
            "browser_mouse_move_xy",
            mapOf(MCPConstants.KEY_SESSION_ID to sessionId, "x" to position.x, "y" to position.y),
        )
    }

    // Dispatch to CustomToolRegistry or AgentToolManager
    // =========================================================================

    /**
     * Unified tool dispatch: tries plugin-registered executors in [CustomToolRegistry]
     * first, then falls back to the per-session agent's [AgentToolManager].
     *
     * Tool name resolution:
     * 1. Normalize via [normalizeFrontendToolCall] (applies frontend aliases)
     * 2. Extract domain from the normalized tool name
     * 3. Look up domain in [CustomToolRegistry.instance]
     * 4. If found → dispatch to the custom executor
     * 5. If not found → dispatch to the session agent's tool manager
     *
     * Special case: `coding_*` tools without a sessionId are dispatched
     * through the [standaloneCodingExecutor] — no browser session required.
     * This enables the `browser4 code <subcommand>` CLI commands that
     * operate on the server's workspace without starting a browser.
     */
    private suspend fun dispatchToToolExecutor(request: MCPToolCallRequest): ResponseEntity<MCPToolCallResponse> {
        val normalizedRequest = normalizeFrontendToolCall(request.tool, request.arguments ?: emptyMap())
        val toolName = normalizedRequest.tool
        val args = normalizeToolArguments(toolName, normalizedRequest.arguments)

        // Extract domain from tool name and try CustomToolRegistry.
        //
        // A registered domain must not shadow a legacy name the dispatcher itself
        // resolves ([LEGACY_TOOL_TARGETS]): `page_url` / `page_title` share their
        // prefix with the registered `page` (formats) domain, so the registry lookup
        // claimed them for an executor that never declared them — answering
        // "Unsupported page method: url" and failing every CLI read of the page URL
        // (`snapshot` first). Those names stay with the built-in agent tools.
        val domain = extractDomain(toolName)
        val customExecutor = CustomToolRegistry.instance.get(domain)
            ?.takeUnless { toolName in LEGACY_TOOL_TARGETS }

        // Reject malformed calls before any dispatch, with the same rules (and
        // codes) the standard MCP server applies.
        validateArguments(toolName, domain, customExecutor, args)?.let { return it }

        // Then spend a token: a malformed call costs nothing, and a throttled call
        // must not reach the browser (that is what makes a retry safe).
        rateLimit(
            toolName = toolName,
            clientToolName = request.tool,
            domain = domain,
            customExecutor = customExecutor,
            sessionId = normalizedRequest.arguments["sessionId"]?.toString(),
        )?.let { return it }

        // A read answered from the cache skips the executor entirely (requirement 10).
        cachedResponse(toolName, domain, customExecutor, args, normalizedRequest)?.let { return it }

        val response = when {
            customExecutor != null -> {
                // Restore sessionId stripped by normalizeToolArguments — custom executors
                // (e.g. webdb_export) may need it.
                val sessionId = normalizedRequest.arguments["sessionId"]
                val execArgs = if (sessionId != null) {
                    args.toMutableMap().also { it["sessionId"] = sessionId }
                } else {
                    args
                }
                dispatchToCustomExecutor(toolName, domain, execArgs, customExecutor, request)
            }

            // Session-independent coding dispatch: when a coding_* tool is called
            // without a sessionId, use the standalone CodingToolExecutor instead
            // of requiring a browser session. This supports the `browser4 code`
            // CLI commands for self-development, plugin/skill scaffolding, and
            // browser JS script writing.
            domain == "coding" && normalizedRequest.arguments["sessionId"]?.toString().isNullOrEmpty() ->
                dispatchToStandaloneCodingTool(toolName, args, request)

            // Fall back to per-session agent tool dispatch
            else -> dispatchToAgentToolExecutor(request)
        }

        cacheResult(toolName, domain, customExecutor, args, normalizedRequest, response)
        return response
    }

    /**
     * Serve a cached read when one is available (requirement 10).
     *
     * Only the tools `ToolCachePolicy` considers idempotent reads are ever cached,
     * so this cannot return a stale answer for a state-changing call.
     */
    private fun cachedResponse(
        toolName: String,
        domain: String,
        customExecutor: ToolExecutor?,
        args: Map<String, Any?>,
        request: NormalizedToolCall,
    ): ResponseEntity<MCPToolCallResponse>? {
        val spec = contractSpec(toolName, domain, customExecutor) ?: return null
        val sessionId = request.arguments["sessionId"]?.toString()
        val cached = toolResultCache.get(spec, sessionId, args, cacheBypassRequested(request)) ?: return null

        ToolInvocationLogger.logCacheHit(request.tool, cached.ageMs)
        return ResponseEntity.ok(
            textResponse(cached.text).copy(cached = true, cacheAgeMs = cached.ageMs)
        )
    }

    /**
     * Feed the result cache, and invalidate it when the call may have changed state.
     *
     * Called for every dispatched call, successful or not: the cache itself decides
     * whether the call was a reusable read or a state change.
     */
    private fun cacheResult(
        toolName: String,
        domain: String,
        customExecutor: ToolExecutor?,
        args: Map<String, Any?>,
        request: NormalizedToolCall,
        response: ResponseEntity<MCPToolCallResponse>,
    ) {
        if (!toolResultCache.enabled) return
        val spec = contractSpec(toolName, domain, customExecutor) ?: return

        val body = response.body
        val success = body?.isError != true
        val text = body?.content?.firstOrNull()?.text.orEmpty()
        val sessionId = request.arguments["sessionId"]?.toString()

        toolResultCache.put(spec, sessionId, args, text, success, cacheBypassRequested(request))
    }

    /**
     * Whether the client asked this call to skip the result cache (`cache: false`).
     *
     * Read from the raw arguments: the flag is stripped by
     * [normalizeToolArguments] before dispatch, so an executor never sees it.
     */
    private fun cacheBypassRequested(request: NormalizedToolCall): Boolean =
        when (val flag = request.arguments[CACHE_FLAG]) {
            null -> false
            is Boolean -> !flag
            else -> flag.toString().equals("false", ignoreCase = true)
        }

    /**
     * Dispatch a coding_* tool call through the standalone [CodingToolExecutor]
     * — no browser session required.
     *
     * This enables the `browser4 code <subcommand>` CLI commands that operate
     * on the server's workspace for self-development, plugin/skill scaffolding,
     * and browser JS script writing.
     */
    private suspend fun dispatchToStandaloneCodingTool(
        toolName: String,
        args: Map<String, Any?>,
        request: MCPToolCallRequest,
    ): ResponseEntity<MCPToolCallResponse> {
        val domain = "coding"
        // Derive method name: "coding_mvnBuild" → "mvnBuild"; the dotted
        // agent-prompt form "coding.mvnBuild" is accepted too.
        val rawMethod = when {
            toolName.startsWith("${domain}_") -> toolName.substring(domain.length + 1)
            toolName.startsWith("${domain}.") -> toolName.substring(domain.length + 1)
            else -> toolName
        }
        // Reverse-match through the executor's tool specs to resolve
        // snake_case tool names back to camelCase method names.
        val method = standaloneCodingExecutor.getToolSpecs().keys.firstOrNull { specMethod ->
            toMcpToolName(domain, specMethod) == toolName
        } ?: rawMethod

        return try {
            val toolCall = ToolCall(domain, method, args.toMutableMap())
            val result = standaloneCodingExecutor.callFunctionOn(toolCall, standaloneCodingTarget)
            val evaluate = result
            val exception = evaluate.exception
            if (exception != null) {
                // Classify from the failure, not from the composed text: the help
                // block appended below carries parameter names like `waitTimeout`,
                // and letting prose decide the code turned a stale-ref lookup miss
                // into a retryable TIMEOUT (see ToolErrorMapper.isTargetMiss).
                ResponseEntity.ok(errorResponse(buildErrorMessage(toolName, exception), exception.cause))
            } else {
                val text = ToolResultTextRenderer.render(evaluate)

                val requestArgs = request.arguments ?: emptyMap()
                val (paginatedText, pagination) = paginateIfRequested(text, requestArgs)
                ResponseEntity.ok(agentResultResponse(request.tool, paginatedText, pagination))
            }
        } catch (e: Exception) {
            logger.warn("Standalone coding tool failed | tool={} | method={} | {}", toolName, method, e.message)
            ResponseEntity.ok(errorResponse("$toolName failed: ${e.message}"))
        }
    }

    /**
     * Extract the domain from an MCP tool name.
     *
     * Tool names follow the `domain_method` convention (e.g. `crawl_submit` →
     * `crawl`).  Compound domains that themselves contain underscores (e.g.
     * `html_snapshot_capture` → domain `html_snapshot`, method `capture`) are
     * resolved by checking the tool name prefix against every domain registered
     * in [CustomToolRegistry].
     *
     * When no registered domain matches, falls back to splitting on the first
     * `_` for backward compatibility with legacy names like `go_back` (domain
     * `go`, method `back`).  For names without `_`, the entire name is the
     * domain.
     */
    internal fun extractDomain(toolName: String): String {
        // 1) Check registered CustomToolRegistry domains first — these may
        //    contain underscores (e.g. "html_snapshot").  Pick the longest
        //    matching prefix so "html_snapshot" beats "html" when both are
        //    hypothetically registered. Both `domain_method` (MCP convention)
        //    and `domain.method` (agent prompt convention) are accepted.
        val knownDomains = CustomToolRegistry.instance.getAllDomains()
        val matchingDomain = knownDomains
            .filter { toolName.startsWith("${it}_") || toolName.startsWith("${it}.") || toolName == it }
            .maxByOrNull { it.length }
        if (matchingDomain != null) {
            return matchingDomain
        }

        // 2) Fall back to legacy first-underscore splitting.
        val underscoreIndex = toolName.indexOf('_')
        return if (underscoreIndex > 0) toolName.substring(0, underscoreIndex) else toolName
    }

    /**
     * The spec a call is judged against, when one can be resolved.
     *
     * A registered (plugin/business) executor wins; otherwise the spec of a live
     * session is used. Never opens a session: validating a request must not have
     * side effects.
     */
    private fun contractSpec(toolName: String, domain: String, customExecutor: ToolExecutor?): ToolSpec? =
        customExecutor?.getToolSpecs()?.get(methodNameOf(toolName, domain, customExecutor))
            ?: liveSpecOf(toolName)

    /**
     * The rate-limit verdict for one call, or `null` when it may proceed.
     *
     * Unlike validation this never skips: when no spec can be resolved (no session
     * yet), the tool name still determines the domain and method, so a stampede is
     * throttled from the very first call. In `shadow` mode the limiter only
     * reports; `error` rejects with `RATE_LIMITED` and `retryAfterMs`.
     *
     * @param toolName canonical tool name, used to find the limit
     * @param clientToolName the name the client sent (`browser_click`), used for
     *   logs and metrics so this channel's counters join with its call counters
     */
    private fun rateLimit(
        toolName: String,
        clientToolName: String,
        domain: String,
        customExecutor: ToolExecutor?,
        sessionId: String?,
    ): ResponseEntity<MCPToolCallResponse>? {
        val spec = contractSpec(toolName, domain, customExecutor) ?: ToolSpec(
            domain = domain,
            method = toolName.removePrefix("${domain}_").removePrefix("$domain."),
        )

        val decision = toolRateLimiter.acquire(spec, sessionId)
        if (!decision.throttled) return null

        toolRateLimiter.report(clientToolName, decision)
        if (!decision.enforced) return null

        return ResponseEntity.ok(
            errorResponse(decision.rejectionMessage(clientToolName), ToolErrorCode.RATE_LIMITED)
                .copy(retryAfterMs = decision.retryAfterMs)
        )
    }

    /**
     * Reject a call that violates its own published schema.
     *
     * The rules and the resulting codes are the ones the standard MCP server
     * applies ([ToolSpecValidator]), so `/mcp/call-tool` and `POST /mcp` answer
     * the same way for the same bad input. `sessionId` is a transport-level
     * argument here and is never treated as unknown.
     *
     * Built-in domains (`tab`, `system`, …) are handled by
     * [ToolSpecValidator.BuiltInPolicy], `error` by default: the standard MCP
     * server has always enforced this same catalog, so a violation here is the
     * verdict `/mcp/call-tool` already gave. `-Dmcp.validateBuiltinArgs=shadow`
     * downgrades it to log-and-count (useful to observe a mismatch before fixing
     * it) and `off` skips built-in validation. Explicitly registered
     * (plugin/business) executors are enforced like before.
     *
     * @return the error response to return, or `null` when the call is valid
     */
    private fun validateArguments(
        toolName: String,
        domain: String,
        customExecutor: ToolExecutor?,
        args: Map<String, Any?>,
    ): ResponseEntity<MCPToolCallResponse>? {
        if (!ToolSpecValidator.validationEnabled()) return null

        val customSpec = customExecutor?.getToolSpecs()?.get(methodNameOf(toolName, domain, customExecutor))
        val policy = ToolSpecValidator.builtInPolicy()
        val builtInSpec = if (customSpec == null && policy != ToolSpecValidator.BuiltInPolicy.OFF) {
            liveSpecOf(toolName)
        } else {
            null
        }
        val spec = customSpec ?: builtInSpec ?: return null
        val violations = validator.validate(spec, args)
        if (violations.isEmpty()) return null

        if (customSpec == null && policy == ToolSpecValidator.BuiltInPolicy.SHADOW) {
            reportShadowViolations(toolName, spec, args, violations)
            return null
        }
        return ResponseEntity.ok(
            errorResponse(violations.joinToString("; ") { it.message }, violations.first().code)
        )
    }

    /**
     * The spec of a built-in tool, resolved from the sessions this server already
     * has.
     *
     * Deliberately side-effect free: it never opens a session just to validate a
     * request, so the first call of a session can only be validated when another
     * live session already advertises the same tool (in practice the CLI opens a
     * session before driving tools, so real traffic is covered).
     */
    private fun liveSpecOf(toolName: String): ToolSpec? {
        sessionManager.getAllSessions().forEach { session ->
            val agent = session.agenticSession.companionAgent as? BasicBrowserAgent ?: return@forEach
            agent.agentToolManager.getAllToolSpecs().forEach { (specDomain, methods) ->
                methods.forEach { (method, spec) ->
                    if (toMcpToolName(specDomain, method) == toolName) return spec
                }
            }
        }
        return null
    }

    /** Log and count a shadow violation without changing the call's outcome. */
    private fun reportShadowViolations(
        toolName: String,
        spec: ToolSpec,
        args: Map<String, Any?>,
        violations: List<ToolSpecValidator.Violation>,
    ) {
        violations.forEach { ToolMetrics.recordShadowViolation(toolName, it.code.wire) }
        logger.warn(
            "mcp.validation.shadow channel={} tool={} spec={} codes={} args={} details={}",
            CHANNEL, toolName, spec.expression,
            violations.joinToString(",") { it.code.wire },
            ToolInvocationLogger.renderArgs(args),
            violations.joinToString("; ") { it.message },
        )
    }

    /** The executor's native method name for an advertised tool name. */
    private fun methodNameOf(
        toolName: String,
        domain: String,
        executor: ToolExecutor,
    ): String {
        executor.getToolSpecs().keys.firstOrNull { toMcpToolName(domain, it) == toolName }?.let { return it }
        return when {
            toolName.startsWith("${domain}_") -> toolName.substring(domain.length + 1)
            toolName.startsWith("${domain}.") -> toolName.substring(domain.length + 1)
            else -> toolName
        }
    }

    /**
     * Dispatch a tool call to a custom executor registered in [CustomToolRegistry].
     *
     * Converts the MCP tool name to a method name (the part after the domain prefix),
     * invokes the executor, and formats the result as an MCP response.
     */
    private suspend fun dispatchToCustomExecutor(
        toolName: String,
        domain: String,
        args: Map<String, Any?>,
        executor: ToolExecutor,
        request: MCPToolCallRequest,
    ): ResponseEntity<MCPToolCallResponse> {
        // Derive method name from tool name: "pptx_generate" → "generate".
        // Both `domain_method` (MCP convention) and `domain.method` (agent
        // prompt convention) are accepted here.
        // The raw substring is snake_case (e.g. "detect_videos"); resolve it
        // back to the executor's native camelCase method name (e.g. "detectVideos")
        // by reverse-matching through the executor's registered tool specs.
        val rawMethod = when {
            toolName.startsWith("${domain}_") -> toolName.substring(domain.length + 1)
            toolName.startsWith("${domain}.") -> toolName.substring(domain.length + 1)
            else -> toolName
        }
        val method = executor.getToolSpecs().keys.firstOrNull { specMethod ->
            toMcpToolName(domain, specMethod) == toolName
        } ?: rawMethod

        // Resolve the receiver through the same helper the standard MCP server
        // uses (see CustomToolTargets): page-bound executors get the addressed
        // session's driver, html_snapshot/webdb get the ManagedSession, and
        // service-backed executors get the collaborating Spring bean.
        val sessionId = args["sessionId"]?.toString()
            ?: request.arguments?.get("sessionId")?.toString()
        val receiver: Any = customToolTargets.resolve(executor, sessionId) ?: Any()

        return try {
            val result = executor.callFunctionOn(ToolCall(domain, method, args.toMutableMap()), receiver)
            val evaluate = result
            val exception = evaluate.exception
            if (exception != null) {
                ResponseEntity.ok(errorResponse(buildErrorMessage(toolName, exception), exception.cause))
            } else {
                val text = ToolResultTextRenderer.render(evaluate)

                val requestArgs = request.arguments ?: emptyMap()
                val (paginatedText, pagination) = paginateIfRequested(text, requestArgs)
                ResponseEntity.ok(agentResultResponse(request.tool, paginatedText, pagination))
            }
        } catch (e: Exception) {
            logger.warn("Custom executor failed | tool={} | domain={} | {}", toolName, domain, e.message)
            // Classify from the exception: the wrapping text below is what the caller reads,
            // but the code has to come from the failure, or a layer that knew it was, say,
            // TARGET_UNAVAILABLE reports as INTERNAL.
            ResponseEntity.ok(errorResponse("$toolName failed: ${e.message}", e))
        }
    }

    private suspend fun executeAgentToolText(toolName: String, args: Map<String, Any?>): String {
        val sessionId = requireSessionId(args)
        val managed = sessionManager.getOrRecoverSession(sessionId)
            ?: throw IllegalArgumentException("${MCPConstants.ERROR_SESSION_NOT_FOUND}$sessionId")

        val agent = managed.agenticSession.companionAgent as? BasicBrowserAgent
            ?: throw IllegalStateException("Session agent does not support tools")

        return executeAgentToolText(agent, toolName, args)
    }

    private suspend fun executeAgentToolText(
        agent: BasicBrowserAgent,
        toolName: String,
        args: Map<String, Any?>,
    ): String {
        val normalizedRequest = normalizeFrontendToolCall(toolName, args)
        val normalizedTool = normalizedRequest.tool
        val normalizedArgs = normalizeToolArguments(normalizedTool, normalizedRequest.arguments)
        val toolCall = resolveMcpToolCall(normalizedTool, normalizedArgs, agent)
            ?: throw IllegalArgumentException("Unknown tool: $toolName")

        val result = agent.agentToolManager.execute(toolCall)

        val evaluate = result.evaluate
        evaluate.exception?.let { exception ->
            val rawMessage = exception.message ?: ""
            val mapped = isMissingPageHelperError(rawMessage)
            // Same mapping as [buildErrorMessage]: a raw JS ReferenceError on the
            // missing page helper is replaced with an actionable message.
            val message = if (mapped) missingPageHelperErrorMessage() else rawMessage
            val errorMsg = buildString {
                append("$toolName failed: $message")
                val causeMsg = exception.cause?.message
                // The cause chain is only informative when it says something the
                // headline does not; never re-leak the raw helper ReferenceError
                // that [mapped] just replaced.
                if (!mapped && causeMsg != null && causeMsg != rawMessage) {
                    append(" ($causeMsg)")
                }
            }
            throw IllegalArgumentException(errorMsg)
        }
        // JS null renders as the literal "null"; JS undefined and Kotlin Unit
        // render as an empty string (shared with the standard MCP server).
        return ToolResultTextRenderer.render(evaluate)
    }

    private fun Any?.toAnyMap(): Map<String, Any?>? {
        if (this !is Map<*, *>) {
            return null
        }
        return this.entries.associate { (key, value) -> key.toString() to value }
    }

    /**
     * Resolve the spec of an advertised tool name and build its result response.
     *
     * Tool names are looked up in the plugin/business registry first (those are
     * the task-submitting domains), then across the live sessions' agent specs.
     */
    private fun agentResultResponse(
        toolName: String,
        text: String,
        pagination: PaginationMeta?,
    ): MCPToolCallResponse = resultResponse(resolveSpec(toolName), text, pagination)

    private fun resolveSpec(toolName: String): ToolSpec? {
        val domain = extractDomain(toolName)
        CustomToolRegistry.instance.get(domain)?.let { executor ->
            val specs = executor.getToolSpecs()
            specs.keys.firstOrNull { toMcpToolName(domain, it) == toolName }?.let { return specs[it] }
        }

        sessionManager.getAllSessions().forEach { session ->
            val agent = session.agenticSession.companionAgent as? BasicBrowserAgent ?: return@forEach
            agent.agentToolManager.getAllToolSpecs().forEach { (specDomain, methods) ->
                methods.forEach { (method, spec) ->
                    if (toMcpToolName(specDomain, method) == toolName) return spec
                }
            }
        }
        return null
    }

    /**
     * Successful result: the text plus, when the tool declares one, its typed form.
     *
     * The typed form is the shared task envelope for a submit tool (so a generic
     * client learns which tool polls it) or the JSON the tool already returns —
     * the same `structuredContent` the standard MCP server sends. When the spec
     * declares an `outputSchema`, the result is validated against it: violations
     * are logged and counted ([ToolResultValidator]) but never fail the call here,
     * because the payload was already produced.
     */
    private fun resultResponse(
        spec: ToolSpec?,
        text: String,
        pagination: PaginationMeta? = null,
    ): MCPToolCallResponse {
        if (spec != null) {
            val node = when {
                spec.task != null && ToolResultValidator.isBareTaskId(text) ->
                    ToolResultValidator.taskEnvelope(text.trim(), spec.task!!)
                else -> ToolResultValidator.parse(text)
            }
            if (node != null) {
                ToolResultValidator.report(spec, ToolResultValidator.validate(spec, node))
            }
        }

        return MCPToolCallResponse(
            content = listOf(MCPContent(text = text)),
            structuredContent = structuredContentOf(spec, text),
            pagination = pagination,
        )
    }

    /**
     * Jackson-shaped view of the typed result, for the REST payload.
     *
     * The task envelope comes from [ToolResultValidator.taskEnvelope] — the same
     * builder the standard server uses. Hand-rolling it here meant the two channels
     * disagreed on what a submit call returns (this one omitted `cancelTool`), which
     * is exactly the kind of drift the shared contract is supposed to prevent.
     */
    private fun structuredContentOf(spec: ToolSpec?, text: String): Map<String, Any?>? {
        spec?.task?.let { policy ->
            if (ToolResultValidator.isBareTaskId(text)) {
                // Round-trip through Jackson so numbers stay numbers (`pollAfterMs`
                // is an integer in the envelope schema, not the string "1000").
                val envelope = ToolResultValidator.taskEnvelope(text.trim(), policy)
                return runCatching {
                    pulsarObjectMapper().readValue(envelope.toString(), Map::class.java) as Map<String, Any?>
                }.getOrNull()
            }
        }
        val node = ToolResultValidator.parse(text) ?: return null
        return runCatching {
            pulsarObjectMapper().readValue(node.toString(), Map::class.java) as Map<String, Any?>
        }.getOrNull()
    }

    private fun Any?.toBatchMousePosition(): BatchMousePosition? {
        val map = this.toAnyMap() ?: return null
        val x = (map["x"] as? Number)?.toDouble() ?: return null
        val y = (map["y"] as? Number)?.toDouble() ?: return null
        return BatchMousePosition(x, y)
    }

    /**
     * Dispatch a tool call to the session's [AgentToolManager].
     *
     * This is the existing path for per-session browser/tab/system tools.
     */
    private suspend fun dispatchToAgentToolExecutor(request: MCPToolCallRequest): ResponseEntity<MCPToolCallResponse> {
        val normalizedRequest = normalizeFrontendToolCall(request.tool, request.arguments ?: emptyMap())
        val sessionId = requireSessionId(normalizedRequest.arguments)
        val managed = sessionManager.getOrRecoverSession(sessionId)
            ?: return ResponseEntity.ok(errorResponse("Session not found: $sessionId"))

        // Fail loud when an externally CDP-attached browser has died: getSession
        // does not run health resolution, so without this gate the stale driver
        // would return cached data (last URL from currentUrl, null from evaluate)
        // with exit status 0. The failure carries its own code — "the browser is
        // gone" and "only the tab this session drove is gone" need different
        // reactions from a script, and wording must not decide the status.
        sessionManager.cdpAttachedSessionUnavailable(managed)?.let {
            return ResponseEntity.ok(errorResponse(it.message, it.code))
        }

        val agent = managed.agenticSession.companionAgent as? BasicBrowserAgent
            ?: return ResponseEntity.ok(errorResponse("Session agent does not support tools"))

        val toolName = normalizedRequest.tool
        val args = normalizeToolArguments(toolName, normalizedRequest.arguments)

        // Find the matching tool in AgentToolManager
        val toolCall = resolveMcpToolCall(toolName, args, agent)
            ?: return ResponseEntity.ok(errorResponse("Unknown tool: ${request.tool}"))

        // The tool layer guards page-state reads and the eval family against a
        // pending native dialog (BrowserTabToolExecutor.DIALOG_GUARDED_ACTIONS),
        // but the session-scoped tab/frame handlers run CDP on the same blocked
        // page and were left out: `tab-list` hung for the whole client timeout
        // and then surfaced a network-timeout error. Check before dispatching so
        // the failure is immediate and names the dialog instead.
        if (dialogGuardedSessionTools.contains(toolCall.domain to toolCall.method)) {
            pendingDialogMessage(managed)?.let { message ->
                return ResponseEntity.ok(errorResponse(message, ToolErrorCode.DIALOG_PENDING))
            }
        }

        return try {
            val result = agent.agentToolManager.execute(toolCall)
            val evaluate = result.evaluate
            val exception = evaluate.exception
            if (exception != null) {
                // Same as the other dispatchers: the code comes from the
                // throwable, never from the composed text (which includes the
                // appended tool description).
                ResponseEntity.ok(errorResponse(buildErrorMessage(request.tool, exception), exception.cause))
            } else {
                // Rendered by the shared renderer so the standard MCP server (8088)
                // and this dispatcher return identical text for the same tool call.
                val text = ToolResultTextRenderer.render(evaluate)

                // Server-side pagination: when page/page-size are present, paginate
                // the result text to reduce network traffic for large snapshots.
                val requestArgs = request.arguments ?: emptyMap()
                val (paginatedText, pagination) = paginateIfRequested(text, requestArgs)
                ResponseEntity.ok(agentResultResponse(request.tool, paginatedText, pagination))
            }
        } catch (e: Exception) {
            // The cause chain, not just the outermost message: the driver wraps a real
            // failure in a phase-named wrapper (`WebDriverException("createDevTools", cause)`),
            // and logging only `e.message` erased the reason from both the log and the CLI
            // ("createDevTools" told the model nothing about why the browser was unusable).
            val chain = exceptionChainMessage(e).ifBlank { e.brief() }
            logger.warn(
                "MCP tool execution failed | tool={} | normalizedTool={} | {}",
                request.tool,
                toolName,
                chain
            )
            ResponseEntity.ok(errorResponse("${request.tool} failed: $chain"))
        }
    }

    /**
     * Resolve a tool call from a tool name and arguments, using explicit mappings for legacy/special names
     * */
    private fun resolveMcpToolCall(toolName: String, args: Map<String, Any?>, agent: BasicBrowserAgent): ToolCall? {
        val args1 = args.toMutableMap()

        // 1. Explicit mapping for legacy/special names.
        // Also includes essential tools whose specs are normally auto-generated from
        // @MCP-annotated WebDriver methods — the explicit entries ensure they resolve
        // even when ToolSpecGenerator cannot read WebDriver.kt from the classpath
        // (e.g. running from a JAR in CI). The same table keeps a custom domain from
        // claiming these names in [dispatchToToolExecutor].
        LEGACY_TOOL_TARGETS[toolName]?.let { (legacyDomain, method) ->
            return ToolCall(legacyDomain, method, args1)
        }

        // 2. Generic mapping
        val specs = agent.agentToolManager.getAllToolSpecs()
        for ((domain, methods) in specs) {
            for ((method, _) in methods) {
                val mcpName = toMcpToolName(domain, method)
                if (mcpName == toolName) {
                    return ToolCall(domain, method, args1)
                }
            }
        }

        return null
    }

    private fun collectAdvertisedToolNames(toolSpecs: Map<String, Map<String, ToolSpec>>): Set<String> {
        val tools = linkedSetOf<String>()

        for ((domain, methods) in toolSpecs) {
            for (method in methods.keys) {
                tools.add(toMcpToolName(domain, method))
            }
        }

        val tabMethods = toolSpecs["tab"].orEmpty().keys
        val tabMcpNames = tabMethods.map { toMcpToolName("tab", it) }.toSet()
        val browserMethods = toolSpecs["browser"].orEmpty().keys

        val legacyTabMappings = mapOf(
            "keyDown" to "keydown",
            "keyUp" to "keyup",
            "mouseMove" to "mousemove",
            "mouseDown" to "mousedown",
            "mouseUp" to "mouseup",
            "mouseWheel" to "mousewheel",
        )
        legacyTabMappings.forEach { (method, advertisedName) ->
            if (method in tabMethods) {
                tools.add(advertisedName)
            }
        }

        if ("title" in tabMethods) {
            tools.add("page_title")
        }
        if ("currentUrl" in tabMethods) {
            tools.add("page_url")
        }

        val browserTabAliases = mapOf(
            "switchTab" to listOf("switch_tab", "tab_select"),
            "newTab" to listOf("tab_new"),
            "closeTab" to listOf("close_tab", "tab_close"),
            "listTabs" to listOf("tab_list"),
        )
        browserTabAliases.forEach { (method, aliases) ->
            if (method in browserMethods) {
                tools.addAll(aliases)
            }
        }

        FRONTEND_TOOL_NAME_ALIASES.forEach { (frontendTool, internalTool) ->
            if (internalTool in tools) {
                tools.add(frontendTool)
            }
        }

        if ("click" in tabMcpNames || "dblclick" in tabMcpNames) {
            tools.add("browser_click")
        }
        if ("dialog_accept" in tabMcpNames || "dialog_dismiss" in tabMcpNames) {
            tools.add("browser_handle_dialog")
        }
        if (browserMethods.any { it in browserTabAliases.keys }) {
            tools.add("browser_tabs")
        }

        return tools
    }

    /**
     * Convert domain+method to snake_case MCP tool name.
     *
     * Delegates to [McpToolNames] so the private dispatcher and the standard MCP
     * server cannot drift apart on spelling.
     */
    internal fun toMcpToolName(domain: String, method: String): String =
        McpToolNames.toMcpToolName(domain, method)

    /**
     * Convert snake_case back to camelCase.
     * Inverse of the snake_case portion of [toMcpToolName].
     *
     * Examples: "detect_videos" → "detectVideos", "generate" → "generate",
     * "get_info" → "getInfo", "html_snapshot_capture" → "htmlSnapshotCapture".
     *
     * This is needed in [dispatchToCustomExecutor] because the MCP tool name
     * is snake_cased (e.g. "media_detect_videos") but custom executors like
     * [MediaToolExecutor] match on the original camelCase method name
     * ("detectVideos").
     */
    internal fun snakeToCamelCase(snake: String): String {
        if (!snake.contains('_')) return snake
        return snake.split('_').mapIndexed { index, part ->
            if (index == 0) part else part.replaceFirstChar { it.uppercase() }
        }.joinToString("")
    }

    private fun normalizeFrontendToolCall(toolName: String, args: Map<String, Any?>): NormalizedToolCall {
        if (toolName == "browser_tabs") {
            val action = args["action"]?.toString()
            val resolvedTool = when (action) {
                "list" -> "tab_list"
                "new" -> "tab_new"
                "close" -> "tab_close"
                "select" -> "tab_select"
                else -> toolName
            }
            return NormalizedToolCall(
                tool = resolvedTool,
                arguments = args.toMutableMap().apply { remove("action") }
            )
        }

        if (toolName == "browser_handle_dialog") {
            val accept = args["accept"].toBooleanValue()
            return NormalizedToolCall(
                tool = if (accept == false) "dialog_dismiss" else "dialog_accept",
                arguments = args.toMutableMap().apply { remove("accept") }
            )
        }

        if (toolName == "browser_click") {
            val doubleClick = args["doubleClick"].toBooleanValue()
            return NormalizedToolCall(
                tool = if (doubleClick == true) "dblclick" else "click",
                arguments = args.toMutableMap().apply { remove("doubleClick") }
            )
        }

        return NormalizedToolCall(
            tool = FRONTEND_TOOL_NAME_ALIASES[toolName] ?: toolName,
            arguments = args
        )
    }

    /**
     * Normalise the arguments of a call and drop the ones the transport owns.
     *
     * `cache` is a client→server control flag (like `sessionId`), not a tool
     * argument: leaving it in made executors with a strict `validateArgs` reject the
     * call as an "extraneous parameter", so the documented escape hatch broke the
     * very call it was meant to refresh.
     */
    private fun normalizeToolArguments(toolName: String, args: Map<String, Any?>): Map<String, Any?> =
        ArgumentNormalizerFactory.normalize(toolName, args).filterKeys { it !in CONTROL_ARGS }

    // =========================================================================
    // Helpers
    // =========================================================================

    private fun requireSessionId(request: MCPToolCallRequest): String {
        return request.arguments?.get("sessionId")?.toString()
            ?: throw IllegalArgumentException("Missing required parameter: sessionId")
    }

    private fun requireSessionId(arguments: Map<String, Any?>): String {
        return arguments[MCPConstants.KEY_SESSION_ID]?.toString()
            ?: throw IllegalArgumentException("Missing required parameter: ${MCPConstants.KEY_SESSION_ID}")
    }

    private fun textResponse(text: String): MCPToolCallResponse =
        MCPToolCallResponse(content = listOf(MCPContent(text = text)))

    /**
     * A successful response whose text stays stable for existing clients while
     * the same facts travel in `structuredContent` for clients that branch on
     * them (see [closeReportPayload]).
     */
    private fun textResponse(text: String, structuredContent: Map<String, Any?>): MCPToolCallResponse =
        MCPToolCallResponse(content = listOf(MCPContent(text = text)), structuredContent = structuredContent)

    private fun textResponse(text: String, pagination: PaginationMeta?): MCPToolCallResponse =
        MCPToolCallResponse(content = listOf(MCPContent(text = text)), pagination = pagination)

    /**
     * Turn a policy refusal that arrived as a *successful* tool result into a failed envelope.
     *
     * `PermissionAudit.denied()` returns the refusal as a string and never throws — deliberately,
     * because a refused step must not fail the agent loop. At the transport layer that made a
     * refusal indistinguishable from a success: `tool call coding_write --json '…outside…'
     * --fail-on-error` printed `Error: PERMISSION_DENIED | code=PATH_DENIED …` and still exited `0`
     * (issue `20261120-0145`, measured 2026-11-20).
     *
     * The text is kept **byte for byte** (the model and every existing client read it), and the
     * envelope gains the machine-readable half:
     *
     * - `isError = true`, so `--fail-on-error` and any `isError`-branching client see the failure;
     * - `errorCode = PERMISSION_DENIED` (a [ToolErrorCode]), so metrics/logs/status classify it;
     * - `structuredContent.permissionCode = <PATH_DENIED | PROTECTED_PATH | SANDBOX_DENIED | …>`,
     *   the specific reason, for callers that want the rails-level attribution.
     *
     * Only a *leading* refusal counts: `coding.permissions` legitimately mentions `PERMISSION_DENIED`
     * while describing what it refuses, and `memory.read` can return JSON that quotes an older
     * refusal.
     */
    private fun withRefusalEnvelope(response: ResponseEntity<MCPToolCallResponse>): ResponseEntity<MCPToolCallResponse> {
        val body = response.body ?: return response
        if (body.isError) return response
        val permissionCode = permissionRefusalCode(body.content.firstOrNull()?.text) ?: return response
        return ResponseEntity.ok(
            body.copy(
                isError = true,
                errorCode = ToolErrorCode.PERMISSION_DENIED.wire,
                structuredContent = (body.structuredContent ?: emptyMap()) +
                    ("permissionCode" to permissionCode),
            )
        )
    }

    /**
     * Build an error response carrying a stable code.
     *
     * The code is derived from the message (see [ToolErrorMapper]) so every
     * existing failure path gains one without being rewritten, appears in the
     * text after the `ERROR:` prefix for backward compatibility, and travels in
     * the `errorCode` field for clients that branch on it.
     */
    private fun errorResponse(
        message: String,
        code: ToolErrorCode = ToolErrorMapper.classifyMessage(message),
    ): MCPToolCallResponse = MCPToolCallResponse(
        content = listOf(MCPContent(text = "ERROR: [${code.wire}] $message")),
        isError = true,
        errorCode = code.wire,
    )

    /**
     * The same response, classified from the failure instead of from its rendered text.
     *
     * A throwable is the better input: [ToolErrorMapper.classify] checks types first (a
     * `TimeoutException` is a timeout whatever its wording) and falls back to the very same
     * message patterns. Classifying the text alone loses everything the type knew — which
     * is how a failure that reported itself as `TARGET_UNAVAILABLE` came back to the client
     * as `INTERNAL`: the wrapper's prose carried no pattern the mapper could match, while
     * the exception it wrapped was explicit about its code.
     *
     * The message stays authoritative when the failure is unclassifiable, because the code
     * and the text are read by the same caller and must not disagree.
     */
    internal fun errorResponse(message: String, error: Throwable?): MCPToolCallResponse =
        errorResponse(
            message,
            error?.let { ToolErrorMapper.classify(it) }
                ?.takeIf { it != ToolErrorCode.INTERNAL }
                ?: ToolErrorMapper.classifyMessage(message),
        )

    /**
     * Build an error message for a tool call failure, enriching it with
     * contextual tips when the error matches known patterns (e.g. "not focusable").
     */
    private fun buildErrorMessage(toolName: String, exception: TcException): String {
        val rawMessage = exception.message ?: "unknown error"

        // Map the raw JS ReferenceError on the missing page helper
        // (__pulsar_utils__ — a session whose tab predates the backend process,
        // or a tab that never received the injected runtime) to an actionable
        // message instead of leaking the internal JS stack.
        val mapped = if (isMissingPageHelperError(rawMessage)) missingPageHelperErrorMessage() else rawMessage
        val message = toCliHints(mapped)
        val sb = StringBuilder("$toolName failed: $message")

        // Contextual tips for known error patterns
        if (message.contains("not focusable", ignoreCase = true)) {
            sb.append(" Tip: Use 'click <ref>' first to focus the element")
        }

        // Explicit help from the tool executor.  The static tool description /
        // signature attached by AbstractToolExecutor is only useful for usage
        // errors (missing/unknown parameters); on runtime errors it reads like
        // a debug dump, so reserve it for usage errors.  A target lookup miss is
        // a runtime error even when the executor signalled it as a bad-argument
        // type — the call's shape was valid, the page simply lacked the target.
        if (isUsageError(exception.cause, rawMessage) && !exception.help.isNullOrBlank()) {
            sb.append(" help: ${exception.help}")
        }

        return sb.toString()
    }

    /**
     * Translate API-facing recovery hints into the commands the caller can
     * actually run.
     *
     * The frame-scope messages are composed in the driver, which knows the MCP
     * method names (`frameList()`, `frameMain()`) but not the client's command
     * surface: a user reading "List the page frames with `frameList()`" has no
     * such command to run. Backticked and bare forms are both handled, so the
     * translation cannot produce doubled backticks.
     */
    private fun toCliHints(message: String): String = message
        .replace("`frameList()`", "`frames`")
        .replace("frameList()", "`frames`")
        .replace("`frameMain()`", "`frame main`")
        .replace("frameMain()", "`frame main`")

    /**
     * Stamp the call with an id, returned to the caller as `X-Request-Id` and used
     * for both log lines and the metrics labels — the same id scheme as the
     * standard MCP server, so one grep follows a call across channels.
     */
    private fun addRequestId(response: HttpServletResponse): String {
        val requestId = ToolInvocationLogger.newRequestId(CHANNEL)
        response.addHeader("X-Request-Id", requestId)
        return requestId
    }
}

// =========================================================================
// Tool error formatting helpers
// =========================================================================

/**
 * Build a chain of exception messages from [e] through all its causes,
 * joined by " ← ".
 *
 * The driver reports several failures as a **phase name only** — e.g.
 * `WebDriverException("createDevTools", cause)` — so rendering `e.message` alone
 * tells the model and the operator nothing about why the browser was unusable
 * (2026-10-28: every navigation failed with the bare word `createDevTools`
 * while Chrome itself was healthy). Keeping the causes answers "what actually
 * broke" without a debugger.
 */
internal fun exceptionChainMessage(e: Throwable): String {
    val messages = LinkedHashSet<String>()
    var current: Throwable? = e
    while (current != null) {
        current.message?.let { messages.add(it) }
        current = current.cause
    }
    return messages.joinToString(" ← ")
}

/**
 * True when [message] is the raw JS ReferenceError raised by code that
 * dereferences the Browser4 page helper (__pulsar_utils__).
 *
 * The helper is injected into a tab when the backend navigates it; sessions
 * whose tab predates the backend process (dev restarts, daemon restarts) or
 * tabs that never received the runtime (tab-new targets) dereference it and
 * surface this raw internal error unless it is mapped.
 */
internal fun isMissingPageHelperError(message: String): Boolean =
    message.contains("__pulsar_utils__") &&
        (message.contains("ReferenceError") || message.contains("is not defined"))

/** Actionable replacement message for a missing page-helper failure. */
internal fun missingPageHelperErrorMessage(): String =
    "the page in this session is missing the injected page helper (__pulsar_utils__ is not " +
        "defined — the tab predates the backend process or never received the helper); " +
        "run `open --fresh` or re-open the session, then retry"

/**
 * Whether an exception should carry the tool's static description/signature as
 * 'help:' text.  Static help is reserved for usage errors (bad parameters,
 * unknown fields/methods); runtime errors get their own actionable mapping and
 * must not read as a debug dump.
 *
 * A target lookup miss is a runtime error even when it arrives as an
 * `IllegalArgumentException` — the call's shape was valid and the page simply
 * lacked the element/ref/frame, so the 30-line signature dump would answer a
 * question nobody asked.
 */
internal fun isUsageError(cause: Throwable?, message: String): Boolean {
    if (ToolErrorMapper.isTargetMiss(message)) return false
    if (cause is IllegalArgumentException) return true
    return listOf(
        "missing parameter",
        "missing required parameter",
        "extraneous parameter",
        "unknown field",
        "unknown html_snapshot method",
        "element references (",
    ).any { message.contains(it, ignoreCase = true) }
}

// =========================================================================
// html_snapshot_inspect — core algorithm (extracted for testability)
// =========================================================================

/**
 * Run the visual geometry first link group detection algorithm
 * ([PageSummaryIndexService.detectLinkGroups]) and extract the best
 * repeating-pattern selector.
 *
 * The visual algorithm clusters elements by bounding-box geometry
 * (width → height → x-position → y-spacing regularity), then walks
 * up the DOM to find the container. It is language-independent,
 * class-name-independent, and tolerant of varying internal DOM structure.
 *
 * @return Pair(bestItemSelector, linkGroups) where bestItemSelector is
 *   the itemSelector of the highest-scoring link group, or null if none
 *   found.
 */
/**
 * A single candidate selector discovered by [autoDiscoverRepeatingSelector],
 * ranked by its structural score. Returned as a list so the CLI can show
 * alternatives when the top pick isn't what the user wants (e.g. `li`
 * nav items on a news portal).
 */
data class DiscoveredSelector(
    val selector: String,
    val matchCount: Int,
    val score: Double,
    val sampleText: String,
)

private fun runVisualDetection(
    document: FeaturedDocument
): Pair<String?, List<PageSummaryIndexService.SummaryLinkGroup>> {
    val linkGroups = PageSummaryIndexService.detectLinkGroups(document)
    val bestSelector = linkGroups.maxByOrNull { it.score }?.itemSelector
    return Pair(bestSelector, linkGroups)
}

/**
 * Auto-discovers the best CSS selector for repeating content patterns on a page.
 *
 * Used as a fallback when the user-specified selector (e.g. default `:root`)
 * matches ≤1 element — making cross-match comparison impossible.
 *
 * Algorithm: walks the DOM, groups each parent's direct children by CSS
 * signature (tag + up to 2 classes), then scores each group by:
 *   size × class-boost(2.0x) × text-diversity(graduated) ×
 *   structural-richness(graduated) × image-presence(1.4x) ×
 *   child-tag-diversity(graduated) × short-text-penalty(0.6x) ×
 *   bare-div-penalty(0.5x)
 *
 * Product cards (images, diverse children, long varied text) score much higher
 * than navigation items (no images, shallow, short uniform text).
 *
 * @return a CSS selector string (e.g. ".product-card", "li"), or null if no
 *   suitable repeating pattern found (single article pages, etc.)
 */
internal fun autoDiscoverRepeatingSelector(document: FeaturedDocument, topN: Int = 5): List<DiscoveredSelector> {
    val structuralTags = setOf("html", "head", "body", "script", "style", "meta", "link", "noscript")
    val structuralBare = setOf("div", "span")

    val allCandidates = mutableListOf<DiscoveredSelector>()

    for (parent in document.select("*")) {
        val parentTag = parent.tagName().lowercase()
        if (parentTag in structuralTags && parentTag != "body") continue

        val children = parent.children()
        if (children.size < 2) continue

        // Group direct children by CSS signature: "tag.class1.class2" or bare "tag"
        val groups = mutableMapOf<String, MutableList<org.jsoup.nodes.Element>>()
        for (child in children) {
            val tag = child.tagName().lowercase()
            if (tag in structuralTags) continue
            val cls = child.className().trim()
            val sig = if (cls.isNotBlank()) {
                val classes = cls.split("\\s+".toRegex()).take(2).joinToString(".") { it }
                "$tag.$classes"
            } else {
                tag
            }
            groups.getOrPut(sig) { mutableListOf() }.add(child)
        }

        for ((sig, members) in groups) {
            if (members.size < 2) continue

            val hasClasses = sig.contains(".")
            // Use text() (all descendant text) rather than ownText() so compound
            // elements like product cards show content variance across matches.
            val distinctText = members.map { it.text().trim() }.filter { it.isNotBlank() }.distinct().size
            val avgDesc = members.map { it.select("*").size.toDouble() }.average()
            val isStructuralDiv = !hasClasses && sig in structuralBare

            var score = members.size.toDouble()
            // Class-based selectors are far more reusable than bare tags
            if (hasClasses) score *= 2.0

            // Graduated text diversity: product cards have distinct titles/prices;
            // navigation shortcuts are nearly uniform.
            score *= when {
                distinctText >= 5 -> 1.8
                distinctText >= 3 -> 1.4
                distinctText >= 2 -> 1.2
                else -> 1.0
            }

            // Graduated structural richness: product cards contain many nested
            // elements (img, h2, span, a); nav items are shallow.
            score *= when {
                avgDesc >= 15 -> 2.0
                avgDesc >= 8  -> 1.6
                avgDesc >= 3  -> 1.2
                else -> 1.0
            }

            // Image presence: product cards almost always contain <img> tags;
            // navigation shortcuts never do.
            val membersWithImages = members.count { it.select("img").isNotEmpty() }
            val imageRatio = membersWithImages.toDouble() / members.size
            if (imageRatio >= 0.5) score *= 1.4

            // Child tag-type diversity: diverse direct children (img, h2, span,
            // a, button) signal a content card rather than a simple nav item.
            val distinctChildTags = members.flatMap { member ->
                member.children().map { it.tagName().lowercase() }
            }.distinct().size
            score *= when {
                distinctChildTags >= 6 -> 1.5
                distinctChildTags >= 4 -> 1.3
                distinctChildTags >= 2 -> 1.1
                else -> 1.0
            }

            // Short-text penalty: navigation items have very brief labels
            // ("Home", "Next"); product cards have rich descriptive text.
            val avgTextLength = members.map { it.text().trim().length.toDouble() }.average()
            if (imageRatio < 0.3 && avgTextLength < 20.0) score *= 0.6

            // Text-length bonus: content elements (headlines, descriptions)
            // have significantly longer text than navigation shortcuts.
            // News headlines: 20-100+ chars; nav items: 2-8 chars.
            // This bonus counteracts the sheer-number advantage of nav <li>
            // elements on sites like people.com.cn (302 nav items vs 15 news).
            score *= when {
                avgTextLength >= 50 -> 2.5
                avgTextLength >= 30 -> 1.8
                avgTextLength >= 20 -> 1.4
                else -> 1.0
            }

            if (isStructuralDiv) score *= 0.5

            // Chrome penalty: patterns inside nav/header/footer/aside containers
            // (or elements with ARIA navigation roles) are page chrome, not
            // primary content. This prevents nav shortcuts from outscoring
            // product cards when they appear more frequently on the page.
            val chromeAncestorTags = setOf("nav", "header", "footer", "aside")
            val chromeAncestorRoles = setOf("navigation", "banner", "contentinfo", "complementary")
            var isChrome = false
            for (member in members.take(3)) {
                var anc: org.jsoup.nodes.Element? = member.parent()
                while (anc != null) {
                    if (anc.tagName().lowercase() in chromeAncestorTags) {
                        isChrome = true; break
                    }
                    val role = anc.attr("role").lowercase()
                    if (role in chromeAncestorRoles) {
                        isChrome = true; break
                    }
                    anc = anc.parent()
                }
                if (isChrome) break
            }
            if (isChrome) score *= 0.3

            // Viewport position weighting: elements near the top of the page
            // are more likely to be primary content. Navigation tends to sit
            // in a narrow band at the very top; product cards span the
            // main content area below.
            //
            // The bands below (<100 / 100..800 / >2500) are **document**
            // coordinates: on base 4.11.31+ `vi` is document-absolute, so the
            // space is stated here instead of assumed. A schema-1 capture
            // (body-relative) is off by the body offset (8–16 px on default
            // pages), which only shifts band edges.
            val yPositions = members.mapNotNull { member ->
                Box.parse(member.attr("vi"), BoxSpace.DOCUMENT)?.y
            }.take(5)
            if (yPositions.isNotEmpty()) {
                val avgY = yPositions.average()
                when {
                    // Prime content band (100–800px): title, price, key details
                    avgY in 100.0..800.0 -> score *= 1.3
                    // Deep page / footer region (> 2500px): likely related items
                    avgY > 2500.0 -> score *= 0.7
                    // Very top (< 100px): likely site header / nav bar
                    avgY in 0.0..100.0 -> score *= 0.8
                }
            }

            // Content-area bonus: if the parent is a semantic content container
            // (<main>, <article>, role="main"), it's more likely to hold
            // meaningful content than a generic <div> wrapper.
            val parentTagLc = parent.tagName().lowercase()
            val parentRole = parent.attr("role").lowercase()
            if (parentTagLc in setOf("main", "article") || parentRole == "main") {
                score *= 1.5
            }

            // Build usable CSS selector: use class if present, otherwise bare tag
            val usableSelector = if (hasClasses) ".${sig.substringAfter(".")}" else sig
            val sampleTexts = members.map { it.text().trim() }.filter { it.isNotBlank() }.take(3)
            allCandidates.add(
                DiscoveredSelector(
                    selector = usableSelector,
                    matchCount = members.size,
                    score = score,
                    sampleText = sampleTexts.joinToString(" | ")
                )
            )
        }
    }

    return allCandidates
        .sortedByDescending { it.score }
        .take(topN)
}

/**
 * Analyse a [document] and produce selector suggestions for recurring patterns.
 *
 * Pure function: takes a parsed document + parameters, returns a JSON result
 * string. Callable from tests without session/browser infrastructure.
 */
internal fun inspectDocument(
    document: FeaturedDocument,
    selector: String,
    maxMatches: Int,
    maxDepth: Int,
): String {
    // ── Visual geometry first detection ──────────────────────────────────
    // Always run visual detection early — it informs both auto-discovery
    // (when the user hasn't specified a selector) and speculative suggestions
    // (when the user's selector could be improved).
    val (visualBestSelector, visualLinkGroups) = runVisualDetection(document)

    // Auto-discovery: when the selector matches ≤1 element (e.g. default
    // :root), find the best repeating content pattern.
    // Prefer the visual geometry algorithm (language-independent,
    // class-name-independent, structure-tolerant). Fall back to the
    // structural-signature approach only when visual detection finds nothing.
    var effectiveSelector = selector
    var autoDiscovered = false
    var autoDiscoveredCandidates: List<DiscoveredSelector> = emptyList()
    var speculativeSuggestion: String? = null
    var speculativeMatchCount: Int? = null
    val initialMatchCount = document.select(selector).size
    if (initialMatchCount <= 1) {
        // If the user specified a container selector (matches exactly 1 element),
        // scope the discovery to descendants of that container rather than searching
        // the entire page. Only fall back to page-level discovery when the container
        // has no repeating children.
        val containerElement = if (initialMatchCount == 1 && selector != ":root") {
            document.selectFirst(selector)
        } else null

        if (containerElement != null) {
            // Try to discover repeating patterns within the container.
            // Build a minimal JSoup document from the container's inner HTML so the
            // discovery algorithm only sees the container's descendants.
            val innerHtml = containerElement.html()
            if (innerHtml.isNotBlank()) {
                val subDoc = FeaturedDocument(org.jsoup.Jsoup.parse(innerHtml))
                val candidates = autoDiscoverRepeatingSelector(subDoc)
                val discovered = candidates.firstOrNull()
                if (discovered != null) {
                    // Prefix the discovered selector with the container selector
                    effectiveSelector = "$selector ${discovered.selector}"
                    autoDiscovered = true
                }
            }
        }

        // If container-scoped discovery didn't find anything (or there's no container),
        // fall back to page-level discovery
        if (!autoDiscovered) {
            if (visualBestSelector != null) {
                effectiveSelector = visualBestSelector
                autoDiscovered = true
            } else {
                // Fallback: structural-signature discovery
                val candidates = autoDiscoverRepeatingSelector(document)
                val discovered = candidates.firstOrNull()
                if (discovered != null) {
                    effectiveSelector = discovered.selector
                    autoDiscovered = true
                }
                // Collect remaining candidates for the user to explore
                autoDiscoveredCandidates = candidates.drop(1)
            }
        }
    } else if (visualBestSelector != null && visualBestSelector != selector) {
        // Mode B (speculative): user's selector already matches ≥2, but visual
        // detection found a potentially better repeating pattern. Surface as a
        // suggestion without overriding the user's choice.
        speculativeSuggestion = visualBestSelector
        speculativeMatchCount = document.select(visualBestSelector).size
    }

    val matches = document.select(effectiveSelector).take(maxMatches)
    val matchCount = document.select(effectiveSelector).size

    // Pre-compute element weights for all interactive elements in the document.
    // Used to boost selector candidates that target high-importance elements.
    val interactiveSelector = "a[href], button, input:not([type=hidden]), select, textarea, " +
            "details, summary, " +
            "[role=button], [role=link], [role=checkbox], [role=radio], " +
            "[role=tab], [role=menuitem], [role=switch], [role=combobox], " +
            "[role=searchbox], [role=textbox], [role=slider], [role=spinbutton], " +
            "[role=option], [role=treeitem], " +
            "[tabindex]:not([tabindex=\"-1\"]), [contenteditable=true], " +
            "[onclick], [onkeydown], [onsubmit]"
    val elementWeightMap: Map<org.jsoup.nodes.Element, Int> = try {
        val allInteractive = document.select(interactiveSelector)
        computeInteractiveWeights(allInteractive).associate { (el, weight, _) -> el to weight }
    } catch (e: Exception) {
        emptyMap()
    }

    if (matches.isEmpty()) {
        return pulsarObjectMapper().createObjectNode().apply {
            put("matchCount", 0)
            put("selector", effectiveSelector)
            // Same coordinate contract as a capture payload: every sample/box
            // derived from `vi` in this response is document-absolute.
            put(BoxContract.FIELD_SCHEMA_VERSION, BoxContract.SCHEMA_VERSION)
            put(BoxContract.FIELD_SPACE, BoxSpace.DOCUMENT.wireName)
            if (autoDiscovered) {
                put("autoDiscovered", true)
                put("originalSelector", selector)
            }
            if (autoDiscoveredCandidates.isNotEmpty()) {
                set<ArrayNode>("autoDiscoveredCandidates", candidatesToJson(autoDiscoveredCandidates))
            }
            if (speculativeSuggestion != null) {
                put("speculativeSuggestion", speculativeSuggestion)
                speculativeMatchCount?.let { put("speculativeMatchCount", it) }
            }
            putArray("suggestions")
            if (visualLinkGroups.isNotEmpty()) {
                set<ArrayNode>("linkGroups", linkGroupsToJson(visualLinkGroups))
            }
        }.toString()
    }

    // Build sample structures for the first 3 matches (Section 8 format)
    val samples = pulsarObjectMapper().createArrayNode()
    for (m in matches.take(3)) {
        val sample = pulsarObjectMapper().createObjectNode()
        // Section 8 element reference: "#closestId tag#id.class1.class2"
        sample.put("ref", buildElementRef(m))
        // Bounding box from vi attr
        val mBox = m.attr("vi")
        if (mBox.isNotBlank()) sample.put("box", mBox)
        // Text: full descendant text ≤5 words / ≤5 CJK chars
        // (ownText is often empty — e.g. <a><em>$</em><span>140</span></a>)
        val rawFullText = m.text().trim()
        val ownText = truncateText(rawFullText)
        if (ownText.isNotBlank()) sample.put("text", ownText)

        // Direct children (also in Section 8 format)
        val children = pulsarObjectMapper().createArrayNode()
        for (child in m.children().take(20)) {
            val childEl = child as? org.jsoup.nodes.Element ?: continue
            val cObj = pulsarObjectMapper().createObjectNode()
            cObj.put("ref", buildElementRef(childEl))
            val cBox = childEl.attr("vi")
            if (cBox.isNotBlank()) cObj.put("box", cBox)
            val cText = truncateText(childEl.text().trim())
            if (cText.isNotBlank()) cObj.put("text", cText)
            children.add(cObj)
        }
        sample.set<ArrayNode>("children", children)

        // ── Truncation detection ──────────────────────────────────────────
        // Text ending with "…"/"..." means CSS text-overflow clipping OR (more
        // often on real sites) truncation baked into the HTML source — the
        // full value then lives in a title/aria-label/alt attribute. The
        // clipped node is frequently NESTED inside the match
        // (e.g. article.product_pod > h3 > a), so scan every element's OWN
        // text instead of only the match's direct children, and accept the
        // fuller attribute on the clipped element itself or its parent.
        run {
            val truncationHints = pulsarObjectMapper().createArrayNode()
            val seen = mutableSetOf<String>()
            for (el in m.allElements) {
                if (truncationHints.size() >= 3) break
                val own = el.ownText().trim()
                val clipped = (own.endsWith("...") || own.endsWith("\u2026")) && own.length > 4
                if (!clipped) continue
                val attrTargets = if (el === m) {
                    listOf(m)
                } else {
                    listOfNotNull(el as org.jsoup.nodes.Element, el.parent())
                }
                outer@ for (target in attrTargets) {
                    for (attr in listOf("title", "aria-label", "alt")) {
                        val attrVal = target.attr(attr).trim()
                        if (attrVal.isNotBlank() && attrVal.length > own.length) {
                            val ref = buildElementRef(target)
                            // one hint per selector+attribute — prefer first match
                            if (seen.add("$ref|$attr")) {
                                val hint = pulsarObjectMapper().createObjectNode()
                                hint.put("childSelector", ref)
                                hint.put("attribute", attr)
                                hint.put("sampleValue", truncateText(attrVal, maxWords = 8))
                                hint.put("fullTextLength", attrVal.length)
                                truncationHints.add(hint)
                            }
                            break@outer
                        }
                    }
                }
            }
            if (truncationHints.size() > 0) {
                sample.set<ArrayNode>("truncationHints", truncationHints)
            }
        }
        samples.add(sample)
    }

    // Find recurring descendant selectors across matches
    data class SelectorCandidate(
        val selector: String,
        val tag: String,
        val selectorType: String, // "id", "class", "attr", "bare", "power"
    )

    // Track count + per-match text samples + max element weight for value previews
    class CandidateStats(
        var count: Int = 0,
        val textValues: MutableMap<Int, String> = mutableMapOf(), // matchIndex -> text
        var maxWeight: Int = 0, // highest weight among elements matching this candidate
    )

    val candidateStats = mutableMapOf<SelectorCandidate, CandidateStats>()

    // Attribute names worth surfacing as selectors (ordered by priority)
    val priorityAttrs = listOf("data-testid", "aria-label", "role", "itemprop")
    val dataAttrPattern = Regex("^data-.+")
    val structuralTags = setOf("html", "head", "body", "script", "style", "meta", "link", "noscript")

    for ((matchIndex, match) in matches.withIndex()) {
        val seen = mutableSetOf<SelectorCandidate>()
        for (desc in match.select("*")) {
            val depth = desc.parents().indexOfFirst { it === match } + 1
            if (depth < 0 || depth > maxDepth) continue
            val descTag = desc.tagName().lowercase()
            if (descTag in structuralTags) continue

            val descClass = desc.className()
                .replace("\"", "").replace("'", "")  // strip literal quotes (defense against malformed HTML)
            val descId = desc.id()
                .replace("\"", "").replace("'", "")  // same for id
            val descText = desc.ownText().trim().take(80)

            // Build selector candidates: class/id first, then attribute, then bare tag
            val candidates = mutableListOf<Pair<String, String>>() // selector to type

            // 1. Class-based selector (primary)
            if (descClass.isNotBlank()) {
                val classes = descClass.split("\\s+".toRegex()).take(2).joinToString(".") { it }
                candidates.add("${descTag}.$classes" to "class")
                // When the element also carries an id, record the compound selector too.
                // Template-generated ids that are unique per match (e.g.
                // id="product-price-B0E000001") would otherwise give every candidate a
                // count of 1, and the recurring class would never reach the recurrence
                // threshold. The compound form only survives when the id itself recurs;
                // unique ids fall out in the threshold filter below.
                if (descId.isNotBlank()) {
                    candidates.add("${descTag}.$classes#${descId}" to "class")
                }
            } else if (descId.isNotBlank()) {
                candidates.add("${descTag}#${descId}" to "id")
            }

            // 2. Bare tag (fallback — lowest priority, always included)
            candidates.add(descTag to "bare")

            // 3. Attribute-based selectors from priority attrs
            for (attr in priorityAttrs) {
                val value = desc.attr(attr).trim()
                if (value.isNotBlank() && value.length <= 40) {
                    candidates.add("[$attr=\"$value\"]" to "attr")
                }
            }
            // 3b. Generic data-* attributes (lower priority than named ones)
            for (attr in desc.attributes()) {
                val key = attr.key
                if (key in priorityAttrs) continue // already handled above
                if (dataAttrPattern.matches(key)) {
                    val value = attr.value.trim()
                    if (value.isNotBlank() && value.length <= 40) {
                        candidates.add("[$key=\"$value\"]" to "attr")
                    }
                }
            }

            // 4. PowerCSS :expr() selectors from visual features (vi attribute)
            val viBox = Box.parse(desc.attr("vi"), BoxSpace.DOCUMENT)
            if (viBox != null) {
                val viWidth = viBox.width.toInt()
                val viHeight = viBox.height.toInt()

                // Large elements are likely meaningful content blocks
                if (viWidth >= 200) {
                    val w = (viWidth / 100) * 100 // round down to nearest 100
                    candidates.add("${descTag}:expr(width>${w})" to "power")
                    if (viHeight >= 100) {
                        val h = (viHeight / 100) * 100
                        candidates.add("${descTag}:expr(width>${w} && height>${h})" to "power")
                    }
                }

                // Image containers: elements that contain <img> descendants
                val imgCount = desc.select("img").size
                if (imgCount > 0) {
                    candidates.add("${descTag}:expr(img>0)" to "power")
                    if (viWidth >= 200) {
                        val w = (viWidth / 100) * 100
                        candidates.add("${descTag}:expr(width>${w} && img>0)" to "power")
                    }
                }

                // Link containers: elements that contain <a> descendants
                val aCount = desc.select("a").size
                if (aCount > 0) {
                    candidates.add("${descTag}:expr(a>0)" to "power")
                }
            }

            for ((sel, type) in candidates) {
                val candidate = SelectorCandidate(sel, descTag, type)
                if (seen.add(candidate)) {
                    val stats = candidateStats.getOrPut(candidate) { CandidateStats() }
                    stats.count++
                    if (descText.isNotBlank()) {
                        stats.textValues[matchIndex] = descText
                    }
                    // Track the highest element weight for this candidate
                    val elemWeight = elementWeightMap[desc] ?: 0
                    if (elemWeight > stats.maxWeight) {
                        stats.maxWeight = elemWeight
                    }
                }
            }
        }
    }

    // Filter to selectors appearing in >= 50% of matches (min 2 matches)
    val threshold = maxOf(2, (matches.size * 0.5).toInt())
    val filtered = candidateStats.entries.filter { it.value.count >= threshold }

    // ---- Quality scoring ----

    val semanticTags =
        setOf("h1", "h2", "h3", "h4", "h5", "h6", "a", "img", "button", "input", "select", "textarea", "label")

    fun distinctTextCount(stats: CandidateStats): Int =
        stats.textValues.values.filter { it.isNotBlank() }.distinct().size

    fun qualityScore(candidate: SelectorCandidate, stats: CandidateStats): Double {
        val n = stats.count.toDouble()
        // Specificity: class/id/attr selectors are more useful than bare tags
        val specificityPerMatch = when (candidate.selectorType) {
            "id" -> 0.7
            "class" -> 0.4
            "power" -> 0.35  // visual features: almost as stable as classes
            "attr" -> 0.2
            "bare" -> if (candidate.tag in setOf("div", "span")) -0.3 else -0.1
            else -> 0.0
        }
        // Distinctiveness: text that varies across matches signals unique data
        val distinctBoost = if (distinctTextCount(stats) >= 2) 0.3 else 0.0
        // Semantic tags (headings, links, form controls) carry more meaning
        val semanticBoost = if (candidate.tag in semanticTags) 0.2 else 0.0
        // Weight boost: candidates matching high-importance elements (buttons, primary controls,
        // prominent link groups) are more valuable. Normalize to 0..1 range (Tier 1 >= 1M).
        val weightBoost = if (stats.maxWeight > 0) {
            (stats.maxWeight / 1_000_000.0).coerceIn(0.0, 1.0) * 0.4
        } else 0.0
        return n + (specificityPerMatch * n) + (distinctBoost * n) + (semanticBoost * n) + (weightBoost * n)
    }

    // Sort by quality score descending, take top 40
    val ranked = filtered
        .sortedByDescending { (c, s) -> qualityScore(c, s) }
        .take(40)

    // Percentile-based quality tier (high = top quartile)
    val scores = ranked.map { (c, s) -> qualityScore(c, s) }
    val p75 = if (scores.isNotEmpty()) {
        val idx = (scores.size * 0.25).toInt().coerceIn(0, scores.size - 1)
        scores.sortedDescending()[idx]
    } else 0.0

    fun qualityTier(score: Double): String = when {
        score >= p75 -> "high"
        score >= p75 * 0.5 -> "medium"
        else -> "low"
    }

    // Build suggestions array
    val suggestions = pulsarObjectMapper().createArrayNode()
    for ((candidate, stats) in ranked) {
        val score = qualityScore(candidate, stats)
        val sug = pulsarObjectMapper().createObjectNode()
        sug.put("selector", candidate.selector)
        sug.put("tag", candidate.tag)
        // textPreview: first non-blank text (backward compat)
        val firstText = stats.textValues.values.firstOrNull { it.isNotBlank() }
        if (firstText != null) sug.put("textPreview", firstText)
        // textSamples: up to 3 distinct values across matches
        val distinctTexts = stats.textValues.values.filter { it.isNotBlank() }.distinct().take(3)
        if (distinctTexts.isNotEmpty()) {
            val samplesArr = pulsarObjectMapper().createArrayNode()
            distinctTexts.forEach { samplesArr.add(it) }
            sug.set<ArrayNode>("textSamples", samplesArr)
        }
        sug.put("matchCount", stats.count)
        sug.put("coverage", "%.0f%%".format(stats.count * 100.0 / matches.size))
        sug.put("quality", qualityTier(score))
        suggestions.add(sug)
    }

    // ── Singleton element detection ────────────────────────────────────────
    // Find semantic singleton elements that auto-discovery may miss because
    // they don't repeat. These include: elements with id attributes, heading
    // elements, and elements containing price-like text patterns.
    val singletonSuggestions = pulsarObjectMapper().createArrayNode()
    val seenSingletonIds = mutableSetOf<String>()

    // Helper: build a selector for an element and add it to suggestions
    fun suggestSingleton(el: org.jsoup.nodes.Element, category: String, note: String) {
        val sel = buildElementRef(el)
        if (!seenSingletonIds.add(sel)) return
        val text = truncateText(el.text().trim())
        val obj = pulsarObjectMapper().createObjectNode()
        obj.put("selector", sel)
        obj.put("tag", el.tagName().lowercase())
        obj.put("category", category)
        if (text.isNotBlank()) obj.put("textPreview", text)
        if (note.isNotBlank()) obj.put("note", note)
        singletonSuggestions.add(obj)
    }

    // 1. Elements with id attributes (stable, semantic targets)
    for (el in document.select("[id]")) {
        val id = el.id()
        if (id.isBlank() || id.any { it == '"' || it == '\'' }) continue
        // Skip structural/repeating ids
        if (id.matches(Regex("^(header|footer|nav|sidebar|main|content|root|app|wrapper|container)$", RegexOption.IGNORE_CASE))) continue
        val tag = el.tagName().lowercase()
        suggestSingleton(el, "id-element", "Semantic ID: $tag#$id")
    }

    // 2. Heading elements (h1-h6) — key content landmarks
    for (tag in listOf("h1", "h2", "h3")) {
        for (el in document.select(tag)) {
            val text = el.text().trim()
            if (text.isBlank()) continue
            suggestSingleton(el, "heading", "Heading: $text")
        }
    }

    // 3. Elements with price-like text patterns
    val pricePattern = Regex("""[$€¥£]\s*\d+(?:[,.]\d+)?|\d+(?:[,.]\d+)\s*[$€¥£]""")
    val seenPriceEls = mutableSetOf<String>()
    for (el in document.select("*")) {
        val ownText = el.ownText().trim()
        if (ownText.isBlank()) continue
        if (pricePattern.containsMatchIn(ownText)) {
            val sel = buildElementRef(el)
            if (seenPriceEls.add(sel)) {
                suggestSingleton(el, "price", "Price pattern: $ownText")
            }
        }
    }

    // Build response
    return pulsarObjectMapper().createObjectNode().apply {
        put("matchCount", matchCount)
        put("selector", effectiveSelector)
        put("analyzed", matches.size)
        // The samples' `box` values come from `vi` (document-absolute); label
        // the space so a consumer never has to guess between document/viewport.
        put(BoxContract.FIELD_SCHEMA_VERSION, BoxContract.SCHEMA_VERSION)
        put(BoxContract.FIELD_SPACE, BoxSpace.DOCUMENT.wireName)
        if (autoDiscovered) {
            put("autoDiscovered", true)
            put("originalSelector", selector)
        }
        if (autoDiscoveredCandidates.isNotEmpty()) {
            set<ArrayNode>("autoDiscoveredCandidates", candidatesToJson(autoDiscoveredCandidates))
        }
        if (speculativeSuggestion != null) {
            put("speculativeSuggestion", speculativeSuggestion)
            speculativeMatchCount?.let { put("speculativeMatchCount", it) }
        }
        set<ArrayNode>("samples", samples)
        set<ArrayNode>("suggestions", suggestions)
        if (singletonSuggestions.size() > 0) {
            set<ArrayNode>("singletonSuggestions", singletonSuggestions)
        }
        if (visualLinkGroups.isNotEmpty()) {
            set<ArrayNode>("linkGroups", linkGroupsToJson(visualLinkGroups))
        }
    }.toString()
}

/**
 * Build a page structure fallback for detail pages where no repeating patterns
 * exist. Finds the most meaningful content container (main, article, #id, or
 * body) and returns its direct children as suggested selectors with text
 * samples — a lightweight alternative to `inspect` for singleton pages.
 *
 * @param document The parsed HTML document
 * @param originalSelector The user's selector (or :root)
 * @param maxDepth How many levels of children to include
 * @return JSON array of structure entries, or null if the document is empty
 */
internal fun buildPageStructureFallback(
    document: FeaturedDocument,
    originalSelector: String,
    maxDepth: Int
): ArrayNode? {
    // Find the best content container: try semantic elements first, then
    // the first element with an id, then fall back to body.
    val contentSelectors = listOf(
        "main", "article", "[role=main]", "#content", "#main", ".content",
        ".main", ".post-content", ".entry-content", ".article-content", ".product",
        "#product-page", ".product-detail", ".product-page"
    )
    var container: org.jsoup.nodes.Element? = null
    for (sel in contentSelectors) {
        val match = document.selectFirst(sel)
        if (match != null && match.childrenSize() > 0) {
            container = match
            break
        }
    }
    // Fall back to the first element with an id that has children
    if (container == null) {
        container = document.select("[id]").firstOrNull { it.childrenSize() > 0 }
    }
    // Last resort: body
    if (container == null) {
        container = document.body
    }
    if (container == null || container.childrenSize() == 0) {
        return null
    }

    val entries = pulsarObjectMapper().createArrayNode()
    val containerRef = buildElementRef(container)

    // Collect direct children (up to maxDepth * 10 — generous for detail pages)
    val children = container.children().take(maxDepth * 10)
    for (child in children) {
        val childEl = child as? org.jsoup.nodes.Element ?: continue
        // Skip script/style/noscript/comment nodes
        if (childEl.tagName().lowercase() in setOf("script", "style", "noscript", "meta", "link")) continue

        val entry = pulsarObjectMapper().createObjectNode()
        val ref = buildElementRef(childEl)
        entry.put("ref", ref)

        val tagName = childEl.tagName().lowercase()
        entry.put("tag", tagName)

        val id = childEl.id()
        if (id.isNotBlank()) entry.put("id", id)

        val cls = childEl.className().trim().takeIf { it.isNotBlank() }
        if (cls != null) entry.put("class", cls)

        val text = truncateText(childEl.text().trim())
        if (text.isNotBlank()) entry.put("text", text)

        // Include child count for context
        val kids = childEl.childrenSize()
        if (kids > 0) entry.put("childCount", kids)

        // Count matching elements (a non-repeating selector can still be useful)
        try {
            val similarCount = document.select(tagName).size
            if (similarCount > 0) entry.put("occurrencesInPage", similarCount)
        } catch (_: Exception) { }

        entries.add(entry)
    }

    return if (entries.size() > 0) entries else null
}
// =========================================================================
// Element serialization utilities (Section 8 format)
// =========================================================================

/** Semantic ancestor tags used for grouping interactive elements. */
private val SEMANTIC_TAGS = setOf("nav", "form", "header", "main", "footer", "aside", "section", "article")

/** ARIA roles that indicate a semantic container. */
private val SEMANTIC_ROLES = setOf(
    "navigation", "search", "form", "banner", "contentinfo", "complementary",
    "main", "region", "article"
)

/**
 * Build the compact element reference format defined in Section 8:
 * `#closestId tag#id.class1.class2`
 *
 * - `#closestId`: id of the nearest ancestor that has an id attribute
 *   (empty string if none within 6 levels)
 * - `tag`: the element's own tag name
 * - `#id`: the element's own id (omitted if none)
 * - `.class1.class2`: up to 2 CSS classes (omitted if none)
 */
internal fun buildElementRef(el: org.jsoup.nodes.Element): String {
    val closestId = findClosestId(el)
    val idPart = if (closestId.isNotEmpty()) "#$closestId " else ""
    val ownId = el.id().takeIf { it.isNotBlank() }?.let { "#$it" } ?: ""
    val classPart = formatClassList(el)
    return "$idPart${el.tagName().lowercase()}$ownId$classPart"
}

/** Find the id of the nearest ancestor element (up to [maxLevels] levels up). */
internal fun findClosestId(el: org.jsoup.nodes.Element, maxLevels: Int = 6): String {
    var current: org.jsoup.nodes.Element? = el.parent()
    var level = 0
    while (current != null && level < maxLevels) {
        val id = current.id()
        if (id.isNotBlank()) return id
        current = current.parent()
        level++
    }
    return ""
}

/** Format up to 2 CSS classes as `.class1.class2`, or empty string if none. */
internal fun formatClassList(el: org.jsoup.nodes.Element): String {
    val cls = el.className().trim()
        .replace("\"", "").replace("'", "")  // strip literal quotes (defense against malformed HTML)
    if (cls.isBlank()) return ""
    val classes = cls.split("\\s+".toRegex()).take(2)
    return classes.joinToString("") { ".$it" }
}

/**
 * Truncate text to fit the Section 8 compact format:
 * ≤5 words for space-separated (Latin) languages, ≤5 characters for CJK.
 */
internal fun truncateText(text: String, maxWords: Int = 5): String {
    val trimmed = text.trim()
    if (trimmed.isEmpty()) return ""
    // If any CJK character is present, use character-based truncation
    if (trimmed.any { isCJK(it) }) {
        return trimmed.take(maxWords)
    }
    // Otherwise, word-based truncation
    val words = trimmed.split("\\s+".toRegex())
    return words.take(maxWords).joinToString(" ")
}

/** Check if a character is in a CJK (Chinese/Japanese/Korean) Unicode range. */
internal fun isCJK(c: Char): Boolean {
    val cp = c.code
    return cp in 0x4E00..0x9FFF   // CJK Unified Ideographs
        || cp in 0x3400..0x4DBF   // CJK Unified Ideographs Extension A
        || cp in 0xF900..0xFAFF   // CJK Compatibility Ideographs
        || cp in 0x3040..0x309F   // Hiragana
        || cp in 0x30A0..0x30FF   // Katakana
        || cp in 0xAC00..0xD7AF   // Hangul Syllables
        || cp in 0x2E80..0x2EFF   // CJK Radicals Supplement
        || cp in 0x3000..0x303F   // CJK Symbols and Punctuation
        || cp in 0xFF00..0xFFEF   // Halfwidth and Fullwidth Forms
}

/**
 * Find the nearest semantic ancestor for grouping.
 * Returns the tag name of the closest ancestor in [SEMANTIC_TAGS],
 * the ARIA role if the ancestor has a [SEMANTIC_ROLES] role,
 * or "Page" if no semantic ancestor is found within reasonable depth.
 */
internal fun findSemanticGroup(el: org.jsoup.nodes.Element): String {
    var current: org.jsoup.nodes.Element? = el.parent()
    var depth = 0
    while (current != null && depth < 10) {
        val tag = current.tagName().lowercase()
        if (tag in SEMANTIC_TAGS) return tag
        val role = current.attr("role").lowercase().trim()
        if (role in SEMANTIC_ROLES) return role
        // Also check for id-based grouping: common container patterns
        val id = current.id().lowercase().trim()
        if (id.isNotBlank() && (id.contains("nav") || id.contains("menu") ||
                id.contains("header") || id.contains("footer") ||
                id.contains("sidebar") || id.contains("content") ||
                id.contains("search") || id.contains("form"))
        ) {
            return id
        }
        current = current.parent()
        depth++
    }
    return "Page"
}

// =========================================================================
// Interactive Element Weighting
// =========================================================================

/**
 * Computes importance weights for interactive elements using a two-tier system.
 *
 * Tier 1 — Primary interactive controls (buttons, inputs, form controls, interactive ARIA roles).
 * Weight = 1_000_000 + area, ensuring they always rank above links.
 *
 * Tier 2 — Links (anchor elements with href). Links are grouped by x-coordinate (tolerance ε=10px),
 * then by area (20% relative tolerance). Each group's score = sum of member areas.
 * Links inherit their group's score as weight.
 *
 * Excluded: hidden (_h attr), aria-hidden, disabled, type=hidden, zero-area, pointer-events:none.
 *
 * @param elements Jsoup Elements to weight
 * @return sorted list of (element, weight, tier) ordered by weight descending
 */
internal fun computeInteractiveWeights(
    elements: List<org.jsoup.nodes.Element>
): List<Triple<org.jsoup.nodes.Element, Int, String>> {
    if (elements.isEmpty()) return emptyList()

    data class BoxInfo(
        val el: org.jsoup.nodes.Element,
        val x: Double, val y: Double, val w: Double, val h: Double,
        val area: Double, val tag: String, val role: String?
    )

    val infos = mutableListOf<BoxInfo>()

    for (el in elements) {
        // ---- exclusion ----
        if (el.attr("_h") == "1") continue
        if (el.attr("aria-hidden") == "true") continue
        if (el.hasAttr("disabled") || el.attr("aria-disabled") == "true") continue
        if (el.attr("type").lowercase() == "hidden") continue

        val style = el.attr("style")
        if ("pointer-events: none" in style.replace(" ", "") ||
            "pointer-events:none" in style.replace(" ", "")
        ) continue

        // ---- parse vi rect (document-absolute on base 4.11.31+; width/height and
        // same-space comparisons below are unaffected by the origin) ----
        val box = Box.parse(el.attr("vi"), BoxSpace.DOCUMENT) ?: continue
        if (box.width <= 0 || box.height <= 0) continue

        val area = box.width * box.height
        val tag = el.tagName().lowercase()
        val role = el.attr("role").takeIf { it.isNotBlank() }?.lowercase()

        infos.add(BoxInfo(el, box.x, box.y, box.width, box.height, area, tag, role))
    }

    // ---- classify ----
    val tier1Tags = setOf("button", "input", "select", "textarea", "details", "summary")
    val tier1Roles = setOf(
        "button", "checkbox", "radio", "switch", "tab", "menuitem",
        "combobox", "searchbox", "textbox", "slider", "spinbutton", "option", "treeitem",
        "link", "menuitemcheckbox", "menuitemradio"
    )

    val tier1 = mutableListOf<Pair<BoxInfo, Int>>() // (info, weight)
    val links = mutableListOf<BoxInfo>()

    for (info in infos) {
        val isTier1 = info.tag in tier1Tags ||
                info.role in tier1Roles ||
                info.el.hasAttr("contenteditable") ||
                info.el.attr("contenteditable") == "true" ||
                info.el.hasAttr("onclick") ||
                info.el.hasAttr("onkeydown") ||
                info.el.hasAttr("onsubmit") ||
                (info.el.hasAttr("tabindex") && info.el.attr("tabindex") != "-1")

        if (isTier1) {
            tier1.add(info to (1_000_000 + info.area.toInt()))
        } else if (info.tag == "a" && info.el.hasAttr("href")) {
            links.add(info)
        }
    }

    // ---- Tier 2: link grouping ----
    val epsilon = 10.0        // x-coordinate tolerance (px)
    val areaTolerance = 0.2   // 20% relative area tolerance

    // Group by x-coordinate
    val xGroups = mutableListOf<MutableList<BoxInfo>>()
    for (link in links) {
        var found = false
        for (group in xGroups) {
            if (Math.abs(link.x - group.first().x) <= epsilon) {
                group.add(link)
                found = true
                break
            }
        }
        if (!found) {
            xGroups.add(mutableListOf(link))
        }
    }

    // Within each x-group, further group by area similarity
    val linkWeights = mutableMapOf<org.jsoup.nodes.Element, Int>()
    for (xGroup in xGroups) {
        xGroup.sortBy { it.area }

        val areaGroups = mutableListOf<MutableList<BoxInfo>>()
        for (link in xGroup) {
            var found = false
            for (group in areaGroups) {
                val refArea = group.first().area
                if (refArea > 0 && Math.abs(link.area - refArea) / refArea <= areaTolerance) {
                    group.add(link)
                    found = true
                    break
                }
            }
            if (!found) {
                areaGroups.add(mutableListOf(link))
            }
        }

        // Score each area-group and assign to all members
        for (areaGroup in areaGroups) {
            val score = areaGroup.sumOf { it.area }.toInt()
            for (link in areaGroup) {
                linkWeights[link.el] = score
            }
        }
    }

    // ---- build sorted result ----
    val result = mutableListOf<Triple<org.jsoup.nodes.Element, Int, String>>()

    // Tier 1: sort by weight descending
    tier1.sortedByDescending { it.second }.forEach { (info, weight) ->
        result.add(Triple(info.el, weight, "primary"))
    }

    // Tier 2: sort by weight descending (links in high-scoring groups first)
    links
        .filter { it.el in linkWeights }
        .sortedByDescending { linkWeights[it.el]!! }
        .forEach { link ->
            result.add(Triple(link.el, linkWeights[link.el]!!, "link"))
        }

    return result
}

// =========================================================================
// Link group serialization
// =========================================================================

/**
 * Serialize detected link groups to a Jackson [ArrayNode] for inclusion in
 * capture and inspect command outputs.
 *
 * Uses the same structure as the YAML output from [PageSummaryIndexService.generate]
 * so consumers get a consistent representation regardless of output format.
 */
internal fun linkGroupsToJson(
    linkGroups: List<PageSummaryIndexService.SummaryLinkGroup>,
): ArrayNode {
    val mapper = pulsarObjectMapper()
    val array = mapper.createArrayNode()
    for (lg in linkGroups) {
        val obj = mapper.createObjectNode().apply {
            val containerLabel = lg.containerTag + lg.containerSelector
            put("container", containerLabel)
            if (lg.containerSelector.isNotEmpty() && lg.containerSelector != lg.containerTag) {
                put("selector", lg.containerSelector)
            }
            put("itemTag", lg.itemTag)
            put("itemSelector", lg.itemSelector)
            put("count", lg.count)
            put("columnCount", lg.columnCount)
            put("viewportWidth", lg.viewportWidth)
            put("viewportHeight", lg.viewportHeight)
            put("allHaveLinks", lg.allHaveLinks)
            put("anyHaveImages", lg.anyHaveImages)
            put("avgCardWidth", lg.avgCardWidth)
            put("avgCardHeight", lg.avgCardHeight)
            put("distinctTextCount", lg.distinctTextCount)
            put("avgDescendants", lg.avgDescendants)
            if (lg.samples.isNotEmpty()) {
                val samplesArr = mapper.createArrayNode()
                for (sample in lg.samples) {
                    val sampleObj = mapper.createObjectNode().apply {
                        put("box", sample.box)
                        if (sample.links.isNotEmpty()) {
                            val linksArr = mapper.createArrayNode()
                            for (link in sample.links) {
                                val linkObj = mapper.createObjectNode().apply {
                                    put("text", link.text)
                                    put("href", link.href)
                                    put("box", link.box)
                                }
                                linksArr.add(linkObj)
                            }
                            set<ArrayNode>("links", linksArr)
                        }
                        put("hasImage", sample.hasImage)
                    }
                    samplesArr.add(sampleObj)
                }
                set<ArrayNode>("samples", samplesArr)
            }
            put("score", lg.score)
        }
        array.add(obj)
    }
    return array
}

/**
 * Serialize auto-discovered selector candidates into a JSON array.
 * Each entry contains the selector, match count, score, and sample text
 * so the CLI can display alternatives when the top pick isn't ideal
 * (e.g. `li` nav items on a news portal — the user can pick a better one).
 */
internal fun candidatesToJson(
    candidates: List<DiscoveredSelector>,
): ArrayNode {
    val mapper = pulsarObjectMapper()
    val array = mapper.createArrayNode()
    for (c in candidates) {
        val obj = mapper.createObjectNode().apply {
            put("selector", c.selector)
            put("matchCount", c.matchCount)
            put("score", c.score)
            put("sampleText", c.sampleText)
        }
        array.add(obj)
    }
    return array
}

/**
 * Parse the `extension` switch of `attach_browser`, which selects the Browser4
 * Extension relay transport.
 *
 * Only a boolean (or its string spelling) may select it. The previous parse
 * accepted ANY non-blank value, so `extension = false` and `extension =
 * "msedge"` both created an extension session — the first against the caller's
 * explicit wish, the second losing the channel name and silently landing on the
 * default chrome family.
 *
 * @throws IllegalArgumentException when the value names something else (e.g. a
 *   channel), instead of guessing which transport the caller meant.
 */
internal fun isExtensionTransportFlag(extensionArg: Any?): Boolean = when (extensionArg) {
    null -> false
    is Boolean -> extensionArg
    else -> when (extensionArg.toString().trim().lowercase()) {
        "true" -> true
        "false", "" -> false
        else -> throw IllegalArgumentException(
            "attach_browser: 'extension' is a boolean transport switch — pass extension=true " +
                "together with channel=\"$extensionArg\" to select a browser channel"
        )
    }
}

/**
 * Parse the `createTab` switch of `attach_browser` (`attach --create-tab`).
 *
 * This switch authorizes a visible side effect in a browser Browser4 does not
 * own: with it, an endpoint that advertises no page target gets exactly one
 * blank tab so the session is drivable. Only a boolean (or its string spelling)
 * selects it — any other value is a mistake that must not silently read as
 * `false`, because the difference is "attach refused" versus "attach changed
 * your browser".
 *
 * @throws IllegalArgumentException when the value is neither a boolean nor its
 *   string spelling
 */
internal fun parseAttachCreateTabFlag(createTabArg: Any?): Boolean = when (createTabArg) {
    null -> false
    is Boolean -> createTabArg
    else -> when (createTabArg.toString().trim().lowercase()) {
        "true" -> true
        "false", "" -> false
        else -> throw IllegalArgumentException(
            "attach_browser: 'createTab' is a boolean switch — pass createTab=true to open one " +
                "blank tab in an endpoint that advertises no page target"
        )
    }
}

/**
 * Parse the `cdpFormat` argument of `attach_browser` (`attach --cdp-format`),
 * which says how a WebSocket `cdpEndpoint` is classified.
 *
 * The value decides whether the caller's URL is DRIVEN (a browser-level socket,
 * path and query preserved) or DISCARDED in favour of HTTP discovery on its
 * host:port, so a typo must not be guessed into `auto` — a hosted provider's
 * browser-level socket only works under `browser`, and silently reading it as
 * `page` is exactly the defect this switch exists to fix.
 *
 * @return the normalized value, or `null` when the argument was absent/blank
 * @throws IllegalArgumentException when the value is not one of the documented
 *   words
 */
internal fun parseAttachCdpFormat(cdpFormatArg: Any?): String? {
    val raw = cdpFormatArg?.toString()?.trim().orEmpty()
    if (raw.isEmpty()) return null
    return when (raw.lowercase()) {
        PulsarSessionManager.CDP_FORMAT_AUTO -> PulsarSessionManager.CDP_FORMAT_AUTO
        PulsarSessionManager.CDP_FORMAT_BROWSER -> PulsarSessionManager.CDP_FORMAT_BROWSER
        PulsarSessionManager.CDP_FORMAT_PAGE -> PulsarSessionManager.CDP_FORMAT_PAGE
        else -> throw IllegalArgumentException(
            "attach_browser: 'cdpFormat' must be ${PulsarSessionManager.CDP_FORMAT_AUTO}, " +
                "${PulsarSessionManager.CDP_FORMAT_BROWSER} or ${PulsarSessionManager.CDP_FORMAT_PAGE} — " +
                "received '$cdpFormatArg'"
        )
    }
}

/**
 * The policy code of a refusal that *leads* [text], or `null` when it is not one.
 *
 * Two producers write the envelope: `coding.shell` returns it directly and `coding.fs` prefixes it
 * with `Error: ` (see `ToolOutcome.isRefusal`), so both prefixes are accepted. Anything else — a
 * report that merely *mentions* `PERMISSION_DENIED`, JSON that quotes an older refusal — is data,
 * not a refusal of this call.
 *
 * @return the code (`PATH_DENIED`, `PROTECTED_PATH`, `SANDBOX_DENIED`, …), or `null`
 */
internal fun permissionRefusalCode(text: String?): String? {
    if (text.isNullOrBlank()) return null
    val firstLine = text.lineSequence().firstOrNull { it.isNotBlank() }?.trimStart() ?: return null
    val candidate = firstLine.removePrefix("Error: ").trimStart()
    if (!candidate.startsWith("PERMISSION_DENIED")) return null
    if (!candidate.contains("| code=")) return null
    val code = candidate.split('|')
        .map { it.trim() }
        .firstOrNull { it.startsWith("code=") }
        ?.removePrefix("code=")
        ?.substringBefore(' ')
        ?.trim()
    return code?.takeIf { it.isNotEmpty() }
}
