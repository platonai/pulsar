package ai.platon.pulsar.agentic.tools.builtin

import ai.platon.pulsar.api.JsWorld
import ai.platon.pulsar.api.model.FrameInfo
import ai.platon.pulsar.api.model.JsEvaluation
import ai.platon.pulsar.agentic.model.ToolCall
import ai.platon.pulsar.agentic.tools.TargetNotFoundException
import ai.platon.pulsar.agentic.tools.ToolErrorCode
import ai.platon.pulsar.agentic.tools.ToolErrorMapper
import ai.platon.pulsar.agentic.tools.specs.ToolSpecValidator
import ai.platon.pulsar.chrome.Browser4WebDriver
import ai.platon.pulsar.chrome.PulsarWebDriver
import ai.platon.pulsar.chrome.dom.model.AriaSnapshotOptions
import ai.platon.pulsar.chrome.protocol.DialogEvent
import ai.platon.pulsar.chrome.protocol.DialogHandler
import ai.platon.pulsar.common.math.geometric.RectD
import ai.platon.pulsar.core.api.WebDriver
import kotlinx.coroutines.runBlocking
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertSame
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test
import org.mockito.Mockito
import org.mockito.Mockito.verify
import org.mockito.Mockito.`when`
import java.util.concurrent.TimeoutException

class BrowserTabToolExecutorTest {
    private val executor = BrowserTabToolExecutor()
    private val defaultAriaSnapshotOptions = AriaSnapshotOptions(
        interactive = false,
        urls = false,
        compact = true,
        maxDepth = -1,
        selector = null,
        viewports = null,
        boxes = true,
        maxNodes = -1,
    )

    @Test
    fun `selectOption delegates to the driver`() = runBlocking {
        // The missing-target check now lives in Browser4WebDriver.selectOption;
        // the executor only validates args and delegates.
        val driver = Mockito.mock(WebDriver::class.java)

        val result = executor.callFunctionOn(
            ToolCall("tab", "selectOption", mutableMapOf("selector" to "#size", "values" to listOf("large"))),
            driver
        )

        assertTrue(result.success)
        verify(driver).selectOption("#size", listOf("large"))
        Unit
    }

    @Test
    fun `selectOption rejects non-list values`() = runBlocking {
        val driver = Mockito.mock(WebDriver::class.java)

        val result = executor.callFunctionOn(
            ToolCall("tab", "selectOption", mutableMapOf("selector" to "#size", "values" to "large")),
            driver
        )

        assertTrue(result.exception?.cause?.message?.contains("values must be a list of strings") == true)
        Mockito.verify(driver, Mockito.never()).selectOption(Mockito.anyString(), Mockito.anyList())
        Unit
    }

    @Test
    fun `selectOption propagates driver failures`() = runBlocking {
        val driver = Mockito.mock(WebDriver::class.java)
        val expected = IllegalStateException("transport failed")
        `when`(driver.selectOption("#size", listOf("large"))).thenThrow(expected)

        val result = executor.callFunctionOn(
            ToolCall("tab", "selectOption", mutableMapOf("selector" to "#size", "values" to listOf("large"))),
            driver
        )

        assertSame(expected, result.exception?.cause)
    }

    @Test
    fun `selectOption publishes the values contract the executor reads`() {
        val spec = executor.getToolSpecs()["selectOption"]
        assertNotNull(spec, "tab.selectOption must publish a spec")

        val arguments = spec!!.arguments.associateBy { it.name }
        assertTrue(arguments.containsKey("values"), "the published spec must declare 'values'")
        assertFalse(arguments.containsKey("value"), "'value' is not what the executor reads")
        assertEquals(null, arguments["values"]?.defaultValue, "'values' is required")

        // The contract the REST channel validates against must accept the call
        // the CLI sends: the generated spec used to demand 'value', and every
        // select call was rejected before it reached the browser.
        val violations = ToolSpecValidator().validate(
            spec,
            mapOf("selector" to "#size", "values" to listOf("large")),
        )
        assertTrue(violations.isEmpty(), "the CLI's select call must satisfy the published spec: $violations")
    }

