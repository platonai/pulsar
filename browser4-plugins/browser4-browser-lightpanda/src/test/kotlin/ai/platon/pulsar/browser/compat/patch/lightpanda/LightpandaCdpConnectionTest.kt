package ai.platon.pulsar.browser.compat.patch.lightpanda

import ai.platon.pulsar.api.model.DevToolsConfig
import ai.platon.pulsar.chrome.Transport
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test
import java.net.URI
import java.util.function.Consumer

/**
 * Pure-message tests for the lightpanda CDP bridge: session tagging and the reflection bridge
 * that reaches the base library's `internal` transport classes.
 */
class LightpandaCdpConnectionTest {

    @Test
    @DisplayName("injectSessionId tags a command and keeps its payload intact")
    fun injectSessionIdTagsCommand() {
        val tagged = injectSessionId(
            """{"id":1000000001,"method":"Runtime.evaluate","params":{"expression":"1+1"}}""",
            "SID-1",
        )

        val node = com.fasterxml.jackson.databind.ObjectMapper().readTree(tagged)
        assertEquals("SID-1", node.get("sessionId").asText())
        assertEquals(1000000001L, node.get("id").asLong())
        assertEquals("Runtime.evaluate", node.get("method").asText())
        assertEquals("1+1", node.get("params").get("expression").asText())
    }

    @Test
    @DisplayName("injectSessionId leaves non-JSON payloads untouched")
    fun injectSessionIdLeavesNonJsonUntouched() {
        assertEquals("not-json", injectSessionId("not-json", "SID-1"))
    }

    @Test
    @DisplayName("sessionIdOf reads the session tag and ignores browser-level messages")
    fun sessionIdOfReadsSessionTag() {
        assertEquals("SID-7", sessionIdOf("""{"id":1,"sessionId":"SID-7","result":{}}"""))
        assertNull(sessionIdOf("""{"id":1,"result":{}}"""))
        assertNull(sessionIdOf("not-json"))
    }

    @Test
    @DisplayName("BaseChromeBridge can build a devtools session over caller-supplied transports")
    fun bridgeBuildsDevTools() {
        val devTools = BaseChromeBridge.newChromeDevTools(
            StubTransport(), StubTransport(), DevToolsConfig(),
        )
        assertNotNull(devTools, "The base devtools session must accept the two transports")
    }

    /** The devtools session must not require a live socket to be constructed. */
    private class StubTransport : Transport {
        override val isOpen: Boolean get() = true

        override fun connect(uri: URI) = Unit

        override suspend fun send(message: String) = Unit

        override fun addMessageHandler(consumer: Consumer<String>) = Unit

        override fun close() = Unit
    }
}
