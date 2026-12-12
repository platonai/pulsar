package ai.platon.pulsar.agentic.tools.builtin

import ai.platon.browser4.behavior.BrowserBehavior
import ai.platon.browser4.behavior.humanization.DelaySource
import ai.platon.browser4.common.model.Box
import ai.platon.browser4.common.model.BoxSpace
import ai.platon.pulsar.chrome.Browser4WebDriver
import ai.platon.pulsar.chrome.FrameManager
import ai.platon.pulsar.chrome.PulsarWebDriver
import ai.platon.pulsar.chrome.dom.model.AriaSnapshotOptions
import ai.platon.pulsar.agentic.model.ToolSpec
import ai.platon.pulsar.agentic.tools.TargetNotFoundException
import ai.platon.pulsar.agentic.tools.specs.ToolSpecGenerator
import ai.platon.pulsar.api.JsWorld
import ai.platon.pulsar.api.model.NavigateEntry
import ai.platon.pulsar.common.urls.URLUtils
import ai.platon.pulsar.core.api.WebDriver
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.TimeoutCancellationException
import java.time.Duration
import java.util.concurrent.TimeoutException
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import java.util.logging.Logger
import kotlin.reflect.KClass
import kotlin.time.Duration.Companion.milliseconds
import kotlin.time.Duration.Companion.seconds

class BrowserTabToolExecutor : AbstractToolExecutor() {
    companion object {
        private const val MIN_READ_INTERVAL_MILLIS = 50L // 50 milliseconds is enough for a DOM to update the state
        private const val READ_ACTIONS_WHITELIST_PROPERTY = "browser4.tab.read.actions.whitelist"
        private const val READ_ACTIONS_WHITELIST_ENV = "BROWSER4_TAB_READ_ACTIONS_WHITELIST"
        private val logger: Logger = Logger.getLogger(BrowserTabToolExecutor::class.java.name)

        /**
         * The schemes a browser navigates to that are not http(s) urls: a local file, an in-memory
         * document (`data:`), a blob url, and the browser's own pages.
         *
         * @see isNavigableAddress
         */
        private val BROWSER_ADDRESS_SCHEMES =
            setOf("about", "chrome", "edge", "brave", "file", "data", "blob")

        /**
         * Result contract of `tab.dialogStatus`.
         *
         * `type`/`message` are optional on purpose: the driver-less fallback answers
         * `{pending: false}` and nothing else, and a schema that demanded all three
         * fields would reject that legitimate result.
         */
        private const val DIALOG_STATUS_SCHEMA =
            """{"type":"object","required":["pending"],"properties":""" +
                """{"pending":{"type":"boolean"},"type":{"type":"string"},"message":{"type":"string"}}}"""

        // Actions that read page state and can become flaky if executed too soon after mutations/navigation.
        private val DEFAULT_READ_PAGE_STATE_ACTIONS = setOf(
            "waitForSelector", "waitForNavigation", "waitForPage",
            "exists", "isVisible", "visible", "isHidden", "isChecked", "isEnabled",
            "ariaSnapshot", "title", "screenshot",
            "outerHTML", "textContent", "nanoDOMTree",
            "selectFirstTextOrNull", "selectTextAll",
            "selectFirstAttributeOrNull", "selectAttributes", "selectAttributeAll",
            "selectFirstPropertyValueOrNull", "selectPropertyValueAll",
            "clickablePoint", "boundingBox",
            "getCookies", "saveStorageState",
            "currentUrl", "url", "documentURI", "baseURI", "referrer", "pageSource"
        )

        private val READ_PAGE_STATE_ACTIONS = resolveReadPageStateActions()

        // Commands that may change DOM/content and can make immediate reads flaky.
        private val DOM_AFFECTING_ACTIONS = setOf(
            "open", "navigate", "reload", "goBack", "goForward",
            "focus", "hover", "type", "fill", "press", "click", "dblclick",
            "upload", "selectOption", "dialogAccept", "dialogDismiss",
            "keydown", "keyDown", "keyup", "keyUp",
            "mousedown", "mouseDown", "mouseup", "mouseUp",
            "mouseWheel", "mouseWheelDown", "mouseWheelUp",
            "scrollDown", "scrollUp", "scrollBy", "scrollTo", "scrollToTop", "scrollToBottom",
            "scrollToMiddle", "scrollToViewport",
            "dragAndDrop", "drag", "clickTextMatches", "clickMatches",
            "check", "uncheck", "setAttribute", "setAttributeAll", "setProperty", "setPropertyAll",
            "evaluate", "evaluateDetail", "eval", "evaluateValue", "evaluateValueDetail",
            "loadStorageState"
        )

        // JS-execution actions that must NOT run while a native JS dialog
        // (alert/confirm/prompt) is open.  Chrome queues CDP Runtime.evaluate
        // (and similar) commands behind the dialog and they never complete,
        // so these hang until the caller gives up.  Keep them separate from
        // READ_PAGE_STATE_ACTIONS: eval-family actions may mutate the DOM, so
        // they intentionally do not participate in the read-timing whitelist,
        // but they still need the dialog guard.
        private val EVAL_EXECUTION_ACTIONS = setOf(
            "evaluate", "evaluateDetail", "eval", "evaluateValue", "evaluateValueDetail"
        )

        /** Actions guarded against an open native JS dialog. */
        private val DIALOG_GUARDED_ACTIONS: Set<String> =
            READ_PAGE_STATE_ACTIONS + EVAL_EXECUTION_ACTIONS

        private const val NAVIGATION_POLL_TIMEOUT_MS = 30_000L
        private const val NAVIGATION_DOM_READY_TIMEOUT_MS = 10_000L
        private const val NAVIGATION_DOM_SETTLE_DELAY_MS = 1_000L

        /**
         * Poll interval while waiting for a selector, in the same range as the
         * driver's own `waitForSelector` polling policy (200–600 ms).
         */
        private const val WAIT_POLL_INTERVAL_MS = 200L

        /**
         * Wait budget of the `waitForSelector(selector)` overload, matching the
         * driver's configured `waitForSelector` timeout (60 s).
         */
        private const val DEFAULT_WAIT_FOR_SELECTOR_TIMEOUT_MS = 60_000L

        /**
         * Wait budget of the no-timeout `waitForFunction`/`waitForPage`
         * overloads, matching the 30 s the executor has always passed there.
         */
        private const val DEFAULT_WAIT_TIMEOUT_MS = 30_000L

        /**
         * Read the concatenated descendant text of an element, skipping
         * SCRIPT/STYLE/NOSCRIPT/TEMPLATE subtrees, then normalize runs of
         * whitespace (including newlines) to single spaces and trim the ends.
         * This is the default for `get text`: `textContent`-style reads
         * otherwise surface the page's layout whitespace (indentation,
         * line breaks) that the rendered text does not show.
         *
         * Both variants run through the same CDP `callFunctionOn` locator path
         * used by the attribute/property reads, so every `get` mode resolves
         * refs (`eN` backend node ids) and CSS selectors identically against
         * the live DOM.
         */
        private val SELECT_FIRST_TEXT_NORMALIZED_JS: String =
            """
            function(element) {
                try {
                    var excluded = new Set(['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE']);
                    var text = '';
                    var walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT, { acceptNode: function(node) {
                        var p = node.parentNode;
                        return p && !excluded.has(p.nodeName) ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_REJECT;
                    }});
                    var n;
                    while ((n = walker.nextNode())) { text += n.nodeValue; }
                    return text.replace(/\s+/g, ' ').trim();
                } catch (e) { return null; }
            }
            """.trimIndent()

        /**
         * Raw variant of [SELECT_FIRST_TEXT_NORMALIZED_JS]: the concatenated
         * descendant text exactly as stored in the DOM, no whitespace
         * normalization.  Selected with `get text --raw`.
         */
        private val SELECT_FIRST_TEXT_READ_JS: String =
            """
            function(element) {
                try {
                    var excluded = new Set(['SCRIPT', 'STYLE', 'NOSCRIPT', 'TEMPLATE']);
                    var text = '';
                    var walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT, { acceptNode: function(node) {
                        var p = node.parentNode;
                        return p && !excluded.has(p.nodeName) ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_REJECT;
                    }});
                    var n;
                    while ((n = walker.nextNode())) { text += n.nodeValue; }
                    return text;
                } catch (e) { return null; }
            }
            """.trimIndent()

        private fun resolveReadPageStateActions(): Set<String> {
            val configuredValue = System.getProperty(READ_ACTIONS_WHITELIST_PROPERTY)?.trim()
                ?.takeIf { it.isNotEmpty() }
                ?: System.getenv(READ_ACTIONS_WHITELIST_ENV)?.trim()?.takeIf { it.isNotEmpty() }
                ?: return DEFAULT_READ_PAGE_STATE_ACTIONS

            val configuredActions = configuredValue
                .split(',', ';', ' ', '\n', '\r', '\t')
                .map { it.trim() }
                .filter { it.isNotEmpty() }
                .toSet()

            if (configuredActions.isEmpty()) {
                return DEFAULT_READ_PAGE_STATE_ACTIONS
            }

            val unknownActions = configuredActions - DEFAULT_READ_PAGE_STATE_ACTIONS
            if (unknownActions.isNotEmpty()) {
                logger.warning(
                    "Ignoring unknown read-action names from whitelist config: ${unknownActions.joinToString(",")}" +
                            " (supported: ${DEFAULT_READ_PAGE_STATE_ACTIONS.joinToString(",")})"
                )
            }

            val effectiveActions = configuredActions intersect DEFAULT_READ_PAGE_STATE_ACTIONS
            if (effectiveActions.isEmpty()) {
                logger.warning(
                    "Read-action whitelist config contains no supported actions, fallback to defaults. " +
                            "property=$READ_ACTIONS_WHITELIST_PROPERTY env=$READ_ACTIONS_WHITELIST_ENV"
                )
                return DEFAULT_READ_PAGE_STATE_ACTIONS
            }

            logger.info(
                "Configured read-action whitelist: ${effectiveActions.joinToString(",")}" +
                        " (property=$READ_ACTIONS_WHITELIST_PROPERTY env=$READ_ACTIONS_WHITELIST_ENV)"
            )
            return effectiveActions
        }
    }

    override val domain = "tab"

    override val receiverClass: KClass<*> = WebDriver::class

    private val lastActionAtMillis = AtomicLong(0L)
    private val lastActionAffectsDom = AtomicBoolean(false)

    init {
        ToolSpecGenerator.apply {
            generateAllOnce()
            selectPreferred(webDriverToolSpecs).toMap(toolSpec)
        }
        // The code-mirror WebDriver.kt declares two `mouseWheel` overloads:
        // - mouseWheel(deltaX, deltaY)  -- no selector
        // - mouseWheel(selector, deltaX, deltaY)  -- selector is the first arg
        //
        // `selectPreferred` keeps the first it scans (the no-selector one), so the
        // auto-generated spec advertises only `deltaX`/`deltaY`. Override it here
        // with a spec that lists `selector` as optional — the executor above routes
        // to the matching driver overload based on its presence.
        toolSpec["mouseWheel"] = ToolSpec(
            domain = domain,
            method = "mouseWheel",
            arguments = listOf(
                ToolSpec.Arg("selector", "String?", "null"),
                ToolSpec.Arg("deltaX", "Double", "0.0"),
                ToolSpec.Arg("deltaY", "Double", "150.0"),
            ),
            returnType = "Unit",
            description = "Scroll the mouse wheel at the current pointer, or over the element matched by selector. ",
            help = """
                tab.mouseWheel(deltaX: Double = 0.0, deltaY: Double = 150.0)
                tab.mouseWheel(selector: String, deltaX: Double = 0.0, deltaY: Double = 150.0)

                With no selector, wheels at wherever the pointer currently rests.
                With a selector, scrolls into view first, glides the pointer to the
                element, then dispatches the wheel event.
            """.trimIndent()
        )
        toolSpec["eval"] = ToolSpec(
            domain = domain,
            method = "eval",
            arguments = listOf(
                ToolSpec.Arg("expression", "String"),
                ToolSpec.Arg("world", "String?", "main"),
            ),
            returnType = "Any?",
            description = "Alias of evaluateValue for page or element-scoped JavaScript evaluation.",
            help = """
                tab.eval(expression: String)
                tab.eval(expression: String, selector: String)

                Alias of tab.evaluateValue(...).
                When both selector and expression are provided, expression is forwarded as functionDeclaration.
                world — the JavaScript world the script sees: "main" (default) is the page's own world, where
                page-defined globals such as window.myApp resolve; "isolated" is the driver's runtime world
                (__browser4_runtime__), which page scripts cannot see or modify.
            """.trimIndent()
        )
        toolSpec["type"] = ToolSpec(
            domain = domain,
            method = "type",
            arguments = listOf(
                ToolSpec.Arg("text", "String"),
                ToolSpec.Arg("selector", "String?", "null"),
                ToolSpec.Arg("method", "String?", "auto"),
                ToolSpec.Arg("verify", "Boolean", "false")
            ),
            returnType = "Unit",
            description = "Insert text into the currently focused element or the element matched by selector. " +
                "method=auto|chars|exec: auto (default) uses per-character typing for short text and one " +
                "execCommand('insertText') bulk insert for long (>150 chars) or multi-line text; chars forces " +
                "per-character typing; exec forces the bulk insert (selector required). verify=true reads the " +
                "element back after typing and fails when the content does not match (never silently lose text).",
            help = """
                tab.type(text: String)
                tab.type(text: String, selector: String?)
                tab.type(text: String, selector: String, method: String?, verify: Boolean?)

                Types text into the currently focused element when selector is omitted.
                When selector is provided, the executor focuses the matched element first and then types text.
                method: auto|chars|exec — see the tool description. method/verify require a selector.
            """.trimIndent()
        )
        toolSpec["press"] = ToolSpec(
            domain = domain,
            method = "press",
            arguments = listOf(
                ToolSpec.Arg("key", "String"),
                ToolSpec.Arg("selector", "String?", "null")
            ),
            returnType = "Unit",
            description = "Press a key on the currently focused element or the element matched by selector.",
            help = """
                tab.press(key: String)
                tab.press(key: String, selector: String?)

                Presses the key on the currently focused element when selector is omitted.
                When selector is provided, the executor focuses the matched element first and then presses the key.
            """.trimIndent()
        )
        // ------------------------------------------------------------------
        // Explicit contracts for methods whose upstream WebDriver signature is
        // not expressible over JSON.
        //
        // `ToolSpecGenerator` mirrors the base library's `WebDriver.kt`, and for
        // an overloaded method it keeps the *last* overload. For the methods
        // below that last overload takes a domain object (`NavigateEntry`,
        // `RectD`, `AriaSnapshotOptions`, `Duration`, a `suspend () -> …`
        // action) that an MCP client cannot send — and the required-argument
        // check then rejected calls that the executor actually handles. Each
        // spec here states what `callFunctionOn` really reads; keep them in
        // sync with the `when (functionName)` branches below.
        // ------------------------------------------------------------------
        toolSpec["click"] = ToolSpec(
            domain = domain,
            method = "click",
            arguments = listOf(
                ToolSpec.Arg("selector", "String", null, "CSS or :expr(...) selector of the element to click."),
                ToolSpec.Arg("count", "Int?", "null", "Click this many times (2 = double click)."),
                ToolSpec.Arg("modifier", "String?", "null", "Modifier key held during the click (e.g. Control, Shift)."),
                ToolSpec.Arg("button", "String?", "null", "Mouse button: left | right | middle."),
                ToolSpec.Arg("autoDismissDialogs", "Boolean?", "false", "Accept any native dialog raised by the click."),
            ),
            returnType = "Unit",
            description = "Click the element matched by selector, optionally with a repeat count, modifier or mouse button.",
            help = """
                tab.click(selector: String)
                tab.click(selector: String, count: Int)
                tab.click(selector: String, modifier: String)

                count and modifier are mutually exclusive. The upstream WebDriver
                overloads declare modifier as required; the executor does not, so the
                advertised contract keeps it optional (a client that only has a
                selector must not be rejected).
            """.trimIndent()
        )
        toolSpec["dblclick"] = ToolSpec(
            domain = domain,
            method = "dblclick",
            arguments = listOf(
                ToolSpec.Arg("selector", "String", null, "CSS or :expr(...) selector of the element to double click."),
                ToolSpec.Arg("modifier", "String?", "null", "Modifier key held during the double click."),
                ToolSpec.Arg("autoDismissDialogs", "Boolean?", "false", "Accept any native dialog raised by the click."),
            ),
            returnType = "Unit",
            description = "Double click the element matched by selector.",
            help = """
                tab.dblclick(selector: String)
                tab.dblclick(selector: String, modifier: String)

                The upstream overload declares modifier as required; the executor does
                not, so a selector-only call is valid here.
            """.trimIndent()
        )
        // `fill` is advertised from the upstream `fill(selector: String, text: String)`
        // declaration, where `text` is required. An empty string is a meaningful value
        // here — it clears the field — but the validator treats a blank string as a
        // missing argument, so `fill <ref> ""` was rejected before dispatch. Declaring
        // the intentional empty default states the contract the executor implements:
        // an empty (or omitted) `text` clears the field.
        toolSpec["fill"] = ToolSpec(
            domain = domain,
            method = "fill",
            arguments = listOf(
                ToolSpec.Arg("selector", "String", null, "CSS or :expr(...) selector of the field to fill."),
                ToolSpec.Arg("text", "String", "", "Text to write; an empty string clears the field."),
                ToolSpec.Arg("submit", "Boolean?", "false", "Press Enter on the field after filling."),
                ToolSpec.Arg("timeoutMillis", "Long?", "null", "How long the fill may take before failing."),
            ),
            returnType = "Unit",
            description = "Replace the content of a field with text; an empty string clears it.",
            help = """
                tab.fill(selector: String, text: String)
                tab.fill(selector: String, text: String, submit: Boolean)

                Fills the matched input, textarea or contenteditable element, respecting
                HTMLInputElement.maxLength.
                `text` defaults to "" on purpose: an empty value clears the field, which is
                a legitimate edit rather than a missing argument.
            """.trimIndent()
        )
        toolSpec["selectOption"] = ToolSpec(
            domain = domain,
            method = "selectOption",
            arguments = listOf(
                ToolSpec.Arg("selector", "String", null, "CSS or :expr(...) selector of the <select> element."),
                ToolSpec.Arg("values", "List<String>", null, "Option values or visible labels to select, in order."),
            ),
            returnType = "Unit",
            description = "Select one or more options of a <select> element by value or visible label.",
            help = """
                tab.selectOption(selector: String, values: List<String>)

                The executor reads a list of values, so that is what the advertised
                contract declares: the generated spec advertised `value: String`
                while the executor requires `values`, and every call was rejected
                before it reached the browser. A legacy `value` argument is still
                accepted by the REST channel, which normalizes it into a
                one-element `values` list.
            """.trimIndent()
        )
        toolSpec["evaluateValue"] = ToolSpec(
            domain = domain,
            method = "evaluateValue",
            arguments = listOf(
                ToolSpec.Arg("expression", "String?", "null", "JavaScript expression, evaluated in the page."),
                ToolSpec.Arg("selector", "String?", "null", "Scope the evaluation to this element."),
                ToolSpec.Arg("functionDeclaration", "String?", "null", "Function body used with 'selector'."),
                ToolSpec.Arg("awaitPromise", "Boolean?", "false", "Await a promise returned by the expression."),
                ToolSpec.Arg("waitSelector", "String?", "null", "Wait for this selector before evaluating."),
                ToolSpec.Arg("waitTimeout", "Long?", "null", "How long to wait for 'waitSelector' (default 30000)."),
                ToolSpec.Arg(
                    "world", "String?", "main",
                    "JavaScript world to evaluate in: main (the page's own world, sees page globals) " +
                        "or isolated (the driver's runtime world)."
                ),
            ),
            returnType = "Any?",
            description = "Evaluate JavaScript in the page, or against the element matched by selector.",
            help = """
                tab.evaluateValue(expression: String)
                tab.evaluateValue(selector: String, functionDeclaration: String)

                `expression` is the page-scoped form the CLI and MCP clients use;
                `selector` + `functionDeclaration` is the element-scoped overload the
                executor resolves through the driver. The upstream declaration lists
                the second overload last and without defaults, which would make both
                of its arguments mandatory for every caller.
            """.trimIndent()
        )
        toolSpec["navigate"] = ToolSpec(
            domain = domain,
            method = "navigate",
            arguments = listOf(
                ToolSpec.Arg("url", "String", null, "URL to navigate to; the executor waits for the page to load."),
                ToolSpec.Arg("rawUrl", "String?", "null", "Low-level alternative to 'url' — must be paired with 'pageUrl'."),
                ToolSpec.Arg("pageUrl", "String?", "null", "Page URL paired with 'rawUrl'."),
            ),
            returnType = "Unit",
            description = "Navigate the current page to a URL and wait for the page to load.",
            help = """
                tab.navigate(url: String)

                Navigates the current page to `url` and then polls document.readyState
                until the page has loaded (covers SPA routes and same-URL navigations,
                which waitForNavigation() cannot observe).
                rawUrl/pageUrl are the low-level pair used by internal drivers; MCP
                clients should pass `url`.
            """.trimIndent()
        )
        toolSpec["waitForSelector"] = ToolSpec(
            domain = domain,
            method = "waitForSelector",
            arguments = listOf(
                ToolSpec.Arg("selector", "String", null, "CSS selector or :expr(...) selector to wait for."),
                ToolSpec.Arg("timeoutMillis", "Long?", "null", "How long to wait before failing; driver default when omitted."),
            ),
            returnType = "Unit",
            description = "Wait until an element matching the selector exists in the DOM.",
            help = """
                tab.waitForSelector(selector: String)
                tab.waitForSelector(selector: String, timeoutMillis: Long)

                Fails (TIMEOUT) instead of returning silently when the selector never appears.
            """.trimIndent()
        )
        toolSpec["waitForNavigation"] = ToolSpec(
            domain = domain,
            method = "waitForNavigation",
            arguments = listOf(
                ToolSpec.Arg("oldUrl", "String?", "null", "URL to navigate away from; omit to just wait for the page to settle."),
                ToolSpec.Arg("timeoutMillis", "Long?", "null", "How long to wait before failing."),
            ),
            returnType = "Unit",
            description = "Wait for an in-flight navigation to finish.",
            help = """
                tab.waitForNavigation()
                tab.waitForNavigation(oldUrl: String, timeoutMillis: Long?)

                Polls document.readyState instead of the upstream `oldUrl != currentUrl()`
                predicate, so same-URL navigations (SPA routes, fragment jumps) also
                complete instead of timing out.
            """.trimIndent()
        )
        toolSpec["waitForPage"] = ToolSpec(
            domain = domain,
            method = "waitForPage",
            arguments = listOf(
                ToolSpec.Arg("url", "String", null, "URL to wait for."),
                ToolSpec.Arg("timeoutMillis", "Long?", "null", "How long to wait before failing; 30000 when omitted."),
            ),
            returnType = "Unit",
            description = "Wait until the browser has a page at the given URL.",
            help = """
                tab.waitForPage(url: String)
                tab.waitForPage(url: String, timeoutMillis: Long)
            """.trimIndent()
        )
        toolSpec["waitForFunction"] = ToolSpec(
            domain = domain,
            method = "waitForFunction",
            arguments = listOf(
                ToolSpec.Arg("pageFunction", "String", null, "JavaScript expression returning a truthy value when done."),
                ToolSpec.Arg("timeoutMillis", "Long?", "null", "How long to wait before failing; 30000 when omitted."),
            ),
            returnType = "Unit",
            description = "Wait until a JavaScript expression evaluates to a truthy value.",
            help = """
                tab.waitForFunction(pageFunction: String)
                tab.waitForFunction(pageFunction: String, timeoutMillis: Long)
            """.trimIndent()
        )
        toolSpec["delay"] = ToolSpec(
            domain = domain,
            method = "delay",
            arguments = listOf(
                ToolSpec.Arg("millis", "Long", "1000", "How long to wait, in milliseconds."),
            ),
            returnType = "Unit",
            description = "Wait unconditionally for the given number of milliseconds.",
            help = """
                tab.delay(millis: Long = 1000)
            """.trimIndent()
        )
        toolSpec["screenshot"] = ToolSpec(
            domain = domain,
            method = "screenshot",
            arguments = listOf(
                ToolSpec.Arg("selector", "String?", "null", "Capture only the element matching this selector."),
                ToolSpec.Arg("fullPage", "Boolean?", "null", "Capture the full scrollable page."),
                ToolSpec.Arg("viewport", "Int?", "null", "Capture the Nth viewport (scroll-relative)."),
            ),
            returnType = "String",
            description = "Capture a screenshot; pass no argument for the visible viewport, or exactly one of selector/fullPage/viewport.",
            help = """
                tab.screenshot()
                tab.screenshot(selector: String)
                tab.screenshot(fullPage: Boolean)
                tab.screenshot(viewport: Int)

                Exactly one of selector/fullPage/viewport may be given; anything else is
                rejected rather than silently capturing the wrong region.
            """.trimIndent()
        )
        toolSpec["ariaSnapshot"] = ToolSpec(
            domain = domain,
            method = "ariaSnapshot",
            arguments = listOf(
                ToolSpec.Arg("viewports", "String?", "null", "Viewport spec (e.g. \"0,1\") to capture."),
                ToolSpec.Arg("interactive", "Boolean?", "false", "Keep only interactive nodes."),
                ToolSpec.Arg("urls", "Boolean?", "false", "Include link URLs."),
                ToolSpec.Arg("compact", "Boolean?", "true", "Drop empty structural nodes."),
                ToolSpec.Arg("depth", "Int?", "-1", "Maximum tree depth; -1 for unlimited."),
                ToolSpec.Arg("selector", "String?", "null", "Root the snapshot at this selector."),
                ToolSpec.Arg("boxes", "Boolean?", "true", "Include element bounding boxes."),
                ToolSpec.Arg(
                    "viewportBoxes", "Boolean?", "false",
                    "Render [box=...] in viewport coordinates (subtract scrollX and scrollY) instead of document-absolute ones."
                ),
                ToolSpec.Arg("limit", "Int?", "-1", "Maximum number of nodes; -1 for unlimited."),
            ),
            returnType = "String",
            description = "Build an ARIA accessibility snapshot of the current page.",
            help = """
                tab.ariaSnapshot()
                tab.ariaSnapshot(selector: String, compact: Boolean, boxes: Boolean, …)

                The upstream WebDriver method takes an AriaSnapshotOptions object; the
                executor flattens it into these options, which is what MCP clients send.
            """.trimIndent()
        )
        toolSpec["saveStorageState"] = ToolSpec(
            domain = domain,
            method = "saveStorageState",
            arguments = emptyList(),
            returnType = "String",
            description = "Save cookies and the active origin's localStorage as a JSON storage-state payload.",
            help = """
                tab.saveStorageState()

                Returns a JSON string containing the current browser cookies and the active origin's localStorage entries.
            """.trimIndent()
        )
        toolSpec["loadStorageState"] = ToolSpec(
            domain = domain,
            method = "loadStorageState",
            arguments = listOf(ToolSpec.Arg("state", "String")),
            returnType = "String",
            description = "Load a JSON storage-state payload, restoring cookies and localStorage.",
            help = """
                tab.loadStorageState(state: String)

                Restores cookies plus localStorage from a JSON string previously returned by tab.saveStorageState().
            """.trimIndent()
        )
        toolSpec["consoleMessages"] = ToolSpec(
            domain = domain,
            method = "consoleMessages",
            arguments = listOf(ToolSpec.Arg("level", "String", "info")),
            returnType = "String",
            description = "Retrieve buffered browser console messages (log/warn/error/info/debug).",
            help = """
                tab.consoleMessages()
                tab.consoleMessages(level: String = "info")

                Returns a JSON array of console messages filtered to the given minimum level.
                Intercepts console.log/warn/error/info/debug on first call and buffers subsequent messages.
            """.trimIndent()
        )
        toolSpec["consoleClear"] = ToolSpec(
            domain = domain,
            method = "consoleClear",
            arguments = emptyList(),
            returnType = "String",
            description = "Clear the buffered console message list.",
            help = """
                tab.consoleClear()

                Empties the in-browser console message buffer.
            """.trimIndent()
        )
        toolSpec["networkRequests"] = ToolSpec(
            domain = domain,
            method = "networkRequests",
            arguments = listOf(
                ToolSpec.Arg("filter", "String?", "null"),
                ToolSpec.Arg("type", "String?", "null"),
                ToolSpec.Arg("method", "String?", "null"),
                ToolSpec.Arg("status", "String?", "null"),
                ToolSpec.Arg("clear", "Boolean", "false"),
            ),
            returnType = "List<TrackedNetworkRequest>",
            description = "List network requests tracked for the current tab, optionally filtered.",
            help = """
                tab.networkRequests()
                tab.networkRequests(filter: String? = null, type: String? = null, method: String? = null, status: String? = null, clear: Boolean = false)

                Enables Network tracking on first use, then returns the requests observed so far.
                filter — only requests whose URL contains this text (case-insensitive).
                type — comma-separated CDP resource types, e.g. "xhr,fetch".
                method — HTTP method, e.g. "POST".
                status — "200", "2xx", or a range like "400-499".
                clear — drop all tracked requests first.
            """.trimIndent()
        )
        toolSpec["networkRequestDetail"] = ToolSpec(
            domain = domain,
            method = "networkRequestDetail",
            arguments = listOf(ToolSpec.Arg("requestId", "String")),
            returnType = "Map<String, Any?>",
            description = "Fetch the full detail of one tracked network request, including headers, timing, and response body.",
            help = """
                tab.networkRequestDetail(requestId: String)

                Returns request/response metadata plus the response body (fetched on demand) for the
                request id shown by tab.networkRequests().
            """.trimIndent()
        )
        toolSpec["harStart"] = ToolSpec(
            domain = domain,
            method = "harStart",
            arguments = listOf(ToolSpec.Arg("contentMode", "String?", "none")),
            returnType = "Map<String, Any?>",
            description = "Start a HAR recording session on the current tab (bodies captured per content mode: none, text, or all).",
            help = """
                tab.harStart(contentMode: String = "none")

                Starts recording network traffic into a HAR 1.2 document.
                contentMode — which response bodies to embed: "none" (default), "text" (text-like MIME types), or "all" (binary base64).
                Stop with tab.harStop() and write the returned "har" document to a .har file.
            """.trimIndent()
        )
        toolSpec["harStop"] = ToolSpec(
            domain = domain,
            method = "harStop",
            arguments = emptyList(),
            returnType = "Map<String, Any?>",
            description = "Stop the active HAR recording and return the complete HAR 1.2 document.",
            help = """
                tab.harStop()

                Stops recording and returns { recording, contentMode, entries, har } where har is the
                HAR 1.2 document. Serialize it to JSON to get a .har file.
            """.trimIndent()
        )
        toolSpec["networkRoute"] = ToolSpec(
            domain = domain,
            method = "networkRoute",
            arguments = listOf(
                ToolSpec.Arg("urlPattern", "String"),
                ToolSpec.Arg("abort", "Boolean", "false"),
                ToolSpec.Arg("body", "String?", "null"),
                ToolSpec.Arg("contentType", "String?", "null"),
                ToolSpec.Arg("resourceType", "String?", "null"),
            ),
            returnType = "Map<String, Any?>",
            description = "Route matching requests to a mock response or abort them (CDP Fetch interception).",
            help = """
                tab.networkRoute(urlPattern: String, abort: Boolean = false, body: String? = null, contentType: String? = null, resourceType: String? = null)

                Intercepts requests whose URL matches urlPattern ("*" matches all; plain text matches
                URLs containing it; "*" globs like "**/api/users" are supported).
                abort — fail matching requests instead of sending them.
                body/contentType — answer matching requests with this mock response.
                resourceType — only intercept these CDP resource types (comma-separated, e.g. "xhr,fetch").
                Remove routes with tab.networkUnroute().
            """.trimIndent()
        )
        toolSpec["networkUnroute"] = ToolSpec(
            domain = domain,
            method = "networkUnroute",
            arguments = listOf(ToolSpec.Arg("urlPattern", "String?", "null")),
            returnType = "Map<String, Any?>",
            description = "Remove request routes; without a pattern every route is removed and Fetch interception is disabled.",
            help = """
                tab.networkUnroute(urlPattern: String? = null)

                Removes the route registered with the exact urlPattern, or all routes (and disables
                Fetch interception) when no pattern is given.
            """.trimIndent()
        )
        toolSpec["networkRoutes"] = ToolSpec(
            domain = domain,
            method = "networkRoutes",
            arguments = emptyList(),
            returnType = "List<Map<String, Any?>>",
            description = "List the request routes currently registered on this tab, in registration order.",
            help = """
                tab.networkRoutes()

                Returns every active route with the same shape networkRoute reports: pattern, action
                ("abort" or "body"), contentType (for a mock) and resourceTypes (empty = every type).
                Read-only: it never installs or removes a route, so inspecting the active routes no
                longer means destroying them first.
            """.trimIndent()
        )
        // Frame-scope specs are normally generated from the WebDriver interface
        // source; the explicit entries keep them resolvable when the generator
        // falls back to the bundled JSON (e.g. running from a JAR).
        toolSpec["frameList"] = ToolSpec(
            domain = domain,
            method = "frameList",
            arguments = emptyList(),
            returnType = "List<FrameInfo>",
            description = "List the frames of the current page (frame tree, depth-first, main frame first).",
            help = """
                tab.frameList()

                Returns the page's frames with their id, name, url, parent frame id, and depth.
                The frame that element operations are currently scoped to is marked active.
            """.trimIndent()
        )
        toolSpec["frameSwitch"] = ToolSpec(
            domain = domain,
            method = "frameSwitch",
            arguments = listOf(ToolSpec.Arg("frame", "String")),
            returnType = "Map<String, Any?>",
            description = "Switch the frame that subsequent CSS-selector element operations resolve against.",
            help = """
                tab.frameSwitch(frame: String)

                Resolves the target in this order: a CSS selector matching an <iframe> in the
                currently scoped document (nested switching works), an exact frame id as printed
                by tab.frameList(), an exact frame name, or a case-insensitive url substring.
                After switching, click/fill/type/hover/focus/waitForSelector/isVisible and the
                element-scoped reads resolve their CSS selectors inside the selected frame.
                Return to the main frame with tab.frameMain(); the scope also resets on navigation.
            """.trimIndent()
        )
        toolSpec["frameMain"] = ToolSpec(
            domain = domain,
            method = "frameMain",
            arguments = emptyList(),
            returnType = "Unit",
            description = "Switch back to the main frame, undoing the scope set by frameSwitch.",
            help = """
                tab.frameMain()

                All subsequent element operations resolve against the main document again.
            """.trimIndent()
        )

        // Two methods the executor dispatches and the API advertises aliases for
        // (`browser_is_enabled`, `browser_dialog_status`), but which the mirrored
        // `WebDriver` interface does not declare — so no generated spec existed and
        // the aliases resolved to nothing. Declared here, they become reachable.
        toolSpec["isEnabled"] = ToolSpec(
            domain = domain,
            method = "isEnabled",
            arguments = listOf(ToolSpec.Arg("selector", "String", null, "Element to inspect.")),
            returnType = "Boolean",
            description = "Whether the element matched by `selector` is enabled — " +
                "not disabled and not read-only."
        )
        toolSpec["dialogStatus"] = ToolSpec(
            domain = domain,
            method = "dialogStatus",
            arguments = emptyList(),
            returnType = "Map",
            description = "Report the pending JavaScript dialog, if any: " +
                "`{pending, type, message}`. Read-only — it never dismisses the dialog.",
            outputSchema = DIALOG_STATUS_SCHEMA
        )

        // Must stay last: the generated examples are KDoc snippets and the explicit
        // specs above replace whole entries, so applying the callable examples
        // (see TabToolExamples) earlier silently loses them for every method
        // declared after this point. `TabToolExamplesTest` pins that.
        toolSpec.replaceExamples(TabToolExamples.EXECUTABLE)
    }

