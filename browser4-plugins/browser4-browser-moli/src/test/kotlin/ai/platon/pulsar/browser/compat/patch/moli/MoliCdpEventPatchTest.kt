package ai.platon.pulsar.browser.compat.patch.moli

import com.fasterxml.jackson.databind.ObjectMapper
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test

/**
 * Pure-message tests for the moli CDP payload repair: only a `Network.requestWillBeSent`
 * frame that omits `request.initialPriority` may be rewritten, everything else must pass
 * through byte-for-byte.
 */
class MoliCdpEventPatchTest {

    private val mapper = ObjectMapper()

    @Test
    @DisplayName("a requestWillBeSent missing required request fields gets neutral defaults")
    fun addsMissingRequestFields() {
        val patched = MoliCdpEventPatch.patch(
            """{"method":"Network.requestWillBeSent","params":{"requestId":"R-1",""" +
                """"request":{"url":"https://example.com/p","method":"GET"},"type":"Document"}}"""
        )

        val request = mapper.readTree(patched).path("params").path("request")
        assertEquals(MoliCdpEventPatch.DEFAULT_INITIAL_PRIORITY, request.path("initialPriority").asText())
        assertEquals(MoliCdpEventPatch.DEFAULT_REFERRER_POLICY, request.path("referrerPolicy").asText())
        assertEquals("https://example.com/p", request.path("url").asText())
        assertEquals("GET", request.path("method").asText())
        assertTrue(
            mapper.readTree(patched).path("params").has("requestId"),
            "the repair must keep the rest of the payload"
        )
    }

    @Test
    @DisplayName("only the missing field is filled when the other one is reported")
    fun fillsOnlyTheMissingField() {
        val patched = MoliCdpEventPatch.patch(
            """{"method":"Network.requestWillBeSent","params":{"request":""" +
                """{"url":"https://example.com/","initialPriority":"High"}}}"""
        )

        val request = mapper.readTree(patched).path("params").path("request")
        assertEquals("High", request.path("initialPriority").asText())
        assertEquals(MoliCdpEventPatch.DEFAULT_REFERRER_POLICY, request.path("referrerPolicy").asText())
    }

    @Test
    @DisplayName("a requestWillBeSent with every required field is untouched")
    fun keepsCompleteRequestUntouched() {
        val original = """{"method":"Network.requestWillBeSent","params":{"request":""" +
            """{"url":"https://example.com/","initialPriority":"High",""" +
            """"referrerPolicy":"origin"}}}"""

        assertEquals(original, MoliCdpEventPatch.patch(original))
    }

    @Test
    @DisplayName("frames of other events are untouched")
    fun leavesOtherEventsUntouched() {
        val original = """{"method":"Network.loadingFinished","params":{"requestId":"R-1"}}"""

        assertEquals(original, MoliCdpEventPatch.patch(original))
    }

    @Test
    @DisplayName("a non-JSON frame mentioning the event name is untouched")
    fun leavesMalformedFramesUntouched() {
        val original = "Network.requestWillBeSent but not json"

        assertEquals(original, MoliCdpEventPatch.patch(original))
    }

    @Test
    @DisplayName("a frame whose method only appears in a value is untouched")
    fun ignoresEventNameInPayloadValues() {
        val original = """{"method":"Runtime.consoleAPICalled","params":{"args":""" +
            """[{"value":"Network.requestWillBeSent"}]}}"""

        assertEquals(original, MoliCdpEventPatch.patch(original))
    }
}