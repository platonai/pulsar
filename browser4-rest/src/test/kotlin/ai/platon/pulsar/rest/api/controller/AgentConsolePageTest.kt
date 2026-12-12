package ai.platon.pulsar.rest.api.controller

import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test

/**
 * Contract tests for the static agent console page (`static/agent.html`).
 *
 * The page ships as three plain files — structure in `agent.html`, styles in
 * `agent.css`, the app in `agent.js` — with no build step, no framework and no
 * remote asset, so these tests guard the two things that would silently break
 * it: the resources being dropped from the package, and the app calling an
 * endpoint that no longer exists. They read the resources as Spring Boot serves
 * them, not the source tree, so packaging is covered too.
 *
 * `page` is the three files concatenated: assertions about CSS rules or JS
 * functions keep reading one text, exactly as they did when it was one file.
 */
class AgentConsolePageTest {

    private val html: String by lazy { resource("/static/agent.html") }
    private val css: String by lazy { resource("/static/agent.css") }
    private val js: String by lazy { resource("/static/agent.js") }
    private val page: String by lazy { html + "\n" + css + "\n" + js }

    private fun resource(path: String): String {
        val stream = checkNotNull(javaClass.getResourceAsStream(path)) {
            "$path must be packaged under src/main/resources/static"
        }
        return stream.use { it.readBytes().toString(Charsets.UTF_8) }
    }

    @Test
    @DisplayName("the console page is a shell plus two same-origin assets")
    fun consolePageShipsAsShellWithLocalAssets() {
        assertTrue(page.contains("<!DOCTYPE html>"), "must be a standalone document")
        assertTrue(page.contains("lang=\"zh-CN\""), "the page speaks to terminal users in Chinese")

        // One page, three files: no bundler, no CDN — the siblings are served as they are.
        assertTrue(
            html.contains("<script src=\"./agent.js\"></script>"),
            "the console script lives in a sibling agent.js"
        )
        assertTrue(
            html.contains("<link rel=\"stylesheet\" href=\"./agent.css\">"),
            "the styles live in a sibling agent.css"
        )
        assertFalse(html.contains("<style>"), "no inline stylesheet may come back into the shell")
        assertFalse(
            Regex("""<script(?![^>]*\bsrc=)[^>]*>[\s\S]*?\S[\s\S]*?</script>""").containsMatchIn(html),
            "no inline script may come back into the shell"
        )
        assertFalse(page.contains("@import"), "no imported CSS")
        listOf(html, css, js).forEach { text ->
            assertFalse(
                Regex("""url\(\s*['"]?https?://""").containsMatchIn(text),
                "no remote backgrounds/fonts"
            )
        }
        assertFalse(
            Regex("""(?:src|href)\s*=\s*["'](?:https?:)?//""").containsMatchIn(html),
            "both assets are same-origin siblings"
        )
    }

    @Test
    @DisplayName("the console page drives the documented command endpoints")
    fun consolePageUsesTheCommandEndpoints() {
        listOf(
            "/api/commands/plain?async=true&sessionId=",
            "/events/stream",
            "/events?after=",
            "/input",
            "/cancel",
            "/answer",
            "/result?sessionId=",
            "/stats?sessionId=",
            "/status?sessionId=",
        ).forEach { endpoint ->
            assertTrue(page.contains(endpoint), "agent.html no longer calls $endpoint")
        }
    }

    @Test
    @DisplayName("the console page exposes the controls a terminal user needs")
    fun consolePageExposesTheCoreControls() {
        listOf(
            "taskInput",      // the task text
            "submitBtn",      // start / send
            "followupToggle", // keep it for the next stop instead of mid-run
            "followupLabel",  // the switch spells out which delivery is armed
            "cancelBtn",      // stop
            "steps",          // live step log
            "runPanel",       // the collapsible execution panel
            "runToggle",      // collapse / expand it
            "resultCard",     // the payoff
        ).forEach { id ->
            assertTrue(page.contains("id=\"$id\""), "missing control #$id")
        }
        assertTrue(page.contains("agent run -i"), "the page explains what it mirrors")
        // The mid-run delivery switch is only readable if the page says what the two
        // deliveries do: steer corrects the step in flight, follow-up waits for it to end.
        assertTrue(
            page.contains("纠正当前步骤") && page.contains("等这一步做完再继续"),
            "the follow-up switch must explain both deliveries in visible text"
        )
        // The primary action is an arrow-only button now: the words moved to its accessible
        // name, and the composer's visible hint strip (Ctrl+Enter / 写得越具体…) was removed.
        assertTrue(page.contains("aria-label=\"开始任务\""), "the arrow keeps a readable accessible name")
        assertFalse(page.contains("id=\"tips\""), "the rotating hint strip is gone")
        assertFalse(page.contains("id=\"submitHint\""), "the keyboard hint beside the arrow is gone")
    }

    @Test
    @DisplayName("a system.askUser question is answered in place, and a restored run keeps its card")
    fun consolePageAnswersQuestionInPlace() {
        listOf("question.asked", "question.answered", "question.expired").forEach { type ->
            assertTrue(page.contains(type), "the step stream publishes $type")
        }
        assertTrue(page.contains("function renderQuestion("), "the asked step renders a card")
        assertTrue(
            page.contains("function resolveQuestionCard("),
            "the answered/expired steps must disable the card so a stale answer cannot be sent",
        )
        // The answer rides the command endpoint, carrying the question id: that is what stops a
        // late answer from landing on the next question the agent asks.
        assertTrue(page.contains("answerPath"), "the card posts to /api/commands/{id}/answer")
        assertTrue(page.contains("questionId, text"), "the answer body names the question it targets")
        // Answering must not be wired to the composer: a steer is delivered after the blocking
        // tool returns, which is too late for the question that is waiting.
        assertTrue(page.contains("async (answer) =>"), "the card submits its own answer")
        // Reopening `?task=` replays the steps, so the pending card comes back with them; the
        // status envelope also names it (`pendingQuestion`) for a view attached after the step.
        assertTrue(page.contains("pendingQuestion"), "the status envelope names the pending question")
        // The console can answer with operator input, so it must not be framed by another site.
        assertTrue(html.contains("frame-ancestors 'none'"), "the console page refuses to be framed")
    }

    @Test
    @DisplayName("the settings dialog carries the task model, the reasoning effort and the appearance — nothing else")
    fun consolePageSettingsDialogCarriesOnlyTheThreePicks() {
        val settings = html.substringAfter("id=\"settingsDialog\"").substringBefore("</dialog>")
        listOf("settingsModelSelect", "settingsEffortSelect", "themeSelect").forEach { id ->
            assertTrue(settings.contains("id=\"$id\""), "missing setting #$id")
        }
        // The order is the dialog's own: the model, then how hard it may think, then the look.
        assertTrue(
            settings.indexOf("id=\"settingsModelSelect\"") < settings.indexOf("id=\"settingsEffortSelect\"") &&
                settings.indexOf("id=\"settingsEffortSelect\"") < settings.indexOf("id=\"themeSelect\""),
            "the settings dialog must read model -> reasoning effort -> appearance",
        )
        // Everything the dialog used to carry is reachable without it (the sidebar switches
        // sessions, a served page talks to its own origin, `?task=` reopens a run), so none
        // of it may come back as a form field here.
        listOf(
            "sessionInput", "sessionLabel", "copySessionBtn", "newSessionBtn",
            "backendInput", "saveBackendBtn", "taskIdInput", "loadTaskBtn",
            "intentToggle", "toolToggle", "verboseToggle", "autoScroll",
        ).forEach { id ->
            assertFalse(settings.contains("id=\"$id\""), "the settings dialog must not carry #$id")
        }
        // The unattended-approval note was part of the information this dialog used to
        // spell out; the run panel's own auth hints still point at `agent run -i`.
        assertFalse(page.contains("settings.note_html"), "the approval note left the page")
        assertFalse(settings.contains("class=\"note\""), "the settings dialog keeps no free-form note block")
        // Each remaining pick is still remembered across visits.
        listOf("b4.agent.web.model", "b4.agent.web.effort", "b4.agent.web.theme").forEach { key ->
            assertTrue(page.contains(key), "the choice $key must be remembered across visits")
        }
    }

    @Test
    @DisplayName("the one composer button submits or stops, and a bare Enter never sends")
    fun consolePageUsesOneButtonForSubmitAndStop() {
        assertTrue(page.contains("function syncSubmitButton("), "one place decides the button's state")
        assertTrue(
            page.contains("btn.textContent = stop ? '■' : '↑'"),
            "the button is an up arrow, and the stop mark while a task runs",
        )
        assertTrue(
            page.contains("void cancelTask(); return;"),
            "clicking the stop mark must stop the running task",
        )
        // Enter submits; an IME composition must never submit a half-typed word.
        assertTrue(
            page.contains("if (event.isComposing) return;"),
            "Enter submits, but not while an IME composition is in flight",
        )
        assertTrue(
            page.contains("if (event.key !== 'Enter') return;"),
            "Enter is the submit key (see composer.submit.title)",
        )
    }

    @Test
    @DisplayName("the run body is minimal by default so the result owns the main area")
    fun consolePageDefaultsToMinimalRunView() {
        // The durable preference lives on state so init can respect it and toggling survives
        // across tasks. The body class is what actually hides the run body.
        assertTrue(page.contains("runMinimal: true"), "minimal is the default")
        assertTrue(page.contains("function setRunMinimal("), "one helper owns the state + body class")
        assertTrue(page.contains("document.body.classList.toggle('run-minimal', next)"))
        // The run panel no longer flexes its way to match the result — both sections are in
        // a column but the run asks for auto height, so the result gets the stretch.
        assertTrue(page.contains(".run {") && page.contains("flex: 0 0 auto"), "run asks for no extra height")
        assertTrue(page.contains(".run-body {") && page.contains("max-height: 260px; overflow: hidden"),
            "when opened, the run body is bounded and clips — its own scrollbar would sit beside the log's")
        assertTrue(page.contains(".run-body {") && page.contains("min-height: 120px; overflow: auto"),
            "the step log itself is the one scroller the auto-follow code drives")
        // The only entry point to peek at the process is the run panel header itself; the
        // result hero no longer carries a toggle button (it was removed for visual clarity).
        assertTrue(page.contains("id=\"runToggle\""), "the run panel header toggles minimal on click")
    }

    @Test
    @DisplayName("the sidebar defaults to collapsed — the operator resumes a session by choice")
    fun consolePageDefaultsToCollapsedSidebar() {
        assertTrue(
            page.contains("state.sidebarCollapsed = prefs.collapsed === undefined ? true : !!prefs.collapsed"),
            "first visit lands with the sidebar out of the way",
        )
        // Opening it once writes the preference and we honour whatever the user last picked.
        assertTrue(page.contains("function applySidebarLayout("), "one helper reads the state into the body class")
        assertTrue(page.contains("document.body.classList.toggle('sidebar-collapsed', !!state.sidebarCollapsed)"))
    }

    @Test
    @DisplayName("the docked composer floats bottom-right and can be shrunk")
    fun consolePageFloatsComposerBottomRight() {
        // The dock no longer spans the full bottom — it's a fixed pill in the bottom-right
        // corner so the result panel reads down to the viewport.
        assertTrue(page.contains("body.composer-docked .composer-wrap"), "docked is still the trigger class")
        assertTrue(page.contains("right: 24px"), "floated from the right")
        assertTrue(page.contains("bottom: 24px"), "floated from the bottom")
        assertTrue(page.contains("width: 500px"), "bounded width")
        // The shrink toggle is wired up and persists.
        assertTrue(page.contains("id=\"minComposerBtn\""), "dock carries its own shrink button")
        assertTrue(page.contains("function setComposerMinimized("), "one helper owns the shrink state")
        assertTrue(page.contains("STORE_COMPOSER_MIN"), "the shrink choice is remembered")
        // Idle (centered) state is untouched — only the docked float responds to composer-minimized.
        assertTrue(page.contains("body.composer-docked.composer-minimized"), "minimized state only takes effect docked")
    }

    @Test
    @DisplayName("the top bar tightens once a task runs — the result owns the page")
    fun consolePageSlimsHeaderWhenDocked() {
        // Idle keeps a relaxed header (brand title visible, 16px bottom margin). Once docked,
        // we collapse it to a tight pill so the breathing room goes to the result card.
        assertTrue(page.contains("body.composer-docked header.top { margin-bottom: 4px; gap: 8px; }"))
        assertTrue(page.contains("body.composer-docked header.top h1 { display: none; }"))
        assertTrue(page.contains("body.composer-docked .top-links { display: none; }"))
    }

    @Test
    @DisplayName("the result card is a flat container — evidence sections separate by thin dividers")
    fun consolePageUsesFlatResultLayout() {
        // The hero (title + task line + buttons) is still the first visual anchor; below it
        // evidence sections no longer nest inside their own cards — they stack as flat segments
        // separated only by a top border.
        assertTrue(page.contains(".result {") && page.contains("padding: 0; border: 0; background: transparent"),
            "the result container is no longer a card")
        assertTrue(page.contains(".result-section {") && page.contains("border-top: 1px solid var(--border-soft)"),
            "each evidence section is separated from the one above by a thin line")
        // The answer (the one text the task was for) is visually distinct — green top border.
        assertTrue(page.contains(".result-section.answer-section") && page.contains("border-top: 2px solid var(--green)"),
            "the answer section keeps its visual weight via a green top divider")
    }

    @Test
    @DisplayName("the live view reads intent-first: tool calls are folded by default, one group at a time")
    fun consolePageFoldsToolCallsUnderTheIntent() {
        // The log has one fixed view now — no switches reach it from the settings dialog.
        // The purpose rows are the story and the tool rows ride folded inside them, which
        // is what the shell's permanent `hide-toolcalls` class expresses.
        assertTrue(
            html.contains("id=\"steps\" class=\"steps hide-toolcalls\""),
            "the step log must be intent-first without a runtime switch",
        )
        assertTrue(
            page.contains(".steps.hide-toolcalls .step-tool"),
            "the tool rows are hidden by CSS, not dropped from the log",
        )
        assertFalse(page.contains("&intent=false"), "the intent line is no longer hideable")
        assertFalse(page.contains("hide-intent"), "the intent switch is gone")
        assertTrue(page.contains("model.intent"), "the page must render the model.intent steps")
        assertTrue(
            page.contains(".steps.hide-toolcalls .step-tool.group-open"),
            "one intent's tool calls must be unfoldable while the rest stay folded",
        )
        listOf("openGroup", "closeCurrentGroup", "attachToGroup", "setGroupOpen").forEach { name ->
            assertTrue(page.contains("function $name("), "missing fold helper $name")
        }
        // Tool calls with no intent above them still need a fold of their own.
        assertTrue(page.contains("openPlainGroup("), "orphan tool calls fold under a plain head")
        assertTrue(page.contains(".step-group"), "…and that head is styled as one")
    }

    @Test
    @DisplayName("the task panel is named by the model's title, with the instruction until it arrives")
    fun consolePageShowsTheModelWrittenTitle() {
        assertTrue(page.contains("'task.titled'"), "the title arrives as its own step on the stream")
        assertTrue(page.contains("setTaskTitle(ev.text)"), "…and is rendered into the heading")
        assertTrue(page.contains("id=\"runTitle\""), "the task panel needs a heading to name")
        assertTrue(page.contains("status.title"), "the status envelope names a task attached after the step")
        assertTrue(page.contains("showPendingTitle("), "the instruction stands in until the title exists")
        assertTrue(page.contains("task.title || task.instruction"), "a session's task rows are named the same way")
        // Switching tasks inside one session swaps the result card without touching the live
        // run's naming: the heading must follow the task the result belongs to, otherwise it
        // keeps showing the newest task's title.
        assertTrue(page.contains("function titleStateFor("), "one helper resolves the title of the task in view")
        assertTrue(page.contains("state.resultTaskId = ownerTaskId"), "each rendered result records its own task")
    }

    @Test
    @DisplayName("the result leads with the outcome, the task's title and one answer")
    fun consolePageLeadsWithOutcomeAndAnswer() {
        listOf("resultIcon", "resultBadge", "resultTitle", "resultTaskLine").forEach { id ->
            assertTrue(page.contains("id=\"$id\""), "missing result heading part #$id")
        }
        assertTrue(page.contains("renderResultHeading("), "the heading is rendered as one unit")
        assertTrue(page.contains("is-failed"), "the card wears the outcome")
        assertTrue(page.contains("answer-section"), "the answer is the primary block of the result")
        assertFalse(page.contains("final-answer-fold"), "the answer is no longer a fold beside a second summary")
    }

    @Test
    @DisplayName("every helper the submit path calls is declared at script scope")
    fun consolePageDeclaresTheSubmitHelpersInScriptScope() {
        // `submitTask` runs from a click and from the keyboard, so a helper declared inside
        // another function is `undefined` there. Submitting used to fail with
        // "parseModelPick is not defined" for exactly that reason while the rest of the page worked.
        val keywords = setOf("if", "for", "while", "switch", "catch", "return", "throw", "new", "function", "async")
        val browserGlobals = setOf(
            "String", "Number", "Object", "Array", "Error", "Promise", "Date", "JSON", "Math",
            "fetch", "setTimeout", "clearTimeout", "encodeURIComponent", "parseInt", "RegExp", "URLSearchParams",
        )
        val calls = Regex("""(?<![\w$.])([A-Za-z_$][\w$]*)\s*\(""")
        // Whole-line comments are dropped first: prose such as "… will appear (…)" reads as a call.
        val submitPath = (scriptScopeFunction("submitTask") + "\n" + scriptScopeFunction("startTask"))
            .replace(Regex("""(?m)^[ \t]*//.*$"""), "")

        val called = calls.findAll(submitPath)
            .map { it.groupValues[1] }
            .filter { it !in keywords && it !in browserGlobals }
            .toSortedSet()
        assertTrue("parseModelPick" in called, "the submit path is expected to read the model pick")

        called.forEach { name ->
            assertTrue(
                Regex("""(?m)^  (?:(?:async )?function|class|const|let|var) ${Regex.escape(name)}(?![\w$])""").containsMatchIn(js),
                "$name is called while submitting but not declared at script scope",
            )
        }
    }

    /** The declaration line and body of a script-scope function: up to the next script-scope line. */
    private fun scriptScopeFunction(name: String): String {
        val lines = js.lines()
        val start = lines.indexOfFirst {
            Regex("""^  (?:async )?function ${Regex.escape(name)}\(""").containsMatchIn(it)
        }
        assertTrue(start >= 0, "$name must be declared at script scope (two-space indent)")
        var end = start + 1
        while (end < lines.size && (lines[end].isBlank() || lines[end].startsWith("    "))) end++
        return lines.subList(start, end).joinToString("\n")
    }

    @Test
    @DisplayName("the console page has one composer: no separate steer box, no fixed tutorial steps")
    fun consolePageHasASingleComposer() {
        assertFalse(page.contains("id=\"steerInput\""), "steering must reuse the one composer input")
        assertFalse(page.contains("id=\"steerBox\""), "there must be no second input box")
        assertFalse(page.contains("第 1 步"), "fixed onboarding steps were replaced by the rotating tips")
        assertFalse(page.contains("遇到问题"), "the side help panel is gone")
    }

    @Test
    @DisplayName("the sidebar exposes workspaces, their sessions, and both collapse switches")
    fun consolePageHasTheSessionSidebar() {
        listOf(
            "sidebar",           // the panel itself
            "sessionTree",       // workspace -> session tree
            "sidebarToggle",     // collapse / expand the whole panel
            "sidebarCollapse",   // the in-panel variant of the same action
            "sidebarRefresh",    // re-read the tree
            "sidebarNewSession", // start a new session from the sidebar
            "sidebarEmpty",      // the empty state
        ).forEach { id ->
            assertTrue(page.contains("id=\"$id\""), "missing sidebar control #$id")
        }
        // The panel is fed by the session index endpoints, not by re-deriving tasks client-side.
        assertTrue(page.contains("/api/agent/sessions"), "the sidebar no longer calls the session index")
        assertTrue(page.contains("/context"), "a clicked session restores its context")
        // The two labels an operator must not have to guess.
        assertTrue(page.contains("工作区"), "the sidebar names the workspace grouping")
        assertTrue(page.contains("临时工作区"), "a session without --workspace is a temporary workspace")
        // A row is named by the task the session ran (the model's title, the instruction as
        // fallback), never by the opaque session id alone.
        assertTrue(
            page.contains("function sessionTaskLabel("),
            "the sidebar needs a friendly name for a session",
        )
        assertTrue(
            page.contains("task.title || task.instruction"),
            "the row keeps the model's title with the instruction as fallback",
        )
    }

    @Test
    @DisplayName("the page is a left-right shell: fixed session column, composer in the content column")
    fun consolePageUsesALeftRightShell() {
        // The sidebar is a body-level column (before the content) and the layout collapses by
        // one class on <body>; both are what make the two columns independent.
        val body = html.substringAfter("<body>")
        assertTrue(
            body.indexOf("id=\"sidebar\"") in 0 until body.indexOf("class=\"wrap\""),
            "the sidebar must be a body-level sibling of the content column, not nested in it",
        )
        assertTrue(page.contains("--sidebar-w"), "the content column still offsets by the sidebar width")
        assertTrue(page.contains("body.sidebar-collapsed"), "one class collapses the whole layout")
        // The docked composer is now a floating bottom-right pill, not a full-width bar tied
        // to the content column's left edge. Its DOM still lives in <main> (see below), so
        // it logically belongs to the content — just visually detached.
        assertTrue(page.contains("body.composer-docked .composer-wrap"), "the dock state still has its own body-triggered layout rule")
        assertTrue(page.contains("right: 24px") && page.contains("bottom: 24px"), "the dock anchors bottom-right as a pill, not as a full-width strip")
        // The composer lives inside <main> so the idle mode can center it with the headline.
        val main = html.indexOf("<main class=\"main\">")
        assertTrue(main in 0 until html.indexOf("id=\"composerWrap\""), "the composer must be inside the main column")
        assertTrue(html.indexOf("id=\"composerWrap\"") < html.indexOf("</main>"), "the composer stays in <main>")
    }

    @Test
    @DisplayName("the composer is centered while idle and docks to the bottom once a task runs")
    fun consolePageCentersThenDocksTheComposer() {
        assertTrue(page.contains("id=\"idleHero\""), "the idle page needs its headline above the composer")
        assertTrue(page.contains("composer-docked"), "one body class switches the composer mode")
        assertTrue(
            page.contains("body:not(.composer-docked) .main"),
            "idle centering is expressed in CSS, not by moving nodes",
        )
        assertTrue(
            page.contains("body.composer-docked .composer-wrap"),
            "the docked position is the override of the idle shape",
        )
        // The mode is driven by the two moments that matter: a started task and a restored session.
        assertTrue(page.contains("setComposerDocked(true)"), "starting a task must dock the composer")
        assertTrue(page.contains("setComposerDocked(false)"), "a brand-new session returns to the idle shape")
    }

    @Test
    @DisplayName("the composer's dialog picks the workspace the next tasks run in")
    fun consolePageHasTheWorkspacePicker() {
        listOf(
            "workspaceSelect",       // the dropdown in the composer's control row
            "refreshWorkspacesBtn",  // re-read the workspace list
            "composerSession",       // names the session the next task joins
        ).forEach { id ->
            assertTrue(page.contains("id=\"$id\""), "missing workspace control #$id")
        }
        assertTrue(
            html.indexOf("id=\"composerWrap\"") < html.indexOf("id=\"workspaceSelect\""),
            "the workspace picker belongs to the composer, not to the settings dialog",
        )
        assertTrue(page.contains("b4.agent.web.workspace"), "the choice is remembered across visits")
        assertTrue(page.contains("&workspace="), "the submission carries the chosen workspace")
    }

    @Test
    @DisplayName("the sidebar remembers its own layout without a server round-trip")
    fun consolePagePersistsSidebarState() {
        assertTrue(page.contains("b4.agent.web.sidebar"), "sidebar prefs need their own storage key")
        assertTrue(page.contains("sidebarGroups"), "folded workspaces are remembered per group")
        assertTrue(page.contains("localStorage"), "layout prefs are client-side")
    }

    @Test
    @DisplayName("a workspace with more than five sessions folds the rest behind a toggle")
    fun consolePageFoldsLongSessionLists() {
        // History is never aged out of the sidebar, so a busy workspace can list dozens of
        // sessions; five stay visible and the rest fold, with the choice remembered.
        assertTrue(page.contains("const SIDEBAR_SESSION_LIMIT = 5;"), "five is the fold threshold")
        assertTrue(page.contains("function sessionRowsFor("), "one helper decides how many rows a group shows")
        assertTrue(page.contains("function toggleSessionOverflow("), "the toggle is its own action")
        assertTrue(page.contains("state.sidebarExpanded"), "the expansion is remembered per group")
        assertTrue(page.contains("'sidebar.sessions.more'"), "the fold says how much is hidden")
        assertTrue(page.contains("'sidebar.sessions.less'"), "and how to fold it back")
        assertTrue(
            page.contains("session.sessionId === state.session"),
            "the session being viewed must not hide behind the toggle",
        )
    }

