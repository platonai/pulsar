package ai.platon.pulsar.rest.mcp.controller

import ai.platon.pulsar.rest.session.PulsarSessionManager
import ai.platon.pulsar.rest.session.ManagedSession
import ai.platon.pulsar.rest.session.SessionKind
import ai.platon.pulsar.common.serialize.json.pulsarObjectMapper
import jakarta.servlet.http.HttpServletResponse
import kotlinx.coroutines.runBlocking
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Test
import org.mockito.Mockito
import org.springframework.http.HttpStatus

class MCPToolControllerOpenSessionTest {

    @Test
    fun openSessionForwardsSequentialProfileModeCapabilities() {
        runBlocking {
            val sessionManager = Mockito.mock(PulsarSessionManager::class.java)
            val response = Mockito.mock(HttpServletResponse::class.java)
            val managedSession = Mockito.mock(ManagedSession::class.java)
            val controller = MCPToolController(sessionManager)
            val request = MCPToolCallRequest(
                tool = "open_session",
                arguments = mapOf(
                    "capabilities" to mapOf(
                        "profileMode" to "SEQUENTIAL",
                    )
                )
            )

            Mockito.`when`(managedSession.sessionId).thenReturn("sequential-session-id")
            Mockito.`when`(sessionManager.getOrCreateSession(mapOf("profileMode" to "SEQUENTIAL")))
                .thenReturn(managedSession)

            val result = controller.callTool(request, response)

            assertEquals(HttpStatus.OK, result.statusCode)
            Mockito.verify(sessionManager).getOrCreateSession(mapOf("profileMode" to "SEQUENTIAL"))

            val payload = pulsarObjectMapper().readTree(result.body!!.content.single().text)
            assertTrue(
                payload.path("concurrency").isMissingNode,
                "an ordinary session must not report swarm limits: $payload"
            )
        }
    }

    @Test
    fun openSessionReportsTheSwarmSessionsEffectiveConcurrency() {
        runBlocking {
            val sessionManager = Mockito.mock(PulsarSessionManager::class.java)
            val response = Mockito.mock(HttpServletResponse::class.java)
            val managedSession = Mockito.mock(ManagedSession::class.java)
            val controller = MCPToolController(sessionManager)
            val request = MCPToolCallRequest(
                tool = "open_session",
                arguments = mapOf(
                    "capabilities" to mapOf(
                        "sessionId" to "SWARM",
                        "channel" to "moli",
                        "maxOpenTabs" to "6",
                        "maxBrowserContexts" to "2",
                    )
                )
            )

            Mockito.`when`(managedSession.sessionId).thenReturn("swarm-id")
            Mockito.`when`(managedSession.kind).thenReturn(SessionKind.SWARM)
            // The manager clamps the swarm pool to the engine's concurrency, and the session
            // record carries the clamped map — which is what the response must report.
            Mockito.`when`(managedSession.capabilities).thenReturn(
                mapOf("channel" to "moli", "maxOpenTabs" to "1", "maxBrowserContexts" to "1")
            )
            Mockito.`when`(sessionManager.getOrCreateSession(Mockito.anyMap()))
                .thenReturn(managedSession)

            val result = controller.callTool(request, response)

            assertEquals(HttpStatus.OK, result.statusCode)
            val payload = pulsarObjectMapper().readTree(result.body!!.content.single().text)
            assertEquals("swarm-id", payload.path("sessionId").asText())
            val concurrency = payload.path("concurrency")
            assertEquals("moli", concurrency.path("channel").asText())
            assertEquals("1", concurrency.path("maxOpenTabs").asText())
            assertEquals("1", concurrency.path("maxBrowserContexts").asText())
        }
    }
}

