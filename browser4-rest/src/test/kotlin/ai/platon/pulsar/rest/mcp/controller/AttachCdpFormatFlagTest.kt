package ai.platon.pulsar.rest.mcp.controller

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test

/**
 * `attach_browser(cdpFormat=…)` decides whether a WebSocket `cdpEndpoint` is DRIVEN as a
 * browser-level socket or REDUCED to its host:port for HTTP discovery — the difference between a
 * hosted provider's opaque browser-level socket attaching and timing out. The value therefore has to
 * be parsed strictly: a typo must be an error, never a silent `auto`.
 */
@DisplayName("attach_browser cdpFormat switch is parsed strictly")
class AttachCdpFormatFlagTest {

    @Test
    @DisplayName("an absent or blank value leaves the classification to the backend")
    fun absentAndBlankAreUnset() {
        assertNull(parseAttachCdpFormat(null))
        assertNull(parseAttachCdpFormat(""))
        assertNull(parseAttachCdpFormat("   "))
    }

    @Test
    @DisplayName("the three documented words are accepted in any case, trimmed")
    fun documentedWordsAreAccepted() {
        assertEquals("auto", parseAttachCdpFormat("auto"))
        assertEquals("auto", parseAttachCdpFormat(" AUTO "))
        assertEquals("browser", parseAttachCdpFormat("Browser"))
        assertEquals("page", parseAttachCdpFormat("PAGE"))
    }

    @Test
    @DisplayName("any other value is refused instead of guessed")
    fun anythingElseIsRefused() {
        listOf("socket", "ws", "browser-socket", "true").forEach { value ->
            val error = assertThrows(IllegalArgumentException::class.java) {
                parseAttachCdpFormat(value)
            }
            assertTrue(
                error.message.orEmpty().contains("cdpFormat"),
                "the error must name the argument and what it accepts: ${error.message}"
            )
        }
    }
}