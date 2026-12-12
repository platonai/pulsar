package ai.platon.pulsar.browser.compat.patch.lightpanda

import ai.platon.pulsar.chrome.Transport
import ai.platon.pulsar.chrome.util.ChromeIOException
import com.fasterxml.jackson.databind.JsonNode
import com.fasterxml.jackson.databind.ObjectMapper
import com.fasterxml.jackson.databind.node.ObjectNode
import java.net.URI
import java.net.http.HttpClient
import java.net.http.WebSocket
import java.util.concurrent.CompletableFuture
import java.util.concurrent.CompletionStage
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException
import java.util.concurrent.atomic.AtomicLong
import java.util.function.Consumer

private val CDP_JSON: ObjectMapper = ObjectMapper()

/**
 * Add a CDP `sessionId` to a JSON-RPC message.
 *
 * Lightpanda exposes exactly one WebSocket endpoint — the root path — and every page command
 * on it must name the target session returned by `Target.attachToTarget(flatten = true)`.
 * Non-object payloads are returned untouched (there is nothing to tag).
 */
internal fun injectSessionId(raw: String, sessionId: String): String {
    val node = runCatching { CDP_JSON.readTree(raw) }.getOrNull()
    if (node !is ObjectNode) return raw
    node.put("sessionId", sessionId)
    return CDP_JSON.writeValueAsString(node)
}

/** The `sessionId` a CDP message carries, or null for browser-level messages. */
internal fun sessionIdOf(raw: String): String? =
    runCatching { CDP_JSON.readTree(raw) }
        .getOrNull()
        ?.get("sessionId")
        ?.takeIf { it.isTextual }
        ?.asText()

/**
 * A single CDP connection to a lightpanda server, addressed by its **root** WebSocket URL.
 *
 * Chrome's transport (`ChromeImpl`) drives a browser over HTTP (`/json/list`, `PUT /json/new`)
 * and gives every tab its own page socket (`/devtools/page/<id>`). Lightpanda has neither:
 * `/json/new`, `/devtools/page/...` and `/devtools/browser/...` all answer 404, and the only
 * socket is `ws://host:port/`. Page commands on that socket are routed by
 * `Target.attachToTarget(flatten = true)`'s `sessionId`.
 *
 * The socket is a JDK [WebSocket] rather than the base `KtorTransport`:
 *
 * - the base transport classes are `internal` to `pulsar-browser`, so a plugin cannot use
 *   them at compile time (see [BaseChromeBridge]);
 * - a JDK socket needs no coroutine dispatcher, so control commands can block on their
 *   response from whatever thread the backend happens to be on. A `runBlocking` bridge over
 *   a coroutine-based transport deadlocks when it runs on the same dispatcher that has to
 *   deliver the response (observed as `Target.createTarget timed out` during `open`).
 *
 * Control commands (`Target.getTargets`, `Target.createTarget`, `Target.attachToTarget`)
 * issued here use ids far above the range a client library (which starts at 1) would
 * allocate, so the two id spaces never collide on the shared socket.
 */
