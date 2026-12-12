package ai.platon.pulsar.browser.compat.patch.moli

import ai.platon.pulsar.api.model.DevToolsConfig
import ai.platon.pulsar.chrome.Transport
import kotlinx.coroutines.runBlocking
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test
import java.net.URI
import java.util.function.Consumer

class PayloadAdaptingTransportTest {

    private class RecordingTransport : Transport {
        val handlers = mutableListOf<Consumer<String>>()
        val sent = mutableListOf<String>()
        var connectedUri: URI? = null
        var reconnects = 0
        var closed = false
        override var isOpen = true

        override fun connect(uri: URI) {
            connectedUri = uri
        }

        override suspend fun send(message: String) {
            sent += message
        }

        override fun addMessageHandler(consumer: Consumer<String>) {
            handlers += consumer
        }

        override suspend fun reconnect(): Boolean {
            reconnects++
            return true
        }

        override fun close() {
            closed = true
        }
    }

    @Test
    @DisplayName("incoming frames are repaired before the consumer sees them")
    fun repairsIncomingFrames() {
        val delegate = RecordingTransport()
        val transport = PayloadAdaptingTransport(delegate, { "repaired:$it" })
        val received = mutableListOf<String>()
        transport.addMessageHandler(Consumer { received += it })

        assertEquals(1, delegate.handlers.size)
        delegate.handlers.single().accept("{\"method\":\"x\"}")

        assertEquals(listOf("repaired:{\"method\":\"x\"}"), received)
    }

    @Test
    @DisplayName("outgoing commands are delegated untouched")
    fun delegatesOutgoingCommands() {
        val delegate = RecordingTransport()
        val transport = PayloadAdaptingTransport(delegate, { "repaired:$it" })

        runBlocking { transport.send("""{"id":1,"method":"Page.enable"}""") }

        assertEquals(listOf("""{"id":1,"method":"Page.enable"}"""), delegate.sent)
    }

    @Test
    @DisplayName("outgoing commands are repaired before the delegate sends them")
    fun repairsOutgoingCommands() {
        val delegate = RecordingTransport()
        val transport = PayloadAdaptingTransport(delegate, { "repaired:$it" }) { "command:$it" }

        runBlocking { transport.send("""{"id":1,"method":"Page.enable"}""") }

        assertEquals(listOf("""command:{"id":1,"method":"Page.enable"}"""), delegate.sent)
    }

    @Test
    @DisplayName("connect, reconnect, close and isOpen are delegated")
    fun delegatesLifecycle() {
        val delegate = RecordingTransport()
        val transport = PayloadAdaptingTransport(delegate, { it })

        val uri = URI.create("ws://127.0.0.1:9222/devtools/page/1")
        transport.connect(uri)
        assertTrue(transport.isOpen)
        assertTrue(runBlocking { transport.reconnect() })
        transport.close()

        assertEquals(uri, delegate.connectedUri)
        assertEquals(1, delegate.reconnects)
        assertTrue(delegate.closed)
    }

    @Test
    @DisplayName("the bridge can build a transport and a devtools session from pulsar-browser")
    fun bridgeBuildsDevTools() {
        val browserTransport = MoliProtocolBridge.newTransport()
        val pageTransport = MoliProtocolBridge.newTransport()
        assertFalse(browserTransport.isOpen, "A fresh transport must not report itself open")

        val devTools = MoliProtocolBridge.newChromeDevTools(
            browserTransport, pageTransport, DevToolsConfig()
        )
        assertNotNull(devTools, "The base devtools session must accept caller-supplied transports")
        runCatching { devTools.close() }
    }
}