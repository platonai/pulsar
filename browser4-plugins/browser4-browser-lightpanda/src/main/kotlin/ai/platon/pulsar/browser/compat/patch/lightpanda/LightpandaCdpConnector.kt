package ai.platon.pulsar.browser.compat.patch.lightpanda

import ai.platon.pulsar.api.BrowserId
import ai.platon.pulsar.api.model.BrowserSettings
import ai.platon.pulsar.chrome.PulsarBrowser
import ai.platon.pulsar.protocol.browser.attach.CdpBrowserConnector
import java.net.URI
import java.net.http.HttpClient
import java.net.http.HttpRequest
import java.net.http.HttpResponse
import java.time.Duration

/**
 * 认领 lightpanda 的根路径 CDP WebSocket（`ws://host:port/`），用于 `attach --cdp`。
 *
 * lightpanda 只在该路径上提供 CDP：`/json/new`、`/devtools/page/...`、
 * `/devtools/browser/...` 全部 404，页面命令必须走 `Target.attachToTarget(flatten)`
 * 的 sessionId。基库的 `PulsarBrowser(browserWebSocketUrl=…)` 会为每个标签页开一条
 * page socket，因此 attach 必须由 [LightpandaChromeService] 接管。
 *
 * 认领要求两条同时成立：
 *
 * 1. [supports] 的结构判断：端点是**裸根** socket（带 `/devtools/...` 路径的本就是
 *    Chromium socket，走默认链路）；
 * 2. [verify] 的身份判断：端点自报是 lightpanda。
 *
 * 第二条是必须的：Chromium 的 URL 形态与 lightpanda 的根 socket 无法区分，只看形状会把
 * Chrome 的端点交给本 patch 驱动。标准浏览器必须是「没有任何 compat patch 认领」的状态。
 *
 * 注意身份只能从 HTTP 侧读：lightpanda 故意让 WebSocket 里的 `Browser.getVersion`
 * 伪装成 `Chrome/124.0.6367.29`（反爬），只有 `/json/version` 诚实自报
 * `{"Browser": "Lightpanda/1.0", "Lightpanda-Version": …}`。
 */
class LightpandaCdpConnector(
    /**
     * 端点身份探测：是 lightpanda 返回 true。可注入，使分类逻辑无需真机即可测试。
     */
    private val probe: (String) -> Boolean = ::claimsLightpandaEndpoint,
) : CdpBrowserConnector {
    override val id: String = "lightpanda"

    override fun supports(browserWebSocketUrl: String): Boolean = isRootSocket(browserWebSocketUrl)

    override fun verify(browserWebSocketUrl: String): Boolean = probe(browserWebSocketUrl)

    override fun connect(
        browserWebSocketUrl: String,
        browserId: BrowserId?,
        settings: BrowserSettings,
    ): PulsarBrowser {
        val uri = URI(browserWebSocketUrl.trim())
        val port = when {
            uri.port > 0 -> uri.port
            uri.scheme == "wss" -> 443
            else -> 80
        }
        val chrome = LightpandaChromeService(uri.host, port, browserWebSocketUrl.trim())
        return PulsarBrowser(
            id = browserId ?: BrowserId.external("lightpanda-attach"),
            chrome = chrome,
            settings = settings,
            launcher = null,
        )
    }

    /** `ws(s)://host[:port]` 且路径为空或 `/`，这才是 lightpanda 的 CDP 入口。 */
    private fun isRootSocket(url: String): Boolean {
        val uri = runCatching { URI(url.trim()) }.getOrNull() ?: return false
        if (uri.scheme != "ws" && uri.scheme != "wss") return false
        if (uri.host.isNullOrBlank()) return false
        val path = uri.path ?: return true
        return path.isEmpty() || path == "/"
    }
}

/**
 * [url] 是否自报为 lightpanda：读同源的 `/json/version`，`Browser` 字段含 `lightpanda`。
 *
 * 只用 HTTP 读，不发 CDP 命令 —— WebSocket 侧的 `Browser.getVersion` 是伪装成 Chrome 的，
 * 读它必然把 lightpanda 认成 Chromium。端点不可达、非 200 或没有该标记时返回 false，
 * 于是 Chromium 端点（`"Browser": "Chrome/…"`）永远不被本 patch 认领。
 */
internal fun claimsLightpandaEndpoint(socketUrl: String, timeoutMillis: Long = 2_000): Boolean {
    val uri = runCatching { URI(socketUrl.trim()) }.getOrNull() ?: return false
    val host = uri.host?.takeIf { it.isNotBlank() } ?: return false
    val httpScheme = if (uri.scheme == "wss") "https" else "http"
    val port = when {
        uri.port > 0 -> uri.port
        uri.scheme == "wss" -> 443
        else -> 80
    }

    return runCatching {
        val timeout = Duration.ofMillis(timeoutMillis)
        val request = HttpRequest.newBuilder(URI("$httpScheme://$host:$port/json/version"))
            .timeout(timeout)
            .GET()
            .build()
        val response = HttpClient.newBuilder()
            .connectTimeout(timeout)
            .build()
            .send(request, HttpResponse.BodyHandlers.ofString())
        response.statusCode() == 200 && response.body().contains("lightpanda", ignoreCase = true)
    }.getOrDefault(false)
}
