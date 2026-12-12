package ai.platon.pulsar.rest.api.controller

import ai.platon.pulsar.agentic.AgenticSession
import ai.platon.pulsar.agentic.context.AgenticContext
import ai.platon.pulsar.agentic.skills.DefinitionBackedSkill
import ai.platon.pulsar.agentic.skills.SkillContext
import ai.platon.pulsar.agentic.skills.SkillDefinition
import ai.platon.pulsar.agentic.skills.SkillRegistry
import ai.platon.pulsar.agentic.tools.advanced.crawl.SwarmFacade
import ai.platon.pulsar.agentic.tools.advanced.crawl.SwarmFacadeRegistry
import ai.platon.pulsar.api.AbstractBrowser
import ai.platon.pulsar.api.AbstractWebDriver
import ai.platon.pulsar.boot.plugin.PluginInfo
import ai.platon.pulsar.boot.plugin.PluginService
import ai.platon.pulsar.boot.skill.SkillService
import ai.platon.pulsar.browser.privacy.PrivacyManager
import ai.platon.pulsar.common.collect.DelayUrl
import ai.platon.pulsar.common.collect.UrlCache
import ai.platon.pulsar.common.collect.UrlPool
import ai.platon.pulsar.loop.TaskLoop
import ai.platon.pulsar.loop.TaskLoops
import ai.platon.pulsar.protocol.browser.driver.WebDriverPoolManager
import ai.platon.pulsar.rest.session.ManagedSession
import ai.platon.pulsar.rest.session.PulsarSessionManager
import ai.platon.pulsar.rest.session.SessionKind
import ai.platon.pulsar.rest.session.SessionStatus
import ai.platon.pulsar.skeleton.context.PulsarContext
import ai.platon.pulsar.skeleton.plugin.Browser4Version
import ai.platon.pulsar.skeleton.plugin.PluginManifest
import ai.platon.pulsar.skeleton.session.PulsarSession
import ai.platon.pulsar.skeleton.workflow.common.GlobalCache
import kotlinx.coroutines.runBlocking
import java.util.Queue
import org.junit.jupiter.api.AfterEach
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import org.mockito.Mockito
import java.io.File
import java.nio.file.Path
@Suppress("UNCHECKED_CAST")
class SystemStatusControllerTest {

    @TempDir
    lateinit var tempDir: Path

    @AfterEach
    fun unregisterSwarmFacade() {
        SwarmFacadeRegistry.instance.unregister()
    }

    private fun context(active: Boolean): PulsarContext {
        val ctx = Mockito.mock(PulsarContext::class.java)
        Mockito.`when`(ctx.isActive).thenReturn(active)
        return ctx
    }

    private fun controller(
        active: Boolean = true,
        sessions: List<ManagedSession> = emptyList(),
        pluginInfos: List<PluginInfo> = emptyList(),
        skillSummaries: List<SkillRegistry.SkillSummary> = emptyList(),
        loggingDir: String = "logs",
        urlPool: UrlPool? = null,
        taskLoops: TaskLoops? = null,
        swarmStats: Map<String, Any>? = null,
    ): SystemStatusController {
        val session = Mockito.mock(PulsarSession::class.java)
        val ctx = context(active)
        Mockito.`when`(session.context).thenReturn(ctx)
        if (urlPool != null) {
            val globalCache = Mockito.mock(GlobalCache::class.java)
            Mockito.`when`(ctx.globalCache).thenReturn(globalCache)
            Mockito.`when`(globalCache.urlPool).thenReturn(urlPool)
        }
        if (taskLoops != null) {
            Mockito.`when`(ctx.taskLoops).thenReturn(taskLoops)
        }
        val sessionManager = Mockito.mock(PulsarSessionManager::class.java)
        Mockito.`when`(sessionManager.getAllSessions()).thenReturn(sessions)
        Mockito.`when`(sessionManager.listExtensionBrowserInfo()).thenReturn(
            PulsarSessionManager.ExtensionBrowserInfoSummary(
                connectedCount = 0, pendingCount = 0, items = emptyList()
            )
        )
        val driverPoolManager = Mockito.mock(WebDriverPoolManager::class.java)
        Mockito.`when`(driverPoolManager.buildStatusString(true)).thenReturn("pool report")
        val privacyManager = Mockito.mock(PrivacyManager::class.java)
        Mockito.`when`(privacyManager.buildStatusString()).thenReturn("privacy report")
        val agenticContext = Mockito.mock(AgenticContext::class.java)
        val pluginService = Mockito.mock(PluginService::class.java)
        Mockito.`when`(pluginService.listPlugins()).thenReturn(pluginInfos)
        val skillService = Mockito.mock(SkillService::class.java)
        Mockito.`when`(skillService.listSkills()).thenReturn(skillSummaries)
        if (swarmStats != null) {
            val facade = Mockito.mock(SwarmFacade::class.java)
            Mockito.`when`(facade.cacheStats()).thenReturn(swarmStats)
            SwarmFacadeRegistry.instance.register(facade)
        }
        return SystemStatusController(
            session, sessionManager, driverPoolManager, privacyManager, agenticContext,
            pluginService, skillService,
            loggingDir = loggingDir,
        )
    }

    private fun managedSession(
        id: String,
        status: SessionStatus = SessionStatus.ACTIVE,
        active: Boolean = true,
        kind: SessionKind = SessionKind.BROWSER4_LAUNCHED,
        browser: AbstractBrowser? = null,
        driver: AbstractWebDriver? = null,
        context: PulsarContext? = null,
    ): ManagedSession {
        val agenticSession = Mockito.mock(AgenticSession::class.java)
        Mockito.`when`(agenticSession.isActive).thenReturn(active)
        if (browser != null) {
            Mockito.`when`(agenticSession.boundBrowser).thenReturn(browser)
        }
        if (driver != null) {
            Mockito.`when`(agenticSession.boundDriver).thenReturn(driver)
        }
        if (context != null) {
            Mockito.`when`(agenticSession.context).thenReturn(context)
        }
        return ManagedSession(
            sessionId = id,
            agenticSession = agenticSession,
            capabilities = null,
            status = status,
            kind = kind,
        )
    }

    @Test
    fun `status returns healthy when context is active`() {
        val result = controller(active = true).status()

        assertEquals("healthy", result["status"])
        @Suppress("UNCHECKED_CAST")
        val health = result["health"] as Map<String, Any?>
        assertEquals(true, health["contextActive"])
        assertEquals("UP", health["check"])
        assertNotNull(result["timestamp"])
    }

    @Test
    fun `status returns unhealthy when context is inactive`() {
        val result = controller(active = false).status()

        assertEquals("unhealthy", result["status"])
        @Suppress("UNCHECKED_CAST")
        val health = result["health"] as Map<String, Any?>
        assertEquals(false, health["contextActive"])
        assertEquals("DOWN", health["check"])
    }

    @Test
    fun `status aggregates session summary`() {
        val sessions = listOf(
            managedSession("session-1", status = SessionStatus.ACTIVE, active = true),
            managedSession("session-2", status = SessionStatus.PAUSED, active = false, kind = SessionKind.SWARM),
        )
        val result = controller(sessions = sessions).status()

        @Suppress("UNCHECKED_CAST")
        val sessionInfo = result["sessions"] as Map<String, Any?>
        assertEquals(2, sessionInfo["total"])
        @Suppress("UNCHECKED_CAST")
        val byStatus = sessionInfo["byStatus"] as Map<String, Int>
        assertEquals(1, byStatus["active"])
        assertEquals(1, byStatus["paused"])

        @Suppress("UNCHECKED_CAST")
        val items = sessionInfo["items"] as List<Map<String, Any?>>
        assertEquals(2, items.size)
        val first = items.first()
        assertEquals("session-1", first["id"])
        assertEquals("active", first["status"])
        assertEquals(SessionKind.BROWSER4_LAUNCHED.name, first["kind"])
        assertEquals(true, first["active"])
        assertEquals(SessionKind.SWARM.name, items[1]["kind"])
    }

    @Test
    fun `status lists log files from logging dir`() {
        val logFile = File(tempDir.toFile(), "pulsar.log")
        logFile.writeText("line1\nline2\n")
        File(tempDir.toFile(), "ignore.txt").writeText("not a log")

        val result = controller(loggingDir = tempDir.toString()).status()

        @Suppress("UNCHECKED_CAST")
        val logs = result["logs"] as Map<String, Any?>
        assertEquals(true, logs["exists"])
        assertEquals(1, logs["count"])
        @Suppress("UNCHECKED_CAST")
        val files = logs["files"] as List<Map<String, Any?>>
        assertEquals("pulsar.log", files[0]["name"])
        assertTrue((files[0]["size"] as Long) > 0)
        assertTrue((files[0]["sizeHuman"] as String).isNotBlank())
    }

    @Test
    fun `status handles missing log directory`() {
        val result = controller(loggingDir = tempDir.resolve("no-such-dir").toString()).status()

        @Suppress("UNCHECKED_CAST")
        val logs = result["logs"] as Map<String, Any?>
        assertEquals(false, logs["exists"])
        assertEquals(0, logs["count"])
        @Suppress("UNCHECKED_CAST")
        val files = logs["files"] as List<*>
        assertTrue(files.isEmpty())
    }

    @Test
    fun `status includes build runtime metrics driver and privacy sections`() {
        val result = controller().status()

        @Suppress("UNCHECKED_CAST")
        val build = result["build"] as Map<String, Any?>
        assertTrue(build.containsKey("version"))

        @Suppress("UNCHECKED_CAST")
        val runtime = result["runtime"] as Map<String, Any?>
        assertTrue((runtime["uptimeSeconds"] as Long) >= 0)
        @Suppress("UNCHECKED_CAST")
        val memory = runtime["memory"] as Map<String, Any?>
        assertTrue((memory["heapUsed"] as Long) >= 0)
        assertTrue((memory["heapMax"] as Long) > 0)

        @Suppress("UNCHECKED_CAST")
        val metrics = result["metrics"] as Map<String, Any?>
        assertTrue((metrics["total"] as Int) >= 0)
        assertTrue(metrics.containsKey("timers"))

        @Suppress("UNCHECKED_CAST")
        val llm = result["llm"] as Map<String, Any?>
        assertTrue(llm.containsKey("configured"))
        assertTrue(llm["configured"] is Boolean)

        @Suppress("UNCHECKED_CAST")
        val drivers = result["drivers"] as Map<String, Any?>
        assertEquals("pool report", drivers["report"])

        @Suppress("UNCHECKED_CAST")
        val privacy = result["privacy"] as Map<String, Any?>
        assertEquals("privacy report", privacy["report"])
    }

    @Test
    fun `status reports plugins with load and compatibility state`() {
        val manifest = PluginManifest(
            name = "browser4-wordcount",
            version = "1.0.0",
            description = "Count words",
            sdkVersion = Browser4Version.version,
        )
        val pluginInfos = listOf(
            PluginInfo(
                fileName = "browser4-wordcount-1.0.0.jar",
                fileSize = 1024,
                path = "/plugins/browser4-wordcount-1.0.0.jar",
                manifest = manifest,
                loaded = true,
                defaultEnabled = true,
                enabled = true,
            ),
            PluginInfo(
                fileName = "legacy.jar",
                fileSize = 512,
                path = "/plugins/legacy.jar",
                manifest = null,
                loaded = false,
                defaultEnabled = true,
                enabled = false,
            ),
        )

        val result = controller(pluginInfos = pluginInfos).status()

        @Suppress("UNCHECKED_CAST")
        val plugins = result["plugins"] as Map<String, Any?>
        assertEquals(2, plugins["total"])
        assertEquals(1, plugins["loaded"])
        assertEquals(1, plugins["enabled"])
        assertEquals(Path.of("/plugins/browser4-wordcount-1.0.0.jar").parent.toString(), plugins["directory"])

        @Suppress("UNCHECKED_CAST")
        val items = plugins["items"] as List<Map<String, Any?>>
        val first = items[0]
        assertEquals("browser4-wordcount", first["name"])
        assertEquals("1.0.0", first["version"])
        assertEquals(Browser4Version.version, first["sdkVersion"])
        assertEquals(true, first["loaded"])
        assertEquals(true, first["enabled"])
        assertEquals(1024L, first["fileSize"])

        @Suppress("UNCHECKED_CAST")
        val compatibility = first["compatibility"] as Map<String, Any?>
        assertEquals("compatible", compatibility["verdict"])

        val second = items[1]
        assertEquals("legacy.jar", second["fileName"])
        assertEquals(false, second["loaded"])
        assertEquals(false, second["enabled"])
        assertEquals(null, second["compatibility"])
    }

    @Test
    fun `status handles empty plugin list`() {
        val result = controller(pluginInfos = emptyList()).status()

        @Suppress("UNCHECKED_CAST")
        val plugins = result["plugins"] as Map<String, Any?>
        assertEquals(0, plugins["total"])
        assertEquals(0, plugins["loaded"])
        assertEquals(0, plugins["enabled"])
        assertEquals(null, plugins["directory"])
        @Suppress("UNCHECKED_CAST")
        val items = plugins["items"] as List<*>
        assertTrue(items.isEmpty())
    }

    @Test
    fun `status reports browsers with open tab counts`() {
        val browser = Mockito.mock(AbstractBrowser::class.java)
        val driver = Mockito.mock(AbstractWebDriver::class.java)
        Mockito.`when`(browser.drivers).thenReturn(mapOf("tab-1" to driver, "tab-2" to driver))
        val session = managedSession("session-1", browser = browser, driver = driver)

        val result = controller(sessions = listOf(session)).status()

        @Suppress("UNCHECKED_CAST")
        val browsers = result["browsers"] as Map<String, Any?>
        assertEquals(1, browsers["total"])
        assertEquals(2, browsers["tabTotal"])
        @Suppress("UNCHECKED_CAST")
        val items = browsers["items"] as List<Map<String, Any?>>
        val first = items[0]
        assertEquals("session-1", first["sessionId"])
        assertEquals("active", first["sessionStatus"])
        assertEquals(true, first["hasBrowser"])
        assertEquals(true, first["hasDriver"])
        assertEquals(2, first["tabCount"])
    }

    @Test
    fun `status reports sessions without browsers`() {
        val session = managedSession("session-1", status = SessionStatus.STOPPED)

        val result = controller(sessions = listOf(session)).status()

        @Suppress("UNCHECKED_CAST")
        val browsers = result["browsers"] as Map<String, Any?>
        assertEquals(0, browsers["total"])
        assertEquals(0, browsers["tabTotal"])
        @Suppress("UNCHECKED_CAST")
        val items = browsers["items"] as List<Map<String, Any?>>
        assertEquals(false, items[0]["hasBrowser"])
        assertEquals(false, items[0]["hasDriver"])
        assertEquals(null, items[0]["tabCount"])
    }

    @Test
    fun `tabs endpoint returns live tab details`() = runBlocking {
        val browser = Mockito.mock(AbstractBrowser::class.java)
        val driver = Mockito.mock(AbstractWebDriver::class.java)
        Mockito.`when`(driver.guid).thenReturn("tab-1")
        runBlocking { Mockito.`when`(driver.title()).thenReturn("Example") }
        runBlocking { Mockito.`when`(driver.currentUrl()).thenReturn("https://example.com") }
        runBlocking { Mockito.`when`(browser.listDrivers()).thenReturn(listOf(driver)) }
        Mockito.`when`(browser.frontDriver).thenReturn(driver)
        val session = managedSession("session-1", browser = browser)

        val result = controller(sessions = listOf(session)).tabs(sessionId = null)

        assertEquals(1, result["total"])
        assertEquals(1, result["tabTotal"])
        @Suppress("UNCHECKED_CAST")
        val items = result["items"] as List<Map<String, Any?>>
        assertEquals("session-1", items[0]["sessionId"])
        assertEquals(1, items[0]["tabCount"])
        @Suppress("UNCHECKED_CAST")
        val tabs = items[0]["tabs"] as List<Map<String, Any?>>
        assertEquals(1, tabs.size)
        assertEquals("tab-1", tabs[0]["guid"])
        assertEquals("Example", tabs[0]["title"])
        assertEquals("https://example.com", tabs[0]["url"])
        assertEquals(true, tabs[0]["active"])
    }

    @Test
    fun `tabs endpoint skips sessions without a bound browser`() = runBlocking {
        val session = managedSession("session-1")
        val result = controller(sessions = listOf(session)).tabs(sessionId = null)

        assertEquals(0, result["total"])
        assertEquals(0, result["tabTotal"])
        @Suppress("UNCHECKED_CAST")
        val items = result["items"] as List<*>
        assertTrue(items.isEmpty())
    }

