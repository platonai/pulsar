package ai.platon.pulsar.memory

import ai.platon.pulsar.agentic.memory.*

import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

@DisplayName("Sanitizer")
class SanitizerTest {

    @Test
    @DisplayName("masks sensitive key values")
    fun testSensitiveKeys() {
        assertEquals("****", Sanitizer.sanitizeKeyValue("password", "hunter2"))
        assertEquals("****", Sanitizer.sanitizeKeyValue("apiKey", "sk-123"))
        assertEquals("****", Sanitizer.sanitizeKeyValue("AUTH_TOKEN", "abc"))
        assertEquals("keep", Sanitizer.sanitizeKeyValue("text", "keep"))
        assertEquals("keep", Sanitizer.sanitizeKeyValue("value", "keep"))
    }

    @Test
    @DisplayName("sanitizes nested JSON arguments")
    fun testSanitizeArgsJson() {
        val json = """{"url":"https://x.com","password":"hunter2","nested":{"token":"t","name":"n"},"list":[{"cookie":"c"}]}"""
        val out = Sanitizer.sanitizeArgsJson(json, maxLen = 10_000)
        assertFalse(out.contains("hunter2"))
        assertFalse(out.contains("\"t\""))
        assertFalse(out.contains("\"c\""))
        assertTrue(out.contains("https://x.com"))
        assertTrue(out.contains("nested"))
        assertTrue(out.contains("****"))
    }

    @Test
    @DisplayName("falls back to regex masking on unparseable input")
    fun testSanitizeArgsJsonFallback() {
        val json = """{"password":"secret-value","x":broken"""
        val out = Sanitizer.sanitizeArgsJson(json)
        assertFalse(out.contains("secret-value"))
    }

    @Test
    @DisplayName("brief compacts whitespace and truncates")
    fun testBrief() {
        val long = "  a    b  " + "c".repeat(500)
        val brief = Sanitizer.brief(long, 100)
        assertEquals(100, brief.length)
        assertFalse(brief.contains("  "))
    }

    @Test
    @DisplayName("extracts the first URL")
    fun testExtractUrl() {
        assertEquals("https://example.com/dp/1", Sanitizer.extractUrl("go to https://example.com/dp/1 now"))
        assertEquals("http://a.b/c", Sanitizer.extractUrl("see http://a.b/c."))
        assertEquals(null, Sanitizer.extractUrl("no url here"))
        assertEquals(null, Sanitizer.extractUrl(null))
    }

    @Test
    @DisplayName("extractUrl terminates at CJK characters and CJK punctuation")
    fun testExtractUrlCjkBoundary() {
        // 中文逗号后跟文字 —— bug 根因场景
        assertEquals("https://www.saucedemo.com", Sanitizer.extractUrl("打开 https://www.saucedemo.com，用 standard_user 登录"))
        // 中文句号结尾
        assertEquals("https://example.com", Sanitizer.extractUrl("访问 https://example.com。然后…"))
        // 中文感叹号
        assertEquals("https://example.org", Sanitizer.extractUrl("去 https://example.org！"))
        // 纯中文紧跟（无标点）
        assertEquals("https://cn.example.com", Sanitizer.extractUrl("打开 https://cn.example.com然后点按钮"))
        // 日语假名
        assertEquals("https://example.jp", Sanitizer.extractUrl("https://example.jpを開く"))
        // 韩语
        assertEquals("https://example.kr", Sanitizer.extractUrl("https://example.kr로 이동"))
        // 已经正确的 URL 不受影响
        assertEquals("https://example.com/path?q=1", Sanitizer.extractUrl("https://example.com/path?q=1"))
    }

    @Test
    @DisplayName("extractUrl preserves all URL-legal characters (no over-matching)")
    fun testExtractUrlPreservesLegalUrlChars() {
        // RFC 3986 unreserved + sub-delims + ":" + "@" + "/" + "?" + "#" + "[" + "]"
        // —— 这些字符都应该被完整保留

        // 1. 路径 + query + hash 组合
        assertEquals(
            "https://example.com/a/b/c?x=1&y=2#section",
            Sanitizer.extractUrl("visit https://example.com/a/b/c?x=1&y=2#section now")
        )

        // 2. 路径中的下划线、波浪线、百分号编码
        assertEquals(
            "https://example.com/path_with_underscore/~user/file%20name",
            Sanitizer.extractUrl("https://example.com/path_with_underscore/~user/file%20name end")
        )

        // 3. query 中的 &、=、+、.
        assertEquals(
            "https://api.example.com/search?q=a+b&filter=tag1.tag2&sort.desc",
            Sanitizer.extractUrl("https://api.example.com/search?q=a+b&filter=tag1.tag2&sort.desc")
        )

        // 4. userinfo (合法但罕见)
        assertEquals(
            "https://user:pass@example.com/secret",
            Sanitizer.extractUrl("https://user:pass@example.com/secret")
        )

        // 5. 端口号
        assertEquals(
            "https://localhost:8080/app?v=1",
            Sanitizer.extractUrl("https://localhost:8080/app?v=1 done")
        )

        // 6. 短横线在 hostname 和 path
        assertEquals(
            "https://my-long-domain.co.uk/path-segment",
            Sanitizer.extractUrl("https://my-long-domain.co.uk/path-segment")
        )

        // 7. 方括号 (IPv6 literal host) —— 罕见但合法
        assertEquals(
            "http://[::1]:8080/test",
            Sanitizer.extractUrl("http://[::1]:8080/test ok")
        )

        // 8. 子分隔符在 query
        assertEquals(
            "https://example.com/?k=a;b,c&d=e!f",
            Sanitizer.extractUrl("https://example.com/?k=a;b,c&d=e!f")
        )

        // 9. 点号在 hostname 和 path
        assertEquals(
            "https://a.b.c.example.com/v1.2.3/",
            Sanitizer.extractUrl("https://a.b.c.example.com/v1.2.3/")
        )

        // 10. 协议相对 URL 不匹配 (需要 scheme)
        assertEquals(null, Sanitizer.extractUrl("//example.com/path"))

        // 11. ftp 等非 http(s) 不匹配
        assertEquals(null, Sanitizer.extractUrl("ftp://example.com/"))
    }

    @Test
    @DisplayName("extractUrl trimEnd only strips trailing punctuation, never internal")
    fun testExtractUrlTrimEndSafety() {
        // 路径内的问号/冒号/引号等不应被 trimEnd 移除
        // trimEnd 只作用于匹配结果的末尾

        // query string 以 = 结尾是合法的
        assertEquals("https://example.com?q=", Sanitizer.extractUrl("https://example.com?q="))

        // 但末尾 . , ) ] 会被剥离
        assertEquals("https://example.com", Sanitizer.extractUrl("(https://example.com)"))
        assertEquals("https://example.com", Sanitizer.extractUrl("https://example.com."))
        assertEquals("https://example.com", Sanitizer.extractUrl("https://example.com,"))

        // 路径末尾的标点也会被剥离 —— 这在自然语言中是正确行为
        assertEquals("https://example.com/page", Sanitizer.extractUrl("See https://example.com/page, it's great"))
    }

    @Test
    @DisplayName("extractDomain handles edge cases safely")
    fun testExtractDomainEdgeCases() {
        // IPv6 literal host — 带端口
        assertEquals("::1:8080", AgentProfile.extractDomain("http://[::1]:8080/test"))
        // IPv6 literal — 不带端口
        assertEquals("::1", AgentProfile.extractDomain("http://[::1]/test"))
        // 完整 IPv6 地址 + 端口
        assertEquals("fe80::1:8080", AgentProfile.extractDomain("http://[fe80::1]:8080/app"))
        // localhost with port
        assertEquals("localhost:8080", AgentProfile.extractDomain("http://localhost:8080/path"))
        // IPv4 with port
        assertEquals("127.0.0.1:9090", AgentProfile.extractDomain("http://127.0.0.1:9090/api"))
        // punycode (真实的国际化域名会在传输层被转换为 punycode)
        assertEquals("xn--fiqs8s.xn--55qx5d", AgentProfile.extractDomain("https://xn--fiqs8s.xn--55qx5d/"))
        // 空 hostname (不应该发生, 但防御性处理)
        assertEquals(null, AgentProfile.extractDomain("https:///path"))
        // www. 前缀仍然被剥离
        assertEquals("example.com", AgentProfile.extractDomain("https://www.example.com/"))
    }
}
