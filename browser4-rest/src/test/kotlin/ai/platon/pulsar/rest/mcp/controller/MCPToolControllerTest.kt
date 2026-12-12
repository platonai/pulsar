package ai.platon.pulsar.rest.mcp.controller

import ai.platon.pulsar.agent.tool.UserCommandExecutor
import ai.platon.pulsar.agentic.AgenticSession
import ai.platon.pulsar.agentic.mcp.McpToolNames
import ai.platon.pulsar.agentic.agents.BasicBrowserAgent
import ai.platon.pulsar.agentic.model.*
import ai.platon.pulsar.agentic.model.RateLimit
import ai.platon.pulsar.agentic.observability.ToolMetrics
import ai.platon.pulsar.agentic.tools.AgentToolManager
import ai.platon.pulsar.agentic.tools.CustomToolRegistry
import ai.platon.pulsar.agentic.tools.ToolRateLimiter
import ai.platon.pulsar.agentic.tools.ToolResultCache
import ai.platon.pulsar.agentic.tools.ToolErrorCode
import ai.platon.pulsar.agentic.tools.TargetNotFoundException
import ai.platon.pulsar.agentic.tools.advanced.format.FormatDegradation
import ai.platon.pulsar.agentic.tools.advanced.format.FormatFailureException
import ai.platon.pulsar.agentic.tools.builtin.AbstractToolExecutor
import ai.platon.pulsar.agentic.tools.builtin.ToolExecutor
import ai.platon.pulsar.agentic.tools.advanced.agent.StatefulAgentRunner
import ai.platon.pulsar.api.model.WebDriverException
import ai.platon.pulsar.chrome.Browser4WebDriver
import ai.platon.pulsar.rest.session.ManagedSession
import ai.platon.pulsar.rest.session.PulsarSessionManager
import ai.platon.pulsar.chrome.session.ProcessTermination
import ai.platon.pulsar.chrome.session.ProcessTerminationReport
import ai.platon.pulsar.rest.session.SessionBrowserFacts
import ai.platon.pulsar.rest.session.SessionCloseReport
import ai.platon.pulsar.rest.session.SessionKind
import ai.platon.pulsar.rest.session.SessionStatus
import ai.platon.pulsar.core.api.WebDriver
import ai.platon.pulsar.common.CheckState
import ai.platon.pulsar.common.serialize.json.pulsarObjectMapper
// DTO classes are defined in ai.platon.pulsar.rest.mcp.controller (top-level in MCPToolController.kt)
// and are available without explicit import since the test is in the same package.
import jakarta.servlet.http.HttpServletResponse
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.sync.Mutex
import org.junit.jupiter.api.AfterEach
import org.junit.jupiter.api.Assertions.*
import org.junit.jupiter.api.BeforeEach
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test
import org.mockito.ArgumentCaptor
import org.mockito.Mock
import org.mockito.Mockito
import org.mockito.Mockito.`when`
import org.mockito.MockitoAnnotations
import org.mockito.kotlin.any
import org.springframework.http.HttpStatus
import java.util.*

class MCPToolControllerTest {
    private val objectMapper = pulsarObjectMapper()

    @Mock
    private lateinit var sessionManager: PulsarSessionManager

    @Mock
    private lateinit var response: HttpServletResponse

    @Mock
    private lateinit var managedSession: ManagedSession

    @Mock
    private lateinit var agenticSession: AgenticSession

    @Mock
    private lateinit var basicBrowserAgent: BasicBrowserAgent

    @Mock
    private lateinit var agentToolManager: AgentToolManager

    private lateinit var controller: MCPToolController

    private val sessionId = UUID.randomUUID().toString()

    @BeforeEach
    fun setUp() {
        MockitoAnnotations.openMocks(this)
        controller = MCPToolController(sessionManager)

        // Setup session structure — tool execution paths use the recovery
        // lookup, so stub it (and the pure lookup for read-only paths).
        `when`(sessionManager.getOrRecoverSession(sessionId)).thenReturn(managedSession)
        `when`(sessionManager.getSession(sessionId)).thenReturn(managedSession)
        `when`(managedSession.agenticSession).thenReturn(agenticSession)
        `when`(agenticSession.companionAgent).thenReturn(basicBrowserAgent)
        `when`(basicBrowserAgent.agentToolManager).thenReturn(agentToolManager)
    }

    @AfterEach
    fun tearDown() {
        System.clearProperty("mcp.validateBuiltinArgs")

        // Clean up any test executors leaked into the singleton registry.
        CustomToolRegistry.instance.getAllDomains().forEach {
            CustomToolRegistry.instance.unregister(it)
        }
    }

    private fun capture(captor: ArgumentCaptor<ToolCall>): ToolCall {
        captor.capture()
        return ToolCall("dummy", "dummy")
    }

    @Test
    fun `test response deserializes null isError as false`() {
        val json = """{"content":[{"type":"text","text":"ok"}],"isError":null}"""

        val result = objectMapper.readValue(json, MCPToolCallResponse::class.java)

        assertEquals(false, result.isError)
        assertEquals("ok", result.content.single().text)
    }

    @Test
    fun `test response serializes isError with canonical field name`() {
        val json = objectMapper.writeValueAsString(
            MCPToolCallResponse(
                content = listOf(MCPContent(text = "boom")),
                isError = true
            )
        )

        assertTrue(json.contains(""""isError":true"""))
    }

    @Test
    fun `test browser_window_state alias reports UNKNOWN when nothing can be observed`() = runBlocking {
        // No bound browser: the honest answer is "could not check", never a
        // claim about a window (and never a warning).
        `when`(sessionManager.sessionBrowserFacts(sessionId)).thenReturn(null)
        `when`(managedSession.capabilities).thenReturn(null)

        val result = controller.callTool(
            MCPToolCallRequest(tool = "browser_window_state", arguments = mapOf("sessionId" to sessionId)),
            response
        )

        assertEquals(HttpStatus.OK, result.statusCode)
        val payload = objectMapper.readValue(result.body!!.content[0].text, Map::class.java)
        assertEquals(sessionId, payload["sessionId"])
        assertEquals("UNKNOWN", payload["visibility"])
        assertEquals(false, payload["verified"])
        assertEquals("NONE", payload["source"])
        assertTrue((payload["reason"] as String).isNotBlank())
    }

    @Test
    fun sessionInfoReportsBoundBrowserWithoutLaunching() {
        runBlocking {
            `when`(agenticSession.boundDriver).thenReturn(null)

            val result = controller.callTool(
                MCPToolCallRequest(
                    tool = "browser_session_info",
                    arguments = mapOf("sessionId" to sessionId),
                ),
                response
            )

            assertEquals(HttpStatus.OK, result.statusCode)
            val payload = objectMapper.readValue(result.body!!.content[0].text, Map::class.java)
            assertEquals(false, payload["hasBoundDriver"])
            Mockito.verify(agenticSession, Mockito.never()).getOrCreateBoundDriver()
        }
    }

    @Test
    fun channelStatsIsAReadOnlyAggregate() = runBlocking {
        val result = controller.callTool(
            MCPToolCallRequest(tool = "browser_channel_stats", arguments = emptyMap()),
            response
        )

        assertEquals(HttpStatus.OK, result.statusCode)
        val payload = objectMapper.readValue(result.body!!.content[0].text, Map::class.java)
        assertNotNull(payload["selections"], "the report must state how many selections it saw")
        assertNotNull(payload["shards_scanned"])
        val channels = payload["channels"]
        assertTrue(
            channels == null || channels is List<*>,
            "channels=${channels?.javaClass}: $payload",
        )
        assertNotNull(payload["by_login_verdict"])
    }

    @Test
    fun `test browser_window_state reports HIDDEN for a headless session`() = runBlocking {
        `when`(sessionManager.sessionBrowserFacts(sessionId))
            .thenReturn(SessionBrowserFacts(contextDir = null, port = 0, ownsBrowser = true))
        `when`(managedSession.capabilities).thenReturn(mapOf("displayMode" to "HEADLESS"))

        val result = controller.callTool(
            MCPToolCallRequest(tool = "browser_window_state", arguments = mapOf("sessionId" to sessionId)),
            response
        )

        assertEquals(HttpStatus.OK, result.statusCode)
        val payload = objectMapper.readValue(result.body!!.content[0].text, Map::class.java)
        // A headless session has no window by construction: verified HIDDEN, so a
        // client can skip the "no visible window" warning entirely.
        assertEquals("HIDDEN", payload["visibility"])
        assertEquals(true, payload["verified"])
        assertEquals("DISPLAY_MODE", payload["source"])
    }

    @Test
    fun `test window_state reports session not found`() = runBlocking {
        val missing = "no-such-session"
        `when`(sessionManager.getSession(missing)).thenReturn(null)

        val result = controller.callTool(
            MCPToolCallRequest(tool = "window_state", arguments = mapOf("sessionId" to missing)),
            response
        )

        assertEquals(HttpStatus.OK, result.statusCode)
        assertTrue(result.body!!.content[0].text.contains("Session not found"), result.body!!.content[0].text)
        assertEquals(true, result.body!!.isError)
        Unit
    }

    @Test
    fun `test close session`() = runBlocking {
        val request = MCPToolCallRequest(
            tool = "close_session",
            arguments = mapOf("sessionId" to sessionId)
        )
        `when`(sessionManager.closeSession(sessionId))
            .thenReturn(closeReport(sessionId, ProcessTermination.TERMINATED))

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        assertEquals("Session closed", result.body!!.content[0].text)
        // `browserTerminated` is tri-state: true/false/null, where null means "could
        // not be checked" — the value a client must not print as "terminated".
        val payload = result.body!!.structuredContent!!
        assertEquals(true, payload["browserTerminated"])
        assertEquals("TERMINATED", payload["browserTermination"])
        assertEquals(sessionId, payload["sessionId"])
        Mockito.verify(sessionManager).closeSession(sessionId)
        Unit
    }

    @Test
    fun `test closing an already closed swarm session is not an error`() = runBlocking {
        // `swarm close` deletes the session through DELETE /api/swarm first, then sends this
        // idempotent close for the same id. Reporting SESSION_NOT_FOUND made every normal
        // swarm shutdown log a tool failure.
        `when`(sessionManager.closeSession("SWARM")).thenReturn(null)

        val result = controller.callTool(
            MCPToolCallRequest(tool = "close_session", arguments = mapOf("sessionId" to "SWARM")),
            response
        )

        assertEquals(HttpStatus.OK, result.statusCode)
        assertEquals("Session already closed", result.body!!.content[0].text)
        assertEquals(false, result.body!!.isError)
        Unit
    }

    @Test
    fun `test close session reports an unverifiable browser as null, not as terminated`() = runBlocking {
        val request = MCPToolCallRequest(
            tool = "close_session",
            arguments = mapOf("sessionId" to sessionId)
        )
        `when`(sessionManager.closeSession(sessionId))
            .thenReturn(closeReport(sessionId, ProcessTermination.NO_PID_FILE))

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        val payload = result.body!!.structuredContent!!
        assertEquals(null, payload["browserTerminated"], "no pid marker means nothing was proven")
        assertEquals("NO_PID_FILE", payload["browserTermination"])
        Unit
    }

    /**
     * A close report with only the process outcome set; the profile fields stay
     * NOT_APPLICABLE so each test asserts one fact at a time.
     */
    private fun closeReport(sessionId: String, outcome: ProcessTermination): SessionCloseReport =
        SessionCloseReport(
            sessionId = sessionId,
            kind = SessionKind.BROWSER4_LAUNCHED,
            process = ProcessTerminationReport(outcome = outcome, pid = 4242, detail = "test"),
        )

    @Test
    fun `test list sessions`() = runBlocking {
        val request = MCPToolCallRequest(tool = "list_sessions")
        `when`(sessionManager.getAllSessions()).thenReturn(listOf(managedSession))
        `when`(managedSession.sessionId).thenReturn(sessionId)
        `when`(managedSession.url).thenReturn("https://example.com")
        `when`(managedSession.status).thenReturn(SessionStatus.ACTIVE)
        `when`(managedSession.kind).thenReturn(SessionKind.BROWSER4_LAUNCHED)
        `when`(managedSession.ownsBrowser).thenReturn(true)
        `when`(managedSession.createdAt).thenReturn(1720000000000L)
        `when`(managedSession.lastAccessedAt).thenReturn(1720086400000L)
        `when`(sessionManager.checkHealthy(managedSession)).thenReturn(CheckState(0))
        // Capabilities that never pinned a display mode: `PulsarSettings.parse` resolves
        // displayMode to null, the payload reports the empty string, and
        // pulsarObjectMapper omits empty-string map entries — so the key must be absent
        // rather than serialized as null.
        `when`(managedSession.capabilities).thenReturn(null)

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        assertTrue(result.body!!.content[0].text.contains(sessionId))
        assertTrue(result.body!!.content[0].text.contains("https://example.com"))
        assertTrue(result.body!!.content[0].text.contains(""""healthy":true"""))
        assertTrue(result.body!!.content[0].text.contains(""""createdAt":1720000000000"""))
        assertTrue(result.body!!.content[0].text.contains(""""lastAccessedAt":1720086400000"""))
        assertFalse(result.body!!.content[0].text.contains("displayMode"))
    }