    @Test
    @DisplayName("tabs endpoint marks the first tab active when no front driver was set")
    fun tabsEndpointFallsBackToFirstDriverForActiveFlag() = runBlocking {
        // A freshly opened managed session never called bringToFront(), so
        // frontDriver is null. Every tab used to report active=false, which broke
        // `.pages[] | select(.active)` on the CLI side.
        val browser = Mockito.mock(AbstractBrowser::class.java)
        val first = Mockito.mock(AbstractWebDriver::class.java)
        val second = Mockito.mock(AbstractWebDriver::class.java)
        Mockito.`when`(first.guid).thenReturn("tab-1")
        Mockito.`when`(second.guid).thenReturn("tab-2")
        runBlocking { Mockito.`when`(first.title()).thenReturn("Example") }
        runBlocking { Mockito.`when`(first.currentUrl()).thenReturn("https://example.com/after-redirect") }
        runBlocking { Mockito.`when`(second.title()).thenReturn("Other") }
        runBlocking { Mockito.`when`(second.currentUrl()).thenReturn("https://example.com/other") }
        runBlocking { Mockito.`when`(browser.listDrivers()).thenReturn(listOf(first, second)) }
        Mockito.`when`(browser.frontDriver).thenReturn(null)
        val session = managedSession("session-1", browser = browser)

        val result = controller(sessions = listOf(session)).tabs(sessionId = null)

        @Suppress("UNCHECKED_CAST")
        val items = result["items"] as List<Map<String, Any?>>
        @Suppress("UNCHECKED_CAST")
        val tabs = items[0]["tabs"] as List<Map<String, Any?>>
        assertEquals(2, tabs.size)
        assertEquals(true, tabs[0]["active"], "the only/first tab of a managed session must be active")
        assertEquals(false, tabs[1]["active"])
        // The reported address is the live one the tab is really on.
        assertEquals("https://example.com/after-redirect", tabs[0]["url"])
    }

    @Test
    @DisplayName("tabs endpoint keeps the front driver as the active tab when it is set")
    fun tabsEndpointPrefersFrontDriverWhenSet() = runBlocking {
        val browser = Mockito.mock(AbstractBrowser::class.java)
        val first = Mockito.mock(AbstractWebDriver::class.java)
        val second = Mockito.mock(AbstractWebDriver::class.java)
        Mockito.`when`(first.guid).thenReturn("tab-1")
        Mockito.`when`(second.guid).thenReturn("tab-2")
        runBlocking { Mockito.`when`(first.title()).thenReturn("First") }
        runBlocking { Mockito.`when`(first.currentUrl()).thenReturn("https://example.com/1") }
        runBlocking { Mockito.`when`(second.title()).thenReturn("Second") }
        runBlocking { Mockito.`when`(second.currentUrl()).thenReturn("https://example.com/2") }
        runBlocking { Mockito.`when`(browser.listDrivers()).thenReturn(listOf(first, second)) }
        Mockito.`when`(browser.frontDriver).thenReturn(second)
        val session = managedSession("session-1", browser = browser)

        val result = controller(sessions = listOf(session)).tabs(sessionId = null)

        @Suppress("UNCHECKED_CAST")
        val items = result["items"] as List<Map<String, Any?>>
        @Suppress("UNCHECKED_CAST")
        val tabs = items[0]["tabs"] as List<Map<String, Any?>>
        assertEquals(false, tabs[0]["active"])
        assertEquals(true, tabs[1]["active"])
    }

    @Test
    @DisplayName("tabs endpoint falls back to the first tab when the front driver is not in the registry")
    fun tabsEndpointFallsBackWhenFrontDriverIsForeign() = runBlocking {
        val browser = Mockito.mock(AbstractBrowser::class.java)
        val tab = Mockito.mock(AbstractWebDriver::class.java)
        val foreign = Mockito.mock(AbstractWebDriver::class.java)
        Mockito.`when`(tab.guid).thenReturn("tab-1")
        Mockito.`when`(foreign.guid).thenReturn("tab-from-another-browser")
        runBlocking { Mockito.`when`(tab.title()).thenReturn("Example") }
        runBlocking { Mockito.`when`(tab.currentUrl()).thenReturn("https://example.com") }
        runBlocking { Mockito.`when`(browser.listDrivers()).thenReturn(listOf(tab)) }
        Mockito.`when`(browser.frontDriver).thenReturn(foreign)
        val session = managedSession("session-1", browser = browser)

        val result = controller(sessions = listOf(session)).tabs(sessionId = null)

        @Suppress("UNCHECKED_CAST")
        val items = result["items"] as List<Map<String, Any?>>
        @Suppress("UNCHECKED_CAST")
        val tabs = items[0]["tabs"] as List<Map<String, Any?>>
        assertEquals(true, tabs[0]["active"], "a stale/foreign front driver must not clear every active flag")
    }

    @Test
    fun `status reports underlying pulsar sessions`() {
        val agenticSession = Mockito.mock(AgenticSession::class.java)
        Mockito.`when`(agenticSession.isActive).thenReturn(true)
        Mockito.`when`(agenticSession.id).thenReturn(42L)
        Mockito.`when`(agenticSession.uuid).thenReturn("uuid-1")
        Mockito.`when`(agenticSession.label).thenReturn("default")
        Mockito.`when`(agenticSession.display).thenReturn("DEFAULT")
        val ctx = Mockito.mock(PulsarContext::class.java)
        Mockito.`when`(ctx.id).thenReturn(7)
        Mockito.`when`(ctx.isActive).thenReturn(true)
        val loops = Mockito.mock(TaskLoops::class.java)
        Mockito.`when`(loops.isRunning).thenReturn(true)
        val loop = Mockito.mock(TaskLoop::class.java)
        Mockito.`when`(loop.report).thenReturn("loop report")
        Mockito.`when`(loops.loops).thenReturn(mutableListOf(loop))
        Mockito.`when`(ctx.taskLoops).thenReturn(loops)
        Mockito.`when`(agenticSession.context).thenReturn(ctx)
        val session = ManagedSession("session-1", agenticSession, null)

        val result = controller(sessions = listOf(session)).status()

        @Suppress("UNCHECKED_CAST")
        val pulsar = result["pulsarSessions"] as Map<String, Any?>
        assertEquals(1, pulsar["total"])
        @Suppress("UNCHECKED_CAST")
        val items = pulsar["items"] as List<Map<String, Any?>>
        val first = items[0]
        assertEquals("session-1", first["managedSessionId"])
        assertEquals(42L, first["id"])
        assertEquals("uuid-1", first["uuid"])
        assertEquals("default", first["label"])
        assertEquals("DEFAULT", first["display"])
        assertEquals(true, first["isActive"])
        assertEquals(7, first["contextId"])
        assertEquals(true, first["contextActive"])
        assertEquals(true, first["mainLoopRunning"])
        assertEquals("loop report", first["mainLoopReport"])
    }

    @Test
    fun `status reports swarm session and task summary`() {
        val swarmSession = managedSession("swarm", status = SessionStatus.ACTIVE, kind = SessionKind.SWARM)
        val summary: Map<String, Any> = mapOf("total" to 5, "done" to 3, "running" to 2)

        val result = controller(sessions = listOf(swarmSession), swarmStats = summary).status()

        @Suppress("UNCHECKED_CAST")
        val swarm = result["swarm"] as Map<String, Any?>
        @Suppress("UNCHECKED_CAST")
        val sessionInfo = swarm["session"] as Map<String, Any?>
        assertEquals("swarm", sessionInfo["id"])
        assertEquals("active", sessionInfo["status"])
        assertEquals(true, sessionInfo["active"])
        @Suppress("UNCHECKED_CAST")
        val tasks = swarm["tasks"] as Map<String, Any>
        assertEquals(5, tasks["total"])
        assertEquals(3, tasks["done"])
        assertEquals(2, tasks["running"])
    }

    @Test
    fun `status reports no swarm session when none exists`() {
        val result = controller().status()

        @Suppress("UNCHECKED_CAST")
        val swarm = result["swarm"] as Map<String, Any?>
        assertEquals(null, swarm["session"])
        @Suppress("UNCHECKED_CAST")
        val tasks = swarm["tasks"] as Map<String, Any>
        assertTrue(tasks.isEmpty())
    }

