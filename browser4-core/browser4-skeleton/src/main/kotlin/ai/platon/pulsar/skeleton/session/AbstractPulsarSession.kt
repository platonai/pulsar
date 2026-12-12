package ai.platon.pulsar.skeleton.session

import ai.platon.pulsar.api.AbstractBrowser
import ai.platon.pulsar.api.Browser
import ai.platon.pulsar.api.BrowserId
import ai.platon.pulsar.api.BrowserProfile
import ai.platon.pulsar.api.model.BrowserSettings
import ai.platon.pulsar.api.model.BrowserTab
import ai.platon.pulsar.chrome.Browser4WebDriver
import ai.platon.pulsar.chrome.PulsarBrowser
import ai.platon.pulsar.chrome.PulsarWebDriver
import ai.platon.pulsar.common.*
import ai.platon.pulsar.common.AppPaths.WEB_CACHE_DIR
import ai.platon.browser4.common.B4Constants.BROWSER_CHANNEL
import ai.platon.browser4.common.B4Constants.BROWSER_CONTEXT_DIR
import ai.platon.browser4.common.B4Constants.BROWSER_LAUNCH_POLICY
import ai.platon.browser4.common.B4Constants.BROWSER_LAUNCH_POLICY_ATTACHED
import ai.platon.browser4.common.B4Constants.BROWSER_PROFILE_PATH
import ai.platon.pulsar.common.browser.BrowserProfileMode
import ai.platon.pulsar.common.browser.BrowserType
import ai.platon.pulsar.common.browser.fingerprint.Fingerprint
import ai.platon.pulsar.common.config.CapabilityTypes.BROWSER_CONTEXT_MODE
import ai.platon.pulsar.common.config.CapabilityTypes.BROWSER_DISPLAY_MODE
import ai.platon.pulsar.common.config.VolatileConfig
import ai.platon.pulsar.common.urls.PlainUrl
import ai.platon.pulsar.common.urls.URLUtils
import ai.platon.pulsar.common.urls.UrlAware
import ai.platon.pulsar.api.WebDriver
import ai.platon.pulsar.core.api.WebPage
import ai.platon.pulsar.dom.FeaturedDocument
import ai.platon.pulsar.dom.select.firstTextOrNull
import ai.platon.pulsar.dom.select.selectFirstOrNull
import ai.platon.pulsar.external.ModelResponse
import ai.platon.pulsar.persist.model.GoraWebPage
import ai.platon.pulsar.skeleton.common.options.LoadOptions
import ai.platon.pulsar.skeleton.common.urls.NormURL
import ai.platon.pulsar.skeleton.context.support.AbstractPulsarContext
import ai.platon.pulsar.skeleton.event.PageEventHandlers
import ai.platon.pulsar.skeleton.workflow.common.FetchEntry
import ai.platon.pulsar.skeleton.workflow.common.url.ListenableHyperlink
import org.jsoup.nodes.Element
import org.slf4j.LoggerFactory
import java.nio.ByteBuffer
import java.nio.file.Files
import java.nio.file.Path
import java.time.Instant
import java.util.*
import java.util.concurrent.CompletableFuture
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong

/**
 * Chooses the page tab to bind a driver to, shared by [AbstractPulsarSession]
 * and the REST layer. Picks a tab whose URL starts with [preferUrl] (when
 * given), else the first non-about:blank page tab, else the first page tab.
 * [excludeTabId] removes a tab from consideration — used during driver-link
 * recovery to skip the stale driver's own tab.
 *
 * Returns null when no candidate remains.
 */
fun choosePageTab(
    tabs: List<BrowserTab>,
    preferUrl: String? = null,
    excludeTabId: String? = null,
): BrowserTab? {
    val pageTabs = tabs.filter { it.isPageType() && it.id != excludeTabId }
    val preferred = preferUrl?.let { url -> pageTabs.firstOrNull { it.url?.startsWith(url) == true } }
    return preferred
        ?: pageTabs.firstOrNull { it.urlOrEmpty.equals("about:blank", ignoreCase = true).not() }
        ?: pageTabs.firstOrNull()
}

/**
 * Created by Vincent on 18-1-17.
 * Copyright @ 2013-2023 Platon AI. All rights reserved
 */
abstract class AbstractPulsarSession(
    /**
     * The pulsar context
     * */
    override val context: AbstractPulsarContext,
    /**
     * The session scope volatile config, every setting is supposed to be changed at any time and any place
     * */
    override val sessionConfig: VolatileConfig,
    /**
     * The session id. Session id is expected to be set by the container, e.g. the h2 database runtime
     * */
    override val id: Long
) : PulsarSession {

    /**
     * Which user data directory a session launch must bind.
     */
    internal enum class LaunchProfileSource {
        /** `open --profile <path>` — the caller named the directory. */
        PROFILE_PATH,

        /** The session's own context dir (named sessions keep one per session). */
        CONTEXT_DIR,

        /** Neither was set: the profile mode decides. */
        NONE,
    }

    companion object {
        private val SEQUENCER = AtomicLong()
        fun nextId() = SEQUENCER.incrementAndGet()

        // Keep existing page/document cache counters
        val pageCacheHits = AtomicLong()
        val documentCacheHits = AtomicLong()

        /**
         * Resolve the [BrowserId] for a [BrowserProfileMode], mirroring the
         * mapping inside pulsar's `AbstractBrowserFactory.launch(profileMode)`.
         *
         * Kept in sync with the upstream mapping so that launching with
         * session-level settings ([BrowserSettings]) uses the same browser
         * profile the legacy `launch(mode)` path would have chosen.
         */
        internal fun browserIdFor(mode: BrowserProfileMode): BrowserId = when (mode) {
            BrowserProfileMode.SYSTEM_DEFAULT -> BrowserId.createSystemDefault()
            BrowserProfileMode.DEFAULT -> BrowserId.createDefault()
            BrowserProfileMode.PROTOTYPE -> BrowserId.createPrototype()
            BrowserProfileMode.SEQUENTIAL -> BrowserId.createNextSequential()
            BrowserProfileMode.TEMPORARY -> BrowserId.createRandomTemp()
        }

        /**
         * Resolve which user data directory source a launch must use.
         *
         * An explicit `open --profile <path>` ([BROWSER_PROFILE_PATH]) always
         * wins over the session's computed context dir
         * ([BROWSER_CONTEXT_DIR]).  The caller asked for that exact directory —
         * e.g. a Chrome profile snapshot produced by `profile-import` — so
         * silently launching into the managed context dir instead would mount
         * the wrong profile and hide every imported cookie, bookmark and login.
         *
         * @param contextDir The session's computed context dir, if any.
         * @param profilePath The requested profile path, if any.
         */
        internal fun resolveLaunchProfileSource(
            contextDir: String?,
            profilePath: String?,
        ): LaunchProfileSource = when {
            !profilePath.isNullOrBlank() -> LaunchProfileSource.PROFILE_PATH
            !contextDir.isNullOrBlank() -> LaunchProfileSource.CONTEXT_DIR
            else -> LaunchProfileSource.NONE
        }
    }

    private val logger = LoggerFactory.getLogger(AbstractPulsarSession::class.java)

    override val uuid: String = UUID.randomUUID().toString()

    override val configuration get() = context.configuration

    /**
     * A label used to identify the session
     * */
    override var label: String = ""

    override val display get() = "$id"

    private val closed = AtomicBoolean()
    override val isActive get() = !closed.get() && context.isActive

    private val dataCache = ConcurrentHashMap<String, Any>()
    private var enablePDCache = true
    override val globalCache get() = context.globalCache
    override val pageCache get() = globalCache.pageCache
    override val documentCache get() = globalCache.documentCache

    override val boundDriver get() = sessionConfig.getBeanOrNull(WebDriver::class)

    override val boundBrowser get() = sessionConfig.getBeanOrNull(Browser::class)

    private val contextOrNull get() = if (isActive) context else null
    private val globalCacheFactoryOrNull get() = contextOrNull?.globalCacheFactory
    private val pageCacheOrNull get() = globalCacheFactoryOrNull?.globalCache?.pageCache
    private val documentCacheOrNull get() = globalCacheFactoryOrNull?.globalCache?.documentCache

    private val closableObjects = mutableSetOf<AutoCloseable>()

    override fun disablePDCache() {
        enablePDCache = false
    }

    override fun registerClosable(closable: AutoCloseable) {
        closableObjects.takeIf { isActive }?.add(closable)
    }

    override fun normalize(options: LoadOptions): LoadOptions {
        options.conf = sessionConfig.toVolatileConfig()
        require(options.conf.fallbackConfig === sessionConfig)
        return options
    }

    override fun options(args: String) = options(args, null)

    override fun options(args: String, eventHandlers: PageEventHandlers?): LoadOptions {
        val opts = LoadOptions.parse(args, sessionConfig.toVolatileConfig())
        if (eventHandlers != null) {
            opts.rawEvent = eventHandlers
        }
        return normalize(opts)
    }

    override fun property(name: String): String? {
        return sessionConfig[name] ?: configuration[name]
    }

    override fun property(name: String, value: String) {
        sessionConfig[name] = value
    }

    override fun normalize(url: String) = normalize(url, "")

    override fun normalize(url: String, args: String, toItemOption: Boolean): NormURL {
        return context.normalize(url, options(args), toItemOption)
    }

    override fun normalize(url: String, options: LoadOptions, toItemOption: Boolean): NormURL {
        return context.normalize(url, normalize(options), toItemOption)
    }

    override fun normalizeOrNull(url: String?, options: LoadOptions, toItemOption: Boolean): NormURL? {
        return context.normalizeOrNull(url, normalize(options), toItemOption)
    }

    override fun normalize(urls: Iterable<String>) = normalize(urls, options(), false)

    override fun normalize(urls: Iterable<String>, args: String, toItemOption: Boolean) =
        normalize(urls, options(args), toItemOption)

    override fun normalize(urls: Iterable<String>, options: LoadOptions, toItemOption: Boolean): List<NormURL> {
        return context.normalize(urls, normalize(options), toItemOption)
    }

    override fun normalize(url: UrlAware) = normalize(url, options())

    override fun normalize(url: UrlAware, args: String, toItemOption: Boolean) =
        normalize(url, options(args), toItemOption)

    override fun normalize(url: UrlAware, options: LoadOptions, toItemOption: Boolean) =
        context.normalize(url, normalize(options), toItemOption)

    override fun normalizeOrNull(url: UrlAware?, options: LoadOptions, toItemOption: Boolean) =
        context.normalizeOrNull(url, normalize(options), toItemOption)

    override fun normalize(urls: Collection<UrlAware>) = normalize(urls, options(), false)

    override fun normalize(urls: Collection<UrlAware>, args: String, toItemOption: Boolean) =
        normalize(urls, options(args), toItemOption)

    override fun normalize(urls: Collection<UrlAware>, options: LoadOptions, toItemOption: Boolean) =
        context.normalize(urls, normalize(options), toItemOption)

    override fun get(url: String): WebPage = ensureActive { context.get(url) }

    override fun get(url: String, vararg fields: String): WebPage = ensureActive { context.get(url, *fields) }

    override fun getOrNull(url: String): WebPage? = contextOrNull?.getOrNull(url)

    override fun getOrNull(url: String, vararg fields: String): WebPage? = contextOrNull?.getOrNull(url, *fields)

    override fun getContent(url: String): ByteBuffer? = contextOrNull?.getContent(url)

    override fun getContentAsString(url: String): String? = contextOrNull?.getContentAsString(url)

    override fun exists(url: String): Boolean = ensureActive { context.exists(url) }

    override fun fetchState(page: WebPage, options: LoadOptions) = context.fetchState(page, options)

    override suspend fun open(url: String): WebPage = load(url, "-refresh")

    override suspend fun open(url: String, eventHandlers: PageEventHandlers): WebPage =
        load(url, options("-refresh", eventHandlers))

    override suspend fun open(url: String, driver: WebDriver): WebPage {
        bindDriver(driver)
        return context.open(url, driver, options("-refresh"))
    }

    override suspend fun open(url: String, driver: WebDriver, eventHandlers: PageEventHandlers): WebPage {
        bindDriver(driver)
        return context.open(url, driver, options("-refresh", eventHandlers))
    }

    override suspend fun capture(driver: WebDriver, url: String?, eventHandlers: PageEventHandlers?): WebPage {
        bindDriver(driver)
        val normURL = normalize(url ?: driver.currentUrl())
        return context.capture(normURL, driver)
    }

    /**
     * Refuse to launch a browser for a session that is **attached to an external
     * browser** (CDP attach or the extension relay).
     *
     * Such a session owns no browser: the browser belongs to the user, and a
     * browser launched here would be a second, unrelated window next to the one
     * the user attached — the exact failure a lazy launch must not introduce.
     * Called only from [createBoundDriver] *after* an already-bound browser was
     * considered, so an attached session with a live browser is unaffected; the
     * failure only happens while no external browser is bound (the attach is
     * still connecting, or it disconnected).
     *
     * @throws IllegalApplicationStateException when this session may not launch
     */
    private fun requireSessionMayLaunchBrowser() {
        val policy = sessionConfig[BROWSER_LAUNCH_POLICY]?.toString()
        if (policy != BROWSER_LAUNCH_POLICY_ATTACHED) {
            return
        }
        throw IllegalApplicationStateException(
            "This session is attached to an external browser and that browser is not connected, " +
                "so Browser4 will not launch a replacement browser (a new Chrome would be a " +
                "second browser next to the one you attached). Reconnect it with " +
                "`browser4-cli attach --extension [<channel>]` or " +
                "`browser4-cli attach --cdp <endpoint>`, then retry."
        )
    }

    override fun createBoundDriver(): WebDriver {
        synchronized(context) {
            // A browser may already be bound to this session — e.g. after
            // `attach --cdp` bound an external browser, or after a driver-link
            // recovery rebound a driver. Create the driver on THAT browser
            // (same Chrome instance, same profile — cookies and manual logins
            // are preserved) instead of launching a brand-new browser, which
            // would silently start a fresh anonymous profile.
            val existingBrowser = boundBrowser
            if (existingBrowser != null) {
                // Prefer binding to an existing page tab (e.g. the user's
                // active tab after attach --cdp) instead of creating a
                // new about:blank tab. Falls back to newDriver() when
                // no existing page tab is available.
                val driver = (existingBrowser as? PulsarBrowser)
                    ?.let { pb ->
                        val tabs = runCatching { pb.listTabs() }.getOrNull()?.toList().orEmpty()
                        choosePageTab(tabs)?.let { pb.newDriverForTab(it) }
                    }
                    ?: existingBrowser.newDriver()
                val pulsarDriver = driver as PulsarWebDriver
                val b4Driver = Browser4WebDriver.from(pulsarDriver)
                bindDriver(b4Driver)
                (existingBrowser as? AbstractBrowser)?.frontDriver = b4Driver
                return b4Driver
            }

            val contextDir = sessionConfig[BROWSER_CONTEXT_DIR]?.toString()?.takeIf { it.isNotBlank() }
            val profilePath = sessionConfig[BROWSER_PROFILE_PATH]?.toString()?.takeIf { it.isNotBlank() }
            val mode = BrowserProfileMode.fromString(sessionConfig[BROWSER_CONTEXT_MODE])
            // An attached session (CDP attach / extension relay) must NEVER launch a
            // browser of its own: the browser belongs to the user, and a silently
            // launched Chrome would appear as a second, unrelated browser next to the
            // one that was attached. With no browser bound yet the attach is still
            // connecting (or has disconnected) — fail loudly instead of replacing it.
            requireSessionMayLaunchBrowser()
            // An explicit `open --profile <path>` wins over the session's
            // computed context dir — see resolveLaunchProfileSource.  Named
            // sessions always carry a context dir, so checking profilePath first
            // is what makes `--profile` (and `profile-import`'s "mount the
            // snapshot" step) actually take effect instead of being silently
            // ignored.
            val browser = when (resolveLaunchProfileSource(contextDir, profilePath)) {
                LaunchProfileSource.PROFILE_PATH -> {
                    // `open --profile <path>`: launch Chrome with the given
                    // directory as the user data dir. The path is used as-is,
                    // so it must point at a full Chrome user data directory
                    // (e.g. a copied system profile), not a Browser4-managed
                    // context dir.
                    val profile = BrowserProfile(Path.of(profilePath!!), Fingerprint.DEFAULT)
                    context.browserManager.launch(BrowserId(profile), BrowserSettings(sessionConfig))
                }
                LaunchProfileSource.CONTEXT_DIR -> {
                    // Named session (e.g. `open --name <n>`): the backend
                    // computed a dedicated context dir from the stable session
                    // id. Bind the same chrome user data dir on every launch
                    // instead of rotating through the SEQUENTIAL pool, so the
                    // session's cookies / login state survive across restarts.
                    val contextDirPath = Path.of(contextDir!!)
                    Files.createDirectories(contextDirPath)
                    val profile = BrowserProfile.create(BrowserType.PULSAR_CHROME, contextDirPath)
                    context.browserManager.launch(BrowserId(profile), BrowserSettings(sessionConfig))
                }
                LaunchProfileSource.NONE -> if (sessionConfig[BROWSER_DISPLAY_MODE] != null || sessionConfig[BROWSER_CHANNEL] != null) {
                    // The session explicitly requested a display mode (e.g.
                    // `headed=true` from `open --headed`) or a browser channel
                    // (`open --channel ego-lite`). The context-level browser
                    // manager launches with the server-wide configuration, which
                    // defaults to HEADLESS (see browser4-resources
                    // config/application.properties) and would silently ignore the
                    // session's choice. Launch with the session's own settings so
                    // the requested display mode / channel actually reaches the
                    // launched browser.
                    context.browserManager.launch(browserIdFor(mode), BrowserSettings(sessionConfig))
                } else {
                    // No explicit display mode on the session — keep the legacy
                    // launch path so server-level defaults apply unchanged.
                    context.browserManager.launch(mode)
                }
            }
            val driver = browser.newDriver() as PulsarWebDriver
            // Swap in Browser4WebDriver so every session uses the extension
            // point — enables typeSafe(), pressSafe(), fillSafe(), and
            // click(button) regardless of session type.
            val b4Driver = Browser4WebDriver.from(driver)
            bindDriver(b4Driver)
            return b4Driver
        }
    }

    override fun getOrCreateBoundDriver(): WebDriver {
        synchronized(context) {
            val driver = boundDriver
            if (driver != null) {
                return driver
            }

            return createBoundDriver()
        }
    }

    override fun bindDriver(driver: WebDriver) {
        synchronized(context) {
            sessionConfig.putBean(driver)
            bindBrowser(driver.browser)
            // HTML captured through this driver records the page URL as a
            // `link[rel=normalizedURI]`, next to the `vi` bounding boxes it also
            // injects while serializing.  Normalization is this session's policy
            // (`PulsarSession.normalize`), so the session installs it on the
            // driver instead of letting every capture path invent its own URL.
            //
            // That link is the document's *identity*, not the address it was
            // opened by — the document may well have been navigated to with a
            // fragment or a tracking query this normalization drops.  The raw
            // address travels beside it as `link[rel=href]` (see JsoupParser), so
            // a consumer that wants to re-open the page has both, and should
            // prefer the href.
            (driver as? Browser4WebDriver)?.pageUrlNormalizer = { url ->
                runCatching { normalize(url).takeIf { it.isNotNil }?.urlString }.getOrNull()
            }
        }
    }

    override fun bindBrowser(browser: Browser) {
        sessionConfig.putBean(browser)
        closableObjects.add(browser)
    }

    override fun unbindDriver(driver: WebDriver) {
        sessionConfig.removeBean(driver)
    }

    override fun unbindBrowser(browser: Browser) {
        sessionConfig.removeBean(browser)
        closableObjects.remove(browser)
    }

    override suspend fun load(url: String): WebPage = load(url, options())

    override suspend fun load(url: String, args: String): WebPage = load(url, options(args))

    override suspend fun load(url: String, options: LoadOptions): WebPage = load(normalize(url, options))

    override suspend fun load(url: UrlAware): WebPage = load(normalize(url, options()))

    override suspend fun load(url: UrlAware, args: String): WebPage = load(normalize(url, options(args)))

    override suspend fun load(url: UrlAware, options: LoadOptions): WebPage = load(normalize(url, options))

    override suspend fun load(url: NormURL): WebPage {
        if (!enablePDCache) {
            return context.load(url)
        }

        return createPageWithCachedCoreOrNull(url) ?: loadAndCache(url)
    }

    override suspend fun loadDeferred(url: String, args: String) = loadDeferred(normalize(url, options(args)))

    override suspend fun loadDeferred(url: String, options: LoadOptions) = loadDeferred(normalize(url, options))

    override suspend fun loadDeferred(url: UrlAware, args: String): WebPage =
        loadDeferred(normalize(url, options(args)))

    override suspend fun loadDeferred(url: UrlAware, options: LoadOptions): WebPage =
        loadDeferred(normalize(url, options))

    override suspend fun loadDeferred(url: NormURL): WebPage {
        if (!enablePDCache) {
            return context.loadDeferred(url)
        }

        return createPageWithCachedCoreOrNull(url) ?: loadAndCacheDeferred(url)
    }

    override fun loadAll(urls: Iterable<String>) = loadAll(urls, options())

    override fun loadAll(urls: Iterable<String>, args: String) = loadAll(urls, options(args))

    override fun loadAll(urls: Iterable<String>, options: LoadOptions) = loadAll(normalize(urls, options))

    override fun loadAll(urls: Collection<UrlAware>) = loadAll(urls, options())

    override fun loadAll(urls: Collection<UrlAware>, args: String) = loadAll(urls, options(args))

    override fun loadAll(urls: Collection<UrlAware>, options: LoadOptions) = loadAll(normalize(urls, options))

    override fun loadAll(normUrls: List<NormURL>) = context.loadAll(normUrls)

    override fun loadAsync(url: String) = loadAsync(normalize(url))

    override fun loadAsync(url: String, args: String) = loadAsync(normalize(url, args))

    override fun loadAsync(url: String, options: LoadOptions) = loadAsync(normalize(url, options))

    override fun loadAsync(url: UrlAware) = loadAsync(normalize(url))

    override fun loadAsync(url: UrlAware, args: String) = loadAsync(normalize(url, args))

    override fun loadAsync(url: UrlAware, options: LoadOptions) = loadAsync(normalize(url, options))

    override fun loadAsync(url: NormURL) = context.loadAsync(url)

    override fun loadAllAsync(urls: Iterable<String>) = loadAllAsync(normalize(urls))

    override fun loadAllAsync(urls: Iterable<String>, args: String) = loadAllAsync(normalize(urls, args))

    override fun loadAllAsync(urls: Iterable<String>, options: LoadOptions) = loadAllAsync(normalize(urls, options))

    override fun loadAllAsync(urls: Collection<UrlAware>) = loadAllAsync(normalize(urls))

    override fun loadAllAsync(urls: Collection<UrlAware>, args: String) = loadAllAsync(normalize(urls, args))

    override fun loadAllAsync(urls: Collection<UrlAware>, options: LoadOptions) = loadAllAsync(normalize(urls, options))

    override fun loadAllAsync(urls: List<NormURL>) = context.loadAllAsync(urls)

    override fun submit(url: String) = submit(PlainUrl(url))

    override fun submit(url: String, args: String) = submit(PlainUrl(url, args))

    override fun submit(url: String, options: LoadOptions) =
        submit(ListenableHyperlink(url, "", args = options.toString(), eventHandlers = options.eventHandlers))

    override fun submit(url: UrlAware) = submit(url, "")

    override fun submit(url: UrlAware, args: String) =
        also { context.submit(url.also { it.args = LoadOptions.normalize(url.args, args) }) }

    override fun submitAll(urls: Iterable<String>) = submitAll(urls.map { PlainUrl(it) })

    override fun submitAll(urls: Iterable<String>, args: String) = submitAll(urls.map { PlainUrl(it, args) })

    override fun submitAll(urls: Iterable<String>, options: LoadOptions) =
        submitAll(urls.map {
            ListenableHyperlink(
                it,
                "",
                args = options.toString(),
                eventHandlers = options.eventHandlers
            )
        })

    override fun submitAll(urls: Collection<UrlAware>) = also { context.submitAll(urls) }

    override fun submitAll(urls: Collection<UrlAware>, args: String) =
        also { context.submitAll(urls.onEach { it.args = LoadOptions.normalize(it.args, args) }) }

    override suspend fun loadOutPages(portalUrl: String, args: String) = loadOutPages(portalUrl, options(args))

    override suspend fun loadOutPages(portalUrl: String, options: LoadOptions) = loadOutPages(PlainUrl(portalUrl), options)

    override suspend fun loadOutPages(portalUrl: UrlAware, args: String) = loadOutPages(portalUrl, options(args))

    override suspend fun loadOutPages(portalUrl: UrlAware, options: LoadOptions) = loadOutPages0(portalUrl, options)

    override suspend fun submitForOutPages(portalUrl: String, args: String) = submitForOutPages(portalUrl, options(args))

    override suspend fun submitForOutPages(portalUrl: String, options: LoadOptions) =
        submitForOutPages(PlainUrl(portalUrl), options)

    override suspend fun submitForOutPages(portalUrl: UrlAware, args: String) = submitForOutPages(portalUrl, options(args))

    override suspend fun submitForOutPages(portalUrl: UrlAware, options: LoadOptions) = submitForOutPages0(portalUrl, options)

    override suspend fun loadOutPagesAsync(portalUrl: String, args: String) = loadOutPagesAsync(portalUrl, options(args))

    override suspend fun loadOutPagesAsync(portalUrl: String, options: LoadOptions) = loadOutPagesAsync0(portalUrl, options)

    override suspend fun loadResource(url: String, referrer: String) = loadResource(url, referrer, options())

    override suspend fun loadResource(url: String, referrer: String, args: String) = loadResource(url, referrer, options(args))

    override suspend fun loadResource(url: String, referrer: String, options: LoadOptions) =
        load(url, options.apply { isResource = true }.also { it.referrer = referrer })

    override suspend fun loadResourceDeferred(url: String, referrer: String) =
        loadResourceDeferred(url, referrer, options())

    override suspend fun loadResourceDeferred(url: String, referrer: String, args: String) =
        loadResourceDeferred(url, referrer, options(args))

    override suspend fun loadResourceDeferred(url: String, referrer: String, options: LoadOptions) =
        loadDeferred(url, options.apply { isResource = true }.also { it.referrer = referrer })

    override fun parse(page: WebPage) = parse0(page, false)

    override fun parse(page: WebPage, noCache: Boolean) = parse0(page, noCache)

    override suspend fun loadDocument(url: String) = parse(load(url))

    override suspend fun loadDocument(url: String, args: String) = parse(load(url, args))

    override suspend fun loadDocument(url: String, options: LoadOptions) = parse(load(url, options))

    override suspend fun loadDocument(url: UrlAware) = parse(load(url))

    override suspend fun loadDocument(url: UrlAware, args: String) = parse(load(url, args))

    override suspend fun loadDocument(url: UrlAware, options: LoadOptions) = parse(load(url, options))

    override suspend fun loadDocument(url: NormURL) = parse(load(url))

    override fun extract(document: FeaturedDocument, fieldSelectors: Iterable<String>): Map<String, String?> {
        return fieldSelectors.associateWith { document.selectFirstOrNull(it)?.text() }
    }

    override fun extract(
        document: FeaturedDocument,
        restrictSelector: String,
        fieldSelectors: Iterable<String>
    ): List<Map<String, String?>> {
        return document.select(restrictSelector).map { ele ->
            fieldSelectors.associateWith { ele.selectFirstOrNull(it)?.text() }
        }
    }

    override fun extract(document: FeaturedDocument, fieldSelectors: Map<String, String>): Map<String, String?> {
        return fieldSelectors.entries.associate { it.key to document.selectFirstOrNull(it.value)?.text() }
    }

    override fun extract(
        document: FeaturedDocument,
        restrictSelector: String,
        fieldSelectors: Map<String, String>
    ): List<Map<String, String?>> {
        return document.select(restrictSelector).map { ele ->
            fieldSelectors.entries.associate { it.key to ele.selectFirstOrNull(it.value)?.text() }
        }
    }

    override suspend fun scrape(url: String, args: String, fieldSelectors: Iterable<String>): Map<String, String?> =
        scrape(url, options(args), fieldSelectors)

    override suspend fun scrape(url: String, options: LoadOptions, fieldSelectors: Iterable<String>): Map<String, String?> {
        val document = loadDocument(url, options)
        return fieldSelectors.associateWith { document.selectFirstOrNull(it)?.text() }
    }

    override suspend fun scrape(url: String, args: String, fieldSelectors: Map<String, String>): Map<String, String?> =
        scrape(url, options(args), fieldSelectors)

    override suspend fun scrape(url: String, options: LoadOptions, fieldSelectors: Map<String, String>): Map<String, String?> {
        val document = loadDocument(url, options)
        return fieldSelectors.entries.associate { it.key to document.selectFirstOrNull(it.value)?.text() }
    }

    override suspend fun scrape(
        url: String, args: String, restrictSelector: String, fieldSelectors: Iterable<String>
    ): List<Map<String, String?>> = scrape(url, options(args), restrictSelector, fieldSelectors)

    override suspend fun scrape(
        url: String, options: LoadOptions, restrictSelector: String, fieldSelectors: Iterable<String>
    ): List<Map<String, String?>> {
        return loadDocument(url, options).select(restrictSelector).map { ele ->
            fieldSelectors.associateWith { ele.selectFirstOrNull(it)?.text() }
        }
    }

    override suspend fun scrape(
        url: String, args: String, restrictSelector: String, fieldSelectors: Map<String, String>
    ): List<Map<String, String?>> = scrape(url, options(args), restrictSelector, fieldSelectors)

    override suspend fun scrape(
        url: String, options: LoadOptions, restrictSelector: String, fieldSelectors: Map<String, String>
    ): List<Map<String, String?>> {
        return loadDocument(url, options).select(restrictSelector).map { ele ->
            fieldSelectors.entries.associate { it.key to ele.selectFirstOrNull(it.value)?.text() }
        }
    }

    override suspend fun scrapeOutPages(portalUrl: String, args: String, fieldSelectors: Iterable<String>) =
        scrapeOutPages(portalUrl, args, ":root", fieldSelectors)

    override suspend fun scrapeOutPages(portalUrl: String, options: LoadOptions, fieldSelectors: Iterable<String>) =
        scrapeOutPages(portalUrl, options, ":root", fieldSelectors)

    override suspend fun scrapeOutPages(
        portalUrl: String, args: String, restrictSelector: String, fieldSelectors: Iterable<String>
    ): List<Map<String, String?>> {
        return loadOutPages(portalUrl, args).asSequence().map { parse(it) }
            .mapNotNull { it.selectFirstOrNull(restrictSelector) }
            .map { ele -> fieldSelectors.associateWith { ele.firstTextOrNull(it) } }
            .toList()
    }

    override suspend fun scrapeOutPages(
        portalUrl: String, options: LoadOptions, restrictSelector: String, fieldSelectors: Iterable<String>
    ): List<Map<String, String?>> {
        return loadOutPages(portalUrl, options).asSequence().map { parse(it) }
            .mapNotNull { it.selectFirstOrNull(restrictSelector) }
            .map { ele -> fieldSelectors.associateWith { ele.firstTextOrNull(it) } }
            .toList()
    }

    override suspend fun scrapeOutPages(portalUrl: String, args: String, fieldSelectors: Map<String, String>) =
        scrapeOutPages(portalUrl, args, ":root", fieldSelectors)

    override suspend fun scrapeOutPages(
        portalUrl: String, options: LoadOptions, fieldSelectors: Map<String, String>
    ): List<Map<String, String?>> = scrapeOutPages(portalUrl, options, ":root", fieldSelectors)

    override suspend fun scrapeOutPages(
        portalUrl: String, args: String, restrictSelector: String, fieldSelectors: Map<String, String>
    ): List<Map<String, String?>> {
        return loadOutPages(portalUrl, args).asSequence().map { parse(it) }
            .mapNotNull { it.selectFirstOrNull(restrictSelector) }
            .map { ele -> fieldSelectors.entries.associate { it.key to ele.firstTextOrNull(it.value) } }
            .toList()
    }

    override suspend fun scrapeOutPages(
        portalUrl: String, options: LoadOptions, restrictSelector: String, fieldSelectors: Map<String, String>
    ): List<Map<String, String?>> {
        return loadOutPages(portalUrl, options).asSequence().map { parse(it) }
            .mapNotNull { it.selectFirstOrNull(restrictSelector) }
            .map { ele -> fieldSelectors.entries.associate { it.key to ele.firstTextOrNull(it.value) } }
            .toList()
    }

    override suspend fun chat(prompt: String): ModelResponse = context.chat(prompt)

    override suspend fun chat(prompt: String, page: WebPage) = chat(
        prompt +
                "\n\nThere is the source code of the page:\n\n\n" + page.contentAsString
    )

    override suspend fun chat(prompt: String, document: FeaturedDocument) = chat(
        prompt +
                "\n\nThere is the text content of the page:\n\n\n" + document.text
    )

    override suspend fun chat(prompt: String, element: Element) = chat(
        prompt +
                "\n\nThere is the text content of the selected element:\n\n\n" + element.text()
    )

    override fun data(name: String): Any? = let { dataCache[name] }

    override fun data(name: String, value: Any) = run { dataCache[name] = value }

    override suspend fun delete(url: String) = ensureActive { context.delete(url) }

    override suspend fun flush() = ensureActive { context.webDb.flush() }

    override suspend fun persist(page: WebPage) = ensureActive { context.webDb.put(page) }

    override suspend fun export(page: WebPage) = export(page, "")

    override suspend fun export(page: WebPage, ident: String): Path {
        val filename = AppPaths.fromUri(page.url, "", ".htm")
        val path = WEB_CACHE_DIR.resolve("export").resolve(ident).resolve(filename)
        return AppFiles.saveTo(page.contentAsString, path, true)
    }

    override suspend fun exportTo(page: WebPage, path: Path): Path {
        return AppFiles.saveTo(page.contentAsString, path, true)
    }

    override suspend fun export(doc: FeaturedDocument) = export(doc, "")

    override suspend fun export(doc: FeaturedDocument, ident: String): Path {
        val filename = AppPaths.fromUri(doc.baseURI, "", ".htm")
        val path = WEB_CACHE_DIR.resolve("export").resolve(ident).resolve(filename)
        return AppFiles.saveTo(doc.outerHtml, path, true)
    }

    override suspend fun exportTo(doc: FeaturedDocument, path: Path): Path {
        return AppFiles.saveTo(doc.outerHtml.toByteArray(), path, true)
    }

    override fun equals(other: Any?) = other === this || (other is PulsarSession && other.id == id)

    override fun hashCode(): Int = uuid.hashCode()

    override fun toString(): String = "#$id"

    override fun close() {
        if (closed.compareAndSet(false, true)) {
            val startTime = Instant.now()

            boundBrowser?.let { unbindBrowser(it) }
            boundDriver?.let { unbindDriver(it) }

            closableObjects.forEach {
                runCatching { it.close() }.onFailure { warnForClose(this, it) }
            }
            closableObjects.clear()

            val elapsed = DateTimes.elapsedTime(startTime)
            logger.info("PulsarSession is closed in {} | #{} | {}#{}", elapsed, display, this.javaClass.name, hashCode())
        }
    }

    private fun parse0(page: WebPage, noCache: Boolean = false): FeaturedDocument {
        val nil = FeaturedDocument.NIL

        if (page.isNil) {
            return nil
        }

        if (noCache) {
            return context.parse(page) ?: nil
        }

        val document = documentCacheOrNull?.getDatum(page.url)
        if (document != null) {
            documentCacheHits.incrementAndGet()
            return document
        }

        return context.parse(page) ?: nil
    }

    private suspend fun loadAndCache(normURL: NormURL): WebPage {
        return context.load(normURL).also {
            pageCacheOrNull?.putDatum(it.url, it)
        }
    }

    private suspend fun loadAndCacheDeferred(normURL: NormURL): WebPage {
        return context.loadDeferred(normURL).also {
            pageCacheOrNull?.putDatum(it.url, it)
        }
    }

    /**
     * Create page with cached core, but not metadata. If the page might be changed, it should be fetched again.
     *
     * If the loading is not a read-only-loading, which might modify the page status, or the loading have event handlers,
     * in such cases, we must render the page in the browser again.
     *
     * TODO: handle the session cache and the FetchComponent cache
     * */
    private fun createPageWithCachedCoreOrNull(normURL: NormURL): WebPage? {
        if (!normURL.options.readonly) {
            return null
        }

        // We have events to handle, so do not use the cached version
        if (normURL.options.rawEvent != null) {
            return null
        }

        val cachedPage = getCachedPageOrNull(normURL)
        val page = FetchEntry.createPageShell(normURL)

        if (cachedPage != null) {
            // the cached page can be or not be persisted, but not guaranteed
            // if a page is loaded from cache, the content remains unchanged and should not persist to database
            require(cachedPage is GoraWebPage)
            require(page is GoraWebPage)
            page.unsafeSetGPage(cachedPage.unbox())

            page.isCached = true
            page.tmpContent = cachedPage.tmpContent
            page.args = normURL.args

            return page
        }

        return null
    }

    private fun getCachedPageOrNull(normURL: NormURL): WebPage? {
        val url = normURL.urlString
        val options = normURL.options
        if (options.refresh) {
            // refresh the page, do not take cached version
            return null
        }

        val now = Instant.now()
        val page = pageCacheOrNull?.getDatum(url, options.expires, now) ?: return null
        if (!options.isExpired(page.prevFetchTime)) {
            pageCacheHits.incrementAndGet()
            return page
        }

        return null
    }

    private fun parseNormalizedLink(ele: Element, normalize: Boolean = false, ignoreQuery: Boolean = false): String? {
        var link = ele.attr("abs:href").takeIf { it.startsWith("http") } ?: return null
        if (normalize) {
            link = normalizeOrNull(link)?.urlString ?: return null
        }

        link = link.takeUnless { ignoreQuery } ?: URLUtils.getUrlWithoutParameters(link)
        // Everything from the first sharp on is a fragment, never part of the resource: use
        // substringBefore, not substringBeforeLast, or `http://h/p#a#b` keeps `#a` — an id no
        // browser would ever request. (CrawlSupport.normalizeForVisit strips it the same way.)
        return link.substringBefore("#")
    }

    private suspend fun loadOutPages0(portalUrl: UrlAware, options: LoadOptions): List<WebPage> {
        val normURL = normalize(portalUrl, options)
        val opts = normURL.options

        val selector = opts.outLinkSelectorOrNull ?: return listOf()
        val itemOpts = normURL.options.createItemOptions()

        require(normURL.options.rawEvent == options.rawEvent)
        require(options.rawItemEvent == itemOpts.rawEvent)

        val links = loadDocument(normURL)
            .select(selector) { parseNormalizedLink(it, !opts.noNorm, opts.ignoreUrlQuery) }
            .mapNotNullTo(mutableSetOf()) { it }
            .take(opts.topLinks)

        return loadAll(links, itemOpts)
    }

    private suspend fun submitForOutPages0(portalUrl: UrlAware, options: LoadOptions): AbstractPulsarSession {
        val normURL = normalize(portalUrl, options)
        val opts = normURL.options
        val selector = opts.outLinkSelectorOrNull ?: return this
        val itemOpts = normURL.options.createItemOptions()

        val outLinks = loadDocument(normURL)
            .select(selector) { parseNormalizedLink(it, !opts.noNorm, opts.ignoreUrlQuery) }
            .mapNotNullTo(mutableSetOf()) { it }
            .take(opts.topLinks)
            // The load options travel as a field, not as text appended to the url: the url parser
            // would treat a '#' in a selector as a fragment and drop the option with the rest.
            .map { ListenableHyperlink(it, "", args = itemOpts.toString()) }
            .onEach { link -> itemOpts.rawEvent?.let { link.eventHandlers = it } }

        submitAll(outLinks)

        return this
    }

    private suspend fun loadOutPagesAsync0(portalUrl: String, options: LoadOptions): List<CompletableFuture<WebPage>> {
        val normURL = normalize(portalUrl, options)
        val opts = normURL.options
        val itemOpts = normURL.options.createItemOptions()
        val selector = opts.outLinkSelectorOrNull ?: return listOf()

        val outLinks = loadDocument(normURL)
            .select(selector) { parseNormalizedLink(it, !opts.noNorm, opts.ignoreUrlQuery) }
            .mapNotNullTo(mutableSetOf()) { it }
            .take(opts.topLinks)
            .map { NormURL(it, itemOpts) }

        return loadAllAsync(outLinks)
    }

    private fun <T> ensureActive(action: () -> T): T =
        if (isActive) action() else throw IllegalApplicationStateException("Pulsar session is not alive")

    private fun <T> ensureActive(defaultValue: T, action: () -> T): T = defaultValue.takeIf { !isActive } ?: action()
}
