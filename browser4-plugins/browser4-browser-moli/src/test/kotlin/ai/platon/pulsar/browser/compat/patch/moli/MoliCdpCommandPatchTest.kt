package ai.platon.pulsar.browser.compat.patch.moli

import com.fasterxml.jackson.databind.ObjectMapper
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test

/**
 * Pure-message tests for the moli command repair: only a `Runtime.callFunctionOn` carrying the
 * realm-specific `this instanceof HTMLElement` guard may be rewritten, everything else must pass
 * through unchanged.
 */
class MoliCdpCommandPatchTest {

    private val mapper = ObjectMapper()

    @Test
    @DisplayName("a callFunctionOn with the realm-specific HTMLElement guard is repaired")
    fun repairsRealmSpecificGuard() {
        val command = """{"id":7,"method":"Runtime.callFunctionOn","params":{""" +
            """"objectId":"1.1.1","returnByValue":false,"functionDeclaration":""" +
            """"function() { if (this instanceof HTMLElement) { this.click(); } }"}}"""

        val patched = MoliCdpCommandPatch.patch(command)
        val declaration = mapper.readTree(patched).path("params").path("functionDeclaration").asText()

        assertTrue(
            declaration.contains("this.ownerDocument.defaultView.HTMLElement"),
            "the guard must resolve against the element's own realm: $declaration"
        )
        assertTrue(
            !declaration.contains("this instanceof HTMLElement"),
            "the realm-specific guard must be gone: $declaration"
        )
        assertTrue(declaration.contains("this.click()"), "the rest of the function must be preserved")
    }

    @Test
    @DisplayName("the repaired frame keeps its id and other fields")
    fun keepsEnvelope() {
        val command = """{"id":42,"method":"Runtime.callFunctionOn","params":{""" +
            """"objectId":"2.3","userGesture":true,"returnByValue":true,"functionDeclaration":""" +
            """"function(){ if (this instanceof HTMLElement) { return 1; } }"}}"""

        val patched = mapper.readTree(MoliCdpCommandPatch.patch(command))

        assertEquals(42, patched.path("id").asInt())
        assertTrue(patched.path("params").path("userGesture").asBoolean())
        assertTrue(patched.path("params").path("returnByValue").asBoolean())
        assertEquals("2.3", patched.path("params").path("objectId").asText())
    }

    @Test
    @DisplayName("a callFunctionOn without the realm-specific guard is untouched")
    fun keepsOtherFunctionsUntouched() {
        val command = """{"id":1,"method":"Runtime.callFunctionOn","params":{""" +
            """"objectId":"1.1.1","functionDeclaration":"function(){ return this.tagName; }"}}"""

        assertEquals(command, MoliCdpCommandPatch.patch(command))
    }

    @Test
    @DisplayName("other commands carrying the same text are untouched")
    fun keepsOtherMethodsUntouched() {
        val command = """{"id":1,"method":"Runtime.evaluate","params":{""" +
            """"expression":"function(){ return this instanceof HTMLElement; }"}}"""

        assertEquals(command, MoliCdpCommandPatch.patch(command))
    }

    @Test
    @DisplayName("malformed frames are returned unchanged")
    fun keepsMalformedFramesUntouched() {
        val command = """{"method":"Runtime.callFunctionOn","params":not-json"""

        assertEquals(command, MoliCdpCommandPatch.patch(command))
    }

    @Test
    @DisplayName("the repair is idempotent")
    fun repairIsIdempotent() {
        val command = """{"id":1,"method":"Runtime.callFunctionOn","params":{""" +
            """"objectId":"1.1.1","functionDeclaration":""" +
            """"function(){ if (this instanceof HTMLElement) { this.click(); } }"}}"""

        val once = MoliCdpCommandPatch.patch(command)
        assertEquals(once, MoliCdpCommandPatch.patch(once))
    }
}