    @Test
    fun `status reports url pool state`() {
        val urlPool = Mockito.mock(UrlPool::class.java)
        Mockito.`when`(urlPool.id).thenReturn("pool-1")
        Mockito.`when`(urlPool.totalCount).thenReturn(10)
        val realTime = Mockito.mock(UrlCache::class.java)
        Mockito.`when`(realTime.name).thenReturn("realtime")
        Mockito.`when`(realTime.size).thenReturn(3)
        Mockito.`when`(urlPool.realTimeCache).thenReturn(realTime)
        val delay = Mockito.mock(Queue::class.java) as Queue<DelayUrl>
        Mockito.`when`(delay.size).thenReturn(2)
        Mockito.`when`(urlPool.delayCache).thenReturn(delay)
        val normal = Mockito.mock(UrlCache::class.java)
        Mockito.`when`(normal.name).thenReturn("normal")
        Mockito.`when`(normal.size).thenReturn(7)
        Mockito.`when`(urlPool.orderedCaches).thenReturn(mutableMapOf(0 to normal))

        val result = controller(urlPool = urlPool).status()

        @Suppress("UNCHECKED_CAST")
        val up = result["urlPool"] as Map<String, Any?>
        assertEquals("pool-1", up["id"])
        assertEquals(10, up["totalCount"])
        assertEquals(3, up["realTime"])
        assertEquals(2, up["delay"])
        @Suppress("UNCHECKED_CAST")
        val caches = up["caches"] as Map<Int, Map<String, Any?>>
        assertEquals("normal", caches[0]?.get("name"))
        assertEquals(7, caches[0]?.get("size"))
    }

    @Test
    fun `status reports url pool error when pool unavailable`() {
        val result = controller(urlPool = null).status()

        // Default mocked context has no globalCache — the pool query fails
        // gracefully and the section carries an error instead of throwing.
        @Suppress("UNCHECKED_CAST")
        val up = result["urlPool"] as Map<String, Any?>
        assertTrue(up.containsKey("error"))
    }

    @Test
    fun `status handles empty skill list`() {
        val result = controller(skillSummaries = emptyList()).status()

        @Suppress("UNCHECKED_CAST")
        val skills = result["skills"] as Map<String, Any?>
        assertEquals(0, skills["total"])
        @Suppress("UNCHECKED_CAST")
        val byOrigin = skills["byOrigin"] as Map<String, Int>
        assertTrue(byOrigin.isEmpty())
        @Suppress("UNCHECKED_CAST")
        val items = skills["items"] as List<*>
        assertTrue(items.isEmpty())
    }

    @Test
    fun `status reports skills with origin classification`() = runBlocking {
        val registry = SkillRegistry.instance
        val context = SkillContext(sessionId = "status-test")
        val classpathSkill = DefinitionBackedSkill(
            definition(
                id = "status-test-classpath",
                name = "Status Test Classpath",
            ),
            DefinitionBackedSkill.Origin.Classpath("skills/status-test-classpath"),
        )
        val fileSystemSkill = DefinitionBackedSkill(
            definition(
                id = "status-test-filesystem",
                name = "Status Test Filesystem",
            ),
            DefinitionBackedSkill.Origin.FileSystem(Path.of("/skills/status-test-filesystem")),
        )
        try {
            registry.register(classpathSkill, context)
            registry.register(fileSystemSkill, context)

            val summaries = listOf(
                SkillRegistry.SkillSummary(
                    id = "status-test-classpath",
                    name = "Status Test Classpath",
                    description = "A classpath-backed test skill",
                    version = "1.0.0",
                    tags = setOf("test"),
                ),
                SkillRegistry.SkillSummary(
                    id = "status-test-filesystem",
                    name = "Status Test Filesystem",
                    description = "A filesystem-backed test skill",
                    version = "2.0.0",
                    tags = setOf("test", "local"),
                ),
            )

            val result = controller(skillSummaries = summaries).status()

            @Suppress("UNCHECKED_CAST")
            val skills = result["skills"] as Map<String, Any?>
            assertEquals(2, skills["total"])
            @Suppress("UNCHECKED_CAST")
            val byOrigin = skills["byOrigin"] as Map<String, Int>
            assertEquals(1, byOrigin["classpath"])
            assertEquals(1, byOrigin["filesystem"])
            @Suppress("UNCHECKED_CAST")
            val items = skills["items"] as List<Map<String, Any?>>
            val first = items.first { it["id"] == "status-test-classpath" }
            assertEquals("Status Test Classpath", first["name"])
            assertEquals("1.0.0", first["version"])
            assertEquals("A classpath-backed test skill", first["description"])
            assertEquals("classpath", first["originKind"])
            assertEquals("classpath:skills/status-test-classpath", first["origin"])
            @Suppress("UNCHECKED_CAST")
            assertEquals(listOf("test"), first["tags"])
            val second = items.first { it["id"] == "status-test-filesystem" }
            assertEquals("filesystem", second["originKind"])
            assertEquals(Path.of("/skills/status-test-filesystem").toString(), (second["origin"] as String).removePrefix("filesystem:"))
        } finally {
            registry.unregister("status-test-classpath", context)
            registry.unregister("status-test-filesystem", context)
        }
    }