    @Test
    @DisplayName("both palettes are token blocks and no rule below them names a colour")
    fun consolePageDeclaresBothPalettesAsTokens() {
        assertTrue(
            page.contains(":root[data-theme=\"light\"]"),
            "the light palette must be a second token block, not a second stylesheet",
        )
        // Everything after the light block is rules. A hex/rgba literal there would stay dark
        // (or stay light) no matter what the attribute says, so the theme would rot silently.
        val rules = css.substringAfter(":root[data-theme=\"light\"]").substringAfter("}")
        assertFalse(Regex("""#[0-9a-fA-F]{3,8}\b""").containsMatchIn(rules), "raw hex outside the token blocks")
        assertFalse(Regex("""rgba?\(""").containsMatchIn(rules), "raw rgba outside the token blocks")
        assertTrue(page.contains("color-scheme"), "native controls and scrollbars follow the palette")
        assertTrue(page.contains("data-theme"), "the resolved theme drives the light block")
    }

    @Test
    @DisplayName("the appearance switch follows the system by default and is remembered")
    fun consolePageOffersTheAppearanceSwitch() {
        assertTrue(page.contains("id=\"themeSelect\""), "the settings dialog needs the appearance control")
        listOf("auto", "light", "dark").forEach { choice ->
            assertTrue(page.contains("value=\"$choice\""), "missing appearance choice $choice")
        }
        assertTrue(page.contains("b4.agent.web.theme"), "the choice is remembered across visits")
        assertTrue(page.contains("prefers-color-scheme: dark"), "auto has to resolve against the system")
        assertTrue(page.contains("applyThemeChoice("), "the attribute is applied from one place")
    }

    @Test
    @DisplayName("the model pickers offer only the current generation of each provider")
    fun consolePageListsOnlyCurrentModels() {
        // The curated list follows the cc-switch model catalog: the first entry of each group
        // is providers.json's defaultModel, and retired generations are gone so the dropdown
        // never offers a model the vendor has stopped selling.
        listOf(
            "deepseek-flash", "openai/gpt-6.1-sol", "gpt-6.1-sol", "claude-sonnet-5.5",
            "kimi-k3.1-pro", "doubao-seed-2-1-pro-260915", "qwen3.8-max", "glm-5.3",
            "gemini-3.8-flash", "mistral-large-4", "grok-4.5", "openai/gpt-oss-120b",
        ).forEach { model ->
            assertTrue(page.contains("'$model'"), "current model $model is missing from the picker")
        }
        listOf(
            "deepseek-reasoner", "gpt-4o.5", "claude-sonnet-4-6", "kimi-k2.6",
            "glm-4.7", "gemini-3.0-flash", "mistral-large-latest", "llama-3.3-70b",
        ).forEach { legacy ->
            assertFalse(page.contains("'$legacy"), "retired model $legacy must be dropped from the picker")
        }
    }

    @Test
    @DisplayName("the settings dialog offers the same model and reasoning picks as the composer")
    fun consolePageExposesTheModelPicksInSettings() {
        // The composer hides its LLM pickers while a task runs, so the settings dialog has to
        // carry the same pair. Both mirrors write the same storage keys through one helper,
        // which is what keeps the two selects from disagreeing.
        val settings = html.substringAfter("id=\"settingsDialog\"").substringBefore("</dialog>")
        listOf("settingsModelSelect", "settingsEffortSelect", "settingsLlmReset").forEach { id ->
            assertTrue(settings.contains("id=\"$id\""), "missing model control #$id in the settings dialog")
        }
        assertTrue(page.contains("id=\"modelSelect\""), "the composer keeps its own model picker")
        assertTrue(page.contains("id=\"effortSelect\""), "the composer keeps its own reasoning picker")
        assertTrue(page.contains("function applyModelPick("), "one helper keeps both model mirrors in step")
        assertTrue(page.contains("function applyEffortPick("), "one helper keeps both reasoning mirrors in step")
        assertTrue(page.contains("EFFORT_OPTIONS"), "both reasoning pickers read one option list")
    }
}