    override fun help(method: String): String {
        val spec = toolSpec[method] ?: return "No help available for unknown method: $method"
        // Keep the authored KDoc prose, but render signature/arguments/examples the
        // same way every other executor does.
        return renderHelp(spec)
    }

    private fun normalizeEvaluateValueArgs(args: Map<String, Any?>): Map<String, Any?> {
        val normalized = args.toMutableMap()
        val selector = normalized["selector"]?.toString()?.takeIf { it.isNotBlank() }
        val expression = normalized["expression"]?.toString()?.takeIf { it.isNotBlank() }

        if (selector != null && expression != null && !normalized.containsKey("functionDeclaration")) {
            normalized.remove("expression")
            normalized["functionDeclaration"] = expression
        }

        return normalized
    }

    private fun evaluationValueUsage(functionName: String): String {
        return when (functionName) {
            "eval" -> "eval requires 'expression' or ('expression','selector')"
            else -> "evaluateValue requires 'expression' or ('selector','functionDeclaration')"
        }
    }

    /**
     * Resolve the `world` argument of an eval call to a [JsWorld].
     *
     * Defaults to [JsWorld.MAIN] — the page's own world, which is what a caller
     * asking to evaluate a script "in the page" expects, and where page-defined
     * globals resolve.  The driver's world-less overloads prefer its isolated runtime
     * world instead, so before this the same script returned `undefined` for
     * `window.myApp` even though the page plainly defined it.
     *
     * An unknown value is refused with the accepted names rather than silently
     * falling back, so a typo cannot change which world the script sees.
     *
     * @throws IllegalArgumentException when the value is not one of [JsWorld.NAMES].
     */
    private fun resolveJsWorld(value: String?): JsWorld {
        if (value.isNullOrBlank()) {
            return JsWorld.DEFAULT
        }
        return JsWorld.parse(value) ?: throw IllegalArgumentException(
            "Unknown eval world '$value'. Valid worlds: ${JsWorld.NAMES} " +
                "(main = the page's own world, isolated = the driver's runtime world)."
        )
    }

    // ---------------------------------------------------------------------------
    // Element-scoped reads — uniform locator resolution for `get` modes
    // ---------------------------------------------------------------------------
    //
    // text / attr / property reads are dispatched to the driver methods
    // selectFirstTextOrNull / selectFirstAttributeOrNull /
    // selectFirstPropertyValueOrNull, whose resolution paths historically
    // diverged (CDP DOM resolution for text/attr vs a page-JS
    // __pulsar_utils__ helper for property that needs an injected runtime and
    // degrades `eN` refs).  Instead, all three modes resolve through the
    // driver's element-scoped evaluateValueDetail (CDP DOM.querySelector for
    // CSS selectors and DOM.resolveNode for `eN` backend-node-id refs) and
    // differ only in the value expression — one live-DOM path with identical
    // semantics for every locator format and every mode.
    //
    // Result contract (backward compatible with the CLI):
    // - element matched  -> the value, or `""` when the element matched but the
    //   requested attribute/property is null/absent (never conflated with a miss)
    // - CSS/XPath selector matched nothing -> null (a miss is a legitimate,
    //   non-fatal outcome when probing static selectors)
    // - an `eN`/`backend:` snapshot ref cannot be resolved -> an explicit
    //   "Element not found for ref ..." error (refs expire after page changes
    //   and must not degrade silently to a bare null)

    /**
     * True when [selector] is a snapshot element-ref (`e1265`, `backend:15`)
     * rather than a CSS/XPath selector.  Refs are ephemeral backend node ids:
     * they expire whenever the page's DOM changes, so a failed lookup most
     * likely means the ref is stale.  Mirrors the CLI's `looks_like_element_ref`.
     */
    private fun isElementRef(selector: String): Boolean {
        val s = selector.trim()
        val rest = when {
            s.startsWith("e") -> s.drop(1)
            s.startsWith("backend:") -> s.removePrefix("backend:")
            else -> return false
        }
        return rest.isNotEmpty() && rest.all { it.isDigit() }
    }

    /**
     * The error message used when [selector] cannot be resolved to a live DOM
     * element.  Ref-shaped targets get the staleness guidance (the hint phrase
     * matches the CLI verbatim so it is not appended twice); CSS/XPath
     * selectors get a plain no-match message.
     */
    private fun elementNotFoundMessage(selector: String): String {
        val target = selector.trim()
        return if (isElementRef(target)) {
            "Element not found for ref $target. Refs expire after page changes — re-run `snapshot` to get fresh refs."
        } else {
            "No element matches selector \"$target\"."
        }
    }

    /**
     * [elementNotFoundMessage] plus a one-shot cross-frame diagnostic.
     *
     * A CSS selector that matches nothing in the ACTIVE scope may well exist in
     * another frame of the same page — the user's mistake is the scope, not the
     * selector, and the plain "No element matches selector" leaves them with no
     * way to find that out. The hint names the frame and the exact command that
     * recovers (see [crossFrameMatchHint]).
     *
     * The base message is never rewritten, only appended to, and the lookup is
     * best-effort: any failure yields the unmodified message.
     */
    private suspend fun elementNotFoundMessageWithFrameHint(driver: WebDriver, selector: String): String {
        val message = elementNotFoundMessage(selector)
        val hint = crossFrameMatchHint(driver, selector) ?: return message
        return message + hint
    }

    /**
     * ` — the selector matched inside frame "payframe"; run \`frame payframe\`
     * first.` when [selector] resolves in a frame OTHER than the active one, or
     * null when it does not (or when the question cannot be answered).
     *
     * The probe is deliberately read-only: it queries the other frames' documents
     * through a private [FrameManager] instead of switching the session's frame
     * scope, because a diagnostic must not leave the session scoped somewhere the
     * caller did not ask for (that is the failure mode the frame-scope work
     * exists to remove). A frame whose document is not reachable through the DOM
     * domain — cross-origin, removed, or a stale frame id — simply produces no
     * hint.
     */
    private suspend fun crossFrameMatchHint(driver: WebDriver, selector: String): String? {
        // Refs are backend node ids: they resolve globally or they are stale, so
        // there is no "other frame" to point at.
        if (isElementRef(selector)) {
            return null
        }
        val pulsarDriver = driver as? PulsarWebDriver ?: return null
        val frames = bestEffort { driver.frameList() } ?: return null
        // Only the main frame exists: no other scope to point at.
        val candidates = frames.filter { !it.isMainFrame && !it.active }
        if (candidates.isEmpty()) {
            return null
        }

        val probe = frameProbeFactory(pulsarDriver) ?: return null
        candidates.forEach { frame ->
            val nodeId = bestEffort { probe.queryInFrame(frame.id, selector) }
            if (nodeId != null && nodeId > 0) {
                return " — the selector matched inside frame \"${frame.label}\"; " +
                    "run `frame ${frame.label}` first."
            }
        }
        return null
    }

    /**
     * The single read the cross-frame diagnostic performs on another frame's
     * document.
     */
    internal interface CrossFrameProbe {
        /** Matching node id inside [frameId], or 0 when the selector matches nothing. */
        suspend fun queryInFrame(frameId: String, selector: String): Int
    }

    /**
     * Builds the [CrossFrameProbe] used by [crossFrameMatchHint], or null when
     * the tab cannot answer.
     *
     * A seam, not a feature: the real probe is a [FrameManager] over the tab's
     * live CDP protocol, which a unit test has no browser to stand up — it
     * substitutes a fake here. Production never reassigns it.
     */
    internal var frameProbeFactory: (PulsarWebDriver) -> CrossFrameProbe? = { driver ->
        val frameManager = FrameManager(driver.browserProtocol)
        object : CrossFrameProbe {
            override suspend fun queryInFrame(frameId: String, selector: String): Int =
                frameManager.queryInFrame(frameId, selector)
        }
    }

    /**
     * [block]'s result, or null when it fails.
     *
     * For best-effort diagnostics only: a cancellation keeps propagating, since
     * swallowing it would break the caller's own timeout/cancellation contract.
     */
    private suspend fun <T> bestEffort(block: suspend () -> T): T? = try {
        block()
    } catch (e: CancellationException) {
        throw e
    } catch (e: Exception) {
        logger.fine("Cross-frame diagnostic failed: ${e.message}")
        null
    }

    /**
     * Resolve [selector] to the first matching live-DOM element and read its
     * text/attribute/property via [functionDeclaration].  See the contract in
     * the section comment above.
     */
    private suspend fun selectFirstValue(
        driver: WebDriver,
        selector: String,
        functionDeclaration: String,
        valueLabel: String
    ): String? {
        val evaluation = driver.evaluateValueDetail(selector, functionDeclaration)
        if (evaluation == null) {
            // The locator could not be resolved.  Refs are ephemeral backend
            // node ids — expire them loudly instead of returning a bare null.
            if (isElementRef(selector)) {
                throw TargetNotFoundException(elementNotFoundMessage(selector))
            }
            return null
        }

        // The element exists.  A null/undefined value or a page-side read
        // exception (e.g. attribute access on a non-element node) both mean
        // "matched, but the value is empty or missing" — encoded as "" so the
        // caller can tell it apart from "no element matched" (null).
        val exception = evaluation.exception
        if (exception != null) {
            logger.fine(
                "Reading $valueLabel from $selector raised a page-side exception: ${exception.text}"
            )
            return ""
        }
        return evaluation.value?.toString() ?: ""
    }

    /**
     * TODO: add an option for each WebDriver action to control the behaviour of the action including waiting.
     * */
    private suspend fun waitBeforeReadIfNeeded(functionName: String) {
        if (functionName !in READ_PAGE_STATE_ACTIONS) {
            return
        }
        if (!lastActionAffectsDom.get()) {
            return
        }

        val lastActionAt = lastActionAtMillis.get()
        if (lastActionAt <= 0L) {
            return
        }

        val elapsed = System.currentTimeMillis() - lastActionAt
        if (elapsed < MIN_READ_INTERVAL_MILLIS) {
            delay((MIN_READ_INTERVAL_MILLIS - elapsed).milliseconds)
        }
    }

    /**
     * Refuse an address the browser cannot be sent to, instead of handing it over and hoping.
     *
     * The navigation path takes the url **verbatim** — *normalize for the key, href for the address*.
     * `PulsarSession.normalize` is the identity the page store and the page cache are keyed by, and a
     * navigation must not go through it: a normalized url has lost its fragment, and
     * `goto "https://h/doc#section"` is a legitimate request.  `NormURL` says the same thing with its
     * `url`/`href` pair, and `NavigateEntry` with `pageUrl`/`userTypedUrl`.
     *
     * What was missing was not normalization but *validation*: a url the driver cannot use was sent
     * anyway.  `PulsarWebDriver` then logs a `warn` and returns before it records the navigation, so
     * the caller is left with an unchanged page and no reason — the same silent failure the load
     * path's NIL diagnosis was added for.
     *
     * The accepted set is "navigable", which is *not* "normalizable": `about:blank`, `chrome://` and
     * a `file:///` target are perfectly good things to open and have no normal form at all.
     */
    private fun requireNavigable(url: String) {
        require(isNavigableAddress(url)) {
            "Not a navigable address: <$url>; expected an http(s) url, or a browser page such as about:blank"
        }
    }

    /**
     * True when a browser can be sent to [url]: an http(s) url, or one of the addresses a browser
     * opens by itself.
     *
     * `URLUtils.isStandard` is http(s)-only, so `file:///…`, `data:` and `blob:` need naming here —
     * without them this gate would refuse an address Chrome loads happily, which is a regression the
     * gate has no business introducing.
     */
    private fun isNavigableAddress(url: String): Boolean {
        if (URLUtils.isBrowserURL(url) || URLUtils.isStandard(url)) {
            return true
        }
        return url.substringBefore(':').lowercase() in BROWSER_ADDRESS_SCHEMES
    }

    /**
     * Whether [selector] matches an element in the page, for the `ariaSnapshot`
     * scoped capture.
     *
     * Two things this must not do, both of which it used to:
     *
     * 1. Emit `document.querySelector(<selector>)` with the selector interpolated
     *    *unquoted*. The escaped text is meant for a single-quoted JavaScript
     *    string literal, so the literal must actually be there — without the
     *    quotes the generated script is a syntax error for EVERY selector
     *    (`document.querySelector(#main)`), which made `snapshot --selector`
     *    unable to work at all.
     * 2. Collapse "the query itself failed" into "no element matched". A selector
     *    the page's CSS parser rejects (or a driver/evaluation failure) is a
     *    different fact from an empty match, and reporting it as an empty match
     *    hides the real message — the syntax error, the DOMException, the
     *    transport failure. Those are rethrown here with the selector and the
     *    underlying message attached.
     *
     * @return true when the query ran and matched; false when it ran and matched
     *   nothing
     * @throws IllegalStateException when the query could not be evaluated
     */
    private suspend fun ariaSnapshotSelectorMatches(driver: WebDriver, selector: String): Boolean {
        val expression = "!!document.querySelector('${Browser4WebDriver.escapeJsSelector(selector)}')"
        val result = try {
            driver.evaluateValue(expression)
        } catch (e: Exception) {
            throw IllegalStateException(
                "ariaSnapshot: CSS selector '$selector' could not be evaluated ($expression): " +
                    "${e.message ?: e.javaClass.simpleName}",
                e
            )
        }
        return when (result) {
            is Boolean -> result
            null -> throw IllegalStateException(
                "ariaSnapshot: CSS selector '$selector' produced no result ($expression); " +
                    "the page did not answer the selector query"
            )

            else -> throw IllegalStateException(
                "ariaSnapshot: CSS selector '$selector' produced ${result::class.simpleName} instead of a " +
                    "boolean ($expression); the selector query did not run as expected"
            )
        }
    }

    /**
     * After a navigation-triggering action, detect whether the page started navigating and wait for
     * the DOM to settle before returning.
     *
     * Delegates to [Browser4WebDriver.waitForNavigationSettled] — the canonical implementation —
     * when the driver is a Browser4WebDriver (all production sessions are, see
     * AbstractPulsarSession.createBoundDriver).  The inline fallback below only serves
     * non-Browser4WebDriver drivers (unit-test mocks, exotic bindings).
     *
     * Algorithm (inspired by [PageStateTracker.waitForDOMSettle]):
     * 1. Check if the URL already changed — if so the navigation is complete, wait for body + settle delay.
     * 2. If the URL is unchanged, eval `document.readyState`. If "loading", the navigation is in flight —
     *    poll readyState until 'complete' (bounded by [pollTimeoutMillis]).
     * 3. Otherwise no navigation occurred — return immediately (no unnecessary delay).
     *
     * TODO: add an option for each WebDriver action to control the behaviour of the action including waiting.
     */
    private suspend fun waitForPotentialNavigation(
        driver: WebDriver,
        urlBefore: String,
        pollTimeoutMillis: Long = NAVIGATION_POLL_TIMEOUT_MS
    ) {
        val b4Driver = driver as? Browser4WebDriver
        if (b4Driver != null) {
            b4Driver.waitForNavigationSettled(urlBefore, pollTimeoutMillis)
            return
        }

        // Legacy fallback for non-Browser4WebDriver drivers — mirrors
        // Browser4WebDriver.waitForNavigationSettled exactly.
        // wait for a while for the action effects
        delay(200.milliseconds)

        try {
            val urlAfter = driver.currentUrl()
            if (urlAfter != urlBefore) {
                // URL already changed — navigation completed, wait for DOM to be ready.
                // Use a shorter timeout here since the navigation itself has already finished;
                // we only need the new page's body element to appear.
                driver.waitForSelector("body", NAVIGATION_DOM_READY_TIMEOUT_MS)
                delay(NAVIGATION_DOM_SETTLE_DELAY_MS.milliseconds)
                return
            }

            // URL unchanged — check if the document is currently loading
            val readyState = driver.evaluateValue("document.readyState") as? String
            if (readyState == "loading") {
                // Navigation is in flight. Do NOT use waitForNavigation(urlBefore, ...)
                // here: its predicate is `currentUrl() != urlBefore`, which can
                // never become true for a same-URL navigation (reload, same-URL
                // goto, fragment/SPA navigation that keeps the URL) — the wait
                // would burn the whole timeout silently. Poll document.readyState
                // instead, which covers both same-URL and URL-changing navigations.
                var sawComplete = false
                val deadline = System.currentTimeMillis() + pollTimeoutMillis
                while (System.currentTimeMillis() < deadline) {
                    val state = driver.evaluateValue("document.readyState") as? String
                    if (state == "complete") {
                        sawComplete = true
                        break
                    }
                    delay(200.milliseconds)
                }

                // A URL change is expected only for link/form navigations; a
                // same-URL navigation (e.g. refresh) legitimately keeps the URL.
                if (sawComplete) {
                    // The document became ready — the navigation completed. The
                    // body should already exist; a short DOM-ready budget is
                    // enough (same as the URL-changing branch above). Do NOT
                    // use the full NAVIGATION_POLL_TIMEOUT_MS here: the poll
                    // already consumed that budget, and stacking another wait
                    // doubles the dead time when the body never appears.
                    driver.waitForSelector("body", NAVIGATION_DOM_READY_TIMEOUT_MS)
                    delay(NAVIGATION_DOM_SETTLE_DELAY_MS.milliseconds)
                } else {
                    // The document never became ready — the navigation appears
                    // to have failed (e.g. the page context is wedged and evals
                    // return null). Do NOT pile waitForSelector("body", 30s) on
                    // top of the exhausted poll: the page is stuck, another
                    // full-timeout wait would double the dead time for every
                    // navigation-triggering action. Surface the warning and let
                    // the caller recover (reload, reopen the tab).
                    val finalUrl = driver.currentUrl()
                    logger.warning(
                        "waitForPotentialNavigation: document never became ready after the action " +
                                "(url='$finalUrl'). Navigation may have failed silently."
                    )
                }
            } else {
                // No navigation detected. The action may have been a no-op (e.g. retry
                // computed a wrong targetIndex). Log at FINE for diagnostics.
                logger.fine(
                    "waitForPotentialNavigation: no navigation detected. " +
                            "urlBefore='$urlBefore', urlAfter='$urlAfter', readyState='$readyState'"
                )
            }
        } catch (e: Exception) {
            // Best-effort: navigation detection failures should not break the command
            logger.fine("waitForPotentialNavigation: exception while checking navigation: ${e.message}")
        }
    }

    /**
     * Poll [driver] until [selector] resolves to a live element, then report how
     * long that took; fail loudly once [timeoutMillis] has passed.
     *
     * The upstream `AbstractWebDriver.waitUntil` wraps its polling loop in
     * `withTimeoutOrNull` and DISCARDS the null, so `waitForSelector` reported
     * success for a selector that never appeared (its leftover-time result
     * simply went negative). A wait that cannot fail is worse than no wait at
     * all: an unready page reads as ready — the CLI printed "✓ Element found"
     * for selectors that cannot exist. Poll [WebDriver.exists] here and throw a
     * real [TimeoutException] instead; the dispatcher classifies that as
     * TIMEOUT, so the caller gets a failure and a non-zero exit.
     *
     * An exception raised by `exists` (an invalid locator, a tab that died
     * mid-wait) propagates immediately, exactly as it did through `waitUntil`.
     *
     * @return the elapsed milliseconds until the element appeared — the success
     *   signal the wait API documents as a non-negative number.
     */
    private suspend fun awaitElement(driver: WebDriver, selector: String, timeoutMillis: Long): Long {
        val startedAt = System.currentTimeMillis()
        val deadline = startedAt + timeoutMillis
        while (true) {
            if (driver.exists(selector)) {
                return System.currentTimeMillis() - startedAt
            }
            if (System.currentTimeMillis() >= deadline) {
                throw TimeoutException(
                    "Timed out after ${timeoutMillis}ms: element \"$selector\" did not appear in the " +
                        "current document. Re-run `snapshot` if it is a ref, check the selector, and " +
                        "check the active frame when one is selected (see `frames`)."
                )
            }
            delay(WAIT_POLL_INTERVAL_MS.milliseconds)
        }
    }

    /** The timeout raised when a `waitForPage` URL never matched. */
    private fun pageWaitTimeoutException(url: String, timeoutMillis: Long): TimeoutException = TimeoutException(
        "Timed out after ${timeoutMillis}ms: no page with URL \"${summarizeWaitTarget(url)}\" was found."
    )

    /** The timeout raised when a `waitForFunction` predicate never became true. */
    private fun conditionWaitTimeoutException(pageFunction: String, timeoutMillis: Long): TimeoutException =
        TimeoutException(
            "Timed out after ${timeoutMillis}ms: condition \"${summarizeWaitTarget(pageFunction)}\" " +
                "never became true."
        )

    /** First line of [target], clipped — a `wait --fn` script can be pages long. */
    private fun summarizeWaitTarget(target: String): String {
        val firstLine = target.lineSequence().firstOrNull().orEmpty().trim()
        return if (firstLine.length > 80) firstLine.take(80) + "..." else firstLine
    }

    /**
     * Last-resort form submission for the element matched by [selector]: dispatch
     * DOM keyboard events (keydown/keypress/keyup) and call
     * `form.requestSubmit()` (with `form.submit()` fallback) when a CDP-dispatched
     * Enter did not navigate (JS-heavy SPAs may intercept both).
     *
     * Delegates to [Browser4WebDriver.submitFormFallback] when the driver is a
     * Browser4WebDriver; otherwise evaluates the shared JS builder (see
     * [Browser4WebDriver.submitFormFallbackJs]) through the WebDriver interface.
     */
    private suspend fun submitFormFallback(driver: WebDriver, selector: String) {
        val b4Driver = driver as? Browser4WebDriver
        if (b4Driver != null) {
            b4Driver.submitFormFallback(selector)
        } else {
            driver.evaluate(Browser4WebDriver.submitFormFallbackJs(selector))
        }
    }

    /**
     * Run [block] with the driver's auto-dismiss-dialogs mode enabled when
     * [enabled] (and the driver supports it — a [PulsarWebDriver]), restoring
     * the property afterwards so the mode does not leak to subsequent
     * operations.
     */
    private suspend fun <T> withAutoDismissDialogs(driver: WebDriver, enabled: Boolean, block: suspend () -> T): T {
        val pulsarDriver = driver as? PulsarWebDriver
        if (enabled && pulsarDriver != null) {
            pulsarDriver.autoDismissDialogs = true
        }
        try {
            return block()
        } finally {
            if (enabled && pulsarDriver != null) {
                pulsarDriver.autoDismissDialogs = false
            }
        }
    }

    /**
     * Execute a WebDriver function by name with named arguments.
     * args: (parameterName -> value). If provided names don't match a supported signature, throw IllegalArgumentException.
     */
    @Suppress("UNUSED_PARAMETER")
    override suspend fun callFunctionOn(
        domain: String, functionName: String, args: Map<String, Any?>, receiver: Any
    ): Any? {
        val driver = requireNotNull(receiver as? WebDriver) { "The target must be a WebDriver" }

        fun allowed(vararg names: String) = names.toSet()

        waitBeforeReadIfNeeded(functionName)

        // Detect if a native JavaScript dialog (alert/confirm/prompt) is
        // blocking the page.  Read-state actions (ariaSnapshot, select*, …)
        // AND the eval family (eval/evaluate/evaluateValue/…) require JS/CDP
        // execution; when a dialog is open, Chrome queues those CDP commands
        // behind the dialog and they never complete.  Instead of hanging,
        // surface a clear error so the user knows to accept or dismiss the
        // dialog first (dialogStatus shows the pending dialog;
        // dialog-accept/dialog-dismiss resolve it).  The guard itself lives
        // in Browser4WebDriver.requireNoPendingDialog; non-Browser4WebDriver
        // drivers keep the legacy inline check.
        //
        // Interactive actions (click/fill/type/press/…) are intentionally NOT
        // guarded here: whether their Input.* CDP path also queues behind a
        // dialog is not established, and some of them run with the
        // autoDismissDialogs option which resolves dialogs first.
        if (functionName in DIALOG_GUARDED_ACTIONS && driver is PulsarWebDriver) {
            val b4Driver = driver as? Browser4WebDriver
            if (b4Driver != null) {
                b4Driver.requireNoPendingDialog()
            } else {
                val dh = driver.dialogHandler
                if (dh.hasPendingDialog()) {
                    val dialog = dh.peekPendingDialog()
                    val type = dialog?.type ?: "unknown"
                    val message = dialog?.message?.let { m -> if (m.length > 80) m.take(80) + "..." else m } ?: ""
                    throw IllegalStateException(
                        "Page is blocked by a native $type dialog${if (message.isNotEmpty()) ": \"$message\"" else ""}. " +
                        "Use dialog-accept or dialog-dismiss to handle the dialog before reading page state."
                    )
                }
            }
        }

