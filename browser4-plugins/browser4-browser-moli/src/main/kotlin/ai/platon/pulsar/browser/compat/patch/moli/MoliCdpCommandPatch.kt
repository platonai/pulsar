package ai.platon.pulsar.browser.compat.patch.moli

import com.fasterxml.jackson.databind.ObjectMapper
import com.fasterxml.jackson.databind.node.ObjectNode

/**
 * Repairs CDP command frames that moli would execute in the wrong JavaScript realm.
 *
 * moli compiles a `Runtime.callFunctionOn` function in the page's main realm even when the
 * target `objectId` belongs to a same-process iframe: the function's globals (`window`,
 * `HTMLElement`, `document`, ...) come from the top document while `this` is the frame's
 * element. A library script that gates its body on `this instanceof HTMLElement` — the DOM
 * click fallback and its focus preparation do — therefore sees `false` and skips the whole
 * body: the CDP command succeeds, no click is dispatched, and a frame-scoped `click` reports
 * success without changing the page (observed on moli 1.1.28; Chrome compiles per realm, which
 * is why the same code works there).
 *
 * The repair rewrites that one realm-specific guard into the equivalent check against the
 * element's *own* realm (`this.ownerDocument.defaultView.HTMLElement`), which is exactly what
 * `HTMLElement` means under Chrome's per-realm compilation. Every other command, and every
 * other part of a function declaration, is returned unchanged.
 */
internal object MoliCdpCommandPatch {

    private val mapper = ObjectMapper()

    private const val CALL_FUNCTION_ON = "Runtime.callFunctionOn"

    /** The realm-specific guard used by the base library's DOM click/focus scripts. */
    private const val REALM_SPECIFIC_GUARD = "this instanceof HTMLElement"

    /** The same test resolved against the element's own document's realm. */
    private const val REALM_AWARE_GUARD =
        "(this && this.ownerDocument && this.ownerDocument.defaultView && " +
            "this instanceof this.ownerDocument.defaultView.HTMLElement)"

    /**
     * Return [command] with a realm-specific `HTMLElement` guard resolved against the target
     * element's own realm when the frame is a `Runtime.callFunctionOn` carrying that guard, and
     * [command] unchanged otherwise.
     */
    fun patch(command: String): String {
        if (!command.contains(CALL_FUNCTION_ON) || !command.contains(REALM_SPECIFIC_GUARD)) {
            return command
        }

        val root = runCatching { mapper.readTree(command) }.getOrNull() ?: return command
        if (root.path("method").asText() != CALL_FUNCTION_ON) {
            return command
        }
        val params = root.path("params")
        if (params !is ObjectNode) {
            return command
        }
        val declaration = params.path("functionDeclaration").asText("")
        if (!declaration.contains(REALM_SPECIFIC_GUARD)) {
            return command
        }

        params.put("functionDeclaration", declaration.replace(REALM_SPECIFIC_GUARD, REALM_AWARE_GUARD))
        return mapper.writeValueAsString(root)
    }
}
