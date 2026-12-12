package ai.platon.pulsar.browser.compat.patch.moli

import com.fasterxml.jackson.databind.ObjectMapper
import com.fasterxml.jackson.databind.node.ObjectNode
import org.slf4j.LoggerFactory
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Repairs the CDP event frames moli sends without the fields the CDP schema requires.
 *
 * moli is not a Chromium-kernel browser: it speaks CDP, but its `Network.requestWillBeSent`
 * payload omits required fields of `params.request` (observed: `initialPriority` and
 * `referrerPolicy`). The base library rejects the whole event when one of them is missing
 * ("missing the schema-required field"), and everything built on Network events — network-idle
 * waits, response status/header detection, request tracing — silently loses that data on moli.
 *
 * The repair is applied to the incoming frame before the event dispatcher decodes it, so the
 * event reaches listeners with a valid shape. It is engine-specific behaviour and lives under
 * `ai.platon.pulsar.browser.compat.patch` per the compatibility policy; the shared schema is
 * deliberately left alone.
 *
 * Only fields with a neutral, side-effect-free default are filled: the two enums below are
 * request metadata, so a neutral value keeps listeners working. Payload fields (`url`,
 * `method`, `headers`) are never invented — a frame that lacks them stays broken rather than
 * being given fabricated content.
 *
 * The patch only touches frames of this one event; every other frame is returned identical.
 */
internal object MoliCdpEventPatch {

    private val logger = LoggerFactory.getLogger(MoliCdpEventPatch::class.java)

    private val mapper = ObjectMapper()

    private const val NETWORK_REQUEST_EVENT = "Network.requestWillBeSent"
    private const val INITIAL_PRIORITY = "initialPriority"
    private const val REFERRER_POLICY = "referrerPolicy"

    /** CDP's neutral value for `initialPriority`; moli does not report a real one. */
    const val DEFAULT_INITIAL_PRIORITY = "Medium"

    /** Chrome's default referrer policy; moli does not report one at all. */
    const val DEFAULT_REFERRER_POLICY = "strict-origin-when-cross-origin"

    private val defaults = linkedMapOf(
        INITIAL_PRIORITY to DEFAULT_INITIAL_PRIORITY,
        REFERRER_POLICY to DEFAULT_REFERRER_POLICY,
    )

    private val warned = AtomicBoolean()

    /**
     * Return [message] with any missing required `request` field defaulted when the frame is a
     * `Network.requestWillBeSent`, and [message] unchanged otherwise.
     */
    fun patch(message: String): String {
        if (!message.contains(NETWORK_REQUEST_EVENT)) {
            return message
        }

        val root = runCatching { mapper.readTree(message) }.getOrNull() ?: return message
        if (root.path("method").asText() != NETWORK_REQUEST_EVENT) {
            return message
        }
        val request = root.path("params").path("request")
        if (request !is ObjectNode) {
            return message
        }

        val missing = defaults.filterKeys { !request.has(it) }
        if (missing.isEmpty()) {
            return message
        }

        missing.forEach { (field, value) -> request.put(field, value) }
        if (warned.compareAndSet(false, true)) {
            logger.info(
                "moli omits {}.{}; defaulting {} for this session",
                NETWORK_REQUEST_EVENT, missing.keys.joinToString(), missing
            )
        }
        return mapper.writeValueAsString(root)
    }
}