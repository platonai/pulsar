package ai.platon.pulsar.rest.api.controller

import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test

/**
 * Contract tests for the static system configuration page (`static/config.html`).
 *
 * Same shape as [AgentConsolePageTest]: the page ships as three plain files — structure in
 * `config.html`, styles in `config.css`, the app in `config.js` — with no build step, no
 * framework and no remote asset. The tests guard packaging and the endpoints the page drives.
 */
class ConfigPageTest {

    private val html: String by lazy { resource("/static/config.html") }
    private val css: String by lazy { resource("/static/config.css") }
    private val js: String by lazy { resource("/static/config.js") }
    private val page: String by lazy { html + "\n" + css + "\n" + js }

    private fun resource(path: String): String {
        val stream = checkNotNull(javaClass.getResourceAsStream(path)) {
            "$path must be packaged under src/main/resources/static"
        }
        return stream.use { it.readBytes().toString(Charsets.UTF_8) }
    }

    @Test
    @DisplayName("the config page is a shell plus two same-origin assets")
    fun configPageShipsAsShellWithLocalAssets() {
        assertTrue(page.contains("<!DOCTYPE html>"), "must be a standalone document")
        assertTrue(html.contains("<script src=\"./config.js\"></script>"), "the script is a sibling file")
        assertTrue(html.contains("<link rel=\"stylesheet\" href=\"./config.css\">"), "the styles are a sibling file")
        assertFalse(html.contains("<style>"), "no inline stylesheet may come back into the shell")
        assertFalse(
            Regex("""<script(?![^>]*\bsrc=)[^>]*>[\s\S]*?\S[\s\S]*?</script>""").containsMatchIn(html),
            "no inline script may come back into the shell",
        )
        assertFalse(page.contains("@import"), "no imported CSS")
        assertFalse(
            Regex("""(?:src|href)\s*=\s*["'](?:https?:)?//""").containsMatchIn(html),
            "both assets are same-origin siblings",
        )
        // The theme bootstrap must run from <head> before the first paint.
        assertTrue(
            html.indexOf("<script src=\"./config.js\"></script>") < html.indexOf("<body>"),
            "the theme bootstrap loads in the head",
        )
        assertTrue(
            html.contains("script-src 'self'; style-src 'self'"),
            "the page keeps the tightened CSP",
        )
    }

    @Test
    @DisplayName("the config page drives the runtime config endpoints")
    fun configPageUsesTheConfigEndpoints() {
        listOf("/api/config", "/api/system/health", "/api/system/build", "/api/system/config").forEach { endpoint ->
            assertTrue(page.contains(endpoint), "config page no longer calls $endpoint")
        }
        assertTrue(page.contains("method: 'PUT'"), "a value is saved as a PUT override")
        assertTrue(page.contains("method: 'DELETE'"), "an override is cleared with DELETE")
        assertTrue(page.contains("?value="), "the override value travels as a query parameter")
        assertTrue(html.contains("id=\"readonlyKeys\""), "the read-only configuration area is part of the shell")
    }

    @Test
    @DisplayName("both palettes are token blocks and no rule below them names a colour")
    fun configPageDeclaresBothPalettesAsTokens() {
        assertTrue(css.contains(":root[data-theme=\"light\"]"), "the light palette is a second token block")
        val rules = css.substringAfter(":root[data-theme=\"light\"]").substringAfter("}")
        assertFalse(Regex("""#[0-9a-fA-F]{3,8}\b""").containsMatchIn(rules), "raw hex outside the token blocks")
        assertFalse(Regex("""rgba?\(""").containsMatchIn(rules), "raw rgba outside the token blocks")
    }

    @Test
    @DisplayName("keys are grouped by area, with a dedicated skill group")
    fun configPageGroupsKeysByArea() {
        assertTrue(js.contains("function groupKeys("), "one helper groups the keys")
        assertTrue(js.contains("function groupOf("), "the group is resolved per key")
        assertTrue(js.contains("item.group"), "the backend-reported group wins over the key prefix")
        assertTrue(js.contains("dataset.group = group"), "each rendered section carries its group")
        assertTrue(js.contains("t('cfg.group.' + group)"), "the group title is localized")
        assertTrue(js.contains("'cfg.group.skill'"), "the skill group has its own title")
        assertTrue(css.contains(".config-group"), "groups are styled as their own sections")
    }

    @Test
    @DisplayName("the agent settings panel links to the config page")
    fun agentSettingsLinksToTheConfigPage() {
        val agentHtml = resource("/static/agent.html")
        val settings = agentHtml.substringAfter("id=\"settingsDialog\"").substringBefore("</dialog>")
        assertTrue(settings.contains("id=\"linkSystemConfig\""), "the settings dialog needs the config entry")
        assertTrue(settings.contains("href=\"./config.html\""), "the entry opens config.html")
    }
}
