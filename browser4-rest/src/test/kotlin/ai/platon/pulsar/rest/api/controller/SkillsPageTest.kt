package ai.platon.pulsar.rest.api.controller

import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test

/**
 * Contract tests for the static skills page (`static/skills.html`).
 *
 * Same shape as [ConfigPageTest]: structure in `skills.html`, styles in `skills.css`, the app
 * in `skills.js` — no build step, no framework, no remote asset. These tests guard packaging
 * and the endpoints the page drives, both of which break silently otherwise.
 */
class SkillsPageTest {

    private val html: String by lazy { resource("/static/skills.html") }
    private val css: String by lazy { resource("/static/skills.css") }
    private val js: String by lazy { resource("/static/skills.js") }
    private val page: String by lazy { html + "\n" + css + "\n" + js }

    private fun resource(path: String): String {
        val stream = checkNotNull(javaClass.getResourceAsStream(path)) {
            "$path must be packaged under src/main/resources/static"
        }
        return stream.use { it.readBytes().toString(Charsets.UTF_8) }
    }

    @Test
    @DisplayName("the skills page is a shell plus two same-origin assets")
    fun skillsPageShipsAsShellWithLocalAssets() {
        assertTrue(page.contains("<!DOCTYPE html>"), "must be a standalone document")
        assertTrue(html.contains("lang=\"zh-CN\""), "the page speaks to terminal users in Chinese")
        assertTrue(html.contains("<script src=\"./skills.js\"></script>"), "the script is a sibling file")
        assertTrue(html.contains("<link rel=\"stylesheet\" href=\"./skills.css\">"), "the styles are a sibling file")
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
            html.indexOf("<script src=\"./skills.js\"></script>") < html.indexOf("<body>"),
            "the theme bootstrap loads in the head",
        )
        assertTrue(
            html.contains("script-src 'self'; style-src 'self'"),
            "the page keeps the tightened CSP",
        )
    }

    @Test
    @DisplayName("the skills page drives the skill registry and draft endpoints")
    fun skillsPageUsesTheSkillEndpoints() {
        listOf(
            "'/api/skills'",
            "'/api/skills/install'",
            "'/api/skills/'",
            "'/api/skills/drafts'",
            "'/api/skills/drafts/'",
            "'/reload'",
            "'/promote'",
        ).forEach { endpoint ->
            assertTrue(page.contains(endpoint), "skills page no longer calls $endpoint")
        }
        assertTrue(page.contains("method: 'DELETE'"), "uninstall is a DELETE")
        assertTrue(page.contains("method: 'POST'"), "install, reload and promote are POSTs")
        assertTrue(page.contains("new FormData()"), "an uploaded zip travels as multipart form data")
        assertTrue(page.contains("form.append('path'"), "a server-side path travels as a form field")
    }

    @Test
    @DisplayName("the page exposes a list per kind, a search, tabs, and both dialogs")
    fun skillsPageExposesTheManagementControls() {
        listOf(
            "skillGrid",        // registered skills
            "skillEmpty",
            "draftGrid",        // auto-generated drafts
            "draftEmpty",
            "searchInput",      // filter both lists
            "tabAll", "tabRegistered", "tabDrafts",
            "installOpenBtn",
            "installDialog", "installPath", "installFile", "installOverwrite", "installSubmit",
            "detailDialog", "detailTitle", "detailMeta", "detailBody", "detailActions",
            "confirmDialog",
        ).forEach { id ->
            assertTrue(page.contains("id=\"$id\""), "missing control #$id")
        }
        // The auto-generated drafts are the point of the page, so the section says where they
        // come from and what promotion does with them.
        assertTrue(page.contains("自动生成的技能草稿"), "the drafts section is named in the visible text")
        assertTrue(page.contains("提升为正式技能") || page.contains("sk.action.promote"), "drafts can be promoted")
        assertTrue(page.contains("draft.registered"), "a promoted draft is flagged in the list")
    }

    @Test
    @DisplayName("both palettes are token blocks and no rule below them names a colour")
    fun skillsPageDeclaresBothPalettesAsTokens() {
        assertTrue(css.contains(":root[data-theme=\"light\"]"), "the light palette is a second token block")
        val rules = css.substringAfter(":root[data-theme=\"light\"]").substringAfter("}")
        assertFalse(Regex("""#[0-9a-fA-F]{3,8}\b""").containsMatchIn(rules), "raw hex outside the token blocks")
        assertFalse(Regex("""rgba?\(""").containsMatchIn(rules), "raw rgba outside the token blocks")
    }

    @Test
    @DisplayName("the agent settings dialog links to the skills page")
    fun agentSettingsLinksToTheSkillsPage() {
        val agentHtml = resource("/static/agent.html")
        val settings = agentHtml.substringAfter("id=\"settingsDialog\"").substringBefore("</dialog>")
        assertTrue(settings.contains("id=\"linkSkills\""), "the settings dialog needs the skills entry")
        assertTrue(settings.contains("href=\"./skills.html\""), "the entry opens skills.html")
    }
}
