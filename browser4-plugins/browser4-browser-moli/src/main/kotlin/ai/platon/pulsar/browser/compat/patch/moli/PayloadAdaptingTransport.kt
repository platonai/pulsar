package ai.platon.pulsar.browser.compat.patch.moli

import ai.platon.pulsar.chrome.Transport
import java.net.URI
import java.util.function.Consumer

/**
 * A [Transport] that rewrites every incoming CDP frame before the event dispatcher sees it,
 * and optionally every outgoing command frame before it reaches the engine.
 *
 * The base library's DevTools session registers its dispatcher directly on the transport it
 * was given, so the only place a compatibility layer can repair an engine's payloads without
 * touching the shared decoder is the transport boundary. The connection lifecycle is always
 * delegated unchanged.
 *
 * @param delegate the real WebSocket transport
 * @param adapt the repair applied to each received frame; must be idempotent and total
 *   (return the input for frames it does not understand)
 * @param adaptCommand the repair applied to each sent command; defaults to identity, so a
 *   read-only event repair keeps the historical behaviour
 */
internal class PayloadAdaptingTransport(
    private val delegate: Transport,
    private val adapt: (String) -> String,
    private val adaptCommand: (String) -> String = { it },
) : Transport {

    override val isOpen: Boolean get() = delegate.isOpen

    override fun connect(uri: URI) = delegate.connect(uri)

    override suspend fun send(message: String) = delegate.send(adaptCommand(message))

    override fun addMessageHandler(consumer: Consumer<String>) {
        delegate.addMessageHandler(Consumer { message -> consumer.accept(adapt(message)) })
    }

    override suspend fun reconnect(): Boolean = delegate.reconnect()

    override fun close() = delegate.close()
}