    @Test
    @DisplayName("browsers 端点标注每个 resolver 的来源")
    fun browsersEndpointLabelsResolverSource() {
        val body = controller().browsers()
        val items = body["items"] as List<Map<String, Any?>>

        assertTrue(items.isNotEmpty(), "至少应有 Chrome 兜底 resolver")

        // source 只有三种取值：配置驱动 / 内置兜底 / ServiceLoader 独立 jar
        val allowedSources = setOf("config", "builtin", "service-loader")
        val sources = items.map { it["source"] as String }.toSet()
        assertEquals(
            emptySet<String>(), sources - allowedSources,
            "出现未知 source: ${sources - allowedSources}"
        )

        // Chrome 兜底必须存在且标为 builtin，否则说明 builtInResolvers 被误改
        val chrome = items.firstOrNull { it["id"] == "chrome" }
        assertNotNull(chrome, "找不到 chrome 兜底 resolver，实际: ${items.map { it["id"] }}")
        assertEquals("builtin", chrome!!["source"])

        // 每个条目字段完整
        val expectedKeys = setOf(
            "id", "aliases", "stealthInjectable", "binaryPath", "binaryExists", "source"
        )
        items.forEach { assertEquals(expectedKeys, it.keys, "条目字段不完整: ${it["id"]}") }
    }

    @Test
    @DisplayName("browsers 端点把 ServiceLoader 发现的独立 jar 标为 service-loader")
    fun browsersEndpointMarksServiceLoadedJars() {
        val items = controller().browsers()["items"] as List<Map<String, Any?>>

        // 测试 classpath 上带了几个 browser4-browser-* 插件 jar 时，必须标成 service-loader。
        // 一个都没带也合法（插件未安装），此时只断言不会有条目被错标成 builtin。
        val serviceLoaded = items.filter { it["source"] == "service-loader" }.map { it["id"] }
        val builtin = items.filter { it["source"] == "builtin" }.map { it["id"] }

        assertEquals(listOf("chrome"), builtin, "builtin 只应包含 Chrome 兜底，实际: $builtin")
        assertTrue(
            serviceLoaded.none { it == "chrome" },
            "Chrome 不应同时被标为 service-loader: $serviceLoaded"
        )

        // browser4-rest 本身不依赖任何 browser4-browser-* 插件，service-loader 分支在这里通常
        // 没有条目；该分支的实际行为由 protocol 的 BrowserBinaryResolverClassLoaderTest 覆盖。
        // 一旦有人给 rest 加上插件依赖，这里就自动收紧：装了 brave 就必须标成 service-loader。
        val braveOnClasspath = runCatching {
            Class.forName(
                "ai.platon.pulsar.protocol.browser.resolver.BraveBinaryResolver",
                false,
                SystemStatusControllerTest::class.java.classLoader
            )
        }.isSuccess
        if (braveOnClasspath) {
            assertTrue(
                serviceLoaded.contains("brave"),
                "classpath 上有 brave 插件 jar，应标为 service-loader，实际: $serviceLoaded"
            )
        }
    }

    private fun definition(id: String, name: String): SkillDefinition {
        return SkillDefinition(
            skillId = id,
            name = name,
            version = "1.0.0",
            author = "status-test",
            tags = setOf("test"),
            description = "Test skill $id",
            dependencies = emptyList(),
            parameters = emptyMap(),
            examples = emptyList(),
        )
    }
}
