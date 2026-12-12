package ai.platon.pulsar.rest.api.service.crawl

import ai.platon.browser4.common.B4Constants.BROWSER_CHANNEL
import ai.platon.browser4.common.B4Constants.DEFAULT_SESSION_ID
import ai.platon.pulsar.api.Browser
import ai.platon.pulsar.rest.session.PulsarSessionManager
import ai.platon.pulsar.skeleton.PulsarSettings
import ai.platon.pulsar.skeleton.session.PulsarSession
import org.slf4j.LoggerFactory

/**
 * The browser a crawl's pages are fetched with, and who owns it.
 *
 * A crawl fetches through [session], and the `Browser` bean carried by that
 * session's config is what the fetch layer resolves first (see
 * `PrivacyManagedBrowserFetcher.getSpecifiedBrowser`): every page load leases a
 * tab from *that* browser, so the crawl reads the site with the profile the
 * caller asked for — its cookies, its locale, its delivery location — and the
 * tabs are still independent, so `--parallel` keeps working.
 *
 * @param session the session the rounds load through; it is only ever used for
 *   its config, and it never holds the caller's driver
 * @param browser the browser the loads are pinned to, or null when it cannot be
 *   resolved (the caller then keeps the historical pool-driven behaviour)
 * @param owned whether this binding created the session *and* the browser; an
 *   owned binding is closed when the crawl finishes, a borrowed one is left
 *   exactly as the caller had it
 * @param description a one-line, human-readable account of what was bound, for
 *   the crawl's log
 */
internal data class CrawlSessionBinding(
    val session: PulsarSession,
    val browser: Browser?,
    val owned: Boolean,
    val description: String,
)

/**
 * The crawl was told to fetch through a session that names its own browser
 * channel, and that browser could not be resolved.
 *
 * Falling back to the shared driver pool would answer with a *different* engine
 * than the one the caller asked for — a moli crawl would quietly run on Chrome,
 * and an unrelated Chrome failure (a locked profile, `exit code 21`) could drag
 * it down.  Failing the seed with this reason keeps the crawl honest and keeps
 * the failure inside the task instead of stalling it.
 */
internal class CrawlBrowserBindingException(message: String, cause: Throwable? = null) :
    IllegalStateException(message, cause)

/**
 * Resolves the browser context a crawl runs in.
 *
 * Three modes, in the order [CrawlRequest] documents them:
 *
 *  * `profile = "<user data dir>"` — launch a browser on that directory, owned by
 *    the crawl and closed with it;
 *  * `sessionId = "<name>"` — borrow the browser of an existing session (a named
 *    session, or the DEFAULT session — which is also the default when neither
 *    field is set), so a crawl reads the site with the profile the user already
 *    browsed and warmed;
 *  * neither — the same as `sessionId = DEFAULT`.
 *
 * The borrowed browser is **not** taken over: the crawl gets its own session that
 * carries nothing but the `Browser` bean, so the caller's session keeps its tab,
 * its URL and its bound driver, and the crawl cannot close it.  Only an owned
 * binding is released by the caller.
 */
internal class CrawlSessionBinder(
    private val sessionManager: PulsarSessionManager,
) {
    private val logger = LoggerFactory.getLogger(CrawlSessionBinder::class.java)

    /**
     * Bind the browser this crawl should fetch with.
     *
     * @return the binding, or null when it cannot be resolved (no browser could
     *   be launched for the requested profile/session); the crawl then falls back
     *   to the historical pool-driven fetch instead of failing the whole task
     * @throws CrawlBrowserBindingException when the named session carries its own
     *   `browser.channel` and that browser cannot be resolved — the shared pool
     *   would serve the request with a *different* engine, so there is no
     *   acceptable fallback and the seed must fail with the real reason
     */
    fun bind(taskId: String, request: CrawlRequest): CrawlSessionBinding? {
        val profile = request.profile?.trim()?.takeIf { it.isNotEmpty() }
        val requestedSession = requestedSessionName(request)

        return try {
            if (profile != null) {
                bindPinnedProfile(taskId, profile)
            } else {
                bindSession(taskId, requestedSession)
            }
        } catch (e: CrawlBrowserBindingException) {
            logger.error("Crawl {}: {}", taskId, e.message)
            throw e
        } catch (e: Exception) {
            logger.warn(
                "Crawl {}: could not bind a browser for profile='{}' session='{}' ({}); " +
                    "falling back to the driver pool",
                taskId, profile, requestedSession, e.message
            )
            null
        }
    }

    /**
     * Launch a browser on an explicit Chrome user-data directory and load through
     * it.  The crawl owns both the session and the browser, so both are closed
     * when the crawl finishes.
     */
    private fun bindPinnedProfile(taskId: String, profile: String): CrawlSessionBinding {
        val session = sessionManager.agenticContext.createSession(
            PulsarSettings(label = crawlSessionLabel(taskId), profilePath = profile)
        )
        // The driver is only the handle that launches the browser on `profile`;
        // it is unbound again so the loads lease independent tabs from the browser
        // instead of queueing on one tab.
        val driver = session.createBoundDriver()
        val browser = driver.browser
        session.unbindDriver(driver)

        logger.info(
            "Crawl {}: fetching through profile '{}' (browser id {}, context dir {})",
            taskId, profile, browser.id, runCatching { browser.id.profile.contextDir }.getOrNull()
        )

        return CrawlSessionBinding(
            session = session,
            browser = browser,
            owned = true,
            description = "profile $profile"
        )
    }

    /**
     * Which session the crawl reads the site with.
     *
     * Precedence: the explicit `fetchSession`, then the session the request was
     * addressed to (the MCP layer stamps it into `sessionId`), then the DEFAULT
     * session — so "a crawl reads the site with DEFAULT unless it is told otherwise"
     * is a property of this function, not of every caller.
     */
    internal fun requestedSessionName(request: CrawlRequest): String =
        listOf(request.fetchSession, request.sessionId)
            .firstNotNullOfOrNull { it?.trim()?.takeIf(String::isNotEmpty) }
            ?: DEFAULT_SESSION_ID

    /**
     * Borrow the browser of [sessionId] (DEFAULT when the crawl did not name one).
     *
     * The session is resolved through [PulsarSessionManager], so a named session
     * keeps its dedicated profile directory and the DEFAULT session is the same
     * one `open`/`goto` drove.
     *
     * The session's channel travels with the crawl: it is copied into the crawl's
     * own session config so pages that end up on the pool path still resolve the
     * engine the caller asked for (`ChannelAwareBrowserFetcher`); and when the
     * session names a channel, a failure to resolve its browser fails the seed
     * instead of falling back to the shared — usually Chrome — pool.
     */
    private fun bindSession(taskId: String, sessionId: String): CrawlSessionBinding {
        val managed = sessionManager.getOrCreateSession(sessionId)
        val target = managed.agenticSession
        val channel = target.sessionConfig.get(BROWSER_CHANNEL)?.trim()?.takeIf { it.isNotEmpty() }

        val browser = try {
            target.boundBrowser ?: target.getOrCreateBoundDriver().browser
        } catch (e: Exception) {
            if (channel == null) {
                // No channel named: the pool serves the same engine, so the historical
                // fallback is still the least destructive outcome (see bind()).
                throw e
            }
            throw CrawlBrowserBindingException(
                "SESSION_BROWSER_UNAVAILABLE: the crawl was told to fetch through session " +
                    "'$sessionId' on channel '$channel', but that browser could not be resolved " +
                    "(${e.message}). Refusing to fall back to the shared driver pool, which would " +
                    "fetch with a different browser. If another Browser4-managed '$channel' browser " +
                    "is still running on the same profile, stop it and retry.",
                e
            )
        }

        // The crawl's own session carries the browser bean and nothing else: no
        // driver, so concurrent loads lease their own tabs; and the bean is put
        // directly (not via bindBrowser) so closing this session cannot close a
        // browser the caller still owns.  The channel is carried too, so a load that
        // does reach the fetch layer without the bean still resolves the same engine.
        val session = sessionManager.agenticContext.createSession(
            PulsarSettings(label = crawlSessionLabel(taskId), channel = channel)
        )
        session.sessionConfig.putBean(browser)

        logger.info(
            "Crawl {}: fetching through session '{}' (browser id {}, context dir {})",
            taskId, sessionId, browser.id, runCatching { browser.id.profile.contextDir }.getOrNull()
        )

        return CrawlSessionBinding(
            session = session,
            browser = browser,
            owned = false,
            description = "session $sessionId"
        )
    }
}