        val result = when (functionName) {
            // Navigation
            "open" -> {
                validateArgs(args, allowed("url"), setOf("url"), functionName)
                val urlBefore = driver.currentUrl()
                driver.open(
                    paramString(
                        args,
                        "url",
                        functionName
                    )!!
                )
                // driver.open() internally calls navigate(url) + the no-arg
                // waitForNavigation(), whose predicate is `"" != currentUrl()` —
                // true as soon as the page has any URL, so it returns immediately
                // without waiting. Poll document.readyState to actually wait for
                // the navigation (covers both URL-changing and same-URL cases).
                waitForPotentialNavigation(driver, urlBefore)
            }

            "navigate" -> {
                when {
                    args.containsKey("url") -> {
                        validateArgs(args, allowed("url"), setOf("url"), functionName)
                        val url = paramString(args, "url", functionName)!!
                        requireNavigable(url)
                        val urlBefore = driver.currentUrl()
                        driver.navigate(url)
                        // After navigation, wait for the page to load. Do NOT use
                        // waitForNavigation() here — the no-arg overload's predicate
                        // is `"" != currentUrl()`, true as soon as the page has any
                        // URL, so it returns immediately without waiting; and the
                        // oldUrl overload can never complete for same-URL navigations
                        // (SPA routes, fragment jumps, same-URL goto). Poll
                        // document.readyState instead, which covers both cases.
                        waitForPotentialNavigation(driver, urlBefore)
                    }

                    args.containsKey("rawUrl") || args.containsKey("pageUrl") -> {
                        validateArgs(args, allowed("rawUrl", "pageUrl"), setOf("rawUrl", "pageUrl"), functionName)
                        val rawUrl = paramString(args, "rawUrl", functionName)!!
                        requireNavigable(rawUrl)
                        val urlBefore = driver.currentUrl()
                        driver.navigate(
                            NavigateEntry(
                                rawUrl,
                                pageUrl = paramString(args, "pageUrl", functionName)!!
                            )
                        )
                        // See the 'url' branch above — waitForNavigation() is a no-op
                        // or a guaranteed timeout for same-URL navigations.
                        waitForPotentialNavigation(driver, urlBefore)
                    }

                    else -> throw IllegalArgumentException("navigate requires 'url' or ('rawUrl','pageUrl')")
                }
            }

            "reload" -> {
                validateArgs(args, emptySet(), emptySet(), functionName)
                val urlBefore = driver.currentUrl()
                driver.reload()
                waitForPotentialNavigation(driver, urlBefore)
            }

            "goBack" -> {
                validateArgs(args, emptySet(), emptySet(), functionName)
                val urlBefore = driver.currentUrl()
                driver.goBack()
                waitForPotentialNavigation(driver, urlBefore)
            }

            "goForward" -> {
                validateArgs(args, emptySet(), emptySet(), functionName)
                val urlBefore = driver.currentUrl()
                driver.goForward()
                waitForPotentialNavigation(driver, urlBefore)
            }

            // Wait
            "waitForSelector" -> {
                when {
                    args.isEmpty() -> throw IllegalArgumentException("waitForSelector requires 'selector' (optional 'timeoutMillis')")
                    args.containsKey("selector") && !args.containsKey("timeoutMillis") -> {
                        validateArgs(args, allowed("selector"), setOf("selector"), functionName)
                        awaitElement(
                            driver,
                            paramString(args, "selector", functionName)!!,
                            DEFAULT_WAIT_FOR_SELECTOR_TIMEOUT_MS
                        )
                    }

                    args.containsKey("selector") && args.containsKey("timeoutMillis") -> {
                        validateArgs(
                            args,
                            allowed("selector", "timeoutMillis"),
                            setOf("selector", "timeoutMillis"),
                            functionName
                        )
                        awaitElement(
                            driver,
                            paramString(args, "selector", functionName)!!,
                            paramLong(args, "timeoutMillis", functionName)!!
                        )
                    }

                    else -> throw IllegalArgumentException("waitForSelector requires 'selector' (optional 'timeoutMillis')")
                }
            }

            "waitForNavigation" -> {
                when {
                    args.isEmpty() -> {
                        // The no-arg waitForNavigation() overload is a no-op: its
                        // predicate is `"" != currentUrl()`, true as soon as the page
                        // has any URL. Poll document.readyState instead so an explicit
                        // wait actually waits for the in-flight navigation.
                        val urlBefore = driver.currentUrl()
                        waitForPotentialNavigation(driver, urlBefore)
                    }

                    args.containsKey("oldUrl") && !args.containsKey("timeoutMillis") -> {
                        validateArgs(args, allowed("oldUrl"), setOf("oldUrl"), functionName)
                        // oldUrl overload's predicate is `oldUrl != currentUrl()`,
                        // which can never complete for same-URL navigations — poll
                        // document.readyState instead (covers both cases).
                        waitForPotentialNavigation(driver, paramString(args, "oldUrl", functionName)!!)
                    }

                    args.containsKey("oldUrl") && args.containsKey("timeoutMillis") -> {
                        validateArgs(
                            args,
                            allowed("oldUrl", "timeoutMillis"),
                            setOf("oldUrl", "timeoutMillis"),
                            functionName
                        )
                        waitForPotentialNavigation(
                            driver,
                            paramString(args, "oldUrl", functionName)!!,
                            paramLong(args, "timeoutMillis", functionName)!!
                        )
                    }

                    else -> throw IllegalArgumentException("waitForNavigation requires 'oldUrl' (optional 'timeoutMillis')")
                }
            }

            "waitForPage" -> {
                when {
                    args.containsKey("url") && args.containsKey("timeoutMillis") -> {
                        validateArgs(args, allowed("url", "timeoutMillis"), setOf("url", "timeoutMillis"), functionName)
                        val url = paramString(args, "url", functionName)!!
                        val timeoutMillis = paramLong(args, "timeoutMillis", functionName)!!
                        // The driver's waitFor* helpers wrap their poll in
                        // withTimeoutOrNull and return null when the condition
                        // never became true — a silent timeout the caller read as
                        // success. Turn the null into a real TimeoutException.
                        driver.waitForPage(url, Duration.ofMillis(timeoutMillis))
                            ?: throw pageWaitTimeoutException(url, timeoutMillis)
                    }

                    args.containsKey("url") -> {
                        validateArgs(args, allowed("url"), setOf("url"), functionName)
                        val url = paramString(args, "url", functionName)!!
                        driver.waitForPage(url, Duration.ofMillis(DEFAULT_WAIT_TIMEOUT_MS))
                            ?: throw pageWaitTimeoutException(url, DEFAULT_WAIT_TIMEOUT_MS)
                    }

                    else -> throw IllegalArgumentException("waitForPage requires 'url' (optional 'timeoutMillis')")
                }
            }

            "waitForFunction" -> {
                when {
                    args.containsKey("pageFunction") && args.containsKey("timeoutMillis") -> {
                        validateArgs(args, allowed("pageFunction", "timeoutMillis"), setOf("pageFunction", "timeoutMillis"), functionName)
                        val pageFunction = paramString(args, "pageFunction", functionName)!!
                        val timeoutMillis = paramLong(args, "timeoutMillis", functionName)!!
                        // See waitForPage: null means the predicate never became
                        // truthy, and used to be reported as a successful wait.
                        driver.waitForFunction(pageFunction, Duration.ofMillis(timeoutMillis))
                            ?: throw conditionWaitTimeoutException(pageFunction, timeoutMillis)
                    }
                    args.containsKey("pageFunction") -> {
                        validateArgs(args, allowed("pageFunction"), setOf("pageFunction"), functionName)
                        val pageFunction = paramString(args, "pageFunction", functionName)!!
                        driver.waitForFunction(pageFunction, Duration.ofMillis(DEFAULT_WAIT_TIMEOUT_MS))
                            ?: throw conditionWaitTimeoutException(pageFunction, DEFAULT_WAIT_TIMEOUT_MS)
                    }
                    else -> throw IllegalArgumentException("waitForFunction requires 'pageFunction' (optional 'timeoutMillis')")
                }
            }

            // Status checking
            "exists" -> {
                validateArgs(
                    args,
                    allowed("selector"),
                    setOf("selector"),
                    functionName
                ); driver.exists(paramString(args, "selector", functionName)!!)
            }

            "isVisible" -> {
                validateArgs(args, allowed("selector"), setOf("selector"), functionName); driver.isVisible(
                    paramString(
                        args,
                        "selector",
                        functionName
                    )!!
                )
            }

            "visible" -> {
                validateArgs(args, allowed("selector"), setOf("selector"), functionName); driver.isVisible(
                    paramString(
                        args,
                        "selector",
                        functionName
                    )!!
                )
            }

            "isHidden" -> {
                validateArgs(args, allowed("selector"), setOf("selector"), functionName); driver.isHidden(
                    paramString(
                        args,
                        "selector",
                        functionName
                    )!!
                )
            }

            "isChecked" -> {
                validateArgs(args, allowed("selector"), setOf("selector"), functionName); driver.isChecked(
                    paramString(
                        args,
                        "selector",
                        functionName
                    )!!
                )
            }

            "isEnabled" -> {
                // No dedicated WebDriver.isEnabled in the pulsar-browser API;
                // resolve the element with evaluateValue and check disabled/readonly.
                // A locator that resolves to nothing yields null — report `false`,
                // like isVisible/isChecked do for the same selector, so all three
                // `is *` commands answer with a boolean of the same type.
                validateArgs(args, allowed("selector"), setOf("selector"), functionName)
                val selector = paramString(args, "selector", functionName)!!
                driver.evaluateValue(selector, "function() { return !(this.disabled || this.readOnly); }")
                    ?: false
            }

            // Interactions
            "focus" -> {
                validateArgs(args, allowed("selector"), setOf("selector"), functionName); driver.focus(
                    paramString(
                        args,
                        "selector",
                        functionName
                    )!!
                )
            }

            "hover" -> {
                validateArgs(args, allowed("selector"), setOf("selector"), functionName); driver.hover(
                    paramString(
                        args,
                        "selector",
                        functionName
                    )!!
                )
            }

            "press" -> {
                val urlBefore = driver.currentUrl()
                when {
                    args.containsKey("selector") && args.containsKey("key") -> {
                        validateArgs(args, allowed("selector", "key"), setOf("selector", "key"), functionName)
                        val key = paramString(args, "key", functionName)!!
                        val selector = paramString(args, "selector", functionName)!!
                        val b4Driver = driver as? Browser4WebDriver
                        if (b4Driver != null) {
                            // Use Browser4WebDriver.pressSafe — conditional cursor
                            // positioning (skipped for nav keys like Home/Delete)
                            b4Driver.pressSafe(key, selector)
                        } else {
                            // Fallback for non-Browser4WebDriver sessions:
                            // inline the same fix via PulsarWebDriver API
                            val pulsarDriver = driver as? PulsarWebDriver
                            if (pulsarDriver != null) {
                                pulsarDriver.page.focusOnSelector(selector)
                                if (key.length == 1 && !Character.isISOControl(key[0])) {
                                    pulsarDriver.evaluate("""
                                        (function(){
                                            var el = document.querySelector('${Browser4WebDriver.escapeJsSelector(selector)}');
                                            if (!el) return;
                                            if (typeof el.setSelectionRange === 'function') {
                                                el.setSelectionRange(99999, 99999);
                                            }
                                        })()
                                    """.trimIndent())
                                }
                                pulsarDriver.press(key)
                            } else {
                                driver.press(key, selector)
                            }
                        }
                    }

                    args.containsKey("key") -> {
                        validateArgs(args, allowed("key"), setOf("key"), functionName)
                        driver.press(paramString(args, "key", functionName)!!)
                    }

                    else -> throw IllegalArgumentException("press requires 'key' and optionally 'selector'")
                }
                waitForPotentialNavigation(driver, urlBefore)
            }

            "type" -> {
                when {
                    args.containsKey("selector") && args.containsKey("text") -> {
                        validateArgs(
                            args,
                            allowed("selector", "text", "submit", "timeoutMillis", "method", "verify"),
                            setOf("selector", "text"),
                            functionName
                        )
                        val selector = paramString(args, "selector", functionName)!!
                        val timeoutMillis = paramLong(args, "timeoutMillis", functionName, required = false)
                        val method = paramString(args, "method", functionName, required = false)
                        val verify = paramBool(args, "verify", functionName, required = false) ?: false
                        val typeBlock: suspend () -> Unit = {
                            val text = paramString(args, "text", functionName)!!
                            val b4Driver = driver as? Browser4WebDriver
                            if (b4Driver != null) {
                                // Browser4WebDriver.typeAuto — pluggable insertion
                                // strategy (auto|chars|exec) with optional read-back
                                // verification.  Long/multi-line text goes through one
                                // execCommand('insertText') bulk insert; short text
                                // keeps the per-code-point chars path.
                                b4Driver.typeAuto(selector, text, method ?: "auto", verify)
                            } else {
                                if (method == "exec") {
                                    throw IllegalArgumentException(
                                        "type method=exec requires the Browser4 driver (unavailable on ${driver::class.simpleName})"
                                    )
                                }
                                if (verify) {
                                    logger.warning(
                                        "type verify requested on a non-Browser4WebDriver driver — verification is only supported on the Browser4 driver; skipping"
                                    )
                                }
                                // Fallback: inline the same fix via PulsarWebDriver API
                                val pulsarDriver = driver as? PulsarWebDriver
                                if (pulsarDriver != null) {
                                    pulsarDriver.page.focusOnSelector(selector)
                                    // Pace the characters through the same replaceable
                                    // humanizer the Browser4 driver uses, so a professional or
                                    // custom edition applies to this fallback path too.
                                    val humanizer = BrowserBehavior.humanizer(pulsarDriver.settings.config)
                                    val delays = DelaySource { bucket -> pulsarDriver.randomDelayMillis(bucket) }
                                    for (charString in Browser4WebDriver.codePoints(text)) {
                                        if (Character.isISOControl(charString.codePointAt(0))) {
                                            pulsarDriver.press(charString)
                                        } else {
                                            pulsarDriver.browserProtocol.insertText(charString)
                                        }
                                        delay(humanizer.typeCharDelayMillis(charString, delays))
                                    }
                                } else {
                                    driver.type(text, selector)
                                }
                            }
                            if (args["submit"] == true) {
                                // Target the filled element for the same reason as fill
                                // above: JS-heavy pages may shift focus after type.
                                val urlBefore = driver.currentUrl()
                                driver.press("Enter", selector)
                                delay(300)
                                if (driver.currentUrl() == urlBefore) {
                                    submitFormFallback(driver, selector)
                                }
                            }
                        }
                        if (timeoutMillis != null && timeoutMillis > 0) {
                            try {
                                withTimeout(timeoutMillis) { typeBlock() }
                            } catch (e: TimeoutCancellationException) {
                                throw IllegalStateException(
                                    "Type timed out after ${timeoutMillis}ms. " +
                                    "The element may be in a non-interactable state. " +
                                    "Try refreshing the page (goto <url>) or check with 'snapshot' first. " +
                                    "Selector: $selector"
                                )
                            }
                        } else {
                            typeBlock()
                        }
                        Unit
                    }

                    args.containsKey("text") -> {
                        validateArgs(args, allowed("text", "submit", "timeoutMillis"), setOf("text"), functionName)
                        val timeoutMillis = paramLong(args, "timeoutMillis", functionName, required = false)
                        val typeBlock: suspend () -> Unit = {
                            driver.type(paramString(args, "text", functionName)!!)
                            if (args["submit"] == true) {
                                driver.press("Enter")
                            }
                        }
                        if (timeoutMillis != null && timeoutMillis > 0) {
                            try {
                                withTimeout(timeoutMillis) { typeBlock() }
                            } catch (e: TimeoutCancellationException) {
                                throw IllegalStateException(
                                    "Type timed out after ${timeoutMillis}ms. " +
                                    "The page may be in an unresponsive state. " +
                                    "Try refreshing the page (goto <url>) first."
                                )
                            }
                        } else {
                            typeBlock()
                        }
                        Unit
                    }

                    else -> throw IllegalArgumentException("type requires 'text' and optionally 'selector'")
                }
            }

            "fill" -> {
                validateArgs(
                    args,
                    allowed("selector", "text", "submit", "timeoutMillis", "verify"),
                    setOf("selector", "text"),
                    functionName
                )
                val selector = paramString(args, "selector", functionName)!!
                val timeoutMillis = paramLong(args, "timeoutMillis", functionName, required = false)
                val verify = paramBool(args, "verify", functionName, required = false) ?: false
                val fillBlock: suspend () -> Unit = {
                    val text = paramString(args, "text", functionName)!!
                    val b4Driver = driver as? Browser4WebDriver
                    if (b4Driver != null) {
                        // fillSafe replaces the content with a framework-compatible
                        // write (prototype `value` setter / one editor transaction)
                        // and reads the result back: a write the page dropped fails
                        // loudly instead of printing "✓ Filled" for a no-op.
                        b4Driver.fillSafe(selector, text, verify)
                    } else {
                        // Fallback: same constraint-aware fill as Browser4WebDriver.fillSafe,
                        // via the shared probe/fill helpers.  evaluateValue resolves
                        // CSS/XPath/backend locators and binds `this` to the element,
                        // matching fillSafe exactly.  The upstream PulsarWebDriver.fill()
                        // is known to fail on constrained inputs (e.g. <input type=number>).
                        if (driver is PulsarWebDriver) {
                            // Probe before writing, exactly like fillSafe: the fill JS is
                            // a no-op when the locator resolves to nothing, and a silent
                            // no-op is reported to the user as a successful fill.
                            val probe = driver.evaluateValue(selector, Browser4WebDriver.inputTargetProbeJs())
                            Browser4WebDriver.inputTargetError("fill", selector, probe)
                                ?.let { throw IllegalArgumentException(it) }
                            val result = driver.evaluateValue(selector, Browser4WebDriver.fillValueJs(text))
                            // A driver that returns the shared JS's payload can be held to
                            // the same "the page actually kept it" contract; one that does
                            // not (older/custom drivers) keeps its previous behaviour.
                            val readBack = result as? Map<*, *>
                            if (readBack != null && readBack["ok"] == true) {
                                val maxLength = (readBack["maxLength"] as? Number)?.toInt() ?: -1
                                val expected = if (maxLength > 0) text.take(maxLength) else text
                                val actual = readBack["text"] as? String ?: ""
                                Browser4WebDriver.fillVerificationError(selector, expected, actual, verify)
                                    ?.let { throw IllegalStateException(it) }
                            }
                        } else {
                            driver.fill(selector, text)
                        }
                    }
                    if (args["submit"] == true) {
                        // Dispatch Enter on the target element so CDP key events land
                        // on the correct input even when JS-heavy pages (e.g. Google
                        // Search) shift focus after fill.  This also re-focuses the
                        // element before dispatching, ensuring the active element is
                        // the one we filled.
                        val urlBefore = driver.currentUrl()
                        driver.press("Enter", selector)
                        // Fallback: if the CDP Enter + form.requestSubmit() did not
                        // cause navigation (JS-heavy SPAs may intercept both), dispatch
                        // DOM keyboard events and form.submit() directly via JS.
                        delay(300)
                        if (driver.currentUrl() == urlBefore) {
                            submitFormFallback(driver, selector)
                        }
                    }
                }
                if (timeoutMillis != null && timeoutMillis > 0) {
                    try {
                        withTimeout(timeoutMillis) { fillBlock() }
                    } catch (e: TimeoutCancellationException) {
                        throw IllegalStateException(
                            "Fill timed out after ${timeoutMillis}ms. " +
                            "The element may be in a non-interactable state. " +
                            "Try refreshing the page (goto <url>) or check with 'snapshot' first. " +
                            "Selector: $selector"
                        )
                    }
                } else {
                    fillBlock()
                }
                Unit
            }

            "click" -> {
                val urlBefore = driver.currentUrl()
                // Auto-dismiss-dialogs: accept any native dialog that appears
                // during the click (alert, confirm, prompt).  Useful for
                // automation/batch workloads where manual dialog handling is
                // not feasible.  The driver property is reset after the click
                // so the mode does not leak to subsequent operations.
                val autoDismiss = args["autoDismissDialogs"] == true
                withAutoDismissDialogs(driver, autoDismiss) {
                    val button = args["button"]?.toString()
                    when {
                        args.containsKey("selector") && args.containsKey("count") && !args.containsKey("modifier") -> {
                            validateArgs(args, allowed("selector", "count", "button", "autoDismissDialogs"), setOf("selector", "count"), functionName)
                            val b4Driver = driver as? Browser4WebDriver
                            if (b4Driver != null) {
                                b4Driver.click(
                                    selector = paramString(args, "selector", functionName)!!,
                                    count = paramInt(args, "count", functionName)!!,
                                    button = button,
                                )
                            } else {
                                driver.click(
                                    selector = paramString(args, "selector", functionName)!!,
                                    count = paramInt(args, "count", functionName)!!,
                                )
                            }
                        }

                        args.containsKey("selector") && args.containsKey("modifier") && !args.containsKey("count") -> {
                            validateArgs(args, allowed("selector", "modifier", "button", "autoDismissDialogs"), setOf("selector", "modifier"), functionName)
                            driver.click(
                                selector = paramString(args, "selector", functionName)!!,
                                modifier = paramString(args, "modifier", functionName)!!
                            )
                        }

                        args.containsKey("selector") && !args.containsKey("count") && !args.containsKey("modifier") -> {
                            validateArgs(args, allowed("selector", "button", "autoDismissDialogs"), setOf("selector"), functionName)
                            val b4Driver = driver as? Browser4WebDriver
                            if (b4Driver != null && button != null) {
                                b4Driver.click(
                                    selector = paramString(args, "selector", functionName)!!,
                                    button = button,
                                )
                            } else {
                                driver.click(selector = paramString(args, "selector", functionName)!!)
                            }
                        }

                        else -> throw IllegalArgumentException("click requires 'selector' plus optionally 'count', 'modifier', or 'button'")
                    }
                }
                waitForPotentialNavigation(driver, urlBefore)
            }

            "dblclick" -> {
                val urlBefore = driver.currentUrl()
                // See the click branch above for the auto-dismiss-dialogs mode.
                val autoDismiss = args["autoDismissDialogs"] == true
                withAutoDismissDialogs(driver, autoDismiss) {
                    validateArgs(
                        args,
                        if (args.containsKey("modifier")) allowed("selector", "modifier", "autoDismissDialogs") else allowed("selector", "autoDismissDialogs"),
                        setOf("selector"),
                        functionName
                    )
                    if (args.containsKey("modifier")) {
                        driver.dblclick(
                            selector = paramString(args, "selector", functionName)!!,
                            modifier = paramString(args, "modifier", functionName)!!
                        )
                    } else {
                        driver.dblclick(selector = paramString(args, "selector", functionName)!!)
                    }
                }
                waitForPotentialNavigation(driver, urlBefore)
            }

            "upload" -> {
                validateArgs(args, allowed("selector", "paths"), setOf("selector", "paths"), functionName)
                val paths =
                    args["paths"] as? List<String> ?: throw IllegalArgumentException("paths must be a list of strings")
                driver.upload(selector = paramString(args, "selector", functionName)!!, paths = paths)
            }

            "selectOption" -> {
                validateArgs(args, allowed("selector", "values"), setOf("selector", "values"), functionName)
                val values = args["values"] as? List<String>
                    ?: throw IllegalArgumentException("values must be a list of strings")
                // The missing-target check now lives in the driver:
                // Browser4WebDriver.selectOption probes the target and fails loudly,
                // because the upstream selectOption reports success even when no
                // element matches (silently swallowing typos and stale refs).
                driver.selectOption(selector = paramString(args, "selector", functionName)!!, values = values)
            }

            "ariaSnapshot" -> {
                validateArgs(
                    args,
                    allowed(
                        "viewports", "interactive", "urls", "compact", "depth", "selector",
                        "boxes", "limit", "viewportBoxes"
                    ),
                    emptySet(),
                    functionName
                )
                val viewports = paramString(args, "viewports", functionName, required = false)
                val interactive = paramBool(args, "interactive", functionName, required = false) ?: false
                val urls = paramBool(args, "urls", functionName, required = false) ?: false
                val compact = paramBool(args, "compact", functionName, required = false) ?: true
                val maxDepth = paramInt(args, "depth", functionName, required = false) ?: -1
                val selector = paramString(args, "selector", functionName, required = false)
                val boxes = paramBool(args, "boxes", functionName, required = false) ?: true
                val maxNodes = paramInt(args, "limit", functionName, required = false) ?: -1
                val viewportBoxes =
                    paramBool(args, "viewportBoxes", functionName, required = false) ?: false

                // Fail loudly when the requested CSS selector matches nothing —
                // the downstream AX renderer would otherwise silently return the
                // full page tree, which is indistinguishable from a successful
                // scoped capture (Issue 1).
                if (selector != null) {
                    require(ariaSnapshotSelectorMatches(driver, selector)) {
                        // Worded with the phrase the error mapper recognises as a
                        // target miss, so "the page does not contain it" is told
                        // apart from "your call was malformed" all the way to the
                        // client's error code.
                        "ariaSnapshot: no element matches selector '$selector' on the page"
                    }
                }

                val options = AriaSnapshotOptions(
                    interactive = interactive,
                    urls = urls,
                    compact = compact,
                    maxDepth = maxDepth,
                    selector = selector,
                    viewports = viewports,
                    boxes = boxes,
                    maxNodes = maxNodes
                )
                val snapshot = driver.ariaSnapshot(options)
                // A browser without an accessibility tree answers with the viewport header
                // (or an empty string) and not a single node.  Silently returning that looked
                // like a successfully captured but empty page, so callers kept retrying ref
                // based interactions against a tree that can never contain a ref.  The rule
                // is engine neutral: a real tree always has at least one `- role ...` line
                // (Chrome always has a WebArea root), so this only fires when no tree exists.
                if (snapshot.isNullOrBlank() || snapshot.lines().none { it.trimStart().startsWith("- ") }) {
                    throw IllegalStateException(
                        "ariaSnapshot: the browser returned no accessibility tree. " +
                            "This browser does not expose ARIA nodes, so refs (`@eN`) are unavailable; " +
                            "use CSS selectors with `htmlsnapshot` or `eval` instead."
                    )
                }
                if (viewportBoxes) boxesAsViewportCoordinates(snapshot, driver) else snapshot
            }

            "title" -> {
                validateArgs(args, emptySet(), emptySet(), functionName); driver.title()
            }

            "dialogAccept" -> {
                validateArgs(args, allowed("promptText"), emptySet(), functionName)
                driver.dialogAccept(paramString(args, "promptText", functionName, required = false))
            }

            "dialogDismiss" -> {
                validateArgs(args, emptySet(), emptySet(), functionName); driver.dialogDismiss()
            }

            "dialogStatus" -> {
                validateArgs(args, emptySet(), emptySet(), functionName)
                val pulsarDriver = driver as? PulsarWebDriver
                if (pulsarDriver == null) {
                    mapOf("pending" to false)
                } else {
                    val dialogHandler = pulsarDriver.dialogHandler
                    val pending = dialogHandler.hasPendingDialog()
                    val dialog = if (pending) dialogHandler.peekPendingDialog() else null
                    mapOf(
                        "pending" to pending,
                        "type" to (dialog?.type ?: ""),
                        "message" to (dialog?.message ?: "")
                    )
                }
            }

            "resize" -> {
                validateArgs(args, allowed("width", "height"), setOf("width", "height"), functionName)
                driver.resize(
                    width = paramInt(args, "width", functionName)!!,
                    height = paramInt(args, "height", functionName)!!
                )
            }

            "keydown", "keyDown" -> {
                validateArgs(args, allowed("key"), setOf("key"), functionName)
                // Browser4WebDriver.keyDown routes through the stateful
                // Keyboard.down() CDP path, which tracks held modifiers so
                // that sequences like keyDown("Control") → press("a")
                // produce DOM events with ctrlKey: true.
                driver.keyDown(paramString(args, "key", functionName)!!)
            }

            "keyup", "keyUp" -> {
                validateArgs(args, allowed("key"), setOf("key"), functionName)
                driver.keyUp(paramString(args, "key", functionName)!!)
            }

            "mousedown", "mouseDown" -> {
                validateArgs(args, allowed("button", "clickCount"), emptySet(), functionName)
                driver.mouseDown(
                    button = paramString(args, "button", functionName, required = false) ?: "left",
                    clickCount = paramInt(args, "clickCount", functionName, required = false, default = 1)!!
                )
            }

            "mouseup", "mouseUp" -> {
                validateArgs(args, allowed("button", "clickCount"), emptySet(), functionName)
                driver.mouseUp(
                    button = paramString(args, "button", functionName, required = false) ?: "left",
                    clickCount = paramInt(args, "clickCount", functionName, required = false, default = 1)!!
                )
            }

            "dragAndDrop" -> {
                validateArgs(
                    args,
                    allowed("selector", "deltaX", "deltaY"),
                    setOf("selector", "deltaX"),
                    functionName
                ); driver.dragAndDrop(
                    paramString(args, "selector", functionName)!!,
                    paramInt(args, "deltaX", functionName)!!,
                    paramInt(args, "deltaY", functionName, required = false, default = 0)!!
                )
            }

            "drag" -> {
                validateArgs(
                    args,
                    allowed("sourceSelector", "targetSelector", "at"),
                    setOf("sourceSelector", "targetSelector"),
                    functionName
                )
                val sourceSelector = paramString(args, "sourceSelector", functionName)!!
                val targetSelector = paramString(args, "targetSelector", functionName)!!
                val b4Driver = driver as? Browser4WebDriver
                if (b4Driver == null) {
                    driver.drag(sourceSelector = sourceSelector, targetSelector = targetSelector)
                    null
                } else {
                    // `at` pins the drop point to the target's center (default)
                    // or its top/bottom edge region, so reorder-list
                    // insert-before/insert-after is deterministic instead of a
                    // ±2px jitter coin flip.  Browser4WebDriver.drag reports
                    // the resulting DOM placement; illegal positions throw
                    // IllegalArgumentException there.
                    val at = paramString(args, "at", functionName, required = false, default = "center")!!
                    b4Driver.drag(sourceSelector, targetSelector, at)
                }
            }

            "clickTextMatches" -> {
                when {
                    args.containsKey("selector") && args.containsKey("pattern") && args.containsKey("count") -> {
                        validateArgs(
                            args,
                            allowed("selector", "pattern", "count"),
                            setOf("selector", "pattern", "count"),
                            functionName
                        )
                        driver.clickTextMatches(
                            selector = paramString(args, "selector", functionName)!!,
                            pattern = paramString(args, "pattern", functionName)!!,
                            count = paramInt(args, "count", functionName)!!
                        )
                    }

                    args.containsKey("selector") && args.containsKey("pattern") -> {
                        validateArgs(args, allowed("selector", "pattern"), setOf("selector", "pattern"), functionName)
                        driver.clickTextMatches(
                            selector = paramString(args, "selector", functionName)!!,
                            pattern = paramString(args, "pattern", functionName)!!
                        )
                    }

                    else -> throw IllegalArgumentException("clickTextMatches requires 'selector','pattern' (optional 'count')")
                }
            }

            "clickMatches" -> {
                when {
                    args.containsKey("selector") && args.containsKey("attrName") && args.containsKey("pattern") && args.containsKey(
                        "count"
                    ) -> {
                        validateArgs(
                            args,
                            allowed("selector", "attrName", "pattern", "count"),
                            setOf("selector", "attrName", "pattern", "count"),
                            functionName
                        )
                        driver.clickMatches(
                            selector = paramString(args, "selector", functionName)!!,
                            attrName = paramString(args, "attrName", functionName)!!,
                            pattern = paramString(args, "pattern", functionName)!!,
                            count = paramInt(args, "count", functionName)!!
                        )
                    }

                    args.containsKey("selector") && args.containsKey("attrName") && args.containsKey("pattern") -> {
                        validateArgs(
                            args,
                            allowed("selector", "attrName", "pattern"),
                            setOf("selector", "attrName", "pattern"),
                            functionName
                        )
                        driver.clickMatches(
                            selector = paramString(args, "selector", functionName)!!,
                            attrName = paramString(args, "attrName", functionName)!!,
                            pattern = paramString(args, "pattern", functionName)!!
                        )
                    }

                    else -> throw IllegalArgumentException("clickMatches requires 'selector','attrName','pattern' (optional 'count')")
                }
            }

            "check" -> {
                validateArgs(args, allowed("selector"), setOf("selector"), functionName); driver.check(
                    paramString(
                        args,
                        "selector",
                        functionName
                    )!!
                )
            }

            "uncheck" -> {
                validateArgs(args, allowed("selector"), setOf("selector"), functionName); driver.uncheck(
                    paramString(
                        args,
                        "selector",
                        functionName
                    )!!
                )
            }

            "scrollTo" -> {
                validateArgs(args, allowed("selector"), setOf("selector"), functionName); driver.scrollTo(
                    paramString(
                        args,
                        "selector",
                        functionName
                    )!!
                )
            }

            "bringToFront" -> {
                validateArgs(args, emptySet(), emptySet(), functionName); driver.bringToFront()
            }

            // Scrolling
            "scrollDown" -> {
                validateArgs(
                    args,
                    if (args.isEmpty()) emptySet() else allowed("count"),
                    emptySet(),
                    functionName
                ); driver.scrollDown(count = if (args.isEmpty()) 1 else paramInt(args, "count", functionName)!!)
            }

            "scrollUp" -> {
                validateArgs(
                    args,
                    if (args.isEmpty()) emptySet() else allowed("count"),
                    emptySet(),
                    functionName
                ); driver.scrollUp(count = if (args.isEmpty()) 1 else paramInt(args, "count", functionName)!!)
            }

            "scrollBy" -> {
                validateArgs(
                    args,
                    allowed("pixels", "smooth"),
                    emptySet(),
                    functionName
                ); driver.scrollBy(
                    pixels = args["pixels"]?.toString()?.toDoubleOrNull() ?: 200.0,
                    smooth = args["smooth"]?.toString()?.lowercase()?.let { it == "true" } ?: true)
            }

            "scrollToTop" -> {
                validateArgs(args, emptySet(), emptySet(), functionName); driver.scrollToTop()
            }

            "scrollToBottom" -> {
                validateArgs(args, emptySet(), emptySet(), functionName); driver.scrollToBottom()
            }

            "scrollToMiddle" -> {
                validateArgs(args, allowed("ratio"), setOf("ratio"), functionName); driver.scrollToMiddle(
                    paramDouble(
                        args,
                        "ratio",
                        functionName
                    )!!
                )
            }

            "scrollToViewport" -> {
                validateArgs(args, allowed("n"), setOf("n"), functionName); driver.scrollToViewport(
                    paramDouble(
                        args,
                        "n",
                        functionName
                    )!!
                )
            }

            "scrollToScreen" -> {
                validateArgs(
                    args,
                    allowed("screenNumber"),
                    setOf("screenNumber"),
                    functionName
                ); driver.scrollToViewport(paramDouble(args, "screenNumber", functionName)!!)
            }

            "mouseWheel" -> {
                val deltaX = args["deltaX"]?.toString()?.toDoubleOrNull() ?: 0.0
                val deltaY = args["deltaY"]?.toString()?.toDoubleOrNull() ?: 150.0
                when {
                    args.containsKey("selector") -> {
                        validateArgs(args, allowed("selector", "deltaX", "deltaY"), setOf("selector"), functionName)
                        driver.mouseWheel(paramString(args, "selector", functionName)!!, deltaX, deltaY)
                    }

                    else -> {
                        validateArgs(args, allowed("deltaX", "deltaY"), emptySet(), functionName)
                        driver.mouseWheel(deltaX, deltaY)
                    }
                }
            }

            "mouseMoveAt" -> {
                // Coordinate-space-aware form of mouseMove: the driver converts
                // `document` coordinates to viewport pixels right before the
                // dispatch, so a box from a snapshot can be fed in directly
                // without the caller subtracting a possibly stale scrollY.
                // `steps`/`durationMillis` (both optional, 0 = driver default)
                // give explicit control over the movement pace.
                validateArgs(
                    args,
                    allowed("x", "y", "space", "steps", "durationMillis"),
                    setOf("x", "y"),
                    functionName
                )
                driver.mouseMoveAt(
                    paramDouble(args, "x", functionName)!!,
                    paramDouble(args, "y", functionName)!!,
                    paramString(args, "space", functionName, required = false) ?: "viewport",
                    paramInt(args, "steps", functionName, required = false, default = 0)!!,
                    paramLong(args, "durationMillis", functionName, required = false, default = 0L)!!,
                )
            }

            "mouseMove" -> {
                when {
                    args.containsKey("x") && args.containsKey("y") -> {
                        validateArgs(args, allowed("x", "y"), setOf("x", "y"), functionName)
                        driver.mouseMove(
                            paramDouble(args, "x", functionName)!!,
                            paramDouble(args, "y", functionName)!!
                        )
                    }

                    args.containsKey("selector") -> {
                        validateArgs(
                            args,
                            allowed("selector", "deltaX", "deltaY"),
                            setOf("selector"),
                            functionName
                        ); driver.moveMouseTo(
                            paramString(args, "selector", functionName)!!,
                            paramInt(args, "deltaX", functionName, required = false, default = 0)!!,
                            paramInt(args, "deltaY", functionName, required = false, default = 0)!!
                        )
                    }

                    else -> throw IllegalArgumentException("moveMouseTo requires ('x','y') or 'selector' (+ optional deltaX, deltaY)")
                }
            }

            "screenshot" -> {
                when {
                    args.isEmpty() -> {
                        validateArgs(args, emptySet(), emptySet(), functionName); driver.screenshot()
                    }

                    args.containsKey("selector") -> {
                        validateArgs(args, allowed("selector"), setOf("selector"), functionName); driver.screenshot(
                            paramString(args, "selector", functionName)!!
                        )
                    }

                    args.containsKey("fullPage") -> {
                        validateArgs(args, allowed("fullPage", "format"), setOf("fullPage"), functionName)
                        val fullPage = paramBool(args, "fullPage", functionName)!!
                        val format = paramString(args, "format", functionName, required = false)
                        val b4Driver = driver as? Browser4WebDriver
                        if (b4Driver != null && fullPage) {
                            // Browser4WebDriver.screenshotFullPage encodes the requested
                            // format (PNG by default); the base full-page path is
                            // JPEG-only, which silently disagreed with a `*.png` output
                            // name.
                            b4Driver.screenshotFullPage(format)
                        } else {
                            if (format != null) {
                                throw IllegalArgumentException(
                                    "screenshot 'format' is only supported together with 'fullPage=true'"
                                )
                            }
                            driver.screenshot(fullPage)
                        }
                    }

                    args.containsKey("viewport") -> {
                        validateArgs(args, allowed("viewport"), setOf("viewport"), functionName)
                        val viewportIndex = paramInt(args, "viewport", functionName)!!
                        // The viewport geometry logic lives in the driver;
                        // non-Browser4WebDriver drivers keep the legacy inline path.
                        val b4Driver = driver as? Browser4WebDriver
                        if (b4Driver != null) {
                            b4Driver.screenshotViewport(viewportIndex.toDouble())
                        } else {
                            val w = driver.evaluateValue("window.innerWidth")?.toString()?.toDoubleOrNull() ?: 1920.0
                            val h = driver.evaluateValue("window.innerHeight")?.toString()?.toDoubleOrNull() ?: 1080.0
                            // Scroll to the target viewport (scroll-relative) so lazy-loaded
                            // content renders before capture. Use the returned scrollY so the
                            // screenshot rect matches the actual post-scroll position.
                            val actualScrollY = driver.scrollToViewport(viewportIndex.toDouble())
                            val rect = ai.platon.pulsar.common.math.geometric.RectD(
                                0.0, actualScrollY, w, h
                            )
                            driver.screenshot(rect)
                        }
                    }

                    else -> throw IllegalArgumentException("screenshot allows none or one of: 'selector' | 'fullPage' | 'viewport'")
                }
            }

            "pdf" -> {
                validateArgs(args, emptySet(), emptySet(), functionName); driver.pdf()
            }

            // HTML / Text
            "outerHTML" -> {
                if (args.isEmpty()) {
                    validateArgs(args, emptySet(), emptySet(), functionName); driver.outerHTML()
                } else {
                    validateArgs(args, allowed("selector"), setOf("selector"), functionName); driver.outerHTML(
                        paramString(args, "selector", functionName)!!
                    )
                }
            }

            "textContent" -> {
                validateArgs(args, emptySet(), emptySet(), functionName); driver.textContent()
            }

            "nanoDOMTree" -> {
                validateArgs(args, emptySet(), emptySet(), functionName); driver.nanoDOMTree()
            }

            "selectFirstTextOrNull" -> {
                validateArgs(args, allowed("selector", "raw"), setOf("selector"), functionName)
                val selector = paramString(args, "selector", functionName)!!
                val raw = paramBool(args, "raw", functionName, required = false) ?: false
                val readJs = if (raw) SELECT_FIRST_TEXT_READ_JS else SELECT_FIRST_TEXT_NORMALIZED_JS
                selectFirstValue(driver, selector, readJs, "text")
            }

            "selectTextAll" -> {
                validateArgs(args, allowed("selector"), setOf("selector"), functionName); driver.selectTextAll(
                    paramString(args, "selector", functionName)!!
                )
            }

            "selectFirstAttributeOrNull" -> {
                validateArgs(
                    args,
                    allowed("selector", "attrName"),
                    setOf("selector", "attrName"),
                    functionName
                )
                val selector = paramString(args, "selector", functionName)!!
                val attrName = paramString(args, "attrName", functionName)!!
                val readJs = "function(element) { return element.getAttribute('${Browser4WebDriver.escapeJsString(attrName)}'); }"
                selectFirstValue(driver, selector, readJs, "attribute '$attrName'")
            }

            "selectAttributes" -> {
                validateArgs(args, allowed("selector"), setOf("selector"), functionName); driver.selectAttributes(
                    paramString(args, "selector", functionName)!!
                )
            }

            "selectAttributeAll" -> {
                when {
                    args.containsKey("selector") && args.containsKey("attrName") && (args.containsKey("start") || args.containsKey(
                        "limit"
                    )) -> {
                        validateArgs(
                            args,
                            allowed("selector", "attrName", "start", "limit"),
                            setOf("selector", "attrName"),
                            functionName
                        )
                        driver.selectAttributeAll(
                            selector = paramString(args, "selector", functionName)!!,
                            attrName = paramString(args, "attrName", functionName)!!,
                            start = paramInt(args, "start", functionName, required = false, default = 0)!!,
                            limit = paramInt(args, "limit", functionName, required = false, default = 10000)!!
                        )
                    }

                    args.containsKey("selector") && args.containsKey("attrName") -> {
                        validateArgs(
                            args,
                            allowed("selector", "attrName"),
                            setOf("selector", "attrName"),
                            functionName
                        ); driver.selectAttributeAll(
                            paramString(args, "selector", functionName)!!,
                            paramString(args, "attrName", functionName)!!
                        )
                    }

                    else -> throw IllegalArgumentException("selectAttributeAll requires 'selector','attrName' (optional 'start','limit')")
                }
            }

            "setAttribute" -> {
                validateArgs(
                    args,
                    allowed("selector", "attrName", "attrValue"),
                    setOf("selector", "attrName", "attrValue"),
                    functionName
                ); driver.setAttribute(
                    paramString(args, "selector", functionName)!!,
                    paramString(args, "attrName", functionName)!!,
                    paramString(args, "attrValue", functionName)!!
                )
            }

            "setAttributeAll" -> {
                validateArgs(
                    args,
                    allowed("selector", "attrName", "attrValue"),
                    setOf("selector", "attrName", "attrValue"),
                    functionName
                ); driver.setAttributeAll(
                    paramString(args, "selector", functionName)!!,
                    paramString(args, "attrName", functionName)!!,
                    paramString(args, "attrValue", functionName)!!
                )
            }

            // Property selection / set
            "selectFirstPropertyValueOrNull" -> {
                validateArgs(
                    args,
                    allowed("selector", "propName"),
                    setOf("selector", "propName"),
                    functionName
                )
                val selector = paramString(args, "selector", functionName)!!
                val propName = paramString(args, "propName", functionName)!!
                val readJs = "function(element) { return element['${Browser4WebDriver.escapeJsString(propName)}']; }"
                selectFirstValue(driver, selector, readJs, "property '$propName'")
            }

            "selectPropertyValueAll" -> {
                when {
                    args.containsKey("selector") && args.containsKey("propName") && (args.containsKey("start") || args.containsKey(
                        "limit"
                    )) -> {
                        validateArgs(
                            args,
                            allowed("selector", "propName", "start", "limit"),
                            setOf("selector", "propName"),
                            functionName
                        )
                        driver.selectPropertyValueAll(
                            selector = paramString(args, "selector", functionName)!!,
                            propName = paramString(args, "propName", functionName)!!,
                            start = paramInt(args, "start", functionName, required = false, default = 0)!!,
                            limit = paramInt(args, "limit", functionName, required = false, default = 10000)!!
                        )
                    }

                    args.containsKey("selector") && args.containsKey("propName") -> {
                        validateArgs(
                            args,
                            allowed("selector", "propName"),
                            setOf("selector", "propName"),
                            functionName
                        ); driver.selectPropertyValueAll(
                            paramString(args, "selector", functionName)!!,
                            paramString(args, "propName", functionName)!!
                        )
                    }

                    else -> throw IllegalArgumentException("selectPropertyValueAll requires 'selector','propName' (optional 'start','limit')")
                }
            }

            "setProperty" -> {
                validateArgs(
                    args,
                    allowed("selector", "propName", "propValue"),
                    setOf("selector", "propName", "propValue"),
                    functionName
                ); driver.setProperty(
                    paramString(args, "selector", functionName)!!,
                    paramString(args, "propName", functionName)!!,
                    paramString(args, "propValue", functionName)!!
                )
            }

            "setPropertyAll" -> {
                validateArgs(
                    args,
                    allowed("selector", "propName", "propValue"),
                    setOf("selector", "propName", "propValue"),
                    functionName
                ); driver.setPropertyAll(
                    paramString(args, "selector", functionName)!!,
                    paramString(args, "propName", functionName)!!,
                    paramString(args, "propValue", functionName)!!
                )
            }

            // JavaScript evaluation
            "evaluate" -> {
                validateArgs(args, allowed("expression"), setOf("expression"), functionName); driver.evaluate(
                    paramString(args, "expression", functionName)!!
                )
            }

            "evaluateDetail" -> {
                validateArgs(args, allowed("expression"), setOf("expression"), functionName); driver.evaluateDetail(
                    paramString(args, "expression", functionName)!!
                )
            }

            "eval", "evaluateValue" -> {
                val normalizedArgs = normalizeEvaluateValueArgs(args)
                val awaitPromise = (normalizedArgs["awaitPromise"] as? Boolean) ?: false

                // --wait-selector: wait for an element before evaluating.
                // Useful for pages that render content asynchronously (React, SPA)
                // where document.querySelectorAll may return empty if called too early.
                val waitSelector = normalizedArgs["waitSelector"] as? String
                if (!waitSelector.isNullOrBlank()) {
                    val waitTimeout = (normalizedArgs["waitTimeout"] as? String)?.toLongOrNull()
                        ?: (normalizedArgs["waitTimeout"] as? Number)?.toLong()
                        ?: 30_000L
                    driver.waitForSelector(waitSelector, waitTimeout)
                }

                when {
                    normalizedArgs.containsKey("selector") && normalizedArgs.containsKey("functionDeclaration") -> {
                        validateArgs(
                            normalizedArgs,
                            allowed("selector", "functionDeclaration", "awaitPromise", "waitSelector", "waitTimeout"),
                            setOf("selector", "functionDeclaration"),
                            functionName
                        )
                        val selector = paramString(normalizedArgs, "selector", functionName)!!
                        // An element-scoped evaluation needs a real element: when the
                        // locator cannot be resolved (stale `eN` snapshot ref, selector
                        // miss, removed element) the driver returns a null JsEvaluation
                        // that is indistinguishable from a legitimate JS null.  Fail
                        // loudly instead so the caller sees an explicit not-found error.
                        driver.evaluateValueDetail(
                            selector,
                            paramString(normalizedArgs, "functionDeclaration", functionName)!!
                        ) ?: throw TargetNotFoundException(elementNotFoundMessageWithFrameHint(driver, selector))
                    }

                    normalizedArgs.containsKey("expression") -> {
                        validateArgs(
                            normalizedArgs,
                            allowed("expression", "awaitPromise", "waitSelector", "waitTimeout", "world"),
                            setOf("expression"),
                            functionName
                        )
                        val expression = paramString(normalizedArgs, "expression", functionName)!!
                        // Which JavaScript world the script sees.  The driver's
                        // world-less overloads prefer its isolated runtime world, which
                        // is where the injected helpers live — but a page-defined global
                        // (`window.myApp`) reads `undefined` there, so a caller asking to
                        // evaluate "in the page" got a confusing empty result.  `main`
                        // (the default) evaluates against the page's own world; `isolated`
                        // stays available for reading the driver runtime.
                        val world = resolveJsWorld(normalizedArgs["world"]?.toString())
                        // A script copied from a function body (`return {...}`) is what
                        // users write; the driver evaluates expressions and drops a
                        // leading `return`, which silently lost the value (#658).
                        driver.evaluateValueDetail(wrapTopLevelReturn(expression), awaitPromise, world)
                    }

                    else -> throw IllegalArgumentException(evaluationValueUsage(functionName))
                }
            }

            "evaluateValueDetail" -> {
                when {
                    args.containsKey("selector") && args.containsKey("functionDeclaration") -> {
                        validateArgs(
                            args,
                            allowed("selector", "functionDeclaration"),
                            setOf("selector", "functionDeclaration"),
                            functionName
                        )
                        val selector = paramString(args, "selector", functionName)!!
                        // See the "eval"/"evaluateValue" branch above — an element
                        // scoped evaluation whose locator resolves to nothing must
                        // surface as an explicit not-found error, never a null result.
                        driver.evaluateValueDetail(
                            selector,
                            paramString(args, "functionDeclaration", functionName)!!
                        ) ?: throw TargetNotFoundException(elementNotFoundMessageWithFrameHint(driver, selector))
                    }

                    args.containsKey("expression") -> {
                        validateArgs(args, allowed("expression", "world"), setOf("expression"), functionName)
                        // Same world contract as the "eval"/"evaluateValue" branch above,
                        // and the same top-level `return` handling (#658).
                        driver.evaluateValueDetail(
                            wrapTopLevelReturn(paramString(args, "expression", functionName)!!),
                            awaitPromise = false,
                            world = resolveJsWorld(args["world"]?.toString())
                        )
                    }

                    else -> throw IllegalArgumentException("evaluateValueDetail requires 'expression' or ('selector','functionDeclaration')")
                }
            }

            "generateLocator" -> {
                validateArgs(args, allowed("selector"), setOf("selector"), functionName)
                driver.generateLocator(paramString(args, "selector", functionName)!!)
            }

            // Element geometry
            "clickablePoint" -> {
                validateArgs(args, allowed("selector"), setOf("selector"), functionName); driver.clickablePoint(
                    paramString(args, "selector", functionName)!!
                )
            }

            "boundingBox" -> {
                validateArgs(
                    args,
                    allowed("selector"),
                    setOf("selector"),
                    functionName
                )
                // Return a plain object: the driver's RectD is a domain model the
                // MCP serializer can only render as {type, description}, so
                // `get box` printed an opaque Java toString instead of the
                // documented {x, y, width, height}. A miss stays null.
                //
                // The numbers are viewport CSS pixels (DOM.getBoxModel space) —
                // the space `mousemove` consumes and the opposite of the
                // document-absolute `vi` a snapshot reports. `boxSpace` states
                // which one this is instead of leaving the caller to guess.
                driver.boundingBox(paramString(args, "selector", functionName)!!)?.let { rect ->
                    Box(BoxSpace.VIEWPORT, rect.x, rect.y, rect.width, rect.height).toWireMap()
                }
            }

            // Jsoup / resource
            "newJsoupSession" -> {
                validateArgs(args, emptySet(), emptySet(), functionName); driver.newJsoupSession()
            }

            "loadJsoupResource" -> {
                validateArgs(args, allowed("url"), setOf("url"), functionName); driver.loadJsoupResource(
                    paramString(
                        args,
                        "url",
                        functionName
                    )!!
                )
            }

            "loadResource" -> {
                validateArgs(args, allowed("url"), setOf("url"), functionName); driver.loadResource(
                    paramString(
                        args,
                        "url",
                        functionName
                    )!!
                )
            }

            // Cookies
            "getCookies" -> {
                validateArgs(args, emptySet(), emptySet(), functionName); driver.getCookies()
            }

            "deleteCookies" -> {
                validateArgs(
                    args,
                    allowed("name", "url", "domain", "path"),
                    setOf("name"),
                    functionName
                ); driver.deleteCookies(
                    name = paramString(args, "name", functionName)!!,
                    url = paramString(args, "url", functionName, required = false),
                    domain = paramString(args, "domain", functionName, required = false),
                    path = paramString(args, "path", functionName, required = false)
                )
            }

            "clearBrowserCookies" -> {
                validateArgs(args, emptySet(), emptySet(), functionName); driver.clearBrowserCookies()
            }

            "saveStorageState" -> {
                validateArgs(args, emptySet(), emptySet(), functionName); driver.saveStorageState()
            }

            "loadStorageState" -> {
                validateArgs(args, allowed("state"), setOf("state"), functionName); driver.loadStorageState(
                    paramString(
                        args,
                        "state",
                        functionName
                    )!!
                )
            }

            // Delay / pause / stop
            "delay" -> {
                validateArgs(
                    args,
                    if (args.isEmpty()) emptySet() else allowed("millis"),
                    emptySet(),
                    functionName
                ); driver.delay(args["millis"]?.toString()?.toLongOrNull() ?: 1000L)
            }

            "pause" -> {
                validateArgs(args, emptySet(), emptySet(), functionName); driver.pause()
            }

            "stop" -> {
                validateArgs(args, emptySet(), emptySet(), functionName); driver.stop()
            }

            // URL & document info
            "currentUrl" -> {
                validateArgs(args, emptySet(), emptySet(), functionName); driver.currentUrl()
            }

            "url" -> {
                validateArgs(args, emptySet(), emptySet(), functionName); driver.url()
            }

            "documentURI" -> {
                validateArgs(args, emptySet(), emptySet(), functionName); driver.documentURI()
            }

            "baseURI" -> {
                validateArgs(args, emptySet(), emptySet(), functionName); driver.baseURI()
            }

            "referrer" -> {
                validateArgs(args, emptySet(), emptySet(), functionName); driver.referrer()
            }

            "pageSource" -> {
                validateArgs(args, emptySet(), emptySet(), functionName); driver.pageSource()
            }

            // Console messages
            "consoleMessages" -> {
                validateArgs(args, allowed("level"), emptySet(), functionName)
                val level = paramString(args, "level", functionName, required = false) ?: "info"
                // The console interception/buffer logic lives in the driver;
                // non-Browser4WebDriver drivers evaluate the shared JS builder.
                val b4Driver = driver as? Browser4WebDriver
                if (b4Driver != null) {
                    b4Driver.consoleMessages(level)
                } else {
                    driver.evaluateValueDetail(Browser4WebDriver.consoleMessagesJs(level))
                }
            }

            "consoleClear" -> {
                validateArgs(args, emptySet(), emptySet(), functionName)
                val b4Driver = driver as? Browser4WebDriver
                if (b4Driver != null) {
                    b4Driver.consoleClear()
                } else {
                    driver.evaluateValueDetail(Browser4WebDriver.consoleClearJs())
                }
            }

            "executeCdpCommand" -> {
                validateArgs(args, allowed("method", "params"), setOf("method"), functionName)
                val method = paramString(args, "method", functionName)!!
                @Suppress("UNCHECKED_CAST")
                val params = args["params"] as? Map<String, Any?>
                driver.executeCdpCommand(method, params)
            }

            // ---- Frame scope (iframe switching) ----
            "frameList" -> {
                validateArgs(args, emptySet(), emptySet(), functionName)
                driver.frameList()
            }

            "frameSwitch" -> {
                validateArgs(args, allowed("frame"), setOf("frame"), functionName)
                val info = driver.frameSwitch(paramString(args, "frame", functionName)!!)
                // Serialize explicitly: FrameInfo is a data class, and the generic
                // response serializer only JSON-encodes maps/lists/collections.
                linkedMapOf(
                    "id" to info.id,
                    "name" to info.name,
                    "url" to info.url,
                    "parentId" to info.parentId,
                    "depth" to info.depth,
                    "active" to info.active,
                    "label" to info.label,
                )
            }

            "frameMain" -> {
                validateArgs(args, emptySet(), emptySet(), functionName)
                driver.frameMain()
            }

            // Network tracking & HAR recording (Browser4-specific; requires a
            // Browser4WebDriver session — all production sessions are).
            "networkRequests" -> {
                validateArgs(args, allowed("filter", "type", "method", "status", "clear"), emptySet(), functionName)
                val b4Driver = driver as? Browser4WebDriver
                    ?: throw IllegalArgumentException("networkRequests requires a Browser4WebDriver session")
                b4Driver.networkRequests(
                    filter = paramString(args, "filter", functionName, required = false),
                    type = paramString(args, "type", functionName, required = false),
                    method = paramString(args, "method", functionName, required = false),
                    status = paramString(args, "status", functionName, required = false),
                    clear = paramBool(args, "clear", functionName, required = false, default = false) ?: false,
                )
            }

            "networkRequestDetail" -> {
                validateArgs(args, allowed("requestId"), setOf("requestId"), functionName)
                val b4Driver = driver as? Browser4WebDriver
                    ?: throw IllegalArgumentException("networkRequestDetail requires a Browser4WebDriver session")
                b4Driver.networkRequestDetail(paramString(args, "requestId", functionName)!!)
            }

            "harStart" -> {
                validateArgs(args, allowed("contentMode"), emptySet(), functionName)
                val b4Driver = driver as? Browser4WebDriver
                    ?: throw IllegalArgumentException("harStart requires a Browser4WebDriver session")
                b4Driver.harStart(paramString(args, "contentMode", functionName, required = false) ?: "none")
            }

            "harStop" -> {
                validateArgs(args, emptySet(), emptySet(), functionName)
                val b4Driver = driver as? Browser4WebDriver
                    ?: throw IllegalArgumentException("harStop requires a Browser4WebDriver session")
                b4Driver.harStop()
            }

            "networkRoute" -> {
                validateArgs(args, allowed("urlPattern", "abort", "body", "contentType", "resourceType"), setOf("urlPattern"), functionName)
                val b4Driver = driver as? Browser4WebDriver
                    ?: throw IllegalArgumentException("networkRoute requires a Browser4WebDriver session")
                b4Driver.networkRoute(
                    urlPattern = paramString(args, "urlPattern", functionName)!!,
                    abort = paramBool(args, "abort", functionName, required = false, default = false) ?: false,
                    body = paramString(args, "body", functionName, required = false),
                    contentType = paramString(args, "contentType", functionName, required = false),
                    resourceType = paramString(args, "resourceType", functionName, required = false),
                )
            }

            "networkUnroute" -> {
                validateArgs(args, allowed("urlPattern"), emptySet(), functionName)
                val b4Driver = driver as? Browser4WebDriver
                    ?: throw IllegalArgumentException("networkUnroute requires a Browser4WebDriver session")
                b4Driver.networkUnroute(paramString(args, "urlPattern", functionName, required = false))
            }

            "networkRoutes" -> {
                validateArgs(args, emptySet(), emptySet(), functionName)
                val b4Driver = driver as? Browser4WebDriver
                    ?: throw IllegalArgumentException("networkRoutes requires a Browser4WebDriver session")
                b4Driver.networkRoutes()
            }

            "help" -> help()

            else -> throw IllegalArgumentException("Unsupported WebDriver tool function: $functionName, call $domain.help() for more details")
        }

        lastActionAtMillis.set(System.currentTimeMillis())
        lastActionAffectsDom.set(functionName in DOM_AFFECTING_ACTIONS)
        return result
    }
}

/**
 * Rewrite a rendered snapshot's `[box=x,y,w,h]` values from document-absolute
 * to viewport coordinates (`x - scrollX`, `y - scrollY`), which is the space
 * `mousemove` and `click` consume.
 *
 * The renderer emits document-space bounds because that is what the CDP layout
 * snapshot reports; converting here keeps the conversion engine-side and uses
 * the scroll offset at render time instead of one a caller read earlier.
 *
 * Returns the snapshot unchanged when it carries no boxes or both offsets are
 * zero. An unreadable offset fails the tool call rather than silently returning
 * document coordinates under the requested viewport-coordinate contract.
 */
private suspend fun boxesAsViewportCoordinates(snapshot: String, driver: WebDriver): String {
    if (!snapshot.contains("[box=")) {
        return snapshot
    }
    val scroll = runCatching {
        driver.evaluateValue(
            "(() => { const s = document.scrollingElement || document.documentElement; " +
                "return [window.scrollX || (s && s.scrollLeft) || 0, " +
                "window.scrollY || (s && s.scrollTop) || 0]; })()"
        )
    }.getOrElse {
        throw IllegalStateException("viewportBoxes could not read the current scroll offset", it)
    }
    val offsets = scroll as? List<*>
        ?: throw IllegalStateException("viewportBoxes expected [scrollX, scrollY], got: $scroll")
    val scrollX = (offsets.getOrNull(0) as? Number)?.toDouble()
        ?: throw IllegalStateException("viewportBoxes received a non-numeric scrollX: $scroll")
    val scrollY = (offsets.getOrNull(1) as? Number)?.toDouble()
        ?: throw IllegalStateException("viewportBoxes received a non-numeric scrollY: $scroll")
    if (scrollX == 0.0 && scrollY == 0.0) {
        return snapshot
    }

    // Rendered boxes are integers ("x,y,w,h"); decimals are tolerated so a
    // rounding change in the renderer cannot silently disable the conversion.
    val boxPattern = Regex("""\[box=(-?\d+(?:\.\d+)?),(-?\d+(?:\.\d+)?),(-?\d+(?:\.\d+)?),(-?\d+(?:\.\d+)?)]""")
    return boxPattern.replace(snapshot) { match ->
        val viewportX = (match.groupValues[1].toDouble() - scrollX).toInt()
        val viewportY = (match.groupValues[2].toDouble() - scrollY).toInt()
        "[box=$viewportX,$viewportY,${match.groupValues[3]},${match.groupValues[4]}]"
    }
}