    @Test
    fun `type accepts focused element text only`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)

            executor.callFunctionOn(
                ToolCall("tab", "type", mutableMapOf<String, Any?>("text" to "hello")),
                driver
            )

            verify(driver).type("hello", null)
        }
    }

    @Test
    fun `type still accepts selector and text`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)

            executor.callFunctionOn(
                ToolCall("tab", "type", mutableMapOf<String, Any?>("selector" to "#q", "text" to "hello")),
                driver
            )

            verify(driver).type("hello", "#q")
        }
    }

    @Test
    fun `press accepts focused element key only`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)

            executor.callFunctionOn(
                ToolCall("tab", "press", mutableMapOf<String, Any?>("key" to "Enter")),
                driver
            )

            verify(driver).press("Enter", null)
        }
    }

    @Test
    fun `press still accepts selector and key`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)

            executor.callFunctionOn(
                ToolCall("tab", "press", mutableMapOf<String, Any?>("selector" to "#q", "key" to "Enter")),
                driver
            )

            verify(driver).press("Enter", "#q")
        }
    }

    @Test
    fun `keydown dispatches driver keyDown with the key`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)

            executor.callFunctionOn(
                ToolCall("tab", "keyDown", mutableMapOf<String, Any?>("key" to "Control")),
                driver
            )

            // Browser4WebDriver overrides keyDown with the stateful
            // Keyboard.down() path; the executor must route the modifier
            // key through the driver rather than dispatching its own JS event.
            verify(driver).keyDown("Control")
        }
    }

    @Test
    fun `keyup dispatches driver keyUp with the key`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)

            executor.callFunctionOn(
                ToolCall("tab", "keyUp", mutableMapOf<String, Any?>("key" to "Control")),
                driver
            )

            verify(driver).keyUp("Control")
        }
    }

    @Test
    fun `fill fallback JS respects input constraints`() {
        runBlocking {
            // The mock must be a PulsarWebDriver so the executor's
            // `driver is PulsarWebDriver` check routes to the fallback path.
            // The fallback probes the target first (so an unmatched selector
            // fails loudly instead of reporting a successful no-op fill) and then
            // reuses the shared Browser4WebDriver.fillValueJs helper via
            // evaluateValue(selector, functionDeclaration).  Capture every
            // function declaration (2nd argument) and assert the LAST one — the
            // fill itself — matches the shared helper (constraint-aware,
            // `this`-bound element).
            val driver = Mockito.mock(PulsarWebDriver::class.java)
            val captured = java.util.concurrent.CopyOnWriteArrayList<String>()
            Mockito.doAnswer { inv ->
                val js = inv.getArgument<String>(1)
                captured.add(js)
                // The target probe must report a usable element, otherwise the
                // fallback correctly refuses to write and the fill never runs.
                if (js == Browser4WebDriver.inputTargetProbeJs()) {
                    mapOf(
                        "found" to true, "kind" to "input",
                        "disabled" to false, "readOnly" to false, "text" to ""
                    )
                } else {
                    null
                }
            }.`when`(driver).evaluateValue(Mockito.anyString(), Mockito.anyString())

            executor.callFunctionOn(
                ToolCall(
                    "tab", "fill",
                    mutableMapOf<String, Any?>("selector" to "#number-target", "text" to "42")
                ),
                driver
            )

            assertEquals(2, captured.size, "expected a target probe followed by the fill: $captured")
            assertEquals(Browser4WebDriver.inputTargetProbeJs(), captured.first())
            val js = captured.last()
            assertEquals(Browser4WebDriver.fillValueJs("42"), js)
            // read-only/disabled inputs keep their value (user input blocked)
            assertTrue(js.contains("el.disabled || el.readOnly"), "JS must skip disabled/readonly: $js")
            // number/range inputs set valueAsNumber instead of string coercion
            assertTrue(js.contains("valueAsNumber"), "JS must use valueAsNumber: $js")
            // contenteditable elements get textContent instead of value
            assertTrue(js.contains("isContentEditable"), "JS must handle contenteditable: $js")
            // maxlength guard still present
            assertTrue(js.contains("maxLength"), "JS must guard maxlength: $js")
        }
    }

    @Test
    fun `fill fallback fails when the page dropped the write`() {
        runBlocking {
            // The fallback gets the shared fill JS back with the element read-back.
            // An editor that stayed empty after a non-empty write is the silent
            // no-op this contract exists to catch (2026-12-03 run: a composer
            // looked filled while the site posted nothing).
            val driver = Mockito.mock(PulsarWebDriver::class.java)
            Mockito.doAnswer { inv ->
                val js = inv.getArgument<String>(1)
                if (js == Browser4WebDriver.inputTargetProbeJs()) {
                    mapOf("found" to true, "kind" to "input", "disabled" to false, "readOnly" to false, "text" to "")
                } else {
                    mapOf("ok" to true, "kind" to "input", "text" to "", "maxLength" to -1)
                }
            }.`when`(driver).evaluateValue(Mockito.anyString(), Mockito.anyString())

            val result = executor.callFunctionOn(
                ToolCall("tab", "fill", mutableMapOf<String, Any?>("selector" to "#composer", "text" to "hello")),
                driver
            )

            val message = result.exception?.cause?.message
            assertNotNull(message)
            assertTrue(message!!.startsWith("fill: [#composer] is still empty after writing 5 character(s)"), message)
        }
    }

    @Test
    fun `fill fallback compares the read-back when verify is requested`() {
        runBlocking {
            val driver = Mockito.mock(PulsarWebDriver::class.java)
            Mockito.doAnswer { inv ->
                val js = inv.getArgument<String>(1)
                if (js == Browser4WebDriver.inputTargetProbeJs()) {
                    mapOf("found" to true, "kind" to "input", "disabled" to false, "readOnly" to false, "text" to "")
                } else {
                    mapOf("ok" to true, "kind" to "input", "text" to "hell", "maxLength" to -1)
                }
            }.`when`(driver).evaluateValue(Mockito.anyString(), Mockito.anyString())

            val result = executor.callFunctionOn(
                ToolCall(
                    "tab", "fill",
                    mutableMapOf<String, Any?>("selector" to "#composer", "text" to "hello", "verify" to true)
                ),
                driver
            )

            val message = result.exception?.cause?.message
            assertNotNull(message)
            assertTrue(message!!.startsWith("fill: verification failed"), message)
        }
    }

    @Test
    fun `isEnabled routes selector through evaluateValue`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            val expectedFn = "function() { return !(this.disabled || this.readOnly); }"
            `when`(driver.evaluateValue("#submit", expectedFn)).thenReturn(true)

            val result = executor.callFunctionOn(
                ToolCall("tab", "isEnabled", mutableMapOf<String, Any?>("selector" to "#submit")),
                driver
            )

            assertEquals(true, result.value)
            verify(driver).evaluateValue("#submit", expectedFn)
        }
    }

    @Test
    fun `dialogStatus reports pending dialog with type and message`() {
        runBlocking {
            val driver = Mockito.mock(PulsarWebDriver::class.java)
            val handler = Mockito.mock(DialogHandler::class.java)
            `when`(driver.dialogHandler).thenReturn(handler)
            `when`(handler.hasPendingDialog()).thenReturn(true)
            `when`(handler.peekPendingDialog())
                .thenReturn(DialogEvent(message = "Please confirm", type = "confirm"))

            val result = executor.callFunctionOn(
                ToolCall("tab", "dialogStatus", mutableMapOf()),
                driver
            )

            @Suppress("UNCHECKED_CAST")
            val map = result.value as Map<String, Any?>
            assertEquals(true, map["pending"])
            assertEquals("confirm", map["type"])
            assertEquals("Please confirm", map["message"])
        }
    }

    @Test
    fun `dialogStatus reports no pending dialog`() {
        runBlocking {
            val driver = Mockito.mock(PulsarWebDriver::class.java)
            val handler = Mockito.mock(DialogHandler::class.java)
            `when`(driver.dialogHandler).thenReturn(handler)
            `when`(handler.hasPendingDialog()).thenReturn(false)

            val result = executor.callFunctionOn(
                ToolCall("tab", "dialogStatus", mutableMapOf()),
                driver
            )

            @Suppress("UNCHECKED_CAST")
            val map = result.value as Map<String, Any?>
            assertEquals(false, map["pending"])
        }
    }

    @Test
    fun `eval is guarded when a native dialog is pending`() {
        runBlocking {
            val driver = Mockito.mock(PulsarWebDriver::class.java)
            val handler = Mockito.mock(DialogHandler::class.java)
            `when`(driver.dialogHandler).thenReturn(handler)
            `when`(handler.hasPendingDialog()).thenReturn(true)
            `when`(handler.peekPendingDialog()).thenReturn(DialogEvent(message = "Are you sure?", type = "confirm"))

            val result = executor.callFunctionOn(
                ToolCall("tab", "eval", mutableMapOf<String, Any?>("expression" to "document.title")),
                driver
            )

            // AbstractToolExecutor wraps thrown errors into TcEvaluate.
            assertFalse(result.success)
            assertTrue(result.exception?.message.orEmpty().contains("blocked by a native"))
            // The page evaluation must never reach the driver while the dialog is open.
            Mockito.verify(driver, Mockito.never()).evaluateValueDetail(Mockito.anyString())
            Mockito.verify(driver, Mockito.never()).evaluate(Mockito.anyString())
        }
    }

    @Test
    fun `evaluateValue is guarded when a native dialog is pending`() {
        runBlocking {
            val driver = Mockito.mock(PulsarWebDriver::class.java)
            val handler = Mockito.mock(DialogHandler::class.java)
            `when`(driver.dialogHandler).thenReturn(handler)
            `when`(handler.hasPendingDialog()).thenReturn(true)

            val result = executor.callFunctionOn(
                ToolCall("tab", "evaluateValue", mutableMapOf<String, Any?>("expression" to "document.title")),
                driver
            )

            assertFalse(result.success)
            assertTrue(result.exception?.message.orEmpty().contains("blocked by a native"))
            Mockito.verify(driver, Mockito.never()).evaluateValueDetail(Mockito.anyString())
        }
    }

    @Test
    fun `eval proceeds when no dialog is pending`() {
        runBlocking {
            val driver = Mockito.mock(PulsarWebDriver::class.java)
            val handler = Mockito.mock(DialogHandler::class.java)
            `when`(driver.dialogHandler).thenReturn(handler)
            `when`(handler.hasPendingDialog()).thenReturn(false)
            `when`(driver.evaluateValueDetail("document.title", awaitPromise = false, world = JsWorld.MAIN))
                .thenReturn(JsEvaluation(value = "Browser4 CLI Other Fixture"))

            val result = executor.callFunctionOn(
                ToolCall("tab", "eval", mutableMapOf<String, Any?>("expression" to "document.title")),
                driver
            )

            assertEquals("Browser4 CLI Other Fixture", result.value)
            verify(driver).evaluateValueDetail("document.title", awaitPromise = false, world = JsWorld.MAIN)
        }
    }

    @Test
    fun `eval honors a top-level return by wrapping the script in a function`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            val wrapped = "(function() {\nreturn { ok: 1 }\n})()"
            `when`(driver.evaluateValueDetail(wrapped, awaitPromise = false, world = JsWorld.MAIN))
                .thenReturn(JsEvaluation(value = mapOf("ok" to 1), cdpType = "object"))

            val result = executor.callFunctionOn(
                ToolCall("tab", "eval", mutableMapOf<String, Any?>("expression" to "return { ok: 1 }")),
                driver
            )

            assertEquals(mapOf("ok" to 1), result.value)
            verify(driver).evaluateValueDetail(wrapped, awaitPromise = false, world = JsWorld.MAIN)
        }
    }

    @Test
    fun `help advertises selector optional type and press`() {
        val typeHelp = executor.help("type")
        val pressHelp = executor.help("press")

        assertTrue(typeHelp.contains("tab.type(text: String)"))
        assertTrue(typeHelp.contains("selector: String?"))
        assertTrue(pressHelp.contains("tab.press(key: String)"))
        assertTrue(pressHelp.contains("selector: String?"))
    }

    @Test
    fun `evaluateValue accepts page expression`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            `when`(driver.evaluateValueDetail("document.title", awaitPromise = false, world = JsWorld.MAIN))
                .thenReturn(JsEvaluation(value = "Browser4 CLI Other Fixture"))

            val result = executor.callFunctionOn(
                ToolCall("tab", "evaluateValue", mutableMapOf<String, Any?>("expression" to "document.title")),
                driver
            )

            assertEquals("Browser4 CLI Other Fixture", result.value)
            verify(driver).evaluateValueDetail("document.title", awaitPromise = false, world = JsWorld.MAIN)
        }
    }

    @Test
    fun `evaluateValue accepts element selector and function declaration`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            `when`(driver.evaluateValueDetail("#page-marker", "(element) => element.textContent"))
                .thenReturn(JsEvaluation(value = "other page"))

            val result = executor.callFunctionOn(
                ToolCall(
                    "tab",
                    "evaluateValue",
                    mutableMapOf<String, Any?>(
                        "selector" to "#page-marker",
                        "functionDeclaration" to "(element) => element.textContent"
                    )
                ),
                driver
            )

            assertEquals("other page", result.value)
            verify(driver).evaluateValueDetail("#page-marker", "(element) => element.textContent")
        }
    }

    @Test
    fun `evaluateValue accepts element selector and expression`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            `when`(driver.evaluateValueDetail("#page-marker", "(element) => element.textContent"))
                .thenReturn(JsEvaluation(value = "other page"))

            val result = executor.callFunctionOn(
                ToolCall(
                    "tab",
                    "evaluateValue",
                    mutableMapOf<String, Any?>(
                        "selector" to "#page-marker",
                        "expression" to "(element) => element.textContent"
                    )
                ),
                driver
            )

            assertEquals("other page", result.value)
            verify(driver).evaluateValueDetail("#page-marker", "(element) => element.textContent")
        }
    }

    @Test
    fun `eval accepts page expression`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            `when`(driver.evaluateValueDetail("document.title", awaitPromise = false, world = JsWorld.MAIN))
                .thenReturn(JsEvaluation(value = "Browser4 CLI Other Fixture"))

            val result = executor.callFunctionOn(
                ToolCall("tab", "eval", mutableMapOf<String, Any?>("expression" to "document.title")),
                driver
            )

            assertEquals("Browser4 CLI Other Fixture", result.value)
            verify(driver).evaluateValueDetail("document.title", awaitPromise = false, world = JsWorld.MAIN)
        }
    }

    @Test
    fun `eval defaults to the page's own JavaScript world`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            `when`(driver.evaluateValueDetail("window.myApp.version", awaitPromise = false, world = JsWorld.MAIN))
                .thenReturn(JsEvaluation(value = "1.2.3"))

            // The reported defect: a page defines window.myApp, `eval window.myApp.version`
            // read undefined because the driver's isolated runtime world has no page
            // globals.  The default must therefore be MAIN — a caller asking to evaluate
            // "in the page" means the page's world.
            val result = executor.callFunctionOn(
                ToolCall("tab", "eval", mutableMapOf<String, Any?>("expression" to "window.myApp.version")),
                driver
            )

            assertEquals("1.2.3", result.value)
            verify(driver).evaluateValueDetail("window.myApp.version", awaitPromise = false, world = JsWorld.MAIN)
            // ...and never the driver's own world.
            Mockito.verify(driver, Mockito.never())
                .evaluateValueDetail("window.myApp.version", awaitPromise = false, world = JsWorld.ISOLATED)
        }
    }

    @Test
    fun `eval honours an explicit isolated world`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            `when`(
                driver.evaluateValueDetail(
                    "typeof __browser4_runtime__", awaitPromise = false, world = JsWorld.ISOLATED
                )
            ).thenReturn(JsEvaluation(value = "object"))

            val result = executor.callFunctionOn(
                ToolCall(
                    "tab", "eval",
                    mutableMapOf<String, Any?>(
                        "expression" to "typeof __browser4_runtime__",
                        "world" to "isolated"
                    )
                ),
                driver
            )

            assertEquals("object", result.value)
            verify(driver).evaluateValueDetail(
                "typeof __browser4_runtime__", awaitPromise = false, world = JsWorld.ISOLATED
            )
        }
    }

    @Test
    fun `eval rejects an unknown world instead of silently choosing one`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)

            val result = executor.callFunctionOn(
                ToolCall(
                    "tab", "eval",
                    mutableMapOf<String, Any?>(
                        "expression" to "document.title",
                        // Cyrillic 'е' — a plausible paste artifact that must not be
                        // rounded to the main world behind the caller's back.
                        "world" to "pag\u0435"
                    )
                ),
                driver
            )

            // AbstractToolExecutor wraps thrown errors into an unsuccessful result.
            assertFalse(result.success)
            val message = result.exception?.message.orEmpty()
            assertTrue(message.contains("main, isolated"), message)
            // The refusal happens before any evaluation: an unknown world must not be
            // rounded to the default one (all-raw-argument verify — no matchers).
            Mockito.verify(driver, Mockito.never())
                .evaluateValueDetail("document.title", false, JsWorld.MAIN)
            Mockito.verify(driver, Mockito.never())
                .evaluateValueDetail("document.title", false, JsWorld.ISOLATED)
        }
    }

    @Test
    fun `eval accepts element selector and expression`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            `when`(driver.evaluateValueDetail("#page-marker", "(element) => element.textContent"))
                .thenReturn(JsEvaluation(value = "other page"))

            val result = executor.callFunctionOn(
                ToolCall(
                    "tab",
                    "eval",
                    mutableMapOf<String, Any?>(
                        "selector" to "#page-marker",
                        "expression" to "(element) => element.textContent"
                    )
                ),
                driver
            )

            assertEquals("other page", result.value)
            verify(driver).evaluateValueDetail("#page-marker", "(element) => element.textContent")
        }
    }

    @Test
    fun `screenshot viewport scrolls before capture`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            `when`(driver.evaluateValue("window.innerWidth")).thenReturn(1920)
            `when`(driver.evaluateValue("window.innerHeight")).thenReturn(1080)
            // scrollToViewport returns the actual scrollY after scrolling;
            // starting from top (scrollY=0): 0 + 2*1080 = 2160
            `when`(driver.scrollToViewport(2.0)).thenReturn(2160.0)

            executor.callFunctionOn(
                ToolCall("tab", "screenshot", mutableMapOf<String, Any?>("viewport" to 2)),
                driver
            )

            verify(driver).scrollToViewport(2.0)
            // Rect uses the actual scrollY returned by scrollToViewport
            verify(driver).screenshot(ai.platon.pulsar.common.math.geometric.RectD(0.0, 2160.0, 1920.0, 1080.0))
        }
    }

    @Test
    fun `screenshot fullPage routes the format to the browser4 capture`() {
        runBlocking {
            val driver = Mockito.mock(Browser4WebDriver::class.java)

            executor.callFunctionOn(
                ToolCall(
                    "tab", "screenshot",
                    mutableMapOf<String, Any?>("fullPage" to true, "format" to "jpeg")
                ),
                driver
            )

            // The base full-page path is JPEG-only, so the requested format only
            // reaches the page through the browser4 capture.
            verify(driver).screenshotFullPage("jpeg")
            Mockito.verify(driver, Mockito.never()).screenshot(true)
        }
    }

    @Test
    fun `screenshot fullPage defaults the browser4 capture to the driver default`() {
        runBlocking {
            val driver = Mockito.mock(Browser4WebDriver::class.java)

            executor.callFunctionOn(
                ToolCall("tab", "screenshot", mutableMapOf<String, Any?>("fullPage" to true)),
                driver
            )

            verify(driver).screenshotFullPage(null)
        }
    }

    @Test
    fun `screenshot format without fullPage is rejected`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)

            val result = executor.callFunctionOn(
                ToolCall(
                    "tab", "screenshot",
                    mutableMapOf<String, Any?>("fullPage" to false, "format" to "png")
                ),
                driver
            )

            assertTrue(
                result.exception?.cause?.message?.contains("'format'") == true,
                "expected a format-without-fullPage error, got ${result.exception?.cause?.message}"
            )
            Mockito.verify(driver, Mockito.never()).screenshot(Mockito.anyBoolean())
            Unit
        }
    }

    @Test
    fun `screenshot viewport negative scrolls up from current position`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            `when`(driver.evaluateValue("window.innerWidth")).thenReturn(1920)
            `when`(driver.evaluateValue("window.innerHeight")).thenReturn(1080)
            // Starting from scrollY=2160 (viewport 2), -1 scrolls up one: 2160 + (-1*1080) = 1080
            `when`(driver.scrollToViewport(-1.0)).thenReturn(1080.0)

            executor.callFunctionOn(
                ToolCall("tab", "screenshot", mutableMapOf<String, Any?>("viewport" to -1)),
                driver
            )

            verify(driver).scrollToViewport(-1.0)
            verify(driver).screenshot(ai.platon.pulsar.common.math.geometric.RectD(0.0, 1080.0, 1920.0, 1080.0))
        }
    }

    @Test
    fun `screenshot viewport negative at top clamps to zero`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            `when`(driver.evaluateValue("window.innerWidth")).thenReturn(1920)
            `when`(driver.evaluateValue("window.innerHeight")).thenReturn(1080)
            // Starting from top (scrollY=0): 0 + (-1*1080) = -1080, clamped to 0
            `when`(driver.scrollToViewport(-1.0)).thenReturn(0.0)

            executor.callFunctionOn(
                ToolCall("tab", "screenshot", mutableMapOf<String, Any?>("viewport" to -1)),
                driver
            )

            verify(driver).scrollToViewport(-1.0)
            verify(driver).screenshot(ai.platon.pulsar.common.math.geometric.RectD(0.0, 0.0, 1920.0, 1080.0))

            // ── awaitPromise tests ──────────────────────────────────────────────

            @Test
            fun `eval with awaitPromise calls two-arg evaluateValueDetail`() {
                runBlocking {
                    val driver = Mockito.mock(WebDriver::class.java)
                    `when`(driver.evaluateValueDetail("fetch('/api/data')", true, JsWorld.MAIN))
                        .thenReturn(JsEvaluation(value = mapOf("status" to 200)))

                    val result = executor.callFunctionOn(
                        ToolCall(
                            "tab",
                            "eval",
                            mutableMapOf<String, Any?>(
                                "expression" to "fetch('/api/data')",
                                "awaitPromise" to true
                            )
                        ),
                        driver
                    )

                    assertEquals(mapOf("status" to 200), result.value)
                    verify(driver).evaluateValueDetail("fetch('/api/data')", true, JsWorld.MAIN)
                }
            }

            @Test
            fun `eval without awaitPromise defaults to one-arg overload`() {
                runBlocking {
                    val driver = Mockito.mock(WebDriver::class.java)
                    `when`(driver.evaluateValueDetail("document.title", awaitPromise = false, world = JsWorld.MAIN))
                        .thenReturn(JsEvaluation(value = "Browser4 CLI Other Fixture"))

                    val result = executor.callFunctionOn(
                        ToolCall("tab", "eval", mutableMapOf<String, Any?>("expression" to "document.title")),
                        driver
                    )

                    assertEquals("Browser4 CLI Other Fixture", result.value)
                    verify(driver).evaluateValueDetail("document.title", awaitPromise = false, world = JsWorld.MAIN)
                }
            }

            @Test
            fun `evaluateValue with awaitPromise calls two-arg evaluateValueDetail`() {
                runBlocking {
                    val driver = Mockito.mock(WebDriver::class.java)
                    `when`(driver.evaluateValueDetail("new Promise(r => setTimeout(() => r(42), 100))", true, JsWorld.MAIN))
                        .thenReturn(JsEvaluation(value = 42))

                    val result = executor.callFunctionOn(
                        ToolCall(
                            "tab",
                            "evaluateValue",
                            mutableMapOf<String, Any?>(
                                "expression" to "new Promise(r => setTimeout(() => r(42), 100))",
                                "awaitPromise" to true
                            )
                        ),
                        driver
                    )

                    assertEquals(42, result.value)
                    verify(driver).evaluateValueDetail("new Promise(r => setTimeout(() => r(42), 100))", true, JsWorld.MAIN)
                }
            }

        }
    }

    @Test
    fun `reload waits for readyState instead of burning waitForNavigation on same-URL navigation`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            `when`(driver.currentUrl()).thenReturn("http://example.com")
            // A reload never changes the URL; the first readyState poll (after
            // the initial 200ms settle) still reports "loading", the second
            // "complete" — the navigation finishes without any URL change.
            `when`(driver.evaluateValue("document.readyState")).thenReturn("loading", "complete")

            executor.callFunctionOn(
                ToolCall("tab", "reload", mutableMapOf<String, Any?>()),
                driver
            )

            // Regression: the executor used to call
            // waitForNavigation(urlBefore, 30s) here, whose predicate is
            // `currentUrl() != urlBefore` — it can never become true when the
            // URL is unchanged (reload / same-URL goto), so it silently burned
            // the full 30s poll timeout. The fix polls document.readyState in
            // a loop instead: readyState must be re-read after the initial
            // check ("loading" -> "complete").
            Mockito.verify(driver, Mockito.atLeast(2))
                .evaluateValue("document.readyState")
        }
    }

    @Test
    fun `reload with no in-flight navigation skips the wait`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            `when`(driver.currentUrl()).thenReturn("http://example.com")
            `when`(driver.evaluateValue("document.readyState")).thenReturn("complete")

            executor.callFunctionOn(
                ToolCall("tab", "reload", mutableMapOf<String, Any?>()),
                driver
            )

            // readyState was already complete — no polling loop at all.
            Mockito.verify(driver, Mockito.times(1))
                .evaluateValue("document.readyState")
        }
    }

    @Test
    fun `navigate to a same-URL destination polls readyState instead of a no-op waitForNavigation`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            `when`(driver.currentUrl()).thenReturn("http://example.com")
            // The URL does not change (SPA route / same-URL goto); the first
            // readyState poll (after the initial settle) still reports "loading",
            // the second "complete" — the navigation finishes without any URL change.
            `when`(driver.evaluateValue("document.readyState")).thenReturn("loading", "complete")

            executor.callFunctionOn(
                ToolCall("tab", "navigate", mutableMapOf<String, Any?>("url" to "http://example.com")),
                driver
            )

            // Regression: the executor used to call the no-arg waitForNavigation()
            // here, whose predicate is `"" != currentUrl()` — true as soon as the
            // page has any URL, so it returned immediately without waiting at all.
            // The oldUrl overload can never complete for same-URL navigations.
            // readyState must now be polled: at least 2 reads (loading -> complete).
            Mockito.verify(driver, Mockito.atLeast(2))
                .evaluateValue("document.readyState")
            Mockito.verify(driver, Mockito.never()).waitForNavigation()
        }
    }

    @Test
    fun `navigate to a different URL waits for the new body`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            // URL changes during navigation: the executor must wait for the new
            // document's body rather than poll readyState indefinitely.
            `when`(driver.currentUrl()).thenReturn("http://old.example.com", "http://new.example.com")

            executor.callFunctionOn(
                ToolCall("tab", "navigate", mutableMapOf<String, Any?>("url" to "http://new.example.com")),
                driver
            )

            Mockito.verify(driver).navigate("http://new.example.com")
            // URL already changed — wait for the body element of the new page.
            Mockito.verify(driver).waitForSelector("body", 10_000L)
            // readyState polling must not happen for a URL-changing navigation.
            Mockito.verify(driver, Mockito.never()).evaluateValue("document.readyState")
        }
    }

    @Test
    fun `navigate refuses an address the browser cannot be sent to`() = runBlocking {
        // The address is handed to the driver verbatim — normalization is the *storage* identity
        // (PulsarSession.normalize keys the page store and the page cache), and `goto
        // "https://h/doc#section"` must keep its fragment — but a url the driver cannot use cannot be
        // handed over either: PulsarWebDriver logs a warn and returns before it records the
        // navigation, so the caller is left with an unchanged page and no reason.
        val driver = Mockito.mock(WebDriver::class.java)

        val result = executor.callFunctionOn(
            ToolCall("tab", "navigate", mutableMapOf<String, Any?>("url" to "not a url")),
            driver
        )

        assertTrue(
            result.exception?.cause?.message?.contains("Not a navigable address") == true,
            "expected a refusal, got ${result.exception?.cause}"
        )
        Mockito.verify(driver, Mockito.never()).navigate(Mockito.anyString())
        Unit
    }

    @Test
    fun `navigate accepts a browser page and a fragment-bearing url`() = runBlocking {
        // "Navigable" is deliberately not "normalizable": `about:blank`, a `file:///` target and a
        // `data:` document are perfectly good addresses with no normal form, and a fragment is part
        // of the address the browser is sent to.
        listOf(
            "about:blank",
            "file:///tmp/page.html",
            "data:text/html,<b>hi</b>",
            "https://example.com/doc#section"
        ).forEach { target ->
            val driver = Mockito.mock(WebDriver::class.java)
            `when`(driver.currentUrl()).thenReturn(target)

            val result = executor.callFunctionOn(
                ToolCall("tab", "navigate", mutableMapOf<String, Any?>("url" to target)),
                driver
            )

            assertFalse(result.exception != null, "expected <$target> to be navigable: ${result.exception}")
            verify(driver).navigate(target)
        }
        Unit
    }

    @Test
    fun `wedged page skips the stacked body wait after readyState poll timeout`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            `when`(driver.currentUrl()).thenReturn("http://example.com")
            // The page context is wedged: evals keep returning "loading" forever
            // (CDP evals return null, the page never becomes ready).
            `when`(driver.evaluateValue("document.readyState")).thenReturn("loading")

            // Use a tiny explicit poll budget so the test does not burn the
            // real 30s default timeout.
            executor.callFunctionOn(
                ToolCall(
                    "tab", "waitForNavigation",
                    mutableMapOf<String, Any?>("oldUrl" to "http://example.com", "timeoutMillis" to 500)
                ),
                driver
            )

            // Regression: after the readyState poll timed out, the executor
            // used to call waitForSelector("body", 30s) unconditionally,
            // stacking a second full-timeout dead wait on top of the exhausted
            // poll — ~61s per navigation action when the page context is
            // wedged. The fix surfaces the warning instead and skips the wait.
            Mockito.verify(driver, Mockito.atLeast(1))
                .evaluateValue("document.readyState")
            Mockito.verify(driver, Mockito.never())
                .waitForSelector("body", 30_000L)
        }
    }

    @Test
    fun `same-URL navigation waits for body with the short DOM-ready budget`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            `when`(driver.currentUrl()).thenReturn("http://example.com")
            `when`(driver.evaluateValue("document.readyState")).thenReturn("loading", "complete")

            executor.callFunctionOn(
                ToolCall("tab", "navigate", mutableMapOf<String, Any?>("url" to "http://example.com")),
                driver
            )

            // After the readyState poll succeeds, the body wait must use the
            // short DOM-ready budget (10s, same as the URL-changing branch),
            // not the full 30s navigation poll timeout — the poll already
            // consumed that budget and stacking it doubles dead time.
            Mockito.verify(driver).waitForSelector("body", 10_000L)
            Mockito.verify(driver, Mockito.never()).waitForSelector("body", 30_000L)
        }
    }

    @Test
    fun `explicit waitForNavigation without oldUrl polls readyState instead of the no-op overload`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            `when`(driver.currentUrl()).thenReturn("http://example.com")
            // The navigation keeps the URL; readyState transitions loading -> complete.
            `when`(driver.evaluateValue("document.readyState")).thenReturn("loading", "complete")

            executor.callFunctionOn(
                ToolCall("tab", "waitForNavigation", mutableMapOf<String, Any?>()),
                driver
            )

            // Regression: the no-arg driver.waitForNavigation() has predicate
            // `"" != currentUrl()` — true as soon as the page has any URL, so it
            // returned immediately without waiting. The explicit wait tool must
            // poll readyState instead (at least 2 reads: loading -> complete).
            Mockito.verify(driver, Mockito.atLeast(2))
                .evaluateValue("document.readyState")
            Mockito.verify(driver, Mockito.never()).waitForNavigation()
        }
    }

    @Test
    fun `explicit waitForNavigation with oldUrl polls readyState on same-URL navigation`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            `when`(driver.currentUrl()).thenReturn("http://example.com")
            `when`(driver.evaluateValue("document.readyState")).thenReturn("loading", "complete")

            executor.callFunctionOn(
                ToolCall("tab", "waitForNavigation", mutableMapOf<String, Any?>("oldUrl" to "http://example.com")),
                driver
            )

            // Regression: driver.waitForNavigation(oldUrl) has predicate
            // `oldUrl != currentUrl()` — it can never become true for a same-URL
            // navigation and would burn the whole timeout silently.
            Mockito.verify(driver, Mockito.atLeast(2))
                .evaluateValue("document.readyState")
            Mockito.verify(driver, Mockito.never())
                .waitForNavigation("http://example.com")
        }
    }

    // -----------------------------------------------------------------------
    // Frame scope tools
    // -----------------------------------------------------------------------

    @Test
    fun `frameSwitch delegates to the driver with the frame argument`() = runBlocking {
        val driver = Mockito.mock(WebDriver::class.java)
        `when`(driver.frameSwitch("#pay-frame")).thenReturn(
            FrameInfo(id = "f1", name = "payframe", url = "http://x/pay", parentId = "main", active = true)
        )

        val result = executor.callFunctionOn(
            ToolCall("tab", "frameSwitch", mutableMapOf("frame" to "#pay-frame")),
            driver
        )

        assertTrue(result.success)
        val value = result.value as Map<*, *>
        assertEquals("f1", value["id"])
        assertEquals("payframe", value["name"])
        assertEquals(true, value["active"])
        Mockito.verify(driver).frameSwitch("#pay-frame")
        // `verify` returns the mock, so without this the method would have a return
        // value and JUnit 5 would silently skip the test.
        Unit
    }

    @Test
    fun `frameMain delegates to the driver`() = runBlocking {
        val driver = Mockito.mock(WebDriver::class.java)

        val result = executor.callFunctionOn(
            ToolCall("tab", "frameMain", mutableMapOf<String, Any?>()),
            driver
        )

        assertTrue(result.success)
        Mockito.verify(driver).frameMain()
    }

    @Test
    fun `frameList delegates to the driver`() = runBlocking {
        val driver = Mockito.mock(WebDriver::class.java)
        `when`(driver.frameList()).thenReturn(
            listOf(
                FrameInfo(id = "main", url = "http://x/", active = true),
                FrameInfo(id = "f1", name = "payframe", url = "http://x/pay", parentId = "main"),
            )
        )

        val result = executor.callFunctionOn(
            ToolCall("tab", "frameList", mutableMapOf<String, Any?>()),
            driver
        )

        assertTrue(result.success)
        val frames = result.value as List<*>
        assertEquals(2, frames.size)
        Mockito.verify(driver).frameList()
        Unit
    }

    @Test
    fun `frameSwitch requires the frame argument`() = runBlocking {
        val driver = Mockito.mock(WebDriver::class.java)

        val result = executor.callFunctionOn(
            ToolCall("tab", "frameSwitch", mutableMapOf<String, Any?>()),
            driver
        )

        assertTrue(!result.success)
        val cause = result.exception?.cause
        assertTrue(
            cause?.message?.contains("frame") == true,
            "the failure must name the missing argument, was: ${cause?.message}",
        )
        assertEquals(
            ToolErrorCode.MISSING_REQUIRED_ARG,
            ToolErrorMapper.classify(cause),
            "a missing argument must carry the stable code, not INTERNAL",
        )
        Mockito.verify(driver, Mockito.never()).frameSwitch(Mockito.anyString())
        // `verify` returns the mock: without this the method would have a return
        // value and JUnit 5 would silently skip the test (which is how this
        // assertion could sit stale for so long).
        Unit
    }

    // ── eval element-scope resolution: unresolvable targets must fail loudly ──

    @Test
    fun `eval with a stale ref fails with an explicit element-not-found error`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            // Unstubbed evaluateValueDetail returns null — the driver reports
            // "element not found" when a locator cannot be resolved.  A stale
            // snapshot ref must never degrade into a successful JS null.
            val result = executor.callFunctionOn(
                ToolCall(
                    "tab", "eval",
                    mutableMapOf<String, Any?>(
                        "selector" to "e9999",
                        "functionDeclaration" to "element => element.tagName"
                    )
                ),
                driver
            )

            assertTrue(result.exception != null, "stale ref must fail the tool call, got value=${result.value}")
            val message = result.exception?.cause?.message ?: ""
            assertTrue(message.contains("Element not found for ref e9999"), "unexpected message: $message")
            // The expiry hint matches the CLI verbatim so it is not appended twice.
            assertTrue(message.contains("Refs expire after page changes — re-run `snapshot` to get fresh refs."), message)
        }
    }

    @Test
    fun `eval on a selector that matches nothing fails loudly too`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)

            val result = executor.callFunctionOn(
                ToolCall(
                    "tab", "eval",
                    mutableMapOf<String, Any?>(
                        "selector" to "#never-in-dom",
                        "functionDeclaration" to "element => element.tagName"
                    )
                ),
                driver
            )

            assertTrue(result.exception != null, "selector miss must fail an element-scoped eval, got value=${result.value}")
            val message = result.exception?.cause?.message ?: ""
            assertTrue(message.contains("No element matches selector \"#never-in-dom\""), message)
        }
    }

    @Test
    fun `eval on an existing element that returns JS null stays a successful null`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            // The element resolved and the expression legitimately returned null
            // (e.g. an attribute that does not exist): the JsEvaluation is
            // non-null with a null value — distinguishable from an unresolved
            // locator (whole JsEvaluation == null), so it must NOT error.
            `when`(driver.evaluateValueDetail("#name", "element => element.getAttribute('name')"))
                .thenReturn(JsEvaluation(value = null, cdpType = "object", cdpSubtype = "null"))

            val result = executor.callFunctionOn(
                ToolCall(
                    "tab", "eval",
                    mutableMapOf<String, Any?>(
                        "selector" to "#name",
                        "expression" to "element => element.getAttribute('name')"
                    )
                ),
                driver
            )

            assertTrue(result.success, "legitimate JS null must stay a success")
            assertEquals(null, result.value)
            assertEquals("null", result.className)
        }
    }

    // ── get text/attr/property: uniform live-DOM resolution for every mode ──

    @Test
    fun `get text resolves through the shared element path and returns the text`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            Mockito.doAnswer { JsEvaluation(value = "4K OLED TV 55") }
                .`when`(driver).evaluateValueDetail(Mockito.anyString(), Mockito.anyString())

            val result = executor.callFunctionOn(
                ToolCall("tab", "selectFirstTextOrNull", mutableMapOf<String, Any?>("selector" to "#title")),
                driver
            )

            assertEquals("4K OLED TV 55", result.value)
            // text/attr/property reads share one driver path (evaluateValueDetail
            // on the resolved element) — the old per-mode driver methods are bypassed.
            Mockito.verify(driver, Mockito.never()).selectFirstTextOrNull(Mockito.anyString())
        }
    }

    @Test
    fun `get text normalizes whitespace by default and returns the raw text with raw=true`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            val readJs = java.util.concurrent.atomic.AtomicReference<String>()
            Mockito.doAnswer { inv ->
                readJs.set(inv.getArgument(1))
                JsEvaluation(value = "ok")
            }.`when`(driver).evaluateValueDetail(Mockito.anyString(), Mockito.anyString())

            executor.callFunctionOn(
                ToolCall("tab", "selectFirstTextOrNull", mutableMapOf<String, Any?>("selector" to "#title")),
                driver
            )
            // Default: the read JS collapses whitespace runs and trims the ends,
            // so layout whitespace (indentation/newlines) does not leak into the
            // extracted text.
            val normalizedJs = readJs.get()
            assertTrue(normalizedJs.contains("text.replace(/\\s+/g, ' ').trim()"), "unexpected read JS: $normalizedJs")

            executor.callFunctionOn(
                ToolCall(
                    "tab", "selectFirstTextOrNull",
                    mutableMapOf<String, Any?>("selector" to "#title", "raw" to true)
                ),
                driver
            )
            // --raw: plain concatenation of the text nodes, no normalization.
            val rawJs = readJs.get()
            assertTrue(rawJs.contains("text += n.nodeValue;") && !rawJs.contains(".trim()"), "unexpected read JS: $rawJs")
        }
    }

    @Test
    fun `get text with a CSS selector that matches nothing returns null`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)

            val result = executor.callFunctionOn(
                ToolCall("tab", "selectFirstTextOrNull", mutableMapOf<String, Any?>("selector" to ".missing")),
                driver
            )

            // A static CSS selector miss is a legitimate outcome (probing), not an error.
            assertTrue(result.success)
            assertEquals(null, result.value)
        }
    }

    @Test
    fun `get text with a stale ref fails with the expiry hint`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)

            val result = executor.callFunctionOn(
                ToolCall("tab", "selectFirstTextOrNull", mutableMapOf<String, Any?>("selector" to "e1265")),
                driver
            )

            assertTrue(result.exception != null, "stale ref must fail the tool call, got value=${result.value}")
            val message = result.exception?.cause?.message ?: ""
            assertTrue(message.contains("Element not found for ref e1265"), message)
            assertTrue(message.contains("Refs expire after page changes — re-run `snapshot` to get fresh refs."), message)
        }
    }

    @Test
    fun `get attr returns empty string when the element matched but the attribute is missing`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            // #email exists, but has no class attribute: JS getAttribute returns
            // null while the locator resolved — must come back as "" (element
            // matched, value empty/missing), NOT as "no element matched" (null).
            val readJs = java.util.concurrent.atomic.AtomicReference<String>()
            Mockito.doAnswer { inv ->
                readJs.set(inv.getArgument(1))
                JsEvaluation(value = null, cdpType = "object", cdpSubtype = "null")
            }.`when`(driver).evaluateValueDetail(Mockito.anyString(), Mockito.anyString())

            val result = executor.callFunctionOn(
                ToolCall(
                    "tab", "selectFirstAttributeOrNull",
                    mutableMapOf<String, Any?>("selector" to "#email", "attrName" to "class")
                ),
                driver
            )

            assertTrue(result.success, "matched element with a null attribute must not fail")
            assertEquals("", result.value)
            // The read expression asks the matched element for the requested attribute.
            assertTrue(readJs.get().contains("getAttribute('class')"), "unexpected read JS: ${readJs.get()}")
        }
    }

    @Test
    fun `get attr with a CSS selector that matches nothing returns null`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)

            val result = executor.callFunctionOn(
                ToolCall(
                    "tab", "selectFirstAttributeOrNull",
                    mutableMapOf<String, Any?>("selector" to "#result-data", "attrName" to "class")
                ),
                driver
            )

            assertTrue(result.success)
            assertEquals(null, result.value)
        }
    }

    @Test
    fun `get attr with a stale ref raises an explicit element-not-found error`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)

            val result = executor.callFunctionOn(
                ToolCall(
                    "tab", "selectFirstAttributeOrNull",
                    mutableMapOf<String, Any?>("selector" to "e1265", "attrName" to "class")
                ),
                driver
            )

            assertTrue(result.exception != null, "stale ref must fail the tool call, got value=${result.value}")
            val message = result.exception?.cause?.message ?: ""
            assertTrue(message.contains("Element not found for ref e1265"), message)
            assertTrue(message.contains("Refs expire after page changes"), message)
        }
    }

    @Test
    fun `get property resolves refs and CSS through the shared element path`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            // The property mode used to route through the page-side
            // __pulsar_utils__ helper (document.querySelector of the raw
            // selector), which cannot resolve `eN` backend-node-id refs and
            // needs the injected runtime.  Now it resolves via the same CDP
            // locator path as text/attr.
            Mockito.doAnswer { JsEvaluation(value = "de") }
                .`when`(driver).evaluateValueDetail(Mockito.anyString(), Mockito.anyString())

            val result = executor.callFunctionOn(
                ToolCall(
                    "tab", "selectFirstPropertyValueOrNull",
                    mutableMapOf<String, Any?>("selector" to "#country", "propName" to "value")
                ),
                driver
            )

            assertEquals("de", result.value)
            Mockito.verify(driver, Mockito.never()).selectFirstPropertyValueOrNull(Mockito.anyString(), Mockito.anyString())
        }
    }

    @Test
    fun `get property with a matched element whose property is missing returns empty string`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            Mockito.doAnswer { JsEvaluation(value = null, cdpType = "undefined") }
                .`when`(driver).evaluateValueDetail(Mockito.anyString(), Mockito.anyString())

            val result = executor.callFunctionOn(
                ToolCall(
                    "tab", "selectFirstPropertyValueOrNull",
                    mutableMapOf<String, Any?>("selector" to "#email", "propName" to "value")
                ),
                driver
            )

            assertTrue(result.success)
            assertEquals("", result.value)
        }
    }

    @Test
    fun `get property with a stale ref raises an explicit element-not-found error`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)

            val result = executor.callFunctionOn(
                ToolCall(
                    "tab", "selectFirstPropertyValueOrNull",
                    mutableMapOf<String, Any?>("selector" to "e1265", "propName" to "value")
                ),
                driver
            )

            assertTrue(result.exception != null, "stale ref must fail the tool call, got value=${result.value}")
            val message = result.exception?.cause?.message ?: ""
            assertTrue(message.contains("Element not found for ref e1265"), message)
        }
    }

    @Test
    @DisplayName("every written tab example reaches the advertised spec")
    fun everyWrittenTabExampleReachesTheSpec() {
        val specs = executor.getToolSpecs()

        val dead = TabToolExamples.EXECUTABLE.filterKeys { it !in specs }
        assertTrue(
            dead.isEmpty(),
            "these examples were written for methods the executor does not advertise, " +
                "so no client can ever see them: ${dead.keys}"
        )

        val dropped = TabToolExamples.EXECUTABLE.filter { (method, examples) ->
            specs[method]?.examples != examples
        }
        assertTrue(
            dropped.isEmpty(),
            "these examples never reached their spec — most likely a spec declared after " +
                "the `replaceExamples` call in the constructor overwrote it: ${dropped.keys}"
        )
    }

    @Test
    @DisplayName("the state readers the executor dispatches are advertised with their contract")
    fun dispatchedStateReadersAreAdvertised() {
        val specs = executor.getToolSpecs()
        for (method in listOf("isEnabled", "dialogStatus")) {
            assertNotNull(specs[method], "tab.$method is dispatched but not advertised")
        }

        assertTrue(specs["dialogStatus"]!!.arguments.isEmpty(), "dialogStatus takes no arguments")
        val schema = specs["dialogStatus"]!!.outputSchema
        assertNotNull(schema, "dialogStatus returns JSON, so it must declare its result schema")
        assertTrue(
            schema!!.contains("\"pending\"") && schema.contains("\"type\":\"object\""),
            "the declared result schema must describe the {pending, type, message} map, was: $schema"
        )
    }

    // ── a wait that cannot fail is worse than no wait: every wait must time out ──

    @Test
    fun `waitForSelector fails with a timeout when the element never appears`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            `when`(driver.exists("#never-in-dom")).thenReturn(false)

            val result = executor.callFunctionOn(
                ToolCall(
                    "tab", "waitForSelector",
                    mutableMapOf<String, Any?>("selector" to "#never-in-dom", "timeoutMillis" to 150L)
                ),
                driver
            )

            assertFalse(result.success, "a selector that never resolves must fail the wait")
            val cause = result.exception?.cause
            assertTrue(cause is TimeoutException, "expected a TimeoutException, got $cause")
            val message = cause?.message.orEmpty()
            assertTrue(message.contains("#never-in-dom"), "the message must name the target: $message")
            assertTrue(message.contains("150"), "the message must name the budget: $message")
            // The upstream wait swallows its own timeout (withTimeoutOrNull), so
            // delegating to it is what made `wait` unable to fail.
            Mockito.verify(driver, Mockito.never()).waitForSelector(Mockito.anyString(), Mockito.anyLong())
        }
    }

    @Test
    fun `waitForSelector reports the elapsed millis when the element appears`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            `when`(driver.exists("#present")).thenReturn(true)

            val result = executor.callFunctionOn(
                ToolCall(
                    "tab", "waitForSelector",
                    mutableMapOf<String, Any?>("selector" to "#present", "timeoutMillis" to 1_000L)
                ),
                driver
            )

            assertTrue(result.success)
            val elapsed = result.value as? Long
            assertTrue(elapsed != null && elapsed >= 0, "expected elapsed millis, got ${result.value}")
        }
    }

    @Test
    fun `waitForFunction fails instead of returning null when the condition never becomes true`() {
        runBlocking {
            // The driver's waitFor* helpers return null on timeout; it used to be
            // reported as a successful wait.
            val driver = Mockito.mock(WebDriver::class.java)

            val result = executor.callFunctionOn(
                ToolCall(
                    "tab", "waitForFunction",
                    mutableMapOf<String, Any?>("pageFunction" to "false", "timeoutMillis" to 1_000L)
                ),
                driver
            )

            assertFalse(result.success, "a condition that never became true must fail the wait")
            val cause = result.exception?.cause
            assertTrue(cause is TimeoutException, "expected a TimeoutException, got $cause")
            assertTrue(cause?.message.orEmpty().contains("never became true"), cause?.message.orEmpty())
        }
    }

    @Test
    fun `waitForPage fails instead of returning null when the URL never matches`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)

            val result = executor.callFunctionOn(
                ToolCall(
                    "tab", "waitForPage",
                    mutableMapOf<String, Any?>("url" to "**/never-matches-this", "timeoutMillis" to 1_000L)
                ),
                driver
            )

            assertFalse(result.success, "a URL that never matched must fail the wait")
            val cause = result.exception?.cause
            assertTrue(cause is TimeoutException, "expected a TimeoutException, got $cause")
            val message = cause?.message.orEmpty()
            assertTrue(message.contains("never-matches-this"), message)
        }
    }

    // ── `is *` assertions and `get box` answer with stable shapes ──

    @Test
    fun `isEnabled reports false for a selector that resolves to nothing`() {
        runBlocking {
            // An unresolvable locator makes evaluateValue return null; isVisible
            // and isChecked answer false for the same selector, so isEnabled must
            // not be the one command that answers null.
            val driver = Mockito.mock(WebDriver::class.java)

            val result = executor.callFunctionOn(
                ToolCall("tab", "isEnabled", mutableMapOf<String, Any?>("selector" to "#missing")),
                driver
            )

            assertTrue(result.success)
            assertEquals(false, result.value)
        }
    }

    @Test
    fun `get box returns a plain object instead of the driver RectD wrapper`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)
            `when`(driver.boundingBox("#scroll-target"))
                .thenReturn(RectD(24.0, 2159.0, 1857.0, 24.0))

            val result = executor.callFunctionOn(
                ToolCall("tab", "boundingBox", mutableMapOf<String, Any?>("selector" to "#scroll-target")),
                driver
            )

            // A RectD reaches the MCP client as {type, description}; the
            // documented contract is {x, y, width, height, boxSpace}.
            assertEquals(
                mapOf(
                    "x" to 24.0,
                    "y" to 2159.0,
                    "width" to 1857.0,
                    "height" to 24.0,
                    "boxSpace" to "viewport",
                ),
                result.value
            )
        }
    }

    @Test
    fun `get box stays null when the element does not exist`() {
        runBlocking {
            val driver = Mockito.mock(WebDriver::class.java)

            val result = executor.callFunctionOn(
                ToolCall("tab", "boundingBox", mutableMapOf<String, Any?>("selector" to "#missing")),
                driver
            )

            assertTrue(result.success)
            assertEquals(null, result.value)
        }
    }

    // ── a scoped selector miss names the frame the selector actually lives in ──

    /**
     * A mocked [PulsarWebDriver] with no pending dialog.
     *
     * The eval family is dialog-guarded, so the guard reads the driver's dialog
     * handler before the branch under test ever runs.
     */
    private fun mockPulsarDriverWithoutDialog(): PulsarWebDriver {
        val driver = Mockito.mock(PulsarWebDriver::class.java)
        val handler = Mockito.mock(DialogHandler::class.java)
        `when`(driver.dialogHandler).thenReturn(handler)
        `when`(handler.hasPendingDialog()).thenReturn(false)
        return driver
    }

    @Test
    fun `a scoped selector miss names the frame the selector exists in`() {
        runBlocking {
            val scopedExecutor = BrowserTabToolExecutor()
            val driver = mockPulsarDriverWithoutDialog()
            `when`(driver.frameList()).thenReturn(
                listOf(
                    FrameInfo(id = "main", url = "https://example.com/", depth = 0, active = true),
                    FrameInfo(
                        id = "pay-id", name = "payframe", url = "https://example.com/pay",
                        parentId = "main", depth = 1
                    ),
                )
            )
            scopedExecutor.frameProbeFactory = { _ ->
                object : BrowserTabToolExecutor.CrossFrameProbe {
                    override suspend fun queryInFrame(frameId: String, selector: String): Int =
                        if (frameId == "pay-id") 42 else 0
                }
            }

            val result = scopedExecutor.callFunctionOn(
                ToolCall(
                    "tab", "eval",
                    mutableMapOf<String, Any?>(
                        "selector" to "#pay-heading",
                        "functionDeclaration" to "element => element.textContent"
                    )
                ),
                driver
            )

            val message = result.exception?.cause?.message ?: ""
            // Appended, never rewritten: the plain miss is still the first line.
            assertTrue(message.contains("No element matches selector \"#pay-heading\""), message)
            assertTrue(message.contains("matched inside frame \"payframe\""), message)
            assertTrue(message.contains("run `frame payframe` first"), message)
        }
    }

    @Test
    fun `a selector miss keeps the plain message when only the main frame exists`() {
        runBlocking {
            val scopedExecutor = BrowserTabToolExecutor()
            val driver = mockPulsarDriverWithoutDialog()
            `when`(driver.frameList()).thenReturn(
                listOf(FrameInfo(id = "main", url = "https://example.com/", depth = 0, active = true))
            )
            var probed = false
            scopedExecutor.frameProbeFactory = { _ ->
                object : BrowserTabToolExecutor.CrossFrameProbe {
                    override suspend fun queryInFrame(frameId: String, selector: String): Int {
                        probed = true
                        return 1
                    }
                }
            }

            val result = scopedExecutor.callFunctionOn(
                ToolCall(
                    "tab", "eval",
                    mutableMapOf<String, Any?>(
                        "selector" to "#never-in-dom",
                        "functionDeclaration" to "element => element.textContent"
                    )
                ),
                driver
            )

            assertEquals("No element matches selector \"#never-in-dom\".", result.exception?.cause?.message)
            assertFalse(probed, "with only the main frame there is no other scope to point at")
        }
    }

    @Test
    fun `a failing cross-frame lookup never replaces the element-not-found message`() {
        runBlocking {
            val scopedExecutor = BrowserTabToolExecutor()
            val driver = mockPulsarDriverWithoutDialog()
            `when`(driver.frameList()).thenReturn(
                listOf(
                    FrameInfo(id = "main", url = "https://example.com/", depth = 0, active = true),
                    FrameInfo(id = "other", name = "otherframe", parentId = "main", depth = 1),
                )
            )
            scopedExecutor.frameProbeFactory = { _ ->
                object : BrowserTabToolExecutor.CrossFrameProbe {
                    // A cross-origin frame is unreachable; the diagnostic must
                    // swallow that, not fail the call a second time.
                    override suspend fun queryInFrame(frameId: String, selector: String): Int =
                        throw IllegalStateException("frame document is not reachable")
                }
            }

            val result = scopedExecutor.callFunctionOn(
                ToolCall(
                    "tab", "eval",
                    mutableMapOf<String, Any?>(
                        "selector" to "#pay-heading",
                        "functionDeclaration" to "element => element.textContent"
                    )
                ),
                driver
            )

            assertEquals("No element matches selector \"#pay-heading\".", result.exception?.cause?.message)
        }
    }

    // ------------------------------------------------------------------
    // ariaSnapshot --selector: the selector must reach the page as a real
    // JavaScript string literal, and a failed query must not read as "no match".
    // ------------------------------------------------------------------

    @Test
    @DisplayName("ariaSnapshot quotes and escapes the CSS selector it evaluates")
    fun ariaSnapshotQuotesAndEscapesSelector() = runBlocking {
        val driver = Mockito.mock(WebDriver::class.java)
        val selector = "div[data-x='a b']"
        `when`(
            driver.ariaSnapshot(
                AriaSnapshotOptions(
                    interactive = false,
                    urls = false,
                    compact = true,
                    maxDepth = -1,
                    selector = selector,
                    viewports = null,
                    boxes = true,
                    maxNodes = -1,
                )
            )
        ).thenReturn("- generic [ref=e1]")
        val captured = mutableListOf<String>()
        `when`(driver.evaluateValue(Mockito.anyString())).thenAnswer { invocation ->
            captured += invocation.getArgument<String>(0)
            true
        }

        val result = executor.callFunctionOn(
            ToolCall("tab", "ariaSnapshot", mutableMapOf<String, Any?>("selector" to selector)),
            driver
        )

        assertTrue(result.success, "the probe must not fail for a valid selector: ${result.exception}")
        assertEquals(1, captured.size)
        // The escaped selector has to be INSIDE quotes: without them the generated
        // script was a syntax error for every selector, so `snapshot --selector`
        // could never work.
        assertEquals("!!document.querySelector('div[data-x=\\'a b\\']')", captured[0])
    }

    @Test
    @DisplayName("ariaSnapshot reports a selector that matched nothing as a target miss")
    fun ariaSnapshotReportsNoMatchAsTargetMiss() = runBlocking {
        val driver = Mockito.mock(WebDriver::class.java)
        `when`(driver.evaluateValue(Mockito.anyString())).thenReturn(false)

        val result = executor.callFunctionOn(
            ToolCall("tab", "ariaSnapshot", mutableMapOf<String, Any?>("selector" to "#missing")),
            driver
        )

        val message = result.exception?.cause?.message.orEmpty()
        assertTrue(message.contains("no element matches selector"), message)
        assertEquals(
            ToolErrorCode.TARGET_NOT_FOUND,
            ToolErrorMapper.classifyMessage(message),
            "an empty match is a permanent target miss, not a usage error: $message"
        )
    }

    @Test
    @DisplayName("ariaSnapshot surfaces a failed selector query instead of reporting no match")
    fun ariaSnapshotSurfacesFailedQuery() = runBlocking {
        val driver = Mockito.mock(WebDriver::class.java)
        val failure = RuntimeException("SyntaxError: '>>>' is not a valid selector")
        `when`(driver.evaluateValue(Mockito.anyString())).thenThrow(failure)

        val result = executor.callFunctionOn(
            ToolCall("tab", "ariaSnapshot", mutableMapOf<String, Any?>("selector" to ">>>")),
            driver
        )

        val message = result.exception?.cause?.message.orEmpty()
        assertTrue(message.contains("could not be evaluated"), message)
        assertTrue(message.contains(">>>"), "the selector must be named: $message")
        assertTrue(
            message.contains("not a valid selector"),
            "the underlying JavaScript/DOM message must survive: $message",
        )
        assertFalse(
            message.contains("no element matches selector"),
            "a failed query is not an empty match: $message",
        )
    }

    @Test
    @DisplayName("ariaSnapshot refuses to read a non-boolean probe result as no match")
    fun ariaSnapshotRejectsNonBooleanProbeResult() = runBlocking {
        val driver = Mockito.mock(WebDriver::class.java)
        // A driver that answers with something unexpected must not be read as
        // "the selector matched nothing" — that is how a broken probe looked like
        // a legitimate empty result.
        `when`(driver.evaluateValue(Mockito.anyString())).thenReturn(3)

        val result = executor.callFunctionOn(
            ToolCall("tab", "ariaSnapshot", mutableMapOf<String, Any?>("selector" to "#x")),
            driver
        )

        val message = result.exception?.cause?.message.orEmpty()
        assertTrue(message.contains("instead of a boolean"), message)
        assertFalse(message.contains("no element matches selector"), message)
    }

    @Test
    @DisplayName("ariaSnapshot viewportBoxes subtracts both scroll offsets")
    fun ariaSnapshotViewportBoxesSubtractsBothScrollOffsets() = runBlocking {
        val driver = Mockito.mock(WebDriver::class.java)
        `when`(driver.ariaSnapshot(defaultAriaSnapshotOptions))
            .thenReturn("- link [box=500,1200,50,40]")
        `when`(driver.evaluateValue(Mockito.anyString())).thenReturn(listOf(200, 800))

        val result = executor.callFunctionOn(
            ToolCall("tab", "ariaSnapshot", mutableMapOf<String, Any?>("viewportBoxes" to true)),
            driver
        )

        assertTrue(result.success, "viewport conversion must succeed: ${result.exception}")
        assertEquals("- link [box=300,400,50,40]", result.value)
    }

    @Test
    @DisplayName("ariaSnapshot viewportBoxes converts a purely horizontal scroll")
    fun ariaSnapshotViewportBoxesConvertsPurelyHorizontalScroll() = runBlocking {
        val driver = Mockito.mock(WebDriver::class.java)
        `when`(driver.ariaSnapshot(defaultAriaSnapshotOptions))
            .thenReturn("- link [box=500,200,50,40]")
        `when`(driver.evaluateValue(Mockito.anyString())).thenReturn(listOf(150, 0))

        val result = executor.callFunctionOn(
            ToolCall("tab", "ariaSnapshot", mutableMapOf<String, Any?>("viewportBoxes" to true)),
            driver
        )

        assertTrue(result.success, "horizontal conversion must succeed: ${result.exception}")
        assertEquals("- link [box=350,200,50,40]", result.value)
    }

    @Test
    @DisplayName("ariaSnapshot viewportBoxes rejects an unreadable scroll offset")
    fun ariaSnapshotViewportBoxesRejectsUnreadableScrollOffset() = runBlocking {
        val driver = Mockito.mock(WebDriver::class.java)
        `when`(driver.ariaSnapshot(defaultAriaSnapshotOptions))
            .thenReturn("- link [box=500,200,50,40]")
        `when`(driver.evaluateValue(Mockito.anyString())).thenReturn("not an offset pair")

        val result = executor.callFunctionOn(
            ToolCall("tab", "ariaSnapshot", mutableMapOf<String, Any?>("viewportBoxes" to true)),
            driver
        )

        assertFalse(result.success)
        assertTrue(result.exception?.cause?.message.orEmpty().contains("expected [scrollX, scrollY]"))
    }

    @Test
    @DisplayName("ariaSnapshot without a selector never probes the page")
    fun ariaSnapshotWithoutSelectorSkipsProbe() = runBlocking {
        val driver = Mockito.mock(WebDriver::class.java)
        `when`(driver.ariaSnapshot(defaultAriaSnapshotOptions)).thenReturn("- generic [ref=e1]")

        val result = executor.callFunctionOn(
            ToolCall("tab", "ariaSnapshot", mutableMapOf<String, Any?>()),
            driver
        )

        assertTrue(result.success, "unscoped capture must still work: ${result.exception}")
        Mockito.verify(driver, Mockito.never()).evaluateValue(Mockito.anyString())
        Unit
    }

    @Test
    @DisplayName("ariaSnapshot reports a browser without an accessibility tree instead of an empty snapshot")
    fun ariaSnapshotReportsMissingAccessibilityTree() = runBlocking {
        val driver = Mockito.mock(WebDriver::class.java)
        // The shape an engine without AX support answers with: the viewport header, no nodes.
        `when`(driver.ariaSnapshot(defaultAriaSnapshotOptions)).thenReturn(
            "# Viewport State\n# - processingViewport: 0\n# - viewportHeight: 1080px\n#"
        )

        val result = executor.callFunctionOn(
            ToolCall("tab", "ariaSnapshot", mutableMapOf<String, Any?>()),
            driver
        )

        assertFalse(result.success, "an empty tree must not look like a successful capture")
        val message = result.exception?.cause?.message.orEmpty()
        assertTrue(message.contains("no accessibility tree"), message)
        assertTrue(message.contains("CSS selector"), "the error must say how to continue: $message")
    }
}