internal class LightpandaCdpConnection(
    private val browserWebSocketUrl: String,
    private val defaultTimeoutMillis: Long = 20_000,
) : AutoCloseable {
    private companion object {
        /**
         * Control-command ids start here instead of at 1: the same socket also carries
         * `ChromeDevToolsImpl`'s requests, whose ids are allocated from 1 upward.
         */
        const val FIRST_CONTROL_ID = 1_000_000_000L
    }

    private val client: HttpClient = HttpClient.newBuilder().build()
    private val controlIds = AtomicLong(FIRST_CONTROL_ID)
    private val pending = ConcurrentHashMap<Long, CompletableFuture<JsonNode>>()
    private val consumers = CopyOnWriteArrayList<MessageConsumer>()

    @Volatile
    private var socket: WebSocket? = null

    fun isOpen(): Boolean = socket?.let { !it.isOutputClosed } == true

    /**
     * Open the socket. Idempotent; every later call is a no-op.
     *
     * Throws [ChromeIOException] when the server refuses the upgrade (lightpanda rejects
     * unknown paths and unexpected `Origin` headers), so callers fail loudly instead of
     * driving a dead connection.
     */
    fun connect() {
        if (isOpen()) return
        val listener = Listener()
        val opened = client.newWebSocketBuilder()
            .buildAsync(URI.create(browserWebSocketUrl), listener)
            .get(defaultTimeoutMillis, TimeUnit.MILLISECONDS)
        socket = opened
        opened.request(1)
    }

    /**
     * Attach to [targetId] on this connection and return the CDP session id.
     *
     * The returned id belongs to **this** socket: CDP sessions are connection-scoped, so it
     * cannot be used from another connection (which is why the page transport is built from
     * the same socket, never from `/devtools/page/<id>`).
     */
    fun attach(targetId: String, timeoutMillis: Long = defaultTimeoutMillis): String {
        val result = command(
            "Target.attachToTarget",
            mapOf("targetId" to targetId, "flatten" to true),
            timeoutMillis = timeoutMillis,
        )
        return result.get("sessionId")?.takeIf { it.isTextual }?.asText()
            ?: throw ChromeIOException(
                "Target.attachToTarget returned no sessionId for target '$targetId': $result",
                null,
                isOpen(),
            )
    }

    /** Send [method] and wait for its response. Browser-level unless [sessionId] is given. */
    fun command(
        method: String,
        params: Map<String, Any?> = emptyMap(),
        sessionId: String? = null,
        timeoutMillis: Long = defaultTimeoutMillis,
    ): JsonNode {
        connect()

        val id = controlIds.incrementAndGet()
        val request = CDP_JSON.createObjectNode().apply {
            put("id", id)
            put("method", method)
            set<JsonNode>("params", CDP_JSON.valueToTree(params))
            if (sessionId != null) put("sessionId", sessionId)
        }

        val future = CompletableFuture<JsonNode>()
        pending[id] = future
        try {
            sendBlocking(CDP_JSON.writeValueAsString(request), timeoutMillis)
            val response = try {
                future.get(timeoutMillis, TimeUnit.MILLISECONDS)
            } catch (e: TimeoutException) {
                throw ChromeIOException("$method timed out after ${timeoutMillis}ms", e, isOpen())
            }
            val error = response.get("error")
            if (error != null && !error.isNull) {
                throw ChromeIOException("$method failed: $error", null, isOpen())
            }
            return response.get("result") ?: CDP_JSON.createObjectNode()
        } finally {
            pending.remove(id)
        }
    }

    /** Browser-level traffic: no `sessionId` on the way out, no session-tagged message back. */
    fun browserTransport(): Transport = FilteredTransport(null)

    /** Page traffic for one target: tags outgoing commands and filters incoming messages. */
    fun sessionTransport(sessionId: String): Transport = FilteredTransport(sessionId)

    override fun close() {
        val current = socket
        socket = null
        val closed = ChromeIOException("CDP connection closed: $browserWebSocketUrl", null, false)
        pending.values.forEach { it.completeExceptionally(closed) }
        pending.clear()
        consumers.clear()
        runCatching { current?.sendClose(WebSocket.NORMAL_CLOSURE, "closing") }
        runCatching { client.close() }
    }

    private fun dispatch(raw: String) {
        val node = runCatching { CDP_JSON.readTree(raw) }.getOrNull()

        // A control-command response is consumed here; everything else belongs to the
        // client library, including responses to its own (low-numbered) ids.
        val id = node?.get("id")?.takeIf { it.isNumber }?.asLong()
        if (id != null) {
            pending.remove(id)?.let { future ->
                future.complete(node)
                return
            }
        }

        val sessionId = node?.get("sessionId")?.takeIf { it.isTextual }?.asText()
        consumers.forEach { consumer ->
            val matches = if (consumer.sessionId == null) {
                sessionId == null
            } else {
                consumer.sessionId == sessionId
            }
            if (matches) consumer.accept(raw)
        }
    }

    private fun sendBlocking(raw: String, timeoutMillis: Long = defaultTimeoutMillis) {
        val target = socket ?: throw ChromeIOException(
            "CDP connection is not open: $browserWebSocketUrl", null, false
        )
        try {
            target.sendText(raw, true).get(timeoutMillis, TimeUnit.MILLISECONDS)
        } catch (e: Exception) {
            throw ChromeIOException("Failed to send a CDP message to $browserWebSocketUrl: ${e.message}", e, isOpen())
        }
    }

    private fun sendWithSession(raw: String, sessionId: String?) {
        sendBlocking(if (sessionId == null) raw else injectSessionId(raw, sessionId))
    }

    private inner class Listener : WebSocket.Listener {
        private val partial = StringBuilder()

        override fun onOpen(webSocket: WebSocket) {
            webSocket.request(1)
        }

        override fun onText(webSocket: WebSocket, data: CharSequence, last: Boolean): CompletionStage<*>? {
            partial.append(data)
            if (last) {
                val raw = partial.toString()
                partial.setLength(0)
                dispatch(raw)
            }
            webSocket.request(1)
            return null
        }

        override fun onClose(webSocket: WebSocket, statusCode: Int, reason: String): CompletionStage<*>? {
            socket = null
            return null
        }

        override fun onError(webSocket: WebSocket, error: Throwable) {
            socket = null
        }
    }

    private inner class FilteredTransport(private val sessionId: String?) : Transport {
        override val isOpen: Boolean get() = this@LightpandaCdpConnection.isOpen()

        override fun connect(uri: URI) {
            // Wrappers share the owning connection; a second socket would lose the CDP session.
            connect()
        }

        override suspend fun send(message: String) = sendWithSession(message, sessionId)

        override fun addMessageHandler(consumer: Consumer<String>) {
            consumers += MessageConsumer(sessionId, consumer)
        }

        override fun close() {
            // The owning connection closes the socket; a wrapper must never do it.
        }
    }

    private class MessageConsumer(val sessionId: String?, val consumer: Consumer<String>) :
        Consumer<String> {
        override fun accept(message: String) = consumer.accept(message)
    }
}