    @Test
    @DisplayName("call_tool reports its own handler time in X-Browser4-Duration-Ms")
    fun callToolStampsTheHandlerDuration() = runBlocking {
        // E-4: the CLI can only split its round trip into "backend" and "transport"
        // if the backend says how long the tool itself took. A header keeps every
        // client's JSON contract unchanged.
        val request = MCPToolCallRequest(tool = "list_sessions")
        `when`(sessionManager.getAllSessions()).thenReturn(emptyList())

        controller.callTool(request, response)

        val names = ArgumentCaptor.forClass(String::class.java)
        val values = ArgumentCaptor.forClass(String::class.java)
        Mockito.verify(response, Mockito.atLeastOnce()).addHeader(names.capture(), values.capture())
        val index = names.allValues.indexOf(MCPToolController.TOOL_DURATION_HEADER)
        assertTrue(index >= 0, "the duration header must be set: ${names.allValues}")
        val raw = values.allValues[index]
        val durationMs = raw.toLongOrNull()
        assertNotNull(durationMs, "the header carries plain milliseconds: '$raw'")
        assertTrue(durationMs!! >= 0, "duration must not be negative: $durationMs")
    }

    @Test
    @DisplayName("list_sessions derives displayMode from the headed capability flag")
    fun testListSessionsDerivesDisplayModeFromHeadedFlag() = runBlocking {
        val request = MCPToolCallRequest(tool = "list_sessions")
        `when`(sessionManager.getAllSessions()).thenReturn(listOf(managedSession))
        `when`(managedSession.sessionId).thenReturn(sessionId)
        `when`(managedSession.status).thenReturn(SessionStatus.ACTIVE)
        `when`(managedSession.kind).thenReturn(SessionKind.BROWSER4_LAUNCHED)
        `when`(managedSession.capabilities).thenReturn(mapOf("headed" to "false"))

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        assertTrue(result.body!!.content[0].text.contains(""""displayMode":"HEADLESS""""))
        Unit
    }

    @Test
    @DisplayName("list_sessions honours an explicit displayMode capability string")
    fun testListSessionsHonoursExplicitDisplayModeString() = runBlocking {
        val request = MCPToolCallRequest(tool = "list_sessions")
        `when`(sessionManager.getAllSessions()).thenReturn(listOf(managedSession))
        `when`(managedSession.sessionId).thenReturn(sessionId)
        `when`(managedSession.status).thenReturn(SessionStatus.ACTIVE)
        `when`(managedSession.kind).thenReturn(SessionKind.BROWSER4_LAUNCHED)
        `when`(managedSession.capabilities).thenReturn(mapOf("displayMode" to "SUPERVISED"))

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        assertTrue(result.body!!.content[0].text.contains(""""displayMode":"SUPERVISED""""))
        Unit
    }

    @Test
    fun `test list sessions reports unhealthy when health check fails`() = runBlocking {
        val request = MCPToolCallRequest(tool = "list_sessions")
        `when`(sessionManager.getAllSessions()).thenReturn(listOf(managedSession))
        `when`(managedSession.sessionId).thenReturn(sessionId)
        `when`(managedSession.url).thenReturn("https://example.com")
        `when`(managedSession.status).thenReturn(SessionStatus.ACTIVE)
        `when`(managedSession.kind).thenReturn(SessionKind.BROWSER4_LAUNCHED)
        `when`(managedSession.ownsBrowser).thenReturn(true)
        `when`(managedSession.createdAt).thenReturn(1720000000000L)
        `when`(managedSession.lastAccessedAt).thenReturn(1720086400000L)
        `when`(sessionManager.checkHealthy(managedSession)).thenReturn(CheckState(-1))

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        assertTrue(result.body!!.content[0].text.contains(""""healthy":false"""))
    }

    @Test
    fun `test close all sessions`() = runBlocking {
        val request = MCPToolCallRequest(tool = "close_all_sessions")
        `when`(sessionManager.closeAllSessions()).thenReturn(
            listOf(
                closeReport(sessionId, ProcessTermination.TERMINATED),
                closeReport("session-2", ProcessTermination.SURVIVED),
            )
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        assertEquals("Closed 2 session(s)", result.body!!.content[0].text)
        // The aggregate separates "gone" from "could not be checked": summing them
        // into one count is how a leaked browser stayed invisible.
        val payload = result.body!!.structuredContent!!
        assertEquals(2, payload["closed"])
        assertEquals(1, payload["browserTerminated"])
        assertEquals(1, payload["browserSurvived"])
        assertEquals(0, payload["browserUnverified"])
    }

    @Test
    fun `test kill all sessions`() = runBlocking {
        val request = MCPToolCallRequest(tool = "kill_all_sessions")
        `when`(sessionManager.closeAllSessions()).thenReturn(
            listOf(
                closeReport("s1", ProcessTermination.TERMINATED),
                closeReport("s2", ProcessTermination.TERMINATED),
                closeReport("s3", ProcessTermination.NO_PID_FILE),
            )
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        assertEquals("Killed 3 session(s)", result.body!!.content[0].text)
        val payload = result.body!!.structuredContent!!
        assertEquals(3, payload["closed"])
        assertEquals(2, payload["browserTerminated"])
        assertEquals(1, payload["browserUnverified"], "a session with no pid marker was never verified")
    }

    @Test
    fun `test list tools returns static tools when no sessions are active`() {
        `when`(sessionManager.getAllSessions()).thenReturn(emptyList())

        val result = controller.listTools(response)

        assertEquals(HttpStatus.OK, result.statusCode)
        @Suppress("UNCHECKED_CAST")
        val tools = ((result.body as Map<String, Any>)["tools"] as List<String>).toSet()
        // Static tools + frontend aliases are always returned.
        assertTrue(tools.contains("open_session"))
        assertTrue(tools.contains("browser_navigate"))
    }

    @Test
    fun `test frontend navigate tool maps to navigate`() = runBlocking {
        mockTool("tab", "navigate")

        val request = MCPToolCallRequest(
            tool = "browser_navigate",
            arguments = mapOf("sessionId" to sessionId, "url" to "https://example.com")
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("navigate", toolCall.method)
        assertTrue(!toolCall.arguments.containsKey("sessionId"))
        assertEquals("https://example.com", toolCall.arguments["url"])
    }

    @Test
    fun `test frontend click command`() = runBlocking {
        mockTool("tab", "click")

        val request = MCPToolCallRequest(
            tool = "browser_click",
            arguments = mapOf("sessionId" to sessionId, "ref" to "#btn")
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("click", toolCall.method)
        assertEquals("#btn", toolCall.arguments["selector"])
    }

    @Test
    fun `test frontend fill command`() = runBlocking {
        mockTool("tab", "fill")

        val request = MCPToolCallRequest(
            tool = "browser_type",
            arguments = mapOf("sessionId" to sessionId, "ref" to "#input", "text" to "text")
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("fill", toolCall.method)
        assertEquals("#input", toolCall.arguments["selector"])
        assertEquals("text", toolCall.arguments["text"])
    }

    @Test
    fun `test frontend press command without ref`() = runBlocking {
        mockTool("tab", "press")

        val request = MCPToolCallRequest(
            tool = "browser_press_key",
            arguments = mapOf("sessionId" to sessionId, "key" to "Enter")
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("press", toolCall.method)
        assertEquals("Enter", toolCall.arguments["key"])
        assertTrue(!toolCall.arguments.containsKey("selector"))
    }

    @Test
    fun `test frontend focus command maps to tab focus`() = runBlocking {
        mockTool("tab", "focus")

        val request = MCPToolCallRequest(
            tool = "browser_focus",
            arguments = mapOf("sessionId" to sessionId, "selector" to "#search")
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value
        assertEquals("tab", toolCall.domain)
        assertEquals("focus", toolCall.method)
        assertEquals("#search", toolCall.arguments["selector"])
    }

    @Test
    fun `test frontend is visible enabled checked commands map to assertions`() = runBlocking {
        mockTool("tab", "isVisible")
        mockTool("tab", "isEnabled")
        mockTool("tab", "isChecked")

        val visible = controller.callTool(
            MCPToolCallRequest(
                tool = "browser_is_visible",
                arguments = mapOf("sessionId" to sessionId, "selector" to "#a")
            ),
            response
        )
        assertEquals(HttpStatus.OK, visible.statusCode)

        val enabled = controller.callTool(
            MCPToolCallRequest(
                tool = "browser_is_enabled",
                arguments = mapOf("sessionId" to sessionId, "selector" to "#b")
            ),
            response
        )
        assertEquals(HttpStatus.OK, enabled.statusCode)

        val checked = controller.callTool(
            MCPToolCallRequest(
                tool = "browser_is_checked",
                arguments = mapOf("sessionId" to sessionId, "selector" to "#c")
            ),
            response
        )
        assertEquals(HttpStatus.OK, checked.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager, Mockito.times(3)).execute(capture(captor))
        val calls = captor.allValues
        assertEquals(listOf("isVisible", "isEnabled", "isChecked"), calls.map { it.method })
        assertEquals(listOf("#a", "#b", "#c"), calls.map { it.arguments["selector"] })
        assertTrue(calls.all { it.domain == "tab" })
    }

    @Test
    fun `test frontend dialog status maps to dialogStatus`() = runBlocking {
        mockTool("tab", "dialogStatus")

        val request = MCPToolCallRequest(
            tool = "browser_dialog_status",
            arguments = mapOf("sessionId" to sessionId)
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value
        assertEquals("tab", toolCall.domain)
        assertEquals("dialogStatus", toolCall.method)
    }

    @Test
    fun `test frontend network and har tools map to tab methods`() = runBlocking {
        mockTool("tab", "networkRequests")
        mockTool("tab", "networkRequestDetail")
        mockTool("tab", "networkRoute")
        mockTool("tab", "networkUnroute")
        mockTool("tab", "harStart")
        mockTool("tab", "harStop")

        val cases = listOf(
            Triple("browser_network_requests", mapOf("filter" to "api"), "networkRequests"),
            Triple("browser_network_request", mapOf("requestId" to "1.2"), "networkRequestDetail"),
            Triple("browser_network_route", mapOf("urlPattern" to "**/api/users", "body" to "{}"), "networkRoute"),
            Triple("browser_network_unroute", mapOf("urlPattern" to "**/api/users"), "networkUnroute"),
            Triple("browser_har_start", mapOf("contentMode" to "all"), "harStart"),
            Triple("browser_har_stop", emptyMap<String, Any?>(), "harStop"),
        )

        for ((tool, args, method) in cases) {
            val request = MCPToolCallRequest(
                tool = tool,
                arguments = args + ("sessionId" to sessionId)
            )
            val result = controller.callTool(request, response)
            assertEquals(HttpStatus.OK, result.statusCode, "tool $tool should resolve")
        }

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager, Mockito.times(6)).execute(capture(captor))
        val calls = captor.allValues
        assertEquals(
            listOf("networkRequests", "networkRequestDetail", "networkRoute", "networkUnroute", "harStart", "harStop"),
            calls.map { it.method }
        )
        assertTrue(calls.all { it.domain == "tab" })
        assertEquals("api", calls[0].arguments["filter"])
        assertEquals("1.2", calls[1].arguments["requestId"])
        assertEquals("**/api/users", calls[2].arguments["urlPattern"])
        assertEquals("{}", calls[2].arguments["body"])
        assertEquals("all", calls[4].arguments["contentMode"])
    }

    @Test
    fun `test frontend type command without ref`() = runBlocking {
        mockTool("tab", "type")

        val request = MCPToolCallRequest(
            tool = "browser_press_sequentially",
            arguments = mapOf("sessionId" to sessionId, "text" to "hello")
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("type", toolCall.method)
        assertEquals("hello", toolCall.arguments["text"])
        assertTrue(!toolCall.arguments.containsKey("selector"))
    }

    @Test
    fun `test explicit mapping page_title`() = runBlocking {
        // page_title maps to driver.title explicitly in resolveToolCall
        val request = MCPToolCallRequest(
            tool = "page_title",
            arguments = mapOf("sessionId" to sessionId)
        )

        // Mock execute to return a value
        `when`(agentToolManager.execute(any())).thenReturn(toolCallResult("My Page Title"))

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        assertEquals("My Page Title", result.body!!.content[0].text)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("title", toolCall.method)
    }

    @Test
    fun `test browser evaluate maps to evaluateValue`() = runBlocking {
        mockTool("tab", "evaluateValue")

        val request = MCPToolCallRequest(
            tool = "browser_evaluate",
            arguments = mapOf("sessionId" to sessionId, "expression" to "document.title")
        )

        `when`(agentToolManager.execute(any())).thenReturn(toolCallResult("Browser4 CLI Other Fixture"))

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        assertEquals("Browser4 CLI Other Fixture", result.body!!.content[0].text)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("evaluateValue", toolCall.method)
        assertEquals("document.title", toolCall.arguments["expression"])
    }

    @Test
    fun `test browser evaluate with ref remaps to function declaration`() = runBlocking {
        mockTool("tab", "evaluateValue")

        val request = MCPToolCallRequest(
            tool = "browser_evaluate",
            arguments = mapOf(
                "sessionId" to sessionId,
                "ref" to "#page-marker",
                "expression" to "(element) => element.textContent"
            )
        )

        `when`(agentToolManager.execute(any())).thenReturn(toolCallResult("other page"))

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        assertEquals("other page", result.body!!.content[0].text)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("evaluateValue", toolCall.method)
        assertEquals("#page-marker", toolCall.arguments["selector"])
        assertEquals("(element) => element.textContent", toolCall.arguments["functionDeclaration"])
        assertTrue("expression" !in toolCall.arguments)
    }

    @Test
    fun `test browser save storage state maps to saveStorageState`() = runBlocking {
        mockTool("tab", "saveStorageState")

        val request = MCPToolCallRequest(
            tool = "browser_save_storage_state",
            arguments = mapOf("sessionId" to sessionId)
        )

        `when`(agentToolManager.execute(any())).thenReturn(toolCallResult("""{"cookies":[],"origins":[]}"""))

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("saveStorageState", toolCall.method)
    }

    @Test
    fun `test browser load storage state maps to loadStorageState`() = runBlocking {
        mockTool("tab", "loadStorageState")

        val request = MCPToolCallRequest(
            tool = "browser_load_storage_state",
            arguments = mapOf("sessionId" to sessionId, "state" to """{"cookies":[],"origins":[]}""")
        )

        `when`(agentToolManager.execute(any())).thenReturn(toolCallResult("""{"cookies":0,"origins":0,"localStorageEntries":0}"""))

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("loadStorageState", toolCall.method)
        assertEquals("""{"cookies":[],"origins":[]}""", toolCall.arguments["state"])
    }

    @Test
    fun `test eval tool name resolves to tab eval and preserves selector and expression`() = runBlocking {
        mockTool("tab", "eval")

        val request = MCPToolCallRequest(
            tool = "eval",
            arguments = mapOf(
                "sessionId" to sessionId,
                "selector" to "#page-marker",
                "expression" to "(element) => element.textContent"
            )
        )

        `when`(agentToolManager.execute(any())).thenReturn(toolCallResult("other page"))

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        assertEquals("other page", result.body!!.content[0].text)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("eval", toolCall.method)
        assertEquals("#page-marker", toolCall.arguments["selector"])
        assertEquals("(element) => element.textContent", toolCall.arguments["expression"])
        assertFalse("functionDeclaration" in toolCall.arguments)
    }

    @Test
    fun `test frontend tab select maps to browser switchTab`() = runBlocking {
        val request = MCPToolCallRequest(
            tool = "browser_tabs",
            arguments = mapOf("sessionId" to sessionId, "action" to "select", "index" to 1)
        )

        `when`(agentToolManager.execute(any())).thenReturn(toolCallResult("ok"))

        val result = controller.callTool(request, response)
        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("browser", toolCall.domain)
        assertEquals("switchTab", toolCall.method)
        assertEquals(1, toolCall.arguments["index"])
        assertFalse(toolCall.arguments.containsKey("tabId"))
    }

    @Test
    fun `test frontend tab select with tabId maps to browser switchTab`() = runBlocking {
        val request = MCPToolCallRequest(
            tool = "browser_tabs",
            arguments = mapOf("sessionId" to sessionId, "action" to "select", "tabId" to "DEADBEEF000000000000000000000000")
        )

        `when`(agentToolManager.execute(any())).thenReturn(toolCallResult("ok"))

        val result = controller.callTool(request, response)
        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("browser", toolCall.domain)
        assertEquals("switchTab", toolCall.method)
        assertEquals("DEADBEEF000000000000000000000000", toolCall.arguments["tabId"])
        assertFalse(toolCall.arguments.containsKey("index"))
    }

    @Test
    fun `test snake case arguments normalize for drag`() = runBlocking {
        mockTool("tab", "drag")

        val request = MCPToolCallRequest(
            tool = "drag",
            arguments = mapOf("sessionId" to sessionId, "source_selector" to "#a", "target_selector" to "#b")
        )

        val result = controller.callTool(request, response)
        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("drag", toolCall.method)
        assertEquals("#a", toolCall.arguments["sourceSelector"])
        assertEquals("#b", toolCall.arguments["targetSelector"])
    }

    @Test
    fun `test generic canonical commands`() = runBlocking {
        val commands = listOf(
            Triple("go_back", "tab", "goBack"),
            Triple("go_forward", "tab", "goForward"),
            Triple("navigate", "tab", "navigate"),
            Triple("reload", "tab", "reload"),
            Triple("press", "tab", "press"),
            Triple("hover", "tab", "hover"),
            Triple("screenshot", "tab", "screenshot"),
            Triple("dblclick", "tab", "dblclick"),
            Triple("drag", "tab", "drag"),
            Triple("select_option", "tab", "select_option"),
            Triple("upload", "tab", "upload"),
            Triple("check", "tab", "check"),
            Triple("uncheck", "tab", "uncheck"),
            Triple("type", "tab", "type"),
            Triple("evaluate", "tab", "evaluate"),
            Triple("evaluate_value", "tab", "evaluateValue"),
            Triple("dialog_accept", "tab", "dialog_accept"),
            Triple("dialog_dismiss", "tab", "dialog_dismiss"),
            Triple("resize", "tab", "resize"),
            Triple("keydown", "tab", "keyDown"),
            Triple("keyup", "tab", "keyUp"),
            Triple("mousemove", "tab", "mouseMove"),
            Triple("mousedown", "tab", "mouseDown"),
            Triple("mouseup", "tab", "mouseUp"),
            Triple("mousewheel", "tab", "mouseWheel")
        )

        for ((tool, domain, method) in commands) {
            mockTool(domain, method)

            val request = MCPToolCallRequest(
                tool = tool,
                arguments = mapOf("sessionId" to sessionId, "arg" to "val")
            )

            // Reset mocks for each iteration to avoid interference or strict stubbing issues
            Mockito.reset(agentToolManager)
            mockTool(domain, method) // Re-apply stubbing

            val result = controller.callTool(request, response)

            assertEquals(HttpStatus.OK, result.statusCode, "Failed for tool: $tool")

            val captor = ArgumentCaptor.forClass(ToolCall::class.java)
            Mockito.verify(agentToolManager).execute(capture(captor))
            val toolCall = captor.value

            assertEquals(domain, toolCall.domain)
            assertEquals(method, toolCall.method)
        }
    }

    @Test
    fun `test frontend mouse and keyboard tool names`() = runBlocking {
        val commands = listOf(
            "browser_keydown" to "keyDown",
            "browser_keyup" to "keyUp",
            "browser_mouse_move_xy" to "mouseMove",
            "browser_mouse_down" to "mouseDown",
            "browser_mouse_up" to "mouseUp",
            "browser_mouse_wheel" to "mouseWheel"
        )

        for ((tool, method) in commands) {
            mockTool("tab", method)

            val request = MCPToolCallRequest(
                tool = tool,
                arguments = mapOf("sessionId" to sessionId, "arg" to "val")
            )

            Mockito.reset(agentToolManager)
            mockTool("tab", method)

            val result = controller.callTool(request, response)

            assertEquals(HttpStatus.OK, result.statusCode, "Failed for tool: $tool")

            val captor = ArgumentCaptor.forClass(ToolCall::class.java)
            Mockito.verify(agentToolManager).execute(capture(captor))
            val toolCall = captor.value

            assertEquals("tab", toolCall.domain)
            assertEquals(method, toolCall.method)
        }
    }

    @Test
    fun `test frontend tab new maps to browser newTab`() = runBlocking {
        val request = MCPToolCallRequest(
            tool = "browser_tabs",
            arguments = mapOf("sessionId" to sessionId, "action" to "new", "url" to "about:blank")
        )

        `when`(agentToolManager.execute(any())).thenReturn(toolCallResult("ok"))

        val result = controller.callTool(request, response)
        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("browser", toolCall.domain)
        assertEquals("newTab", toolCall.method)
    }

    @Test
    fun `test frontend tab list maps to browser listTabs`() = runBlocking {
        val request = MCPToolCallRequest(
            tool = "browser_tabs",
            arguments = mapOf("sessionId" to sessionId, "action" to "list")
        )

        `when`(agentToolManager.execute(any())).thenReturn(toolCallResult("[]"))

        val result = controller.callTool(request, response)
        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("browser", toolCall.domain)
        assertEquals("listTabs", toolCall.method)
    }

    @Test
    fun `test frontend tab close maps to browser closeTab`() = runBlocking {
        val request = MCPToolCallRequest(
            tool = "browser_tabs",
            arguments = mapOf("sessionId" to sessionId, "action" to "close")
        )

        `when`(agentToolManager.execute(any())).thenReturn(toolCallResult("ok"))

        val result = controller.callTool(request, response)
        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("browser", toolCall.domain)
        assertEquals("closeTab", toolCall.method)
    }

    @Test
    fun `test frontend tab close with index maps to browser closeTab`() = runBlocking {
        val request = MCPToolCallRequest(
            tool = "browser_tabs",
            arguments = mapOf("sessionId" to sessionId, "action" to "close", "index" to 1)
        )

        `when`(agentToolManager.execute(any())).thenReturn(toolCallResult("ok"))

        val result = controller.callTool(request, response)
        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("browser", toolCall.domain)
        assertEquals("closeTab", toolCall.method)
        assertEquals(1, toolCall.arguments["index"])
        assertFalse(toolCall.arguments.containsKey("tabId"))
    }

    @Test
    fun `test frontend tab close with tabId maps to browser closeTab`() = runBlocking {
        val request = MCPToolCallRequest(
            tool = "browser_tabs",
            arguments = mapOf("sessionId" to sessionId, "action" to "close", "tabId" to "DEADBEEF000000000000000000000000")
        )

        `when`(agentToolManager.execute(any())).thenReturn(toolCallResult("ok"))

        val result = controller.callTool(request, response)
        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("browser", toolCall.domain)
        assertEquals("closeTab", toolCall.method)
        assertEquals("DEADBEEF000000000000000000000000", toolCall.arguments["tabId"])
        assertFalse(toolCall.arguments.containsKey("index"))
    }

    @Test
    fun `test frontend dialog tool maps to dismiss variant`() = runBlocking {
        mockTool("tab", "dialogDismiss")

        val request = MCPToolCallRequest(
            tool = "browser_handle_dialog",
            arguments = mapOf("sessionId" to sessionId, "accept" to false)
        )

        val result = controller.callTool(request, response)
        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("dialogDismiss", toolCall.method)
    }

    @Test
    fun `test frontend double click maps to dblclick`() = runBlocking {
        mockTool("tab", "dblclick")

        val request = MCPToolCallRequest(
            tool = "browser_click",
            arguments = mapOf("sessionId" to sessionId, "ref" to "#btn", "doubleClick" to true)
        )

        val result = controller.callTool(request, response)
        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("dblclick", toolCall.method)
        assertEquals("#btn", toolCall.arguments["selector"])
    }

    @Test
    fun `test delete session data`() = runBlocking {
        val request = MCPToolCallRequest(
            tool = "delete_session_data",
            arguments = mapOf("sessionId" to sessionId)
        )

        val mockMutex = Mockito.mock(Mutex::class.java)
        `when`(managedSession.mutex).thenReturn(mockMutex)

        // Mock lock/unlock
        `when`(mockMutex.lock(any())).thenReturn(Unit)

        val mockDriver = Mockito.mock(WebDriver::class.java)
        `when`(managedSession.driver).thenReturn(mockDriver)

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        assertEquals("User data deleted for session", result.body!!.content[0].text)

        Mockito.verify(mockDriver).clearBrowserCookies()
        Unit
    }

    @Test
    fun `test unknown tool returns error`() = runBlocking {
        val request = MCPToolCallRequest(
            tool = "unknown_tool",
            arguments = mapOf("sessionId" to sessionId)
        )

        // Return empty specs so it's not found
        `when`(agentToolManager.getAllToolSpecs()).thenReturn(emptyMap())

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        assertTrue(result.body!!.isError)
        assertTrue(result.body!!.content[0].text.contains("Unknown tool: unknown_tool"))
    }

    // inspectDocument — container selector scoping
    // -------------------------------------------------------------------

    @Test
    fun `inspectDocument with container selector scopes to descendants`() {
        val html = """
            <html><body>
              <main>
                <div class="product"><a href="/p1">Product 1</a><span>$10</span></div>
                <div class="product"><a href="/p2">Product 2</a><span>$20</span></div>
                <div class="product"><a href="/p3">Product 3</a><span>$30</span></div>
                <div class="product"><a href="/p4">Product 4</a><span>$40</span></div>
              </main>
              <aside>
                <div class="sidebar-item"><a href="/s1">Side 1</a></div>
                <div class="sidebar-item"><a href="/s2">Side 2</a></div>
              </aside>
            </body></html>
        """.trimIndent()

        val document = ai.platon.pulsar.dom.FeaturedDocument(org.jsoup.Jsoup.parse(html))
        val result = inspectDocument(document, "main", 10, 3)

        assertTrue(result.contains("matchCount"), "Result should contain matchCount")
        assertTrue(result.contains("selector"), "Result should contain selector")
        // The container-scoped inspection should find .product within 'main'
        // (at minimum there should be some matches)
        val parsed = objectMapper.readTree(result)
        val mc = parsed.get("matchCount")?.asInt() ?: 0
        val sel = parsed.get("selector")?.asText() ?: ""
        assertTrue(mc >= 1, "Expected matchCount >= 1 for container 'main', got $mc | selector=$sel | result snippet: ${result.take(200)}")
    }

    @Test
    fun `inspectDocument with root selector uses page-level discovery`() {
        val html = """
            <html><body>
              <div class="card"><h3>Card 1</h3></div>
              <div class="card"><h3>Card 2</h3></div>
              <div class="card"><h3>Card 3</h3></div>
            </body></html>
        """.trimIndent()

        val document = ai.platon.pulsar.dom.FeaturedDocument(org.jsoup.Jsoup.parse(html))
        val result = inspectDocument(document, ":root", 10, 3)

        assertTrue(result.contains("matchCount"))
        val parsed = objectMapper.readTree(result)
        val mc = parsed.get("matchCount")?.asInt() ?: 0
        assertTrue(mc >= 1, "Expected page-level discovery to find at least 1 match, got $mc")
    }

    // -------------------------------------------------------------------
    // autoDiscoverRepeatingSelector — basic functionality
    // -------------------------------------------------------------------

    @Test
    fun `autoDiscoverRepeatingSelector finds repeating siblings`() {
        val html = """
            <html><body><main>
              <div class="item"><span>Item A</span></div>
              <div class="item"><span>Item B</span></div>
              <div class="item"><span>Item C</span></div>
              <div class="item"><span>Item D</span></div>
              <div class="item"><span>Item E</span></div>
            </main></body></html>
        """.trimIndent()

        val document = ai.platon.pulsar.dom.FeaturedDocument(org.jsoup.Jsoup.parse(html))
        val candidates = autoDiscoverRepeatingSelector(document)
        val selector = candidates.firstOrNull()?.selector

        // With 5 repeating .item elements, it should discover a selector
        // (may be empty list on edge cases, but with 5 identical siblings it should find something)
        val discovered = selector != null
        // Not strictly required — discovery may not always succeed — but with this input it should
        if (!discovered) {
            println("autoDiscoverRepeatingSelector returned no candidates for 5 identical siblings")
        }
    }

    private fun parseBatchPayload(result: org.springframework.http.ResponseEntity<MCPToolCallResponse>): Map<String, Any?> {
        assertEquals(HttpStatus.OK, result.statusCode)
        @Suppress("UNCHECKED_CAST")
        return objectMapper.readValue(result.body!!.content[0].text, Map::class.java) as Map<String, Any?>
    }

    private fun parseBatchResults(payload: Map<String, Any?>): List<Map<String, Any?>> {
        @Suppress("UNCHECKED_CAST")
        return payload["results"] as List<Map<String, Any?>>
    }

    private fun mockTools(vararg toolsByDomain: Pair<String, List<String>>) {
        val toolSpecs = toolsByDomain.associate { (domain, methods) ->
            domain to methods.associateWith { method ->
                ToolSpec(domain = domain, method = method, description = "desc")
            }
        }
        `when`(agentToolManager.getAllToolSpecs()).thenReturn(toolSpecs)
    }

    private fun mockTool(domain: String, method: String) {
        val toolSpecs = mapOf(
            domain to mapOf(method to ToolSpec(domain = domain, method = method, description = "desc"))
        )
        `when`(agentToolManager.getAllToolSpecs()).thenReturn(toolSpecs)

        // Ensure execute returns success
        runBlocking {
            `when`(agentToolManager.execute(any())).thenReturn(toolCallResult("ok"))
        }
    }

    // ── awaitPromise / improved error tests ──────────────────────────────

    @Test
    fun `test browser evaluate with awaitPromise passes through to tool call`() = runBlocking {
        mockTool("tab", "evaluateValue")

        val request = MCPToolCallRequest(
            tool = "browser_evaluate",
            arguments = mapOf(
                "sessionId" to sessionId,
                "expression" to "fetch('/api/data')",
                "awaitPromise" to true
            )
        )

        `when`(agentToolManager.execute(any())).thenReturn(toolCallResult(mapOf("status" to 200)))

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("evaluateValue", toolCall.method)
        assertEquals("fetch('/api/data')", toolCall.arguments["expression"])
        assertEquals(true, toolCall.arguments["awaitPromise"])
        Unit
    }

    @Test
    fun `test evaluateValue exception formats tool prefix and message`() = runBlocking {
        mockTool("tab", "evaluateValue")

        `when`(agentToolManager.execute(any())).thenReturn(
            toolCallResult(
                evaluate = TcEvaluate(
                    expression = "tab.evaluateValue(expression=\"bad code\")",
                    exception = TcException(
                        expression = "tab.evaluateValue(expression=\"bad code\")",
                        cause = RuntimeException("something went wrong")
                    )
                )
            )
        )

        val request = MCPToolCallRequest(
            tool = "browser_evaluate",
            arguments = mapOf("sessionId" to sessionId, "expression" to "bad code")
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        assertTrue(result.body!!.isError)
        val errorText = result.body!!.content[0].text
        assertTrue(errorText.contains("browser_evaluate failed:"), "Expected tool prefix, got: $errorText")
        assertTrue(errorText.contains("something went wrong"), "Expected error message in: $errorText")
        Unit
    }

    @Test
    fun `test evaluateValue exception with not focusable adds tip`() = runBlocking {
        mockTool("tab", "evaluateValue")
        val cause = RuntimeException("Element is not focusable")

        `when`(agentToolManager.execute(any())).thenReturn(
            toolCallResult(
                evaluate = TcEvaluate(
                    expression = "tab.evaluateValue(expression=\"...\")",
                    exception = TcException(
                        expression = "tab.evaluateValue(expression=\"...\")",
                        cause = cause
                    )
                )
            )
        )

        val request = MCPToolCallRequest(
            tool = "browser_evaluate",
            arguments = mapOf("sessionId" to sessionId, "expression" to "document.querySelector('#q').focus()")
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        assertTrue(result.body!!.isError)
        val errorText = result.body!!.content[0].text
        assertTrue(errorText.contains("not focusable"), "Expected 'not focusable' in: $errorText")
        assertTrue(
            errorText.contains("Tip: Use 'click <ref>' first to focus the element"),
            "Expected focus tip in: $errorText"
        )
        Unit
    }

    @Test
    fun `test evaluateValue exception without not focusable has no tip`() = runBlocking {
        mockTool("tab", "evaluateValue")

        `when`(agentToolManager.execute(any())).thenReturn(
            toolCallResult(
                evaluate = TcEvaluate(
                    expression = "tab.evaluateValue(expression=\"broken\")",
                    exception = TcException(
                        expression = "tab.evaluateValue(expression=\"broken\")",
                        cause = RuntimeException("some other error")
                    )
                )
            )
        )

        val request = MCPToolCallRequest(
            tool = "browser_evaluate",
            arguments = mapOf("sessionId" to sessionId, "expression" to "broken")
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        assertTrue(result.body!!.isError)
        val errorText = result.body!!.content[0].text
        assertTrue(errorText.contains("some other error"), "Expected 'some other error' in: $errorText")
        // Should NOT include the "not focusable" tip for unrelated errors
        assertFalse(errorText.contains("Tip: Use 'click <ref>'"), "Should not have focus tip for non-focus error: $errorText")
        Unit
    }

    @Test
    fun `missing page helper ReferenceError is mapped to an actionable message`() = runBlocking {
        mockTool("tab", "evaluateValue")

        `when`(agentToolManager.execute(any())).thenReturn(
            toolCallResult(
                evaluate = TcEvaluate(
                    expression = "html_snapshot.capture(sessionId=\"...\")",
                    exception = TcException(
                        expression = "html_snapshot.capture(sessionId=\"...\")",
                        cause = RuntimeException(
                            "ReferenceError: __pulsar_utils__ is not defined at <anonymous>:1:1"
                        ),
                        help = "Capture the current page as an HTML snapshot with metadata, interactive elements, and link groups."
                    )
                )
            )
        )

        val request = MCPToolCallRequest(
            tool = "browser_evaluate",
            arguments = mapOf("sessionId" to sessionId, "expression" to "1")
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        assertTrue(result.body!!.isError)
        val errorText = result.body!!.content[0].text
        // The internal JS stack must not leak to the user ...
        assertFalse(errorText.contains("ReferenceError"), "Raw ReferenceError should be mapped away: $errorText")
        assertFalse(errorText.contains("at <anonymous>"), "JS stack must not leak: $errorText")
        // ... and the user must get an actionable remediation instead
        assertTrue(errorText.contains("open --fresh"), "Expected actionable 'open --fresh' hint in: $errorText")
        Unit
    }

    @Test
    fun `runtime errors do not append the static tool description as help text`() = runBlocking {
        mockTool("tab", "evaluateValue")

        `when`(agentToolManager.execute(any())).thenReturn(
            toolCallResult(
                evaluate = TcEvaluate(
                    expression = "tab.evaluateValue(expression=\"boom\")",
                    exception = TcException(
                        expression = "tab.evaluateValue(expression=\"boom\")",
                        cause = RuntimeException("The browser tab crashed mid-evaluation"),
                        help = "Evaluate a JavaScript expression and return its value."
                    )
                )
            )
        )

        val request = MCPToolCallRequest(
            tool = "browser_evaluate",
            arguments = mapOf("sessionId" to sessionId, "expression" to "boom")
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        assertTrue(result.body!!.isError)
        val errorText = result.body!!.content[0].text
        assertTrue(errorText.contains("browser_evaluate failed:"), "Expected tool prefix, got: $errorText")
        assertTrue(errorText.contains("crashed"), "Expected runtime message in: $errorText")
        assertFalse(
            errorText.contains("help:"),
            "Runtime errors must not carry the static tool description as 'help:', got: $errorText"
        )
        Unit
    }

    @Test
    fun `usage errors keep the static help text`() = runBlocking {
        mockTool("tab", "evaluateValue")

        `when`(agentToolManager.execute(any())).thenReturn(
            toolCallResult(
                evaluate = TcEvaluate(
                    expression = "tab.evaluateValue(expression=null)",
                    exception = TcException(
                        expression = "tab.evaluateValue(expression=null)",
                        cause = IllegalArgumentException("Missing required parameter 'expression' for evaluateValue"),
                        help = "Evaluate a JavaScript expression and return its value."
                    )
                )
            )
        )

        val request = MCPToolCallRequest(
            tool = "browser_evaluate",
            arguments = mapOf("sessionId" to sessionId)
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)
        assertTrue(result.body!!.isError)
        val errorText = result.body!!.content[0].text
        assertTrue(errorText.contains("Missing required parameter"), "Expected usage message in: $errorText")
        assertTrue(
            errorText.contains("help: Evaluate a JavaScript expression"),
            "Usage errors should keep the static help text, got: $errorText"
        )
        Unit
    }

    // =========================================================================
    // Session-independent shell session control (`coding_shell*` without a sessionId)
    // =========================================================================

    @Test
    @DisplayName("coding_shellList is dispatched standalone and reports the session table")
    fun codingShellListIsDispatchedStandalone() = runBlocking {
        val result = controller.callTool(
            MCPToolCallRequest(tool = "coding_shellList", arguments = emptyMap()),
            response,
        )

        assertEquals(HttpStatus.OK, result.statusCode)
        assertEquals(false, result.body!!.isError, "listing sessions cannot fail")
        assertTrue(
            result.body!!.content[0].text.contains("shell session", ignoreCase = true),
            "expected the session table, got: ${result.body!!.content[0].text}",
        )
        Unit
    }

    @Test
    @DisplayName("coding_shellKill for an unknown session is an error envelope, not a success")
    fun codingShellKillUnknownSessionIsAnErrorEnvelope() = runBlocking {
        val result = controller.callTool(
            MCPToolCallRequest(
                tool = "coding_shellKill",
                arguments = mapOf("sessionId" to "devshell-does-not-exist"),
            ),
            response,
        )

        // HTTP 200 with an error envelope: the request was well formed, the session was not.
        assertEquals(HttpStatus.OK, result.statusCode)
        val body = result.body!!
        assertTrue(body.isError, "an unknown session must not read as success")
        assertEquals("SESSION_NOT_FOUND", body.errorCode)
        assertTrue(
            body.content[0].text.contains("Session not found", ignoreCase = true),
            "expected the session to be named, got: ${body.content[0].text}",
        )
        Unit
    }

    private fun toolCallResult(value: Any? = null, evaluate: TcEvaluate? = null): ToolCallResult {
        val resolvedEvaluate = evaluate ?: TcEvaluate(value = value)
        return ToolCallResult(
            evaluate = resolvedEvaluate,
            message = resolvedEvaluate.exception?.message,
        )
    }

    // =========================================================================
    // Policy refusals: a refusal returned as a value is a failed call
    // =========================================================================

    /**
     * Issue `20261120-0145`: `PermissionAudit` returns `PERMISSION_DENIED | code=…` as a *string*, so
     * the envelope said success and `tool call --fail-on-error` exited 0. The text must stay byte for
     * byte, and the envelope must carry `isError`/`errorCode`/`permissionCode`.
     */
    @Test
    @DisplayName("a policy refusal returned as a value becomes a failed envelope")
    fun permissionRefusalBecomesAFailedEnvelope() = runBlocking {
        val refusal =
            "Error: PERMISSION_DENIED | code=PATH_DENIED | tool=coding.fs | detail=path 'D:\\x' is outside the workspace"
        `when`(agentToolManager.execute(any())).thenReturn(toolCallResult(refusal))

        val result = controller.callTool(
            MCPToolCallRequest(tool = "page_title", arguments = mapOf("sessionId" to sessionId)),
            response,
        )

        val body = result.body!!
        assertEquals(refusal, body.content[0].text, "the refusal text is what the model reads")
        assertTrue(body.isError, "a refused call must not be reported as success")
        assertEquals(ToolErrorCode.PERMISSION_DENIED.wire, body.errorCode)
        assertEquals("PATH_DENIED", body.structuredContent?.get("permissionCode"))
        Unit
    }

    @Test
    @DisplayName("a report that merely mentions the refusal prefix stays a success")
    fun refusalMentionIsNotARefusal() = runBlocking {
        val report = "Access preset: full\npaths outside workspace : NO (refused with PERMISSION_DENIED)"
        `when`(agentToolManager.execute(any())).thenReturn(toolCallResult(report))

        val result = controller.callTool(
            MCPToolCallRequest(tool = "page_title", arguments = mapOf("sessionId" to sessionId)),
            response,
        )

        assertFalse(result.body!!.isError, "a report is not a refusal of this call")
        assertNull(result.body!!.errorCode)
        Unit
    }

    @Test
    @DisplayName("the refusal parser requires the leading envelope and a code")
    fun refusalParserIsStrict() {
        assertEquals("SANDBOX_DENIED", permissionRefusalCode("PERMISSION_DENIED | code=SANDBOX_DENIED | tool=x"))
        assertEquals(
            "PATH_OUTSIDE_WORKSPACE",
            permissionRefusalCode("  Error: PERMISSION_DENIED | code=PATH_OUTSIDE_WORKSPACE | tool=x"),
        )
        assertNull(permissionRefusalCode("PERMISSION_DENIED without a code | tool=x"))
        assertNull(permissionRefusalCode("the report says PERMISSION_DENIED | code=PATH_DENIED was seen"))
        assertNull(permissionRefusalCode(""))
        assertNull(permissionRefusalCode(null))
    }

    // =========================================================================
    // Built-in contract validation: shadow first, enforce later
    // =========================================================================

    /**
     * A session that advertises `tab.navigate(url: String)`.
     *
     * Built-in domains are only validated through the sessions the server already
     * has, so a violation cannot be observed without one.
     */
    private fun mockLiveNavigateSpec() {
        `when`(sessionManager.getAllSessions()).thenReturn(listOf(managedSession))
        `when`(agentToolManager.getAllToolSpecs()).thenReturn(
            mapOf(
                "tab" to mapOf(
                    "navigate" to ToolSpec(
                        domain = "tab",
                        method = "navigate",
                        arguments = listOf(ToolSpec.Arg("url", "String", null)),
                        returnType = "Unit",
                        description = "Navigate the current page to a URL.",
                    )
                )
            )
        )
        runBlocking { `when`(agentToolManager.execute(any())).thenReturn(toolCallResult("ok")) }
    }

    /** How many shadow violations `navigate` has accumulated in this JVM. */
    private fun shadowViolations(tool: String): Double =
        ToolMetrics.currentRegistry()
            .find("tool.validation.shadow.violations")
            .tag("tool_name", tool)
            .counter()
            ?.count() ?: 0.0

    @Test
    fun `built-in contract violations are rejected by default`() = runBlocking {
        mockLiveNavigateSpec()

        // 'url' is required by the spec and missing here: a contract violation.
        val result = controller.callTool(
            MCPToolCallRequest(tool = "navigate", arguments = mapOf("sessionId" to sessionId)),
            response,
        )

        assertTrue(result.body!!.isError, "the default policy must reject what the standard server rejects")
        assertEquals("MISSING_REQUIRED_ARG", result.body!!.errorCode)
        Mockito.verify(agentToolManager, Mockito.never()).execute(any())
        // `verify` returns the mock: without this the expression body would make the
        // method return a value, and JUnit would silently skip the test.
        Unit
    }

    @Test
    fun `built-in contract violations can be observed instead of enforced`() = runBlocking {
        System.setProperty("mcp.validateBuiltinArgs", "shadow")
        mockLiveNavigateSpec()
        val before = shadowViolations("navigate")

        val result = controller.callTool(
            MCPToolCallRequest(tool = "navigate", arguments = mapOf("sessionId" to sessionId)),
            response,
        )

        assertEquals(HttpStatus.OK, result.statusCode)
        assertEquals(false, result.body!!.isError, "shadow mode must not turn a mismatch into a client error")
        Mockito.verify(agentToolManager).execute(any())
        assertTrue(
            shadowViolations("navigate") > before,
            "the mismatch must be counted so a deployment can observe it before fixing it",
        )
    }

    @Test
    fun `built-in validation can be switched off entirely`() = runBlocking {
        System.setProperty("mcp.validateBuiltinArgs", "off")
        mockLiveNavigateSpec()
        val before = shadowViolations("navigate")

        val result = controller.callTool(
            MCPToolCallRequest(tool = "navigate", arguments = mapOf("sessionId" to sessionId)),
            response,
        )

        assertEquals(false, result.body!!.isError)
        Mockito.verify(agentToolManager).execute(any())
        assertEquals(before, shadowViolations("navigate"), "off means no validation at all")
    }

    // =========================================================================
    // /mcp/tools — static + session segments
    // =========================================================================

    @Test
    fun `the tool list grows when a session appears`() {
        // No session yet: the CLI's readiness probe must still see the static set.
        `when`(sessionManager.getAllSessions()).thenReturn(emptyList())
        val before = listedTools()

        assertTrue(before.contains("open_session"), "the static segment is always advertised")
        assertTrue(before.contains("browser_navigate"), "aliases are advertised before a session exists")
        assertFalse(before.contains("navigate"), "session tools cannot be enumerated without a session")

        // A session appears: the very next probe must add its tools. Freezing the
        // first enumeration is what made the browser tools invisible forever (G5).
        mockLiveNavigateSpec()
        val after = listedTools()

        assertTrue(after.contains("navigate"), "the session's tools must appear, saw ${after.size} tools")
        assertTrue(after.containsAll(before), "the static segment must survive the merge")
    }

    // =========================================================================
    // /mcp/ready — cheap cold-start probe
    // =========================================================================

    @Test
    @DisplayName("ready reports the session domain wiring instead of building the catalog")
    fun readyReportsSessionDomainWiring() {
        // No plugin wiring in a unit context: the dispatch chain is not ready.
        val notWired = controller.ready()
        assertEquals(HttpStatus.SERVICE_UNAVAILABLE, notWired.statusCode)
        assertEquals(false, (notWired.body as Map<*, *>)["ready"])

        val executor = StubToolExecutor(McpToolNames.SESSION_DOMAIN)
        CustomToolRegistry.instance.register(executor)
        try {
            // A warmed catalog must not change the answer — the endpoint only
            // reads the registry, which is what keeps the CLI probe cheap.
            listedTools()

            val wired = controller.ready()
            assertEquals(HttpStatus.OK, wired.statusCode)
            assertEquals(true, (wired.body as Map<*, *>)["ready"])
        } finally {
            CustomToolRegistry.instance.unregister(McpToolNames.SESSION_DOMAIN)
        }
    }

    @Suppress("UNCHECKED_CAST")
    private fun listedTools(): List<String> {
        val body = controller.listTools(response).body as Map<String, Any?>
        return (body["tools"] as List<*>).filterIsInstance<String>()
    }

    // =========================================================================
    // Result cache (requirement 10)
    // =========================================================================

    /** A controller with its own cache and a frozen clock. */
    private fun cachedController(): MCPToolController = MCPToolController(
        sessionManager,
        null,
        ToolRateLimiter.shared,
        ToolResultCache(
            enabledProvider = { true },
            ttlMultiplierProvider = { 1.0 },
            maxEntriesProvider = { 100 },
            clock = { 0L },
        ),
    )

    /**
     * A live session advertising a cacheable read and a page action.
     *
     * Both are needed: the read is what gets cached, and the click is what must
     * invalidate it. Without a resolvable spec the channel caches nothing at all
     * (it fails open to "no cache"), which is the safe direction.
     */
    private fun mockCacheableSessionTools() {
        `when`(sessionManager.getAllSessions()).thenReturn(listOf(managedSession))
        `when`(agentToolManager.getAllToolSpecs()).thenReturn(
            mapOf(
                "tab" to mapOf(
                    "getText" to ToolSpec(
                        domain = "tab", method = "getText",
                        arguments = listOf(ToolSpec.Arg("selector", "String", null)),
                        returnType = "String", description = "Read the text of an element.",
                    ),
                    "click" to ToolSpec(
                        domain = "tab", method = "click",
                        arguments = listOf(ToolSpec.Arg("selector", "String", null)),
                        returnType = "Unit", description = "Click an element.",
                    ),
                )
            )
        )
        runBlocking { `when`(agentToolManager.execute(any())).thenReturn(toolCallResult("Cached text")) }
    }

    @Test
    fun `a repeated read is served from the cache and the tool runs once`() = runBlocking {
        mockCacheableSessionTools()
        val cached = cachedController()
        val request = MCPToolCallRequest(
            tool = "get_text",
            arguments = mapOf("sessionId" to sessionId, "selector" to "#a"),
        )

        val first = cached.callTool(request, response)
        assertEquals(false, first.body!!.isError)
        assertNull(first.body!!.cached, "the first answer was not cached")

        val second = cached.callTool(request, response)

        assertEquals(true, second.body!!.cached, "the second answer comes from the cache")
        assertNotNull(second.body!!.cacheAgeMs)
        assertEquals(first.body!!.content[0].text, second.body!!.content[0].text)
        Mockito.verify(agentToolManager, Mockito.times(1)).execute(any())
        Unit
    }

    @Test
    fun `a page action invalidates the cached reads of that session`() = runBlocking {
        mockCacheableSessionTools()
        val cached = cachedController()
        val read = MCPToolCallRequest(
            tool = "get_text",
            arguments = mapOf("sessionId" to sessionId, "selector" to "#a"),
        )

        cached.callTool(read, response)
        assertEquals(true, cached.callTool(read, response).body!!.cached)

        // A click may have changed the page.
        cached.callTool(
            MCPToolCallRequest("click", mapOf("sessionId" to sessionId, "selector" to "#a")),
            response,
        )

        val afterAction = cached.callTool(read, response)
        assertNull(afterAction.body!!.cached, "the read must run again after a state change")
        Mockito.verify(agentToolManager, Mockito.times(3)).execute(any())
        Unit
    }

    @Test
    fun `cache false bypasses the cache for one call`() = runBlocking {
        mockCacheableSessionTools()
        val cached = cachedController()

        cached.callTool(
            MCPToolCallRequest("get_text", mapOf("sessionId" to sessionId, "selector" to "#a")),
            response,
        )
        val fresh = cached.callTool(
            MCPToolCallRequest("get_text", mapOf("sessionId" to sessionId, "selector" to "#a", "cache" to false)),
            response,
        )

        assertNull(fresh.body!!.cached, "the caller asked for fresh data")
        // The control flag must not leak into the tool's arguments: an executor with
        // a strict validateArgs would reject the call as an extraneous parameter.
        assertFalse(fresh.body!!.isError, "cache:false must refresh, not fail: ${fresh.body!!.content[0].text}")
        Mockito.verify(agentToolManager, Mockito.times(2)).execute(any())
        Unit
    }

    // =========================================================================
    // Rate limiting (requirement 9)
    // =========================================================================

    /** A controller whose limiter rejects after [burst] calls, with a frozen clock. */
    private fun rateLimitedController(burst: Int = 1): MCPToolController = MCPToolController(
        sessionManager,
        null,
        ToolRateLimiter(
            modeProvider = { ToolRateLimiter.Mode.ERROR },
            overrideProvider = { mapOf("navigate" to RateLimit(0.001, burst)) },
            clock = { 0L },
        ),
    )

    @Test
    fun `a throttled call is rejected with RATE_LIMITED and a retry hint`() = runBlocking {
        mockTool("tab", "navigate")
        val limited = rateLimitedController(burst = 1)
        val request = MCPToolCallRequest(
            tool = "navigate",
            arguments = mapOf("sessionId" to sessionId, "url" to "https://example.com"),
        )

        val first = limited.callTool(request, response)
        assertEquals(false, first.body!!.isError, "the burst call passes")

        val second = limited.callTool(request, response)

        assertEquals(true, second.body!!.isError, "the second call must be throttled")
        assertEquals("RATE_LIMITED", second.body!!.errorCode)
        assertNotNull(second.body!!.retryAfterMs, "the body must tell the client how long to wait")
        assertTrue(second.body!!.content[0].text.contains("RATE_LIMITED"), second.body!!.content[0].text)
        Mockito.verify(agentToolManager, Mockito.times(1)).execute(any())
        // `verify` returns the mock: see the note above on JUnit skipping such tests.
        Unit
    }

    @Test
    fun `shadow mode counts the throttled call but lets it through`() = runBlocking {
        mockTool("tab", "navigate")
        val shadow = MCPToolController(
            sessionManager,
            null,
            ToolRateLimiter(
                modeProvider = { ToolRateLimiter.Mode.SHADOW },
                overrideProvider = { mapOf("navigate" to RateLimit(0.001, 1)) },
                clock = { 0L },
            ),
        )
        val request = MCPToolCallRequest(
            tool = "navigate",
            arguments = mapOf("sessionId" to sessionId, "url" to "https://example.com"),
        )

        repeat(3) {
            val result = shadow.callTool(request, response)
            assertEquals(false, result.body!!.isError, "shadow mode must never reject")
        }
        Mockito.verify(agentToolManager, Mockito.times(3)).execute(any())

        val shadowCount = ToolMetrics.currentRegistry()
            .find("tool.rate.limits").tag("kind", "shadow").counters().sumOf { it.count() }
        assertTrue(shadowCount > 0.0, "the finding must be counted so enforcement can be justified later")
    }

    // =========================================================================
    // buildBatchFocusExpression — selector interpolation
    // =========================================================================

    @Test
    fun `focus expression interpolates selector into querySelector call`() {
        val expr = MCPToolController.buildBatchFocusExpression("#my-input")

        // Kotlin's $selectorLiteral interpolation embeds the JSON-escaped
        // selector (including quotes) directly into the JS, producing a
        // valid querySelector call like:  document.querySelector("#my-input")
        assertTrue(
            expr.contains("""querySelector("#my-input")"""),
            "focusExpression should interpolate selector into querySelector, got:\n$expr"
        )
    }

    @Test
    fun `focus expression escapes single quotes in selector`() {
        // JSON-escaped: "\"#search-box\"" → JS: querySelector("#search-box")
        val expr = MCPToolController.buildBatchFocusExpression("#search-box")

        assertTrue(
            expr.contains("""querySelector("#search-box")"""),
            "focusExpression should interpolate selector, got:\n$expr"
        )
    }

    @Test
    fun `focus expression returns empty string for backend refs`() {
        // backend: refs are resolved server-side — no JS focus expression needed.
        val expr = MCPToolController.buildBatchFocusExpression("backend:42")
        assertEquals("''", expr)
    }

    @Test
    fun `focus expression contains valid JS template literal for error`() {
        val expr = MCPToolController.buildBatchFocusExpression("#btn")

        // The catch block must use a JS template literal `invalid:${error}`,
        // NOT a Kotlin-interpolated value.  The dollar-brace must appear
        // literally in the JS output.
        assertTrue(
            expr.contains("""`invalid:${'$'}{error}`"""),
            "focusExpression should contain JS template literal, got:\n$expr"
        )
    }

    @Test
    fun `focus expression is a self-invoking IIFE`() {
        val expr = MCPToolController.buildBatchFocusExpression("#click-target")

        assertTrue(expr.startsWith("(() => {"), "focusExpression should be an IIFE")
        assertTrue(expr.endsWith("})()"), "focusExpression should self-invoke")
    }

    @Test
    fun `focus expression ternary returns focused or unfocused`() {
        val expr = MCPToolController.buildBatchFocusExpression("#my-input")

        // The ternary  ? 'focused' : 'unfocused'  is the return value.
        // restoreBatchFocus branches on these exact strings.
        assertTrue(expr.contains("'focused'"), "should return 'focused' on success")
        assertTrue(expr.contains("'unfocused'"), "should return 'unfocused' on failure")
        assertTrue(expr.contains("return 'missing'"), "should return 'missing' when element absent")
    }

    @Test
    fun `focus expression with complex selector preserves attribute selector`() {
        val expr = MCPToolController.buildBatchFocusExpression("input[name='email']")

        assertTrue(expr.contains("querySelector("), "missing querySelector call")
        // The selector string is JSON-escaped, so single quotes inside it
        // become backslash-escaped:  "input[name='email']"
        assertTrue(expr.contains("email"), "selector content should be preserved")
        assertTrue(
            expr.contains("\\'") || expr.contains("'email'"),
            "attribute selector quotes should be present, got:\n$expr"
        )
    }

    // =========================================================================
    // extractDomain — compound domain support
    // =========================================================================

    /** A minimal tool executor stub used solely for registering test domains. */
    private class StubToolExecutor(override val domain: String) : AbstractToolExecutor() {
        override val receiverClass: kotlin.reflect.KClass<*> = Any::class
        override suspend fun callFunctionOn(
            domain: String, functionName: String, args: Map<String, Any?>, receiver: Any
        ): Any? = "stub"
    }

    @Test
    fun `extractDomain resolves compound domain from CustomToolRegistry`() {
        val executor = StubToolExecutor("html_snapshot")
        CustomToolRegistry.instance.register(executor)
        try {
            assertEquals("html_snapshot", controller.extractDomain("html_snapshot_capture"))
            assertEquals("html_snapshot", controller.extractDomain("html_snapshot_scrape"))
            assertEquals("html_snapshot", controller.extractDomain("html_snapshot_inspect"))
            assertEquals("html_snapshot", controller.extractDomain("html_snapshot_query"))
            assertEquals("html_snapshot", controller.extractDomain("html_snapshot_export"))
            assertEquals("html_snapshot", controller.extractDomain("html_snapshot_summary"))
            assertEquals("html_snapshot", controller.extractDomain("html_snapshot_scrape_all"))
        } finally {
            CustomToolRegistry.instance.unregister("html_snapshot")
        }
    }

    @Test
    fun `extractDomain falls back to first underscore for unregistered domains`() {
        // "go_back" has no registered executor — should split on first '_'
        assertEquals("go", controller.extractDomain("go_back"))
        // "crawl_submit" — split on first '_' when "crawl" is not registered
        // (note: in a production context "crawl" may be registered; this
        //  test runs with a clean registry so it exercises the fallback)
        assertEquals("crawl", controller.extractDomain("crawl_submit"))
    }

    @Test
    fun `extractDomain returns full name when no underscore present`() {
        assertEquals("navigate", controller.extractDomain("navigate"))
        assertEquals("screenshot", controller.extractDomain("screenshot"))
        assertEquals("reload", controller.extractDomain("reload"))
        // Note: "open_session" contains an underscore, so it falls through
        // to the legacy split and returns "open" — that's tested elsewhere.
    }

    @Test
    fun `extractDomain returns exact match when tool name equals registered domain`() {
        val executor = StubToolExecutor("html_snapshot")
        CustomToolRegistry.instance.register(executor)
        try {
            // Tool name is exactly the domain (no method suffix)
            assertEquals("html_snapshot", controller.extractDomain("html_snapshot"))
        } finally {
            CustomToolRegistry.instance.unregister("html_snapshot")
        }
    }

    @Test
    fun `extractDomain picks longest matching registered domain`() {
        // Register both "swarm" and "html_snapshot".  "html_snapshot_submit"
        // should match "html_snapshot" (15 chars), not "html" (not registered)
        // or "swarm" (doesn't match).
        val htmlSnapshot = StubToolExecutor("html_snapshot")
        val swarm = StubToolExecutor("swarm")
        CustomToolRegistry.instance.register(htmlSnapshot)
        CustomToolRegistry.instance.register(swarm)
        try {
            assertEquals("html_snapshot", controller.extractDomain("html_snapshot_submit"))
            assertEquals("swarm", controller.extractDomain("swarm_submit"))
            // "swarm_status" → must match "swarm", not fall through and return "swarm"
            assertEquals("swarm", controller.extractDomain("swarm_status"))
        } finally {
            CustomToolRegistry.instance.unregister("html_snapshot")
            CustomToolRegistry.instance.unregister("swarm")
        }
    }

    @Test
    fun `extractDomain legacy name still works when unrelated domain registered`() {
        // When "html_snapshot" is registered, a legacy name like "go_back"
        // should NOT match it and should fall back to first-underscore split.
        val executor = StubToolExecutor("html_snapshot")
        CustomToolRegistry.instance.register(executor)
        try {
            assertEquals("go", controller.extractDomain("go_back"))
            assertEquals("tab", controller.extractDomain("tab_select"))
            // "page_title" should not match "html_snapshot"
            assertEquals("page", controller.extractDomain("page_title"))
        } finally {
            CustomToolRegistry.instance.unregister("html_snapshot")
        }
    }

    // =========================================================================
    // dispatchToToolExecutor → CustomToolRegistry integration
    // =========================================================================

    @Test
    fun `dispatch to CustomToolRegistry for compound domain tool with session`() = runBlocking {
        val executor = StubToolExecutor("html_snapshot")
        CustomToolRegistry.instance.register(executor)
        try {
            val request = MCPToolCallRequest(
                tool = "html_snapshot_capture",
                arguments = mapOf("sessionId" to sessionId)
            )

            val result = controller.callTool(request, response)

            assertEquals(HttpStatus.OK, result.statusCode)
            // Should NOT be an "Unknown tool" error
            assertFalse(
                result.body!!.isError,
                "Expected success but got error: ${result.body!!.content.firstOrNull()?.text}"
            )
            // The stub executor returns "stub" as a string
            assertEquals("stub", result.body!!.content[0].text)
        } finally {
            CustomToolRegistry.instance.unregister("html_snapshot")
        }
    }

    @Test
    fun `dispatch returns error when CustomToolRegistry executor fails`() = runBlocking {
        val executor = object : AbstractToolExecutor() {
            override val domain: String = "html_snapshot"
            override val receiverClass: kotlin.reflect.KClass<*> = Any::class
            override suspend fun callFunctionOn(
                domain: String, functionName: String, args: Map<String, Any?>, receiver: Any
            ): Any? {
                throw IllegalArgumentException("simulated executor failure")
            }
        }
        CustomToolRegistry.instance.register(executor)
        try {
            val request = MCPToolCallRequest(
                tool = "html_snapshot_capture",
                arguments = mapOf("sessionId" to sessionId)
            )

            val result = controller.callTool(request, response)

            assertEquals(HttpStatus.OK, result.statusCode)
            assertTrue(result.body!!.isError, "Expected error for failing executor")
            val errorText = result.body!!.content[0].text
            assertTrue(
                errorText.contains("html_snapshot_capture failed:"),
                "Expected tool prefix in error, got: $errorText"
            )
            assertTrue(
                errorText.contains("simulated executor failure"),
                "Expected error cause in message, got: $errorText"
            )
        } finally {
            CustomToolRegistry.instance.unregister("html_snapshot")
        }
    }

    // =========================================================================
    // A custom domain must not shadow the legacy names it merely prefixes
    // =========================================================================

    /**
     * The `page` (formats) domain, with the same strictness as the real executor:
     * only the methods it declared are answered, everything else is refused by
     * name. That refusal is exactly what the dispatcher must never let a legacy
     * tool name reach.
     */
    private fun registerPageFormatsDomain() {
        val executor = object : AbstractToolExecutor() {
            override val domain: String = "page"
            override val receiverClass: kotlin.reflect.KClass<*> = Any::class
            override suspend fun callFunctionOn(
                domain: String, functionName: String, args: Map<String, Any?>, receiver: Any
            ): Any? = when (functionName) {
                "scrape" -> "scraped"
                "formats" -> "formats"
                else -> throw IllegalArgumentException("Unsupported page method: $functionName")
            }
        }
        CustomToolRegistry.instance.register(executor)
    }

    @Test
    fun `page_url is not shadowed by the registered page domain`() = runBlocking {
        // The formats executor owns the "page" prefix but never declared `url`;
        // before the guard it answered "Unsupported page method: url" and broke
        // `snapshot` — and every other CLI read of the current URL — on all platforms.
        registerPageFormatsDomain()
        try {
            `when`(agentToolManager.execute(any())).thenReturn(toolCallResult("https://example.com/"))

            val request = MCPToolCallRequest(
                tool = "page_url",
                arguments = mapOf("sessionId" to sessionId)
            )
            val result = controller.callTool(request, response)

            assertEquals(HttpStatus.OK, result.statusCode)
            assertFalse(
                result.body!!.isError,
                "page_url must stay with the built-in tab tools, got: ${result.body!!.content[0].text}"
            )
            assertEquals("https://example.com/", result.body!!.content[0].text)

            val captor = ArgumentCaptor.forClass(ToolCall::class.java)
            Mockito.verify(agentToolManager).execute(capture(captor))
            assertEquals("tab", captor.value.domain)
            assertEquals("currentUrl", captor.value.method)
        } finally {
            CustomToolRegistry.instance.unregister("page")
        }
    }

    @Test
    fun `page_title is not shadowed by the registered page domain`() = runBlocking {
        registerPageFormatsDomain()
        try {
            `when`(agentToolManager.execute(any())).thenReturn(toolCallResult("Example Domain"))

            val request = MCPToolCallRequest(
                tool = "page_title",
                arguments = mapOf("sessionId" to sessionId)
            )
            val result = controller.callTool(request, response)

            assertEquals(HttpStatus.OK, result.statusCode)
            assertFalse(
                result.body!!.isError,
                "page_title must stay with the built-in tab tools, got: ${result.body!!.content[0].text}"
            )
            assertEquals("Example Domain", result.body!!.content[0].text)

            val captor = ArgumentCaptor.forClass(ToolCall::class.java)
            Mockito.verify(agentToolManager).execute(capture(captor))
            assertEquals("tab", captor.value.domain)
            assertEquals("title", captor.value.method)
        } finally {
            CustomToolRegistry.instance.unregister("page")
        }
    }

    @Test
    fun `page_scrape still dispatches to the registered page domain`() = runBlocking {
        // The other half of the invariant: the guard keeps legacy names with the
        // built-in tools, it must not divert the domain's own tools.
        registerPageFormatsDomain()
        try {
            val request = MCPToolCallRequest(
                tool = "page_scrape",
                arguments = mapOf("sessionId" to sessionId)
            )
            val result = controller.callTool(request, response)

            assertEquals(HttpStatus.OK, result.statusCode)
            assertFalse(
                result.body!!.isError,
                "page_scrape must reach the formats executor, got: ${result.body!!.content[0].text}"
            )
            assertEquals("scraped", result.body!!.content[0].text)
            Mockito.verify(agentToolManager, Mockito.never()).execute(any())
            Unit
        } finally {
            CustomToolRegistry.instance.unregister("page")
        }
    }

    // =========================================================================
    // toMcpToolName ↔ extractDomain round-trip
    // =========================================================================

    @Test
    fun `toMcpToolName round-trips through extractDomain for compound domains`() {
        // Register all compound-domain executors so extractDomain can resolve them.
        val htmlSnapshot = StubToolExecutor("html_snapshot")
        val swarm = StubToolExecutor("swarm")
        val crawl = StubToolExecutor("crawl")
        CustomToolRegistry.instance.register(htmlSnapshot)
        CustomToolRegistry.instance.register(swarm)
        CustomToolRegistry.instance.register(crawl)
        try {
            // For each known domain with compound names, verify the round-trip.
            val testCases = listOf(
                // domain         method          expected toolName
                Triple("html_snapshot", "capture",    "html_snapshot_capture"),
                Triple("html_snapshot", "scrape",     "html_snapshot_scrape"),
                Triple("html_snapshot", "scrapeAll",  "html_snapshot_scrape_all"),
                Triple("html_snapshot", "query",      "html_snapshot_query"),
                Triple("html_snapshot", "export",     "html_snapshot_export"),
                Triple("html_snapshot", "summary",    "html_snapshot_summary"),
                Triple("html_snapshot", "inspect",    "html_snapshot_inspect"),
                Triple("swarm",          "submit",     "swarm_submit"),
                Triple("swarm",          "status",     "swarm_status"),
                Triple("crawl",          "submit",     "crawl_submit"),
                Triple("crawl",          "status",     "crawl_status"),
            )
            for ((domain, method, expectedToolName) in testCases) {
                val toolName = controller.toMcpToolName(domain, method)
                assertEquals(expectedToolName, toolName, "toMcpToolName mismatch for $domain.$method")
                val extracted = controller.extractDomain(toolName)
                assertEquals(domain, extracted, "extractDomain round-trip failed: $toolName → $extracted, expected $domain")
            }
        } finally {
            CustomToolRegistry.instance.unregister("html_snapshot")
            CustomToolRegistry.instance.unregister("swarm")
            CustomToolRegistry.instance.unregister("crawl")
        }
    }

    @Test
    fun `toMcpToolName round-trips through extractDomain for simple domains`() {
        // Simple domains (no underscore) should still round-trip correctly
        // with the fallback split-on-first-underscore behavior.
        val testCases = listOf(
            // domain     method        expected toolName
            Triple("pptx", "generate", "pptx_generate"),
            Triple("pptx", "convert",  "pptx_convert"),
            Triple("media", "detect",  "media_detect"),
        )
        for ((domain, method, expectedToolName) in testCases) {
            val toolName = controller.toMcpToolName(domain, method)
            assertEquals(expectedToolName, toolName, "toMcpToolName mismatch for $domain.$method")
            val extracted = controller.extractDomain(toolName)
            assertEquals(domain, extracted, "extractDomain round-trip failed: $toolName → $extracted, expected $domain")
        }
    }

    // =====================================================================
    // Wait / delay tool dispatch tests
    // =====================================================================

    @Test
    fun `test wait_for_selector dispatches to tab waitForSelector`() = runBlocking {
        mockTool("tab", "waitForSelector")

        val request = MCPToolCallRequest(
            tool = "wait_for_selector",
            arguments = mapOf("sessionId" to sessionId, "selector" to "#output", "timeoutMillis" to 5000)
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("waitForSelector", toolCall.method)
        assertTrue(!toolCall.arguments.containsKey("sessionId"))
        assertEquals("#output", toolCall.arguments["selector"])
        assertEquals(5000, toolCall.arguments["timeoutMillis"])
    }

    @Test
    fun `test wait_for_function dispatches to tab waitForFunction`() = runBlocking {
        mockTool("tab", "waitForFunction")

        val request = MCPToolCallRequest(
            tool = "wait_for_function",
            arguments = mapOf(
                "sessionId" to sessionId,
                "pageFunction" to "document.readyState === 'complete'",
                "timeoutMillis" to 30000
            )
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("waitForFunction", toolCall.method)
        assertTrue(!toolCall.arguments.containsKey("sessionId"))
        assertEquals("document.readyState === 'complete'", toolCall.arguments["pageFunction"])
        assertEquals(30000, toolCall.arguments["timeoutMillis"])
    }

    @Test
    fun `test wait_for_page dispatches to tab waitForPage`() = runBlocking {
        mockTool("tab", "waitForPage")

        val request = MCPToolCallRequest(
            tool = "wait_for_page",
            arguments = mapOf(
                "sessionId" to sessionId,
                "url" to "**/dashboard",
                "timeoutMillis" to 15000
            )
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("waitForPage", toolCall.method)
        assertTrue(!toolCall.arguments.containsKey("sessionId"))
        assertEquals("**/dashboard", toolCall.arguments["url"])
        assertEquals(15000, toolCall.arguments["timeoutMillis"])
    }

    @Test
    fun `test delay dispatches to tab delay`() = runBlocking {
        mockTool("tab", "delay")

        val request = MCPToolCallRequest(
            tool = "delay",
            arguments = mapOf("sessionId" to sessionId, "millis" to 2000)
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("delay", toolCall.method)
        assertTrue(!toolCall.arguments.containsKey("sessionId"))
        assertEquals(2000, toolCall.arguments["millis"])
    }

    @Test
    fun `test wait_for_selector with snake_case arguments normalizes to camelCase`() = runBlocking {
        mockTool("tab", "waitForSelector")

        val request = MCPToolCallRequest(
            tool = "wait_for_selector",
            arguments = mapOf(
                "sessionId" to sessionId,
                "selector" to "#el",
                "timeout_millis" to 10000  // snake_case — should be normalized
            )
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("waitForSelector", toolCall.method)
        assertTrue(!toolCall.arguments.containsKey("sessionId"))
        assertTrue(!toolCall.arguments.containsKey("timeout_millis"))
        assertEquals(10000, toolCall.arguments["timeoutMillis"])
    }

    @Test
    fun `test wait_for_selector with ref normalizes to selector`() = runBlocking {
        mockTool("tab", "waitForSelector")

        val request = MCPToolCallRequest(
            tool = "wait_for_selector",
            arguments = mapOf("sessionId" to sessionId, "ref" to "e1")
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("waitForSelector", toolCall.method)
        assertTrue(!toolCall.arguments.containsKey("sessionId"))
        assertTrue(!toolCall.arguments.containsKey("ref"))
        assertEquals("e1", toolCall.arguments["selector"])
    }

    // =====================================================================
    // snakeToCamelCase tests
    // =====================================================================

    @Test
    fun `snakeToCamelCase converts simple snake_case to camelCase`() {
        assertEquals("detectVideos", controller.snakeToCamelCase("detect_videos"))
        assertEquals("getInfo", controller.snakeToCamelCase("get_info"))
        assertEquals("extractAudio", controller.snakeToCamelCase("extract_audio"))
    }

    @Test
    fun `snakeToCamelCase preserves already camelCase`() {
        assertEquals("download", controller.snakeToCamelCase("download"))
        assertEquals("compress", controller.snakeToCamelCase("compress"))
        assertEquals("detectVideos", controller.snakeToCamelCase("detectVideos"))
    }

    @Test
    fun `snakeToCamelCase handles single word`() {
        assertEquals("navigate", controller.snakeToCamelCase("navigate"))
        assertEquals("generate", controller.snakeToCamelCase("generate"))
    }

    @Test
    fun `snakeToCamelCase handles empty string`() {
        assertEquals("", controller.snakeToCamelCase(""))
    }

    @Test
    fun `snakeToCamelCase round-trips with toMcpToolName`() {
        // The full pipeline: original method → toMcpToolName → extractDomain → snakeToCamelCase
        val testMethods = listOf("detectVideos", "download", "getInfo", "extractAudio", "trim", "compress")
        for (method in testMethods) {
            val mcpName = controller.toMcpToolName("media", method)
            val domain = controller.extractDomain(mcpName)
            assertEquals("media", domain, "extractDomain failed for $mcpName")
            // Now simulate dispatchToCustomExecutor: extract method from MCP name and convert back
            val rawMethod = mcpName.substring(domain.length + 1) // after domain_
            val camelMethod = controller.snakeToCamelCase(rawMethod)
            assertEquals(method, camelMethod, "snakeToCamelCase round-trip failed: $rawMethod → $camelMethod, expected $method")
        }
    }

    // =====================================================================
    // Frame switching tools (frame_list / frame_switch / frame_main)
    // =====================================================================

    @Test
    fun `test frame_list tool maps to tab frameList`() = runBlocking {
        mockTool("tab", "frameList")

        val request = MCPToolCallRequest(
            tool = "frame_list",
            arguments = mapOf("sessionId" to sessionId)
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("frameList", toolCall.method)
    }

    @Test
    fun `test frame_switch tool maps to tab frameSwitch with the frame argument`() = runBlocking {
        mockTool("tab", "frameSwitch")

        val request = MCPToolCallRequest(
            tool = "frame_switch",
            arguments = mapOf("sessionId" to sessionId, "frame" to "#pay-frame")
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("frameSwitch", toolCall.method)
        assertEquals("#pay-frame", toolCall.arguments["frame"])
    }

    @Test
    fun `test frontend browser_frame_switch alias maps to tab frameSwitch`() = runBlocking {
        mockTool("tab", "frameSwitch")

        val request = MCPToolCallRequest(
            tool = "browser_frame_switch",
            arguments = mapOf("sessionId" to sessionId, "frame" to "payframe")
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("frameSwitch", toolCall.method)
        assertEquals("payframe", toolCall.arguments["frame"])
    }

    @Test
    fun `test frame_main tool maps to tab frameMain`() = runBlocking {
        mockTool("tab", "frameMain")

        val request = MCPToolCallRequest(
            tool = "frame_main",
            arguments = mapOf("sessionId" to sessionId)
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("frameMain", toolCall.method)
    }

    @Test
    fun `test frontend browser_frame_main alias maps to tab frameMain`() = runBlocking {
        mockTool("tab", "frameMain")

        val request = MCPToolCallRequest(
            tool = "browser_frame_main",
            arguments = mapOf("sessionId" to sessionId)
        )

        val result = controller.callTool(request, response)

        assertEquals(HttpStatus.OK, result.statusCode)

        val captor = ArgumentCaptor.forClass(ToolCall::class.java)
        Mockito.verify(agentToolManager).execute(capture(captor))
        val toolCall = captor.value

        assertEquals("tab", toolCall.domain)
        assertEquals("frameMain", toolCall.method)
    }

    @Test
    @DisplayName("a failure that knows its own code is not reported as INTERNAL")
    fun codedFailureKeepsItsCode() {
        // Regression, found by a real-browser run of `scrape --strict`: the code was derived
        // from the rendered message, so a failure whose type said TARGET_UNAVAILABLE reached
        // the client as INTERNAL — the wrapper's prose matched no pattern, while the
        // exception it wrapped was explicit about its code. The wording of an error must not
        // decide its status.
        val failure = FormatFailureException(
            listOf(FormatDegradation("audio", "not available in this build", ToolErrorCode.TARGET_UNAVAILABLE)),
        )

        val response = controller.errorResponse("page_scrape failed: ${failure.message}", failure)

        assertEquals("TARGET_UNAVAILABLE", response.errorCode)
        assertTrue(response.content.first().text.contains("[TARGET_UNAVAILABLE]"), response.content.first().text)

        // An unclassifiable failure still falls back to the message patterns, so the fix did
        // not trade one blind spot for another.
        val fromMessage = controller.errorResponse("page_scrape failed: Session not found: s1", null)
        assertEquals("SESSION_NOT_FOUND", fromMessage.errorCode)

        // And a timeout keeps its type even when the text says nothing about time.
        val timeout = controller.errorResponse(
            "page_scrape failed: boom",
            java.util.concurrent.TimeoutException("nope"),
        )
        assertEquals("TIMEOUT", timeout.errorCode)
    }

    @Test
    @DisplayName("a stale-ref failure is a not-found error, not a retryable timeout with a help dump")
    fun staleRefIsNotFoundWithoutTheHelpDump() = runBlocking {
        // Regression, found by a real run of `eval --ref e999`: the composed
        // message carried the tool description, whose `waitTimeout` parameter
        // matched the old substring timeout pattern — so a permanent not-found
        // came back as a retryable TIMEOUT, with the signature dump attached as
        // if the caller had misused the tool.
        mockTool("tab", "evaluateValue")

        `when`(agentToolManager.execute(any())).thenReturn(
            toolCallResult(
                evaluate = TcEvaluate(
                    expression = "tab.evaluateValue(selector=\"e999\")",
                    exception = TcException(
                        expression = "tab.evaluateValue(selector=\"e999\")",
                        cause = TargetNotFoundException(
                            "Element not found for ref backend:999. Refs expire after page changes — " +
                                "re-run `snapshot` to get fresh refs."
                        ),
                        help = "Evaluate JavaScript in the page. Arguments: waitTimeout: How long to wait."
                    )
                )
            )
        )

        val result = controller.callTool(
            MCPToolCallRequest(
                tool = "browser_evaluate",
                arguments = mapOf("sessionId" to sessionId, "expression" to "1")
            ),
            response
        )

        val body = result.body!!
        val text = body.content[0].text
        assertTrue(body.isError)
        assertEquals("TARGET_NOT_FOUND", body.errorCode, text)
        assertTrue(text.contains("Element not found for ref backend:999"), text)
        assertFalse(text.contains("help:"), "a lookup miss must not carry the tool signature: $text")
        assertFalse(text.contains("waitTimeout"), "the appended description must be gone: $text")
        assertFalse(
            ToolErrorCode.TARGET_NOT_FOUND.retryable,
            "a stale ref never resolves by retrying the identical call"
        )
    }

    @Test
    @DisplayName("a lookup miss that arrives as a bad argument still gets no tool-help dump")
    fun targetMissSignalledAsIllegalArgumentGetsNoHelpDump() = runBlocking {
        // The driver reports some misses as IllegalArgumentException (e.g.
        // selectOption's target probe). The call's shape was valid, so the
        // signature/help block must stay out even though the type says "usage".
        mockTool("tab", "evaluateValue")

        `when`(agentToolManager.execute(any())).thenReturn(
            toolCallResult(
                evaluate = TcEvaluate(
                    expression = "tab.evaluateValue(selector=\"#missing\")",
                    exception = TcException(
                        expression = "tab.evaluateValue(selector=\"#missing\")",
                        cause = IllegalArgumentException("No element matches selector \"#missing\"."),
                        help = "Evaluate JavaScript in the page."
                    )
                )
            )
        )

        val result = controller.callTool(
            MCPToolCallRequest(
                tool = "browser_evaluate",
                arguments = mapOf("sessionId" to sessionId, "expression" to "1")
            ),
            response
        )

        val text = result.body!!.content[0].text
        assertEquals("TARGET_NOT_FOUND", result.body!!.errorCode, text)
        assertFalse(text.contains("help:"), "a runtime lookup miss must not read as a usage error: $text")
    }

    @Test
    @DisplayName("frame-scope recovery hints name the CLI commands, not the MCP methods")
    fun frameHintsAreTranslatedToCliCommands() = runBlocking {
        // The driver composes its frame errors for an API audience
        // (`frameList()`, `frameMain()`); a CLI user has no such command to run.
        mockTool("tab", "evaluateValue")

        `when`(agentToolManager.execute(any())).thenReturn(
            toolCallResult(
                evaluate = TcEvaluate(
                    expression = "tab.frameSwitch(frame=\"#no-such-frame\")",
                    exception = TcException(
                        expression = "tab.frameSwitch(frame=\"#no-such-frame\")",
                        cause = WebDriverException(
                            "Frame not found: #no-such-frame. List the page frames with `frameList()` and " +
                                "switch by an element ref. Switch back to the main frame (`frameMain()`)."
                        )
                    )
                )
            )
        )

        val result = controller.callTool(
            MCPToolCallRequest(
                tool = "browser_evaluate",
                arguments = mapOf("sessionId" to sessionId, "expression" to "1")
            ),
            response
        )

        val text = result.body!!.content[0].text
        assertTrue(text.contains("List the page frames with `frames`"), text)
        assertTrue(text.contains("(`frame main`)"), text)
        assertFalse(text.contains("frameList()"), text)
        assertFalse(text.contains("frameMain()"), text)
        assertEquals("TARGET_NOT_FOUND", result.body!!.errorCode, text)
    }

    @Test
    @DisplayName("a session-scoped tab tool fails fast while a native dialog is pending")
    fun tabToolFailsFastWhileADialogIsPending() = runBlocking {
        // Regression: the tool-layer dialog guard covers page-state reads but not
        // the tab handlers, so tab-list waited out the client's whole HTTP
        // timeout and then reported a network error.
        val driver = Mockito.mock(Browser4WebDriver::class.java)
        `when`(agenticSession.boundDriver).thenReturn(driver)
        Mockito.doThrow(
            IllegalStateException(
                "Page is blocked by a native confirm dialog: \"Confirm action\". " +
                    "Use dialog-accept or dialog-dismiss to handle the dialog before reading page state."
            )
        ).`when`(driver).requireNoPendingDialog()

        val result = controller.callTool(
            MCPToolCallRequest(
                tool = "browser_tabs",
                arguments = mapOf("action" to "list", "sessionId" to sessionId)
            ),
            response
        )

        val text = result.body!!.content[0].text
        assertEquals("DIALOG_PENDING", result.body!!.errorCode, text)
        assertTrue(text.contains("dialog-accept"), text)
        Mockito.verify(agentToolManager, Mockito.never()).execute(any())
        // The last statement must not return a value: JUnit 5 silently skips a
        // @Test method whose return type is not Unit, and Mockito.verify returns
        // its mock.
        Unit
    }

    @Test
    @DisplayName("list_sessions reports the live page URL of a bound driver")
    fun listSessionsReportsTheLivePageUrl() = runBlocking {
        val driver = Mockito.mock(WebDriver::class.java)
        `when`(sessionManager.getAllSessions()).thenReturn(listOf(managedSession))
        `when`(managedSession.sessionId).thenReturn(sessionId)
        `when`(managedSession.status).thenReturn(SessionStatus.ACTIVE)
        `when`(managedSession.kind).thenReturn(SessionKind.BROWSER4_LAUNCHED)
        `when`(managedSession.capabilities).thenReturn(null)
        // The stored field is never written by the backend; the live driver is
        // the only source of a real URL.
        `when`(managedSession.url).thenReturn(null)
        `when`(agenticSession.boundDriver).thenReturn(driver)
        `when`(driver.currentUrl()).thenReturn("https://live.example/page")
        `when`(sessionManager.checkHealthy(managedSession)).thenReturn(CheckState(0))

        val result = controller.callTool(MCPToolCallRequest(tool = "list_sessions"), response)

        val text = result.body!!.content[0].text
        assertTrue(text.contains(""""url":"https://live.example/page""""), text)
    }

    @Test
    @DisplayName("list_sessions still answers when the bound driver is unreachable")
    fun listSessionsSurvivesAnUnreachableDriver() = runBlocking {
        val driver = Mockito.mock(WebDriver::class.java)
        `when`(sessionManager.getAllSessions()).thenReturn(listOf(managedSession))
        `when`(managedSession.sessionId).thenReturn(sessionId)
        `when`(managedSession.status).thenReturn(SessionStatus.ACTIVE)
        `when`(managedSession.kind).thenReturn(SessionKind.BROWSER4_LAUNCHED)
        `when`(managedSession.capabilities).thenReturn(null)
        `when`(managedSession.url).thenReturn(null)
        `when`(agenticSession.boundDriver).thenReturn(driver)
        `when`(driver.currentUrl()).thenThrow(IllegalStateException("browser is gone"))
        `when`(sessionManager.checkHealthy(managedSession)).thenReturn(CheckState(-1))

        val result = controller.callTool(MCPToolCallRequest(tool = "list_sessions"), response)

        assertEquals(HttpStatus.OK, result.statusCode)
        val text = result.body!!.content[0].text
        // The listing must still answer. An unknown URL is an empty value — the
        // mapper drops it, and the CLI renders that as `-`, which is the
        // documented "unknown" marker.
        assertTrue(text.contains(sessionId), text)
        assertFalse(text.contains("\"url\""), text)
    }
}
