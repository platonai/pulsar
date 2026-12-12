package ai.platon.pulsar.rest.session

import ai.platon.pulsar.agentic.tools.ToolErrorCode
import com.sun.net.httpserver.HttpServer
import org.junit.jupiter.api.AfterEach
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertThrows
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.BeforeEach
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test
import java.net.InetSocketAddress

/**
 * Tests for the CDP endpoint verification added to [PulsarSessionManager]
 * (attach --cdp must fail loud instead of silently attaching to nothing).
 */
class CdpEndpointVerificationTest {

    private lateinit var server: HttpServer
    private var port: Int = 0

    @BeforeEach
    fun startServer() {
        server = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
        port = server.address.port
        server.start()
    }

    @AfterEach
    fun stopServer() {
        server.stop(0)
    }

    private fun stubCdpEndpoints(browser: String?, pageTargets: List<Map<String, String>>) {
        server.createContext("/json/version") { exchange ->
            val body = browser?.let {
                """{"Browser":"$it","Protocol-Version":"1.3","webSocketDebuggerUrl":"ws://x/"}"""
            } ?: ""
            exchange.sendResponseHeaders(200, body.toByteArray().size.toLong())
            exchange.responseBody.use { it.write(body.toByteArray()) }
        }
        server.createContext("/json") { exchange ->
            val array = pageTargets.joinToString(",", "[", "]") { t ->
                """{"id":"x","type":"${t["type"]}","title":"${t["title"]}","url":"${t["url"]}"}"""
            }
            exchange.sendResponseHeaders(200, array.toByteArray().size.toLong())
            exchange.responseBody.use { it.write(array.toByteArray()) }
        }
    }

    @Test
    @DisplayName("verifyCdpEndpoint accepts a healthy endpoint with page targets")
    fun verifyCdpEndpointAcceptsHealthyEndpoint() {
        stubCdpEndpoints("Chrome/151.0.0.0", listOf(mapOf("type" to "page", "title" to "t", "url" to "about:blank")))
        val result = PulsarSessionManager.verifyCdpEndpoint("http://127.0.0.1:$port")
        assertTrue(result.reachable)
        assertEquals("Chrome/151.0.0.0", result.browser)
        assertEquals(1, result.pageTargetCount)
    }

    @Test
    @DisplayName("verifyCdpEndpoint counts only page targets, ignoring browser_ui")
    fun verifyCdpEndpointCountsOnlyPageTargets() {
        stubCdpEndpoints(
            "Chrome/151.0.0.0",
            listOf(
                mapOf("type" to "page", "title" to "t", "url" to "about:blank"),
                mapOf("type" to "browser_ui", "title" to "Omnibox", "url" to "chrome://omnibox"),
            )
        )
        val result = PulsarSessionManager.verifyCdpEndpoint("http://127.0.0.1:$port")
        assertEquals(1, result.pageTargetCount)
    }

    @Test
    @DisplayName("verifyCdpEndpoint reports unreachable endpoint as not reachable")
    fun verifyCdpEndpointReportsUnreachable() {
        val deadPort = runCatching { java.net.ServerSocket(0).use { it.localPort } }.getOrNull() ?: return
        val result = PulsarSessionManager.verifyCdpEndpoint("http://127.0.0.1:$deadPort")
        assertFalse(result.reachable)
        assertEquals(0, result.pageTargetCount)
        assertEquals(null, result.versionStatus)
    }

    @Test
    @DisplayName("verifyCdpEndpoint records the /json/version status when the endpoint answers 404")
    fun verifyCdpEndpointRecordsHttpStatus() {
        server.createContext("/json/version") { exchange ->
            exchange.sendResponseHeaders(404, -1)
            exchange.close()
        }
        val result = PulsarSessionManager.verifyCdpEndpoint("http://127.0.0.1:$port")
        assertFalse(result.reachable)
        assertEquals(404, result.versionStatus)
    }

    @Test
    @DisplayName("describeAttachFailure treats HTTP 404 as a non-CDP endpoint, built-in mode only a possibility")
    fun describeAttachFailureExplainsBuiltInRemoteDebugging() {
        server.createContext("/json/version") { exchange ->
            exchange.sendResponseHeaders(404, -1)
            exchange.close()
        }
        val endpoint = "http://127.0.0.1:$port"
        val result = PulsarSessionManager.verifyCdpEndpoint(endpoint)
        val failure = PulsarSessionManager.describeAttachFailure(endpoint, result)
            ?: error("an endpoint without CDP discovery must produce a failure message")

        // The certain fact: something answered HTTP but it is not a CDP endpoint.
        assertTrue(failure.contains("reachable but is not a Chrome DevTools"), failure)
        assertTrue(failure.contains("HTTP 404"), failure)
        // A plain web server returns the same 404 — it must not be claimed to BE Chrome.
        assertTrue(failure.contains("Any non-CDP web server answers the same way"), failure)
        // Built-in remote debugging is offered only as ONE possibility.
        assertTrue(failure.contains("One possibility"), failure)
        assertTrue(failure.contains("chrome://inspect/#remote-debugging"), failure)
        assertTrue(failure.contains("attach --extension"), failure)
    }

    @Test
    @DisplayName("describeAttachFailure translates a raw ConnectException into plain language")
    fun describeAttachFailureHumanizesConnectionRefused() {
        // Simulate the transport failure verifyCdpEndpoint records when nothing
        // is listening — its detail is the raw exception class name.
        val endpoint = "http://127.0.0.1:19999"
        val result = PulsarSessionManager.CdpEndpointVerification(
            reachable = false,
            browser = null,
            pageTargetCount = 0,
            detail = "ConnectException",
            versionStatus = null,
        )
        val failure = PulsarSessionManager.describeAttachFailure(endpoint, result)
            ?: error("an unreachable endpoint must produce a failure message")

        assertTrue(failure.contains("is not reachable"), failure)
        assertTrue(failure.contains("nothing is listening"), failure)
        // The raw Java class name must not leak to the user.
        assertFalse(failure.contains("ConnectException"), failure)
        assertTrue(failure.contains("--remote-debugging-port"), failure)
    }

    @Test
    @DisplayName("verifyCdpEndpoint keeps the browser-level socket the endpoint advertises")
    fun verifyCdpEndpointCapturesTheAdvertisedBrowserSocket() {
        stubCdpEndpoints("Chrome/151.0.0.0", listOf(mapOf("type" to "page", "title" to "t", "url" to "about:blank")))
        val result = PulsarSessionManager.verifyCdpEndpoint("http://127.0.0.1:$port")
        assertEquals("ws://x/", result.browserWebSocketUrl)
    }

    @Test
    @DisplayName("attachEndpointHost keeps the verified host, and only a host-less endpoint falls back to loopback")
    fun attachEndpointHostKeepsTheVerifiedHost() {
        assertEquals(
            "10.1.2.3",
            PulsarSessionManager.attachEndpointHost("http://10.1.2.3:9222", 9222),
        )
        assertEquals(
            "browser-host",
            PulsarSessionManager.attachEndpointHost("https://browser-host:9222", 9222),
        )
        // A page-level socket is a host:port hint for the HTTP discovery path.
        assertEquals(
            "10.1.2.3",
            PulsarSessionManager.attachEndpointHost("ws://10.1.2.3:9222/devtools/page/AB", 9222),
        )
        // Bare port: nothing names a host, so loopback (the wrapper's own default).
        assertEquals("127.0.0.1", PulsarSessionManager.attachEndpointHost("9222", 9222))
    }

    @Test
    @DisplayName("sameCdpHost treats the loopback spellings as one machine, and nothing else")
    fun sameCdpHostEquatesOnlyLoopbackSpellings() {
        assertTrue(PulsarSessionManager.sameCdpHost("localhost", "127.0.0.1"))
        assertTrue(PulsarSessionManager.sameCdpHost("127.0.0.1", "::1"))
        assertTrue(PulsarSessionManager.sameCdpHost("[::1]", "LOCALHOST"))
        assertFalse(
            PulsarSessionManager.sameCdpHost("localhost", "127.0.0.2"),
            "only the loopback spellings are the same machine",
        )
        assertFalse(PulsarSessionManager.sameCdpHost("10.0.0.1", "10.0.0.2"))
    }

    @Test
    @DisplayName("isIpLiteralHost accepts IP literals only, never a name to resolve")
    fun isIpLiteralHostAcceptsOnlyLiterals() {
        assertTrue(PulsarSessionManager.isIpLiteralHost("10.0.0.5"))
        assertTrue(PulsarSessionManager.isIpLiteralHost("127.0.0.1"))
        assertTrue(PulsarSessionManager.isIpLiteralHost("::1"))
        assertTrue(PulsarSessionManager.isIpLiteralHost("[fe80::1]"))
        assertFalse(PulsarSessionManager.isIpLiteralHost("browser-host"))
        assertFalse(PulsarSessionManager.isIpLiteralHost("10.0.0.256"))
        assertFalse(PulsarSessionManager.isIpLiteralHost(null))
        assertTrue(PulsarSessionManager.isLoopbackHost("localhost"))
        assertFalse(PulsarSessionManager.isLoopbackHost("10.0.0.5"))
    }

    @Test
    @DisplayName("describeAttachFailure explains a 500 from a hostname endpoint as the IP-literal rule")
    fun describeAttachFailureExplainsHostnameHostHeaderRejection() {
        // What a remote Chrome answers to `Host: browser-host:9222`: its
        // DNS-rebinding protection refuses a name outright.
        val endpoint = "http://browser-host:9222"
        val failure = PulsarSessionManager.describeAttachFailure(
            endpoint,
            PulsarSessionManager.CdpEndpointVerification(
                reachable = false,
                browser = null,
                pageTargetCount = 0,
                detail = "GET /json/version → HTTP 500",
                versionStatus = 500,
            ),
        ) ?: error("a refused discovery request must produce a failure message")

        assertTrue(failure.contains("HTTP 500"), failure)
        assertTrue(failure.contains("IP literal"), failure)
        assertTrue(failure.contains("--cdp http://<ip>:9222"), failure)
        // It must not claim nothing is listening: something answered.
        assertFalse(failure.contains("Start the target browser with --remote-debugging-port"), failure)
    }

    @Test
    @DisplayName("describeAttachFailure keeps the generic message when an IP endpoint answers 500")
    fun describeAttachFailureKeepsTheGenericMessageForAnIpEndpoint() {
        val endpoint = "http://10.0.0.5:9222"
        val failure = PulsarSessionManager.describeAttachFailure(
            endpoint,
            PulsarSessionManager.CdpEndpointVerification(
                reachable = false,
                browser = null,
                pageTargetCount = 0,
                detail = "GET /json/version → HTTP 500",
                versionStatus = 500,
            ),
        ) ?: error("an unreachable endpoint must produce a failure message")

        assertTrue(failure.contains("is not reachable"), failure)
        assertFalse(failure.contains("IP literal"), "an IP endpoint already satisfies the rule")
    }

    @Test
    @DisplayName("humanizeConnectionFailure keeps unknown causes verbatim")
    fun humanizeConnectionFailureKeepsUnknownCause() {
        assertEquals(
            "SSL handshake failed: certificate expired",
            PulsarSessionManager.humanizeConnectionFailure("SSL handshake failed: certificate expired"),
        )
        assertTrue(
            PulsarSessionManager.humanizeConnectionFailure("Connection refused: /127.0.0.1:1")
                .contains("nothing is listening"),
        )
    }

    @Test
    @DisplayName("describeAttachFailure keeps page-target guidance and adds the extension fallback")
    fun describeAttachFailureGuidesOnPageLessEndpoint() {
        stubCdpEndpoints("Chrome/151.0.0.0", emptyList())
        val endpoint = "http://127.0.0.1:$port"
        val result = PulsarSessionManager.verifyCdpEndpoint(endpoint)
        assertEquals(0, result.pageTargetCount)

        val failure = PulsarSessionManager.describeAttachFailure(endpoint, result)
            ?: error("a page-less endpoint must produce a failure message")
        assertTrue(failure.contains("has no page targets"), failure)
        assertTrue(failure.contains("Open a tab in the target browser"), failure)
        assertTrue(failure.contains("attach --extension"), failure)
    }

    @Test
    @DisplayName("--create-tab turns the page-less refusal into 'proceed and create one'")
    fun describeAttachFailureAllowsPageLessEndpointWhenCreateTabIsGiven() {
        stubCdpEndpoints("Chrome/151.0.0.0", emptyList())
        val endpoint = "http://127.0.0.1:$port"
        val result = PulsarSessionManager.verifyCdpEndpoint(endpoint)
        assertEquals(0, result.pageTargetCount)

        // Without the flag the attach is still refused (the default, and the safe choice for a
        // browser Browser4 does not own).
        assertNotNull(PulsarSessionManager.describeAttachFailure(endpoint, result))
        // With it, the caller explicitly authorized the one visible side effect.
        assertNull(PulsarSessionManager.describeAttachFailure(endpoint, result, createTab = true))
    }

    @Test
    @DisplayName("a first tab is created only for a page-less endpoint, and only when asked")
    fun shouldCreateFirstTabNeedsBothTheFlagAndAnEmptyEndpoint() {
        assertTrue(PulsarSessionManager.shouldCreateFirstTab(createTab = true, observedPageTargets = 0))
        assertFalse(
            PulsarSessionManager.shouldCreateFirstTab(createTab = false, observedPageTargets = 0),
            "without the flag a page-less endpoint stays a loud refusal"
        )
        assertFalse(
            PulsarSessionManager.shouldCreateFirstTab(createTab = true, observedPageTargets = 1),
            "an endpoint that already has a page must not get an extra tab"
        )
        assertFalse(PulsarSessionManager.shouldCreateFirstTab(createTab = false, observedPageTargets = 1))
    }

    @Test
    @DisplayName("describeAttachFailure accepts an endpoint that lists a page target")
    fun describeAttachFailureAcceptsAttachableEndpoint() {
        stubCdpEndpoints(
            "Chrome/151.0.0.0",
            listOf(mapOf("type" to "page", "title" to "t", "url" to "about:blank"))
        )
        val endpoint = "http://127.0.0.1:$port"
        val result = PulsarSessionManager.verifyCdpEndpoint(endpoint)
        assertEquals(200, result.versionStatus)
        assertEquals(null, PulsarSessionManager.describeAttachFailure(endpoint, result))
    }

    @Test
    @DisplayName("verifyCdpEndpoint reports zero page targets when /json is missing")
    fun verifyCdpEndpointReportsZeroPagesWhenJsonMissing() {
        server.createContext("/json/version") { exchange ->
            val body = """{"Browser":"Chrome/151.0.0.0"}"""
            exchange.sendResponseHeaders(200, body.toByteArray().size.toLong())
            exchange.responseBody.use { it.write(body.toByteArray()) }
        }
        val result = PulsarSessionManager.verifyCdpEndpoint("http://127.0.0.1:$port")
        assertTrue(result.reachable)
        assertEquals(0, result.pageTargetCount)
    }

    @Test
    @DisplayName("browserLevelWebSocketUrl accepts browser sockets and leaves page sockets alone")
    fun browserLevelWebSocketUrlClassifiesEndpoints() {
        val browserSocket = "ws://127.0.0.1:9222/devtools/browser/8b91cacf-d8aa-4fa3-8b45-687c7de7af8a"
        assertEquals(browserSocket, PulsarSessionManager.browserLevelWebSocketUrl(browserSocket))
        assertEquals(
            "wss://cloud.example.com/devtools/browser/x",
            PulsarSessionManager.browserLevelWebSocketUrl("  wss://cloud.example.com/devtools/browser/x ")
        )

        // A page socket carries one tab and cannot answer Target.getTargets, so
        // it keeps going through the HTTP-discovery path.
        assertEquals(null, PulsarSessionManager.browserLevelWebSocketUrl("ws://127.0.0.1:9222/devtools/page/ABC"))
        assertEquals(null, PulsarSessionManager.browserLevelWebSocketUrl("http://127.0.0.1:9222"))
        assertEquals(null, PulsarSessionManager.browserLevelWebSocketUrl("127.0.0.1:9222"))
        assertEquals(null, PulsarSessionManager.browserLevelWebSocketUrl(""))

        // A bare root socket is not a Chrome route: the core leaves it alone and only a
        // `compat.patch` provider may claim it (see attach_browser's compat hook).
        assertEquals(null, PulsarSessionManager.browserLevelWebSocketUrl("ws://127.0.0.1:9405/"))
        assertEquals(null, PulsarSessionManager.browserLevelWebSocketUrl("  ws://127.0.0.1:9405 "))
    }

    @Test
    @DisplayName("normalizeCdpEndpoint handles host:port and ws forms")
    fun normalizeCdpEndpointHandlesForms() {
        assertEquals("http://localhost:9222", PulsarSessionManager.normalizeCdpEndpoint("http://localhost:9222", 9222))
        assertEquals("http://127.0.0.1:38653", PulsarSessionManager.normalizeCdpEndpoint("127.0.0.1:38653", 38653))
        assertEquals(
            "http://localhost:9222",
            PulsarSessionManager.normalizeCdpEndpoint("ws://localhost:9222/devtools/browser/x", 9222)
        )
        assertEquals("http://example.com:9222", PulsarSessionManager.normalizeCdpEndpoint("http://example.com", 9222))
    }

    @Test
    @DisplayName("normalizeCdpEndpoint keeps a wss endpoint on TLS instead of probing http://wss://")
    fun normalizeCdpEndpointKeepsWssOnTls() {
        // `wss://` used to fall into the generic branch, producing the host
        // "wss" ("http://wss://…"): a discovery probe that could only time out.
        assertEquals(
            "https://browser.cloud.example.com:9443",
            PulsarSessionManager.normalizeCdpEndpoint(
                "wss://browser.cloud.example.com:9443/browser-run?token=abc",
                9443
            )
        )
        assertEquals(
            "https://cloud.example.com:443",
            PulsarSessionManager.normalizeCdpEndpoint("wss://cloud.example.com", 443)
        )
    }

    @Test
    @DisplayName("cdpFormat decides whether an opaque WebSocket is driven or reduced to host:port")
    fun cdpFormatClassifiesOpaqueWebSockets() {
        val opaque = "wss://provider.example.com/browser-run?token=abc"

        // The path heuristic cannot know this is a browser-level socket.
        assertEquals(null, PulsarSessionManager.browserLevelWebSocketUrl(opaque))
        // An explicit `browser` decision drives it verbatim, query included.
        assertEquals(opaque, PulsarSessionManager.browserLevelWebSocketUrl(opaque, "browser"))
        // A `page` decision keeps even Chrome's own browser route on HTTP discovery.
        assertEquals(
            null,
            PulsarSessionManager.browserLevelWebSocketUrl(
                "ws://127.0.0.1:9222/devtools/browser/x",
                "page"
            )
        )
        // `auto` and its spellings keep the path heuristic.
        assertEquals(
            "ws://127.0.0.1:9222/devtools/browser/x",
            PulsarSessionManager.browserLevelWebSocketUrl(
                "ws://127.0.0.1:9222/devtools/browser/x",
                " AUTO "
            )
        )
        // A non-WebSocket endpoint has nothing to classify, whatever was asked.
        assertEquals(null, PulsarSessionManager.browserLevelWebSocketUrl("http://127.0.0.1:9222", "browser"))
    }

    @Test
    @DisplayName("normalizeCdpFormat refuses an unknown word instead of guessing auto")
    fun normalizeCdpFormatRefusesUnknownWords() {
        assertEquals("auto", PulsarSessionManager.normalizeCdpFormat(null))
        assertEquals("auto", PulsarSessionManager.normalizeCdpFormat("  "))
        assertEquals("browser", PulsarSessionManager.normalizeCdpFormat(" Browser "))
        assertEquals("page", PulsarSessionManager.normalizeCdpFormat("PAGE"))

        val error = assertThrows(IllegalArgumentException::class.java) {
            PulsarSessionManager.normalizeCdpFormat("socket")
        }
        assertTrue(
            error.message.orEmpty().contains("cdpFormat"),
            "the error must name the argument: ${error.message}"
        )
    }

    @Test
    @DisplayName("webSocketPort reads the URL port and falls back to the TLS default")
    fun webSocketPortReadsTheUrl() {
        assertEquals(9222, PulsarSessionManager.webSocketPort("ws://127.0.0.1:9222/devtools/browser/x"))
        assertEquals(9443, PulsarSessionManager.webSocketPort("wss://provider.example.com:9443/run?token=a"))
        assertEquals(443, PulsarSessionManager.webSocketPort("wss://provider.example.com/browser-run"))
        assertEquals(80, PulsarSessionManager.webSocketPort("ws://provider.example.com/browser-run"))
    }

    @Test
    @DisplayName("opaqueBrowserSocketHint names the flag only for a path-classified WebSocket")
    fun opaqueBrowserSocketHintOnlyForPathClassifiedWebSockets() {
        val opaque = "wss://provider.example.com/browser-run?token=abc"
        val hint = PulsarSessionManager.opaqueBrowserSocketHint(opaque)
        assertNotNull(hint, "an opaque ws URL classified by path needs the hint")
        assertTrue(hint!!.contains("--cdp-format browser"), "got: $hint")

        // Chrome's route is classified correctly; an explicit decision needs no hint.
        assertEquals(
            null,
            PulsarSessionManager.opaqueBrowserSocketHint("ws://127.0.0.1:9222/devtools/browser/x")
        )
        assertEquals(null, PulsarSessionManager.opaqueBrowserSocketHint(opaque, "browser"))
        assertEquals(null, PulsarSessionManager.opaqueBrowserSocketHint(opaque, "page"))
        assertEquals(null, PulsarSessionManager.opaqueBrowserSocketHint("http://127.0.0.1:9222"))
        assertEquals(null, PulsarSessionManager.opaqueBrowserSocketHint(null))
    }

    @Test
    @DisplayName("verifyCdpEndpoint reports the page target addresses it observed")
    fun verifyCdpEndpointReportsObservedPageTargets() {
        stubCdpEndpoints(
            "Chrome/151.0.0.0",
            listOf(
                mapOf("type" to "page", "title" to "Example", "url" to "https://example.com/after-redirect"),
                mapOf("type" to "browser_ui", "title" to "Omnibox", "url" to "chrome://omnibox"),
            )
        )
        val result = PulsarSessionManager.verifyCdpEndpoint("http://127.0.0.1:$port")

        assertEquals(listOf("https://example.com/after-redirect"), result.pageTargetUrls)
        assertEquals(1, result.pageTargetCount)
    }

    @Test
    @DisplayName("attachFailureCode names the observed endpoint condition, never a retryable CDP error")
    fun attachFailureCodeNamesObservedCondition() {
        // Nothing listening: the transport failed and no HTTP status was seen.
        assertEquals(
            ToolErrorCode.ENDPOINT_UNREACHABLE,
            PulsarSessionManager.attachFailureCode(
                PulsarSessionManager.CdpEndpointVerification(
                    reachable = false, browser = null, pageTargetCount = 0, detail = "ConnectException"
                )
            )
        )
        // Something answered HTTP, but not on the CDP discovery path.
        assertEquals(
            ToolErrorCode.ENDPOINT_NOT_CDP,
            PulsarSessionManager.attachFailureCode(
                PulsarSessionManager.CdpEndpointVerification(
                    reachable = false, browser = null, pageTargetCount = 0,
                    detail = "GET /json/version → HTTP 404", versionStatus = 404,
                )
            )
        )
        // A live browser with nothing to drive.
        assertEquals(
            ToolErrorCode.ENDPOINT_NO_PAGE_TARGETS,
            PulsarSessionManager.attachFailureCode(
                PulsarSessionManager.CdpEndpointVerification(
                    reachable = true, browser = "Chrome/151.0.0.0", pageTargetCount = 0,
                    detail = "browser=Chrome/151.0.0.0 pages=0", versionStatus = 200,
                )
            )
        )
        // All three are permanent: retrying the identical attach cannot help.
        assertFalse(ToolErrorCode.ENDPOINT_UNREACHABLE.retryable)
        assertFalse(ToolErrorCode.ENDPOINT_NOT_CDP.retryable)
        assertFalse(ToolErrorCode.ENDPOINT_NO_PAGE_TARGETS.retryable)
    }

    @Test
    @DisplayName("findForeignBrowserOwner names the session that already drives the port")
    fun findForeignBrowserOwnerFindsTheOtherSession() {
        val bindings = listOf("managed" to 41698, "other" to 35616)

        assertEquals(
            "managed",
            PulsarSessionManager.findForeignBrowserOwner(41698, bindings, excludeSessionId = "ch")
        )
        // Re-attaching the SAME session to its own browser is not a conflict.
        assertEquals(
            null,
            PulsarSessionManager.findForeignBrowserOwner(41698, bindings, excludeSessionId = "managed")
        )
        // An endpoint no live session drives is not a conflict either.
        assertEquals(
            null,
            PulsarSessionManager.findForeignBrowserOwner(19999, bindings, excludeSessionId = "ch")
        )
        // Port 0 (extension attach / WebSocket without a port) never matches.
        assertEquals(null, PulsarSessionManager.findForeignBrowserOwner(0, listOf("x" to 0), "ch"))
    }
}
