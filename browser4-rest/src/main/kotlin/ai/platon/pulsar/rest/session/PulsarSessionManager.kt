package ai.platon.pulsar.rest.session

import ai.platon.pulsar.api.BrowserId
import ai.platon.pulsar.api.WebDriver
import ai.platon.pulsar.chrome.Browser4WebDriver
import ai.platon.pulsar.chrome.PulsarBrowser
import ai.platon.pulsar.chrome.PulsarWebDriver
import ai.platon.pulsar.chrome.network.NetworkObserver
import ai.platon.pulsar.chrome.network.RouteManager
import ai.platon.pulsar.chrome.protocol.transport.ExtensionChromeService
import ai.platon.pulsar.chrome.protocol.transport.ExtensionMessageSender
import ai.platon.pulsar.chrome.session.BrowserProcessReaper
import ai.platon.pulsar.chrome.session.ProcessTermination
import ai.platon.pulsar.chrome.session.ProcessTerminationReport
import ai.platon.pulsar.chrome.session.ProfileCleanup
import ai.platon.pulsar.chrome.session.ProfileCleanupReport
import ai.platon.pulsar.chrome.session.SessionProfileReaper
import ai.platon.pulsar.common.AppPaths
import ai.platon.browser4.common.B4Constants.ATTACHED_CAPABILITY
import ai.platon.browser4.common.B4Constants.BROWSER_CHANNEL
import ai.platon.browser4.common.B4Constants.BROWSER_PROFILE_MODE
import ai.platon.browser4.common.B4Constants.CHANNEL_CAPABILITY
import ai.platon.browser4.common.B4Constants.CONTEXT_DIR_CAPABILITY
import ai.platon.browser4.common.B4Constants.DEFAULT_SESSION_ID
import ai.platon.browser4.common.B4Constants.PROFILE_MODE_CAPABILITY
import ai.platon.browser4.common.B4Constants.PROFILE_PATH_CAPABILITY
import ai.platon.browser4.common.B4Constants.SESSION_ID_CAPABILITY
import ai.platon.browser4.common.B4Constants.SWARM_SESSION_ID
import ai.platon.pulsar.agentic.AgenticSession
import ai.platon.pulsar.agentic.context.AbstractAgenticContext
import ai.platon.pulsar.agentic.context.AgenticContext
import ai.platon.pulsar.agentic.context.AgenticContexts
import ai.platon.pulsar.agentic.tools.AttachFailureException
import ai.platon.pulsar.agentic.tools.ToolErrorCode
import ai.platon.pulsar.api.AbstractBrowser
import ai.platon.pulsar.api.AbstractWebDriver
import ai.platon.pulsar.api.model.BrowserSettings
import ai.platon.pulsar.common.CheckState
import ai.platon.pulsar.common.browser.BrowserProfileMode
import ai.platon.pulsar.common.browser.BrowserType
import ai.platon.pulsar.common.config.CapabilityTypes.BROWSER_CONTEXT_MODE
import ai.platon.pulsar.common.serialize.json.pulsarObjectMapper
import ai.platon.pulsar.core.api.PulsarSettings
import ai.platon.pulsar.protocol.browser.attach.CdpBrowserConnectorRegistry
import ai.platon.pulsar.protocol.browser.resolver.BrowserBinaryResolverRegistry
import ai.platon.pulsar.skeleton.session.choosePageTab
import kotlinx.coroutines.runBlocking
import org.slf4j.LoggerFactory
import java.io.Closeable
import java.net.URI
import java.net.http.HttpClient
import java.net.http.HttpRequest
import java.net.http.HttpResponse
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardCopyOption
import java.time.Duration
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.TimeUnit

/**
 * Manages AgenticSession-backed browser sessions and their lifecycle.
 *
 * This component is framework-agnostic and can be wired manually or exposed
 * through an external dependency injection container.
 *
 * # Session lifecycle
 *
 * - Sessions live **in memory only** — a backend restart loses every session
 *   (clients detect this via `list_sessions` and recreate on next use).
 * - Non-default sessions that have not been accessed for longer than
 *   [idleSessionTimeout] (default 4 hours) are reaped automatically by an
 *   internal idle reaper.  The default session, the shared swarm session and
 *   all attached (CDP / extension) sessions are **never** reaped.
 * - Unhealthy Browser4-launched sessions are recreated transparently on the
 *   next access (same session ID, fresh browser); attached sessions are never
 *   recreated implicitly.
 */
/**
 * How long a health verdict may be reused by the CDP liveness gate, ms.
 *
 * The tool dispatcher resolves a session's health immediately before the gate, so a verdict
 * this fresh needs no second probe; anything older is re-checked. Kept short on purpose: a
 * browser or tab that dies inside the window makes the command itself fail with a CDP error,
 * which is the same outcome as before, only without the friendly typing.
 */
private const val ATTACHED_HEALTH_VERDICT_FRESH_MS = 500L

class PulsarSessionManager(
    val agenticContext: AgenticContext,
    /** Idle timeout after which non-default sessions are reaped. */
    private val idleSessionTimeout: Duration = DEFAULT_IDLE_SESSION_TIMEOUT,
    /**
     * Optional file for persisting the display-name → session-id mapping
     * across backend restarts.  When null, the mapping is in-memory only
     * (default for tests); when set, every mapping change is written through.
     */
    private val registryFile: Path? = null,
) : Closeable {
    private val logger = LoggerFactory.getLogger(PulsarSessionManager::class.java)

    /**
     * Reaps non-default sessions that have been idle for longer than
     * [idleSessionTimeout].
     *
     * The default session (the CLI's unnamed slot) is never reaped so
     * `open`-without-`-s` keeps reusing it across invocations.  The shared
     * swarm session is kept by design (it is shared across requests), and
     * attached (CDP / extension) sessions are kept because their browser is
     * external — tearing it down implicitly would sever the user's real
     * browser connection.
     *
     * @return the number of sessions reaped.
     */
    fun reapIdleSessions(): Int {
        val now = System.currentTimeMillis()
        val defaultSessionId = displayNameToSessionId[DEFAULT_SESSION_ID]
        val idleCandidates = sessions.entries.filter { (sessionId, session) ->
            !sessionId.equals(SWARM_SESSION_ID, ignoreCase = true) &&
                sessionId != defaultSessionId &&
                session.kind == SessionKind.BROWSER4_LAUNCHED &&
                now - session.lastAccessedAt > idleSessionTimeout.toMillis()
        }
        idleCandidates.forEach { (sessionId, session) ->
            logger.info(
                "Reaping idle session {} (idle for {} min, timeout {} min)",
                sessionId,
                (now - session.lastAccessedAt) / 60_000,
                idleSessionTimeout.toMinutes()
            )
            deleteSession(sessionId)
        }
        if (idleCandidates.isNotEmpty()) {
            logger.info("Reaped {} idle session(s)", idleCandidates.size)
        }
        return idleCandidates.size
    }

    private val sessions = ConcurrentHashMap<String, ManagedSession>()

    /**
     * Safety net for the browser process tree a session launched: the normal
     * close asks Chrome to exit, and this verifies (and, if needed, enforces)
     * that no process of that tree is left behind.
     */
    private val browserProcessReaper = BrowserProcessReaper()

    /** Maps display names (e.g. "DEFAULT") to UUID-based session IDs for consistent reuse. */
    private val displayNameToSessionId = ConcurrentHashMap<String, String>()

    /**
     * Periodic idle-session reaper.  Runs on a daemon thread so it never
     * blocks JVM shutdown; stopped in [shutdown].
     */
    private val idleReaperExecutor: ScheduledExecutorService =
        Executors.newSingleThreadScheduledExecutor { runnable ->
            Thread(runnable, "pulsar-session-idle-reaper").apply { isDaemon = true }
        }

    init {
        // Restore the display-name mapping across restarts (best effort).
        loadSessionRegistry()
        // Scan for idle sessions periodically.  The initial delay avoids doing
        // pointless work right after startup (nothing can be idle yet).
        idleReaperExecutor.scheduleWithFixedDelay(
            {
                runCatching { reapIdleSessions() }.onFailure { e ->
                    logger.warn("Idle session reaper failed: {}", e.message, e)
                }
            },
            IDLE_REAP_INITIAL_DELAY_MINUTES,
            IDLE_REAP_INTERVAL_MINUTES,
            TimeUnit.MINUTES
        )
    }

    // ------------------------------------------------------------------
    // Display-name registry persistence
    // ------------------------------------------------------------------

    /**
     * Loads the display-name → session-id mapping from [registryFile], if
     * configured.  Restored entries whose sessions no longer exist are simply
     * reused (same UUID) the next time the display name is opened — the UUID
     * identity is preserved even though the browser state is gone.
     */
    private fun loadSessionRegistry() {
        val file = registryFile ?: return
        runCatching {
            if (Files.exists(file)) {
                val raw = Files.readString(file)
                val parsed = pulsarObjectMapper().readValue(raw, Map::class.java)
                parsed.forEach { (key, value) ->
                    val name = key?.toString()?.takeIf { it.isNotBlank() } ?: return@forEach
                    val sessionId = value?.toString()?.takeIf { it.isNotBlank() } ?: return@forEach
                    displayNameToSessionId.putIfAbsent(name, sessionId)
                }
                logger.info("Loaded {} display-name mappings from session registry {}", displayNameToSessionId.size, file)
            }
        }.onFailure { e ->
            logger.warn("Failed to load session registry from {}: {}", file, e.message)
        }
    }

    /**
     * Writes the display-name → session-id mapping to [registryFile] (atomic
     * temp-file + rename).  Best effort — a failed write is logged, never
     * thrown, so session operations are not blocked by disk issues.
     */
    private fun persistSessionRegistry() {
        val file = registryFile ?: return
        runCatching {
            file.parent?.let(Files::createDirectories)
            val json = pulsarObjectMapper().writeValueAsString(displayNameToSessionId)
            val tmp = file.resolveSibling("${file.fileName}.tmp")
            Files.writeString(tmp, json)
            Files.move(tmp, file, StandardCopyOption.REPLACE_EXISTING)
        }.onFailure { e ->
            logger.warn("Failed to persist session registry to {}: {}", file, e.message)
        }
    }

    /**
     * The swarm session is a special session that used for swarm use cases. It is created on demand and shared
     * across all requests that specify the swarm session ID. The profile mode is pinned to SEQUENTIAL or TEMPORARY
     * based on the input capabilities, but defaults to SEQUENTIAL if not specified or invalid. The swarm session
     * is designed to be shared across multiple requests, so it should not be recreated if it already exists.
     * The capabilities can be used to create the swarm session profile if the swarm session does not exist,
     * or will be ignored if the swarm session is already exists.
     *
     * The swarm session may launch multiple browser contexts, each browser context isolated and has its own profile,
     * but all browser contexts share the same session-level profile which is determined by the profile mode.
     * */
    fun ensureSwarmSession(capabilities: Map<String, String?>? = null): ManagedSession {
        val sessionId = SWARM_SESSION_ID
        // `profileSession` / `profilePath` pin the profile the swarm browsers launch on;
        // they are translated here (not in a controller) because every entry point —
        // `POST /api/swarm`, the `open_session` MCP tool the CLI uses, and anything that
        // creates the SWARM session directly — must honour them.
        val pinnedCapabilities = resolveSwarmProfile(capabilities)
        val normalizedCapabilities = normalizeCapabilities(sessionId, pinnedCapabilities).toMutableMap()
        normalizedCapabilities[SESSION_ID_CAPABILITY] = sessionId
        // normalizedCapabilities[BROWSER_PROFILE_MODE] = browserProfileMode

        // A session-level channel is honoured end to end now (ChannelAwareBrowserFetcher builds
        // channel-scoped browser components), so the concurrency ceiling must come from the
        // engine the session asked for — moli allows one page in flight even on a Chrome-default
        // backend (issue #664 / I1, I4).
        val requestedChannel = normalizedCapabilities[CHANNEL_CAPABILITY]?.trim()?.takeIf { it.isNotEmpty() }
        val serverChannel = runCatching {
            (agenticContext as? AbstractAgenticContext)?.configuration?.get(BROWSER_CHANNEL)
        }.getOrNull()
        val concurrencyChannel = requestedChannel ?: serverChannel

        // Clamp BEFORE parsing so the settings the swarm session is built with already carry the
        // limit, instead of letting the pool thrash and return empty pages (#664 / I4).
        clampSwarmConcurrency(normalizedCapabilities, engineMaxConcurrentPages(concurrencyChannel))?.let { note ->
            logger.warn("Swarm session {} on '{}': {}", sessionId, concurrencyChannel ?: "chrome", note)
        }

        val settings = PulsarSettings.parse(normalizedCapabilities)

        // Refuse only a channel the backend cannot resolve: a known channel is honoured per
        // session now, so it no longer has to match the server configuration (#664 / I1).
        swarmChannelRefusal(settings.channel)?.let { refusal ->
            logger.warn("Refusing swarm session channel='{}': {}", settings.channel, refusal)
            throw IllegalArgumentException(refusal)
        }
        val agenticSession = AgenticContexts.ensureSwarmSession(settings, (agenticContext as AbstractAgenticContext).applicationContext)

        // val pulsarSession = session.agenticSession

        // post check if the session is a swarm session
//        require(pulsarSession.boundBrowser == null)
//        require(pulsarSession.boundDriver == null)
        val conf = agenticSession.sessionConfig

        val browserProfileMode = conf.getWithFallback(BROWSER_PROFILE_MODE, BROWSER_CONTEXT_MODE)
        require(browserProfileMode == BrowserProfileMode.SEQUENTIAL.name || browserProfileMode == BrowserProfileMode.TEMPORARY.name) {
            "Swarm session must have profile mode SEQUENTIAL or TEMPORARY, but got $browserProfileMode"
        }

        val session = sessions.computeIfAbsent(sessionId) {
            ManagedSession(sessionId, agenticSession, normalizedCapabilities, kind = SessionKind.SWARM)
        }

        return session
    }

    /**
     * Translate the profile the swarm should read the site with into a pinned `contextDir`.
     *
     * Swarm browsers are otherwise chosen from the managed sequential pool, and a pool
     * browser starts from the (cold) prototype profile: no cookies, so a marketplace
     * answers for whatever region the exit IP suggests instead of the region the caller
     * prepared.  Naming a session (`profileSession`) or a directory (`profilePath`) pins
     * the profile the swarm browsers launch on.
     *
     * Both forms force a single browser context: a Chrome user-data directory can only be
     * used by one browser process at a time, so a second context on the same directory
     * could not launch at all.
     *
     * @return the capabilities to normalize and parse into the swarm session
     */
    private fun resolveSwarmProfile(capabilities: Map<String, String?>?): Map<String, String?>? {
        if (capabilities == null) return null
        val profileSession = capabilities["profileSession"]?.trim()?.takeIf { it.isNotEmpty() }
        val profilePath = capabilities["profilePath"]?.trim()?.takeIf { it.isNotEmpty() }
        require(profileSession == null || profilePath == null) {
            "profileSession and profilePath are mutually exclusive: reuse an existing session's profile, " +
                "or name a Chrome user-data directory"
        }
        if (profileSession == null && profilePath == null) return capabilities

        val contextDir = profilePath ?: run {
            val facts = sessionBrowserFacts(profileSession!!)
                ?: throw IllegalArgumentException(
                    "Session '$profileSession' drives no browser yet: open it first " +
                        "(e.g. `open -s $profileSession <url>`) so its profile directory exists, " +
                        "or pass an explicit Chrome user-data directory instead"
                )
            facts.contextDir?.toString()
                ?: throw IllegalArgumentException(
                    "Session '$profileSession' has no browser profile directory to reuse"
                )
        }

        logger.info(
            "Swarm profile pinned to '{}' (from {}) — one browser context",
            contextDir, if (profilePath != null) "profilePath" else "session $profileSession"
        )

        return LinkedHashMap(capabilities).apply {
            remove("profileSession")
            remove("profilePath")
            put("contextDir", contextDir)
            // One browser per user-data directory: a second context would fail to launch.
            put("maxBrowserContexts", "1")
        }
    }

    fun getOrCreateSession(sessionId: String, capabilities: Map<String, String?>? = null): ManagedSession {
        // Route SWARM sessions before computeIfAbsent — ensureSwarmSession
        // internally calls computeIfAbsent, and ConcurrentHashMap forbids
        // nested computeIfAbsent on the same key.
        if (sessionId.equals(SWARM_SESSION_ID, ignoreCase = true)) {
            return ensureSwarmSession(capabilities)
        }

        // normalizeCapabilities resolves the display name (or DEFAULT) to the
        // same stable UUID the capabilities-only path uses, registering the
        // name -> UUID mapping — so addressing a session by explicit id or by
        // capability always lands on the same session and the same dedicated
        // context dir.
        val normalizedCapabilities = normalizeCapabilities(sessionId, capabilities)
        val resolvedId = normalizedCapabilities.getValue(SESSION_ID_CAPABILITY).toString()
        val session = sessions.computeIfAbsent(resolvedId) {
            createManagedSession(resolvedId, normalizedCapabilities)
        }
        applyRequestedCapabilityOverrides(session, normalizedCapabilities)

        val activeSession = resolveHealthySession(resolvedId, normalizedCapabilities, session)

        activeSession.lastAccessedAt = System.currentTimeMillis()
        return activeSession
    }

    /**
     * Creates a new browser session with the specified capabilities.
     *
     * @param capabilities Optional browser capabilities (browserName, etc.)
     * @return The created managed session.
     */
    fun getOrCreateSession(capabilities: Map<String, String?>? = null): ManagedSession {
        val normalizedCapabilities = normalizeCapabilities(capabilities = capabilities)
        val requestedId = normalizedCapabilities.getValue(SESSION_ID_CAPABILITY).toString()

        // Route SWARM sessions before computeIfAbsent (see explanation above).
        if (requestedId.equals(SWARM_SESSION_ID, ignoreCase = true)) {
            return ensureSwarmSession(capabilities)
        }

        val session = sessions.computeIfAbsent(requestedId) {
            createManagedSession(requestedId, normalizedCapabilities)
        }
        applyRequestedCapabilityOverrides(session, normalizedCapabilities)
        val activeSession = resolveHealthySession(requestedId, normalizedCapabilities, session)
        activeSession.lastAccessedAt = System.currentTimeMillis()
        return activeSession
    }

    /**
     * After [computeIfAbsent] returns an already-existing session, apply any
     * caller-requested capabilities overrides that were normalized on this call
     * but never reached the session because creation was skipped.
     *
     * Only the capabilities keys that the caller can legitimately change after
     * first creation are synced here — currently only [PROFILE_MODE_CAPABILITY].
     * Other fields (SESSION_ID_CAPABILITY, CONTEXT_DIR_CAPABILITY, …) are
     * structural and once set by creation must not silently be rewritten.
     */
    private fun applyRequestedCapabilityOverrides(
        session: ManagedSession,
        normalizedCapabilities: Map<String, String?>
    ) {
        val existing = session.capabilities ?: return
        val newProfileMode = normalizedCapabilities[PROFILE_MODE_CAPABILITY]?.toString()
        if (newProfileMode == null) return
        val existingProfileMode = existing[PROFILE_MODE_CAPABILITY]?.toString()
        if (newProfileMode == existingProfileMode) return
        session.capabilities = LinkedHashMap(existing).apply {
            put(PROFILE_MODE_CAPABILITY, newProfileMode)
        }
    }

    fun checkHealthyBlocking(session: ManagedSession): CheckState {
        return runBlocking { checkHealthy(session) }
    }

    /**
     * Liveness gate for tool calls against an externally **CDP-attached** session.
     *
     * A CDP-attached browser is owned by the user, not by Browser4, so
     * [resolveHealthySession] never recreates it when it dies. Tool dispatch
     * (`MCPToolController`) looks the session up with [getSession], which does
     * NOT run [resolveHealthySession] — so without this gate it would still
     * hold the stale driver and happily return cached data with exit status 0:
     * the last-known URL from `currentUrl`, `null` from `evaluate`, etc. That
     * hides the fact that the target browser is gone.
     *
     * A driven tab disappearing is not a dead session: the browser is routinely
     * alive, and the same rebind a re-attach performs is attempted here first
     * ([rebindCdpAttachedDriverToLiveTab]). Only when even that cannot produce a
     * drivable tab does the call fail, with the failure that states which link
     * died.
     *
     * Returns the user-facing failure — the message plus the code a client
     * branches on — when the bound browser can no longer drive the session's
     * page, or `null` when the call may proceed. Browser4-launched and
     * extension-attached sessions always return `null` here: they have their
     * own recreation / readiness paths.
     */
    fun cdpAttachedSessionUnavailable(session: ManagedSession): AttachLivenessFailure? {
        if (session.kind != SessionKind.CDP_ATTACHED) return null
        // Nothing was ever bound — let the normal tool path report its own
        // error instead of masking it with a liveness message.
        if (session.agenticSession.boundBrowser == null) return null

        // The dispatcher resolved this session's health (`getOrRecoverSession`) immediately
        // before the gate. Re-probing here would pay a second `WebDriver.healthy()` CDP round
        // trip for every command, so a fresh verdict is reused; an old one is re-checked.
        val freshVerdict = session.healthCheckedAtMs > 0 &&
            System.currentTimeMillis() - session.healthCheckedAtMs <= ATTACHED_HEALTH_VERDICT_FRESH_MS
        val healthy = if (freshVerdict) session.lastHealthOk else checkHealthyBlocking(session).isOK
        if (healthy) return null

        // The driven tab may be gone while the browser is perfectly fine. That is
        // not a dead session: rebind to another live page tab of the SAME browser
        // (the recovery a re-attach performs) and let the call proceed, so
        // `tab list` / `tab select` keep working after a user closes a tab. The
        // tab the stale driver was last on is preferred.
        val rebind = rebindCdpAttachedDriverToLiveTab(session)
        if (rebind == CdpAttachedRebind.REBOUND) {
            markSessionActive(session)
            recordHealthVerdict(session, healthy = true)
            logger.info(
                "Attached session {} recovered in place: its driven tab was gone, its driver was " +
                    "rebound to another live tab of the same browser",
                session.sessionId
            )
            return null
        }

        markSessionInactive(session)
        recordHealthVerdict(session, healthy = false)
        val label = session.browserIdentity
            ?.let { listOfNotNull(it.name, it.version).joinToString(" ").ifBlank { null } }
            ?.let { " ($it)" }
            .orEmpty()

        // Two different failures reach this point and they need different
        // answers: the browser process is gone, or the browser is alive and only
        // the tab/driver link died. One "it was closed or crashed" sentence for
        // both made users chase a crash that never happened, while `curl` on the
        // CDP port answered 200 (attach-remote-debug#4). The rebind attempt above
        // already asked the browser; a browser that cannot answer is reported as
        // unreachable, which is the answer that assumes the least.
        val browserAlive = when (rebind) {
            CdpAttachedRebind.NO_LIVE_TAB -> true
            CdpAttachedRebind.BROWSER_GONE -> false
            // No pulsar browser wrapper (or an unexpected state): ask directly.
            else -> runCatching {
                runBlocking { session.agenticSession.boundBrowser?.healthy() }
            }.getOrNull()?.isOK == true
        }

        return if (browserAlive) {
            AttachLivenessFailure(
                "The browser$label for session '${session.sessionId}' is still running — only the tab " +
                    "this session was driving is gone (closed, replaced, or its DevTools connection " +
                    "dropped) and no other live tab could be bound. Nothing was lost with the browser, " +
                    "and Browser4 will not restart it. Open a tab there if the browser shows none, then " +
                    "re-attach: browser4-cli attach --cdp <endpoint> (or attach --extension).",
                ToolErrorCode.ENDPOINT_NO_PAGE_TARGETS,
            )
        } else {
            AttachLivenessFailure(
                "The CDP-attached browser$label for session '${session.sessionId}' is no longer " +
                    "reachable — it was closed or crashed. Browser4 does not own this browser, so it is " +
                    "not restarted automatically. Re-attach to reconnect: " +
                    "browser4-cli attach --cdp <endpoint> (or attach --extension).",
                ToolErrorCode.ENDPOINT_UNREACHABLE,
            )
        }
    }

    /** How an in-place rebind of a CDP-attached session ended (see [rebindCdpAttachedDriverToLiveTab]). */
    private enum class CdpAttachedRebind {
        /** A replacement driver is bound to a live page tab of the attached browser. */
        REBOUND,

        /** The browser answers, but offers no page tab this session can drive. */
        NO_LIVE_TAB,

        /** The browser itself does not answer: only a re-attach to a new endpoint helps. */
        BROWSER_GONE,

        /** Not a CDP-attached session, or nothing is bound: the gate does not apply. */
        NOT_APPLICABLE,
    }

    /**
     * Rebind a CDP-attached session whose driven tab is gone to a live page tab of
     * the browser it is attached to.
     *
     * Why: an attached browser outlives the tab this session was driving routinely
     * — the user closes it, the page crashes, an OAuth flow replaces it. The
     * browser process, profile, logins and every other tab are untouched, so
     * demanding a manual re-attach for that case is unnecessary interference:
     * `attach` would just perform this same rebind. The tab the stale driver was
     * last on is preferred, so a recovery lands back on the page the task was
     * using instead of whichever tab happens to be first.
     *
     * Nothing is launched and no tab is created: when the browser offers no page
     * tab the session is left exactly as it was, and the caller reports
     * `ENDPOINT_NO_PAGE_TARGETS`. The dead link is never used — `navigateUrl` is a
     * plain field read.
     *
     * @return how the attempt ended; only [CdpAttachedRebind.REBOUND] means the
     *   session is usable again
     */
    private fun rebindCdpAttachedDriverToLiveTab(session: ManagedSession): CdpAttachedRebind {
        if (session.kind != SessionKind.CDP_ATTACHED) return CdpAttachedRebind.NOT_APPLICABLE
        val agenticSession = session.agenticSession
        val browser = agenticSession.boundBrowser as? PulsarBrowser
            ?: return CdpAttachedRebind.NOT_APPLICABLE

        // A browser that cannot answer its own health check has no live tab to
        // bind; the caller reports it as unreachable.
        val browserAlive = runCatching { runBlocking { browser.healthy() } }
            .getOrNull()?.isOK == true
        if (!browserAlive) return CdpAttachedRebind.BROWSER_GONE

        // Serialised per session: two tool calls failing together must not bind
        // two drivers and leave one of them orphaned.
        return synchronized(session) {
            val staleDriver = agenticSession.boundDriver
            val lastUrl = (staleDriver as? PulsarWebDriver)?.navigateUrl
            val replacement = runCatching {
                bindToExistingPageTab(
                    browser,
                    agenticSession,
                    preferUrl = lastUrl,
                    staleDriver = staleDriver,
                )
            }.onFailure {
                logger.warn(
                    "Failed to rebind attached session {} to a live tab of its browser: {}",
                    session.sessionId, it.message
                )
            }.getOrNull()

            if (replacement != null) CdpAttachedRebind.REBOUND else CdpAttachedRebind.NO_LIVE_TAB
        }
    }

    suspend fun checkHealthy(session: ManagedSession): CheckState {
        val s = session.agenticSession
        val browser = s.boundBrowser
        val driver = s.boundDriver

        if (driver != null && driver.browser != browser) {
            logger.warn(
                "Inconsistent driver/browser. Driver {} state: {} browser {} state: {}",
                driver.id, driver.readableState, browser?.id, browser?.readableState
            )
        }

        var healthy = CheckState(if (s.isActive) 0 else -1)
        if (!healthy.isOK) {
            logger.warn("AgenticSession {} is not healthy", s.id)
        }

        if (healthy.isOK) {
            healthy = browser?.healthy() ?: CheckState()
            if (!healthy.isOK && browser != null) {
                logger.warn("Bound browser {} is unhealthy, state: {}", browser.id, browser.readableState)
            }

            if (healthy.isOK) {
                // For extension-attached sessions, the driver's CDP target may
                // not be "alive" until the first CDP command initializes the
                // protocol (Page.enable, etc.).  As long as the driver exists
                // and has left INIT state, the session is usable — but its own
                // state flags are still checked: a closed/quit/crashed driver
                // (the relay's tab was closed) must not be reported healthy.
                val isExtensionSession = extensionBrowsers.containsKey(session.sessionId)
                if (isExtensionSession && driver != null && driver.readableState != "INIT") {
                    healthy = (driver as? AbstractWebDriver)?.quickCheckHealthy() ?: CheckState()
                } else {
                    healthy = driver?.healthy() ?: CheckState()
                }
                if (!healthy.isOK && driver != null) {
                    logger.warn("Bound driver {} is unhealthy, state: {}", driver.id, driver.readableState)
                }
            }
        }

        if (!healthy.isOK) {
            logger.warn(
                "Session {} is unhealthy: session active={}, browser healthy={}, driver healthy={}",
                session.sessionId,
                s.isActive,
                s.boundBrowser?.healthy() ?: "N/A",
                s.boundDriver?.healthy() ?: "N/A"
            )
        }

        recordHealthVerdict(session, healthy.isOK)
        return healthy
    }

    /**
     * Remember the health verdict [checkHealthy] just produced for [session].
     *
     * The CDP liveness gate runs right after the dispatcher resolved the session's health, and
     * a verdict taken moments ago is enough to skip its duplicate probe — `WebDriver.healthy()`
     * is a CDP round trip, not a flag read.
     */
    private fun recordHealthVerdict(session: ManagedSession, healthy: Boolean) {
        session.lastHealthOk = healthy
        session.healthCheckedAtMs = System.currentTimeMillis()
    }

    private fun resolveHealthySession(
        sessionId: String,
        capabilities: Map<String, String?>,
        session: ManagedSession,
    ): ManagedSession {
        // Extension-attached or CDP-attached sessions that still have a
        // connected WebSocket or active browser are healthy — return as-is
        // regardless of the kind field.
        if (extensionBrowsers.containsKey(sessionId)) {
            return markSessionActive(session)
        }

        // Extension-attached session whose WebSocket has disconnected.
        // Do NOT fall through to the non-owned/health paths — an extension
        // session without a connected WebSocket must stay inactive (and must
        // never be recreated as a Browser4-CDP session, which would silently
        // replace the extension-backed browser with a fresh Chrome the CLI
        // still displays as "Extension").
        if (extensionSessionIds.contains(sessionId)) {
            markSessionInactive(session)
            logger.info(
                "Extension-attached session {} is disconnected — keeping as inactive " +
                "(will not recreate as Browser4-CDP). Re-run attach --extension to reconnect.",
                sessionId
            )
            return session
        }

        // Sessions that do NOT own their browser must never be recreated by
        // Browser4 — that would launch a new browser instance, severing the
        // link to the user's existing browser.
        if (!session.kind.ownsBrowser) {
            // All non-owned sessions without a connected browser: check
            // health, but never recreate.  The user must re-attach manually.
            if (checkHealthyBlocking(session).isOK) {
                return markSessionActive(session)
            }

            // …but a CDP-attached browser is routinely alive while only the tab this
            // session was driving is gone. Rebinding to another live page tab of
            // THAT browser is not recreation: nothing is launched, no tab is
            // created, and the user's profile/logins/other tabs are untouched — it
            // is the same rebind a re-attach performs, without the round trip.
            if (session.kind == SessionKind.CDP_ATTACHED &&
                rebindCdpAttachedDriverToLiveTab(session) == CdpAttachedRebind.REBOUND
            ) {
                // The heal produced a drivable session: record it, or the liveness gate that
                // runs right after this resolution would see the pre-heal "unhealthy" verdict
                // as fresh and try to heal again.
                recordHealthVerdict(session, healthy = true)
                logger.info(
                    "Non-owned session {} recovered in place: its driven tab was gone, its driver was " +
                        "rebound to another live tab of the same browser",
                    sessionId
                )
                return markSessionActive(session)
            }

            markSessionInactive(session)
            logger.info(
                "Non-owned session {} is unhealthy — keeping as inactive " +
                "(will not recreate). Re-attach to reconnect.",
                sessionId
            )
            return session
        }

        if (checkHealthyBlocking(session).isOK) {
            return markSessionActive(session)
        }

        // The browser process may be perfectly healthy while only the driver
        // link (the CDP connection to the backend tab) is dead — e.g. the
        // machine slept and the websocket died, or the backend tab was closed.
        // Rebind a fresh driver to the SAME browser instance first: the Chrome
        // profile (cookies, manual logins) is preserved, so the session comes
        // back where it was instead of as a fresh anonymous browser.
        if (recoverLostDriverLink(session)) {
            logger.info("Recovered session {} by rebinding a new driver to the same browser", sessionId)
            return markSessionActive(session)
        }

        // The browser process may be perfectly healthy while only the driver
        // link (the CDP connection to the backend tab) is dead — e.g. the
        // machine slept and the websocket died, or the backend tab was closed.
        // Rebind a fresh driver to the SAME browser instance first: the Chrome
        // profile (cookies, manual logins) is preserved, so the session comes
        // back where it was instead of as a fresh anonymous browser.
        if (recoverLostDriverLink(session)) {
            logger.info("Recovered session {} by rebinding a new driver to the same browser", sessionId)
            return markSessionActive(session)
        }

        val recreatedSession = recreateUnhealthySession(sessionId, capabilities, session)
        return if (checkHealthyBlocking(recreatedSession).isOK) {
            markSessionActive(recreatedSession)
        } else {
            markSessionInactive(recreatedSession)
            logger.warn("Replacement session {} is still unhealthy after recreation", sessionId)
            recreatedSession
        }
    }

    private fun createManagedSession(
        sessionId: String,
        capabilities: Map<String, String?>,
        kind: SessionKind = SessionKind.BROWSER4_LAUNCHED,
    ): ManagedSession {
        // Ownership decides whether the session may ever launch a browser. An
        // attached session (CDP / extension relay) references a browser the user
        // already runs, so it must never start one of its own — the capability is
        // carried into the session config as `browser.launch.policy=attached` (see
        // [ai.platon.browser4.common.B4Constants.BROWSER_LAUNCH_POLICY]).
        val launchCapabilities = if (kind.ownsBrowser) {
            capabilities
        } else {
            capabilities + (ATTACHED_CAPABILITY to "true")
        }
        val settings = PulsarSettings.parse(launchCapabilities)
        val agenticSession = agenticContext.createSession(settings)

        return ManagedSession(
            sessionId = sessionId,
            agenticSession = agenticSession,
            capabilities = capabilities,
            kind = kind,
            status = if (agenticSession.isActive) SessionStatus.ACTIVE else SessionStatus.STOPPED
        ).also {
            logger.info("Created session {} with capabilities: {}", sessionId, capabilities)
        }
    }

    /**
     * Creates a session and attaches it to an already-running browser via CDP.
     *
     * Unlike [getOrCreateSession], this does not launch a new browser process.
     * Instead, it connects to an existing browser at the given CDP endpoint or port
     * and binds it to the newly created session.
     *
     * @param cdpEndpoint A CDP HTTP endpoint URL (e.g. "http://localhost:9222") or a
     *   browser-level WebSocket URL (e.g. "ws://127.0.0.1:9222/devtools/browser/<uuid>",
     *   the form Chrome's built-in remote debugging publishes in `DevToolsActivePort`).
     * @param cdpPort A CDP port number. Used when [cdpEndpoint] is null.
     * @param capabilities Optional session capabilities.
     * @param expectedChannel Optional browser channel the caller named (e.g.
     *   `msedge`). The product reported by the endpoint is compared with the
     *   channel's family BEFORE anything is bound — a wrong-family endpoint
     *   ([ToolErrorCode.ENDPOINT_WRONG_BROWSER]) leaves no session, driver or
     *   tab behind.
     * @param createTab When the endpoint advertises no page target, create ONE
     *   blank tab in it instead of refusing the attach. This is the explicit
     *   authorization for a visible side effect in a browser Browser4 does not
     *   own (`attach --create-tab`); the default is to refuse with
     *   [ToolErrorCode.ENDPOINT_NO_PAGE_TARGETS] and touch nothing.
     * @param cdpFormat How a WebSocket [cdpEndpoint] is classified, from
     *   `attach --cdp-format`: `auto` (default, infer from the path), `browser`
     *   (drive it over the socket, path and query preserved) or `page` (reduce
     *   to host:port and discover over HTTP). `browser` is what makes a hosted
     *   provider's browser-level socket — `wss://provider/browser-run?token=…`,
     *   no `/devtools/browser` path — attachable at all.
     * @return The created managed session with the external browser bound.
     * @throws AttachFailureException when the endpoint cannot host a session, or
     *   reports a browser family other than the requested channel's.
     */
    fun createAttachedSession(
        cdpEndpoint: String? = null,
        cdpPort: Int? = null,
        capabilities: Map<String, String?>? = null,
        expectedChannel: String? = null,
        createTab: Boolean = false,
        cdpFormat: String? = null,
    ): ManagedSession {
        require(cdpEndpoint != null || cdpPort != null) {
            "attach_browser requires either 'cdpEndpoint' (URL) or 'cdpPort' (number)"
        }

        val normalizedCapabilities = normalizeCapabilities(capabilities = capabilities)
        val sessionId = normalizedCapabilities.getValue(SESSION_ID_CAPABILITY).toString()

        // A browser-level WebSocket is a first-class endpoint: it is the only one
        // Chrome's built-in remote debugging (chrome://inspect/#remote-debugging)
        // publishes — that mode answers every /json* request with 404 — so it must
        // be driven over the socket instead of probed over HTTP. The caller can
        // also say so explicitly (`--cdp-format browser`), because a hosted
        // provider's browser-level socket lives under its own route.
        //
        // Endpoints the core does not classify may still be claimed by a
        // `compat.patch` provider (a non-Chromium engine that serves its whole CDP
        // on a root socket). The core only asks the registry — the probe and the
        // transport live in the patch, and a standard browser is unaffected
        // because no patch claims its endpoints.
        val format = normalizeCdpFormat(cdpFormat)
        val browserWebSocketUrl = cdpEndpoint?.let { endpoint ->
            browserLevelWebSocketUrl(endpoint, format) ?: compatClaimedEndpoint(endpoint, format)
        }

        val port = when {
            cdpPort != null -> cdpPort
            browserWebSocketUrl != null -> webSocketPort(browserWebSocketUrl)
            cdpEndpoint != null -> parsePortFromEndpoint(cdpEndpoint)
            else -> throw IllegalArgumentException("No CDP endpoint or port provided")
        }

        if (browserWebSocketUrl != null) {
            return createWebSocketAttachedSession(
                sessionId = sessionId,
                capabilities = normalizedCapabilities,
                port = port,
                browserWebSocketUrl = browserWebSocketUrl,
                expectedChannel = expectedChannel,
                createTab = createTab,
            )
        }

        // Verify the CDP endpoint is actually reachable and hosts a page target
        // BEFORE binding it to a session. Previously this step was skipped: a
        // `PulsarBrowser(port)` wrapper was bound unconditionally, so attach
        // reported success even when the endpoint pointed at a dead or wrong
        // browser (the CLI then "navigated" a window that never moved). Fail
        // loud here instead of silently attaching to nothing.
        val normalizedEndpoint = cdpEndpoint?.let { normalizeCdpEndpoint(it, port) }
            ?: "http://127.0.0.1:$port"
        val verification = verifyCdpEndpoint(normalizedEndpoint)
        describeAttachFailure(normalizedEndpoint, verification, createTab = createTab)?.let { failure ->
            // A WebSocket URL that was classified as page-level by its path is
            // the one case where the failure is very likely our inference rather
            // than the endpoint: name the flag that overrides it.
            val hint = opaqueBrowserSocketHint(cdpEndpoint, format)
            // The code travels with the failure so the client branches on the
            // OBSERVED condition instead of inferring it from prose: "nothing is
            // listening" and "no page target" need different fixes, and neither
            // is a retryable browser rejection (which is what the generic CDP
            // rule inferred from the words "CDP endpoint").
            throw AttachFailureException(
                if (hint == null) failure else "$failure. $hint",
                attachFailureCode(verification)
            )
        }
        // The requested channel vs the product that actually answered. Runs
        // before the session is created and before any driver exists, so a
        // wrong-browser attach has nothing to undo.
        requireAttachChannelMatches(
            requestedChannel = expectedChannel,
            actualBrowser = verification.browser,
            endpointDescription = "endpoint $normalizedEndpoint",
        )
        logger.info(
            "CDP attach verification OK | {} | browser={} | pageTargets={}",
            normalizedEndpoint, verification.browser, verification.pageTargetCount
        )

        // A browser on ANOTHER machine cannot be driven through the HTTP wrapper:
        // `PulsarBrowser(port = port)` builds `ChromeImpl(port)`, whose host is
        // always `localhost`, so the attach would verify the remote endpoint and
        // then drive this machine's loopback — a browser nobody verified, or
        // nothing at all. That is what the documented remote form
        // (`attach --endpoint http://browser4-server:18182 --cdp <browser-url>`)
        // used to do. The advertised browser-level socket carries the host it was
        // reached on (a browser echoes the request's Host), so a remote endpoint is
        // driven over that instead — the same transport the extension relay and
        // Chrome's built-in remote debugging already use.
        val endpointHost = attachEndpointHost(cdpEndpoint ?: "http://127.0.0.1:$port", port)
        if (!isLoopbackHost(endpointHost)) {
            val remoteSocket = verification.browserWebSocketUrl
                ?: throw AttachFailureException(
                    "CDP endpoint $normalizedEndpoint is on another host ($endpointHost) and " +
                        "advertised no browser-level WebSocket (GET /json/version carried no " +
                        "webSocketDebuggerUrl), so there is no transport that can drive it from " +
                        "here. Every Chrome/Edge DevTools endpoint advertises one; a proxy that " +
                        "strips it is the usual cause. Attach over that socket instead: " +
                        "browser4-cli attach --cdp ws://$endpointHost:$port/devtools/browser/<id>",
                    ToolErrorCode.ENDPOINT_NOT_CDP,
                )
            logger.info(
                "Attach: endpoint {} is on another host; driving it over the advertised " +
                    "browser-level socket {}",
                normalizedEndpoint, remoteSocket
            )
            return createWebSocketAttachedSession(
                sessionId = sessionId,
                capabilities = normalizedCapabilities,
                port = port,
                browserWebSocketUrl = remoteSocket,
                expectedChannel = expectedChannel,
                createTab = createTab,
            )
        }

        // Mark the session CDP_ATTACHED (non-owned) so resolveHealthySession
        // never silently recreates it with a fresh Browser4-launched Chrome —
        // that would sever the link to the user's browser and lose its profile.
        val session = sessions.computeIfAbsent(sessionId) {
            createManagedSession(sessionId, normalizedCapabilities, SessionKind.CDP_ATTACHED)
        }

        // The /json/version probe already parsed the product string — keep it
        // so attach responses / list / status can show which browser the CDP
        // endpoint actually drives (the CLI cannot infer it from the port).
        session.browserIdentity = BrowserIdentity.parse(verification.browser)

        // Idempotent re-attach: if the session already has a healthy driver on
        // the same browser endpoint (host AND port), keep the existing binding.
        // Creating a fresh PulsarBrowser wrapper + driver on every attach would
        // leak their DevTools connections until the session closes.
        val existingDriver = session.agenticSession.boundDriver
        val existingBrowser = existingDriver?.browser as? PulsarBrowser
        if (existingDriver != null && existingBrowser?.port == port &&
            sameCdpHost(existingBrowser?.host, endpointHost) &&
            runCatching { runBlocking { existingDriver.healthy().isOK } }.getOrDefault(false)
        ) {
            (existingDriver.browser as? AbstractBrowser)?.frontDriver = existingDriver
            logger.info(
                "Re-attached session {} to browser at {}:{} (existing driver kept)",
                sessionId, existingBrowser?.host, port
            )
            return session
        }

        // An explicit attach by the SAME session id to a DIFFERENT endpoint is a
        // deliberate re-attach; rebind rather than fail, but say so loudly — it
        // must never look like the previous binding silently moved.
        val previousPort = existingBrowser?.port
        if (existingDriver != null) {
            logger.warn(
                "Session {} is explicitly re-attaching from browser {}:{} to {}:{}; rebinding now",
                sessionId, existingBrowser?.host ?: "unknown", previousPort, endpointHost, port
            )
        }

        // Which OTHER live session already drives this port? `attach --cdp chrome`
        // resolves a channel to whatever endpoint answers first, so the browser a
        // session ends up driving is routinely the one ANOTHER session opened.
        // That is a supported workflow, but never a silent one: the evidence goes
        // into the attach report so the client can say whose browser it bound.
        val foreignOwnerSessionId = findSessionOwningBrowserPort(port, sessionId)
        if (foreignOwnerSessionId != null) {
            logger.warn(
                "attach: endpoint {} (port {}) is already the browser of session '{}'; " +
                    "session '{}' is being bound to it as well (observed page targets: {})",
                normalizedEndpoint, port, foreignOwnerSessionId, sessionId, verification.pageTargetUrls
            )
        }

        // Bind the external browser to the session. This endpoint is on THIS
        // machine (a remote one took the WebSocket route above), so the port-only
        // wrapper is exactly right: it binds `localhost:<port>`.
        val browser = PulsarBrowser(port = port, settings = BrowserSettings())

        // Verify the wrapper really drives the browser that was probed. Both
        // readings are taken from the same endpoint moments apart, so a difference
        // means the endpoint changed hands between the probe and the bind — binding
        // it would drive a browser nobody verified. Fail loud, naming both
        // products and everything that was observed.
        val boundProduct = runCatching { browser.chrome.version.browser }.getOrNull()
        val verifiedProduct = verification.browser
        if (!verifiedProduct.isNullOrBlank() && !boundProduct.isNullOrBlank() &&
            verifiedProduct.trim() != boundProduct.trim()
        ) {
            runCatching { browser.close() }
            throw AttachFailureException(
                "attach refused: $endpointHost:$port answered as '$verifiedProduct' during verification " +
                    "but the browser bound to session '$sessionId' reports '$boundProduct' — the endpoint " +
                    "changed between probe and bind (verified page targets: " +
                    "${verification.pageTargetUrls.ifEmpty { listOf("<none>") }.joinToString()}). " +
                    "Re-run attach with an explicit --cdp http://$endpointHost:$port of the browser you mean.",
                ToolErrorCode.ENDPOINT_UNREACHABLE,
            )
        }

        // `--create-tab` is the caller's explicit authorization to touch the
        // user's browser: the endpoint verified reachable but advertised no page
        // target, so the attach would otherwise be refused (see
        // [describeAttachFailure]). Create the tab BEFORE the session is bound:
        // a browser that cannot create targets must fail the attach, not leave a
        // half-bound session behind. A stale driver from an earlier binding does
        // not change the decision — with no page target it cannot be healthy, and
        // it is replaced below.
        val createdDriver = if (shouldCreateFirstTab(createTab, verification.pageTargetCount)) {
            createFirstPageTab(browser, normalizedEndpoint)
        } else {
            null
        }

        session.agenticSession.bindBrowser(browser)
        // A re-attach binds a NEW browser wrapper, so the driver left over from
        // the previous binding must be replaced with it here — while attach can
        // still see and report what happened (attach-remote-debug#1). A driver
        // created for the first page is bound instead of the re-bind attempt.
        if (createdDriver != null) {
            if (existingDriver != null) {
                runCatching { session.agenticSession.unbindDriver(existingDriver) }
                    .onFailure {
                        logger.warn(
                            "attach: could not unbind the stale driver of session {} ({}); " +
                                "the created-tab driver is bound next",
                            sessionId, it.message
                        )
                    }
            }
            session.agenticSession.bindDriver(createdDriver)
            (browser as? AbstractBrowser)?.frontDriver = createdDriver
            logger.info(
                "Attach: {} advertised no page target; created one blank tab for session {}",
                normalizedEndpoint, sessionId
            )
        } else if (existingDriver != null) {
            rebuildDriverAfterReattach(session, browser, existingDriver)
        }
        session.attachEvidence = AttachEvidence(
            endpoint = normalizedEndpoint,
            port = port,
            verifiedBrowser = verifiedProduct,
            pageTargetCount = verification.pageTargetCount,
            pageTargetUrls = verification.pageTargetUrls,
            ownedBySessionId = foreignOwnerSessionId,
            reboundFromPort = previousPort?.takeIf { it != port },
            createdTab = createdDriver != null,
        )

        logger.info(
            "Attached session {} to browser at port {} (endpoint: {}, verified targets: {})",
            sessionId, port, cdpEndpoint ?: "N/A", verification.pageTargetUrls
        )

        return session
    }

    /**
     * The session that already drives the browser listening on [port], or null.
     *
     * Reads the bound browser's own port instead of any recorded value: the
     * question is which session is *currently* on that browser, and a session
     * that was rebound elsewhere must not keep claiming it.
     */
    private fun findSessionOwningBrowserPort(port: Int, excludeSessionId: String): String? {
        return findForeignBrowserOwner(port, boundBrowserPortBindings(), excludeSessionId)
    }

    /**
     * Every live session currently bound to a browser listening on [port],
     * ignoring [excludeSessionId] — the list form a close needs, because an
     * attached endpoint can be shared by more than two sessions.
     *
     * [host] narrows the question to sessions bound to THAT machine: the port
     * alone stopped being an identity once a session could attach to a browser on
     * another host, where two different browsers routinely share a port.
     */
    private fun findSessionsOwningBrowserPort(
        port: Int,
        excludeSessionId: String,
        host: String? = null,
    ): List<String> {
        return findForeignBrowserOwners(port, boundBrowserPortBindings(host), excludeSessionId)
    }

    /**
     * `sessionId to boundPort` for every live session whose browser reports a
     * port. The port is read from the bound browser itself, never from a
     * recorded value: the question is who is on that browser *now*.
     *
     * When [host] is given, only sessions bound to that host are reported.
     */
    private fun boundBrowserPortBindings(host: String? = null): List<Pair<String, Int>> =
        sessions.values.mapNotNull { candidate ->
            runCatching {
                val bound = candidate.agenticSession.boundBrowser as? PulsarBrowser
                val boundPort = bound?.port?.takeIf { it > 0 } ?: return@runCatching null
                if (host != null && !sameCdpHost(bound.host, host)) return@runCatching null
                candidate.sessionId to boundPort
            }.getOrNull()
        }

    /**
     * An endpoint a `compat.patch` provider claims, for a non-Chromium engine whose whole
     * CDP lives on a URL the core does not classify as browser-level.
     *
     * The core deliberately knows Chrome's routes only; it asks the registry and lets the
     * patch decide ([CdpBrowserConnectorRegistry.find] probes the endpoint itself). A
     * standard browser is unaffected: no patch claims its endpoints, so the classification
     * result stays exactly what the Chrome heuristic produced.
     *
     * @return the trimmed endpoint when a patch claims it, otherwise null
     */
    private fun compatClaimedEndpoint(endpoint: String, cdpFormat: String): String? {
        if (cdpFormat != CDP_FORMAT_AUTO) return null
        val trimmed = endpoint.trim()
        if (!trimmed.startsWith("ws://") && !trimmed.startsWith("wss://")) return null
        return trimmed.takeIf { CdpBrowserConnectorRegistry.find(it) != null }
    }

    /**
     * Bind a session to a browser reached through its **browser-level CDP
     * WebSocket**.
     *
     * This is the endpoint Chrome's built-in remote debugging
     * (`chrome://inspect/#remote-debugging`) publishes: the port file
     * `DevToolsActivePort` names the socket while every `/json*` path answers
     * HTTP 404, so the HTTP verification path can never see a page target.
     * Providers that hand out a `ws://…/devtools/browser/<uuid>` URL directly
     * (cloud browsers, Electron shells) are served by the same path.
     *
     * Verification happens over the socket itself — connect, `Browser.getVersion`,
     * `Target.getTargets` — so an unusable endpoint fails here, loudly, instead of
     * producing a session that drives nothing.
     */
    private fun createWebSocketAttachedSession(
        sessionId: String,
        capabilities: Map<String, String?>,
        port: Int,
        browserWebSocketUrl: String,
        expectedChannel: String? = null,
        createTab: Boolean = false,
    ): ManagedSession {
        // Constructing the wrapper must not leak a raw platform exception: the
        // caller needs the endpoint and what to do about it.
        val browser = try {
            val settings = BrowserSettings()
            // A browser-engine plugin may own the endpoint: engines that serve their whole CDP
            // on a single root socket (lightpanda) cannot use the page-socket transport.
            CdpBrowserConnectorRegistry.find(browserWebSocketUrl)
                ?.connect(browserWebSocketUrl, BrowserId.external(sessionId), settings)
                ?: PulsarBrowser(
                    browserWebSocketUrl = browserWebSocketUrl,
                    settings = settings
                )
        } catch (e: Exception) {
            throw AttachFailureException(
                webSocketAttachFailure(browserWebSocketUrl, e),
                ToolErrorCode.ENDPOINT_UNREACHABLE,
            )
        }

        val tabs = try {
            browser.chrome.listTabs()
        } catch (e: Exception) {
            runCatching { browser.close() }
            throw AttachFailureException(
                webSocketAttachFailure(browserWebSocketUrl, e),
                ToolErrorCode.ENDPOINT_UNREACHABLE,
            )
        }
        if (tabs.isEmpty() && !shouldCreateFirstTab(createTab, tabs.size)) {
            runCatching { browser.close() }
            throw AttachFailureException(
                "CDP endpoint $browserWebSocketUrl is reachable but lists no page target. " +
                    "Open a tab in that browser, then retry attach — or attach through the extension: " +
                    "browser4-cli attach --extension. Pass `--create-tab` to have Browser4 open one " +
                    "blank tab instead",
                ToolErrorCode.ENDPOINT_NO_PAGE_TARGETS,
            )
        }

        // Identity comes from Browser.getVersion over the same socket: the CLI
        // cannot infer which browser a socket URL drives.
        val browserIdentity = runCatching { browser.chrome.version.browser }.getOrNull()
        // Same pre-bind channel check as the HTTP path: a socket URL names one
        // concrete browser, so a requested channel that disagrees is a mistake
        // the caller has to see before a session claims it.
        runCatching {
            requireAttachChannelMatches(
                requestedChannel = expectedChannel,
                actualBrowser = browserIdentity,
                endpointDescription = "endpoint $browserWebSocketUrl",
            )
        }.onFailure { failure ->
            runCatching { browser.close() }
            throw failure
        }
        logger.info(
            "CDP WebSocket attach verification OK | {} | browser={} | pageTargets={}",
            browserWebSocketUrl, browserIdentity, tabs.size
        )

        // Mark the session CDP_ATTACHED (non-owned), exactly like the HTTP path:
        // resolveHealthySession must never silently replace it with a fresh
        // Browser4-launched Chrome.
        val session = sessions.computeIfAbsent(sessionId) {
            createManagedSession(sessionId, capabilities, SessionKind.CDP_ATTACHED)
        }
        session.browserIdentity = BrowserIdentity.parse(browserIdentity)

        // Idempotent re-attach: keep a healthy driver already bound to this
        // ENDPOINT — the socket's host too, because a browser on another host that
        // happens to use the same port is a different browser. The probe wrapper is
        // discarded — closing it only drops connections, never the browser.
        val socketHost = runCatching { URI(browserWebSocketUrl).host }.getOrNull()
        val existingDriver = session.agenticSession.boundDriver
        val existingBrowser = existingDriver?.browser as? PulsarBrowser
        if (existingDriver != null && existingBrowser?.port == port &&
            sameCdpHost(existingBrowser?.host, socketHost) &&
            runCatching { runBlocking { existingDriver.healthy().isOK } }.getOrDefault(false)
        ) {
            runCatching { browser.close() }
            (existingDriver.browser as? AbstractBrowser)?.frontDriver = existingDriver
            logger.info(
                "Re-attached session {} to the browser WebSocket {} (existing driver kept)",
                sessionId, browserWebSocketUrl
            )
            return session
        }

        // Same explicit-authorization rule as the HTTP path: create the first
        // page tab only when `--create-tab` was given and the socket listed none,
        // and do it before the session is bound so a browser that cannot create
        // targets fails the attach instead of leaving a half-bound session. A
        // stale driver does not change the decision: with no page target it
        // cannot be healthy, and it is replaced below.
        val createdDriver = if (shouldCreateFirstTab(createTab, tabs.size)) {
            createFirstPageTab(browser, browserWebSocketUrl)
        } else {
            null
        }

        session.agenticSession.bindBrowser(browser)
        // Same rule as the HTTP path: a stale driver would keep driving the
        // previous wrapper and every later command would fail on it
        // (attach-remote-debug#1).
        if (createdDriver != null) {
            if (existingDriver != null) {
                runCatching { session.agenticSession.unbindDriver(existingDriver) }
                    .onFailure {
                        logger.warn(
                            "attach: could not unbind the stale driver of session {} ({}); " +
                                "the created-tab driver is bound next",
                            sessionId, it.message
                        )
                    }
            }
            session.agenticSession.bindDriver(createdDriver)
            (browser as? AbstractBrowser)?.frontDriver = createdDriver
            logger.info(
                "Attach: {} listed no page target; created one blank tab for session {}",
                browserWebSocketUrl, sessionId
            )
        } else if (existingDriver != null) {
            rebuildDriverAfterReattach(session, browser, existingDriver)
        } else {
            runCatching { bindToExistingPageTab(browser, session.agenticSession) }
                .onFailure {
                    logger.warn("attach --cdp: no existing page tab bound for {}; {}", sessionId, it.message)
                }
        }

        // Evidence mirrors the HTTP path, including `createdTab`, so the attach
        // report never has to guess what the endpoint looked like before the
        // bind. The HTTP path records the observed page URLs; a socket probe only
        // has the target list, whose URLs it keeps in discovery order.
        session.attachEvidence = AttachEvidence(
            endpoint = browserWebSocketUrl,
            port = port,
            verifiedBrowser = browserIdentity,
            pageTargetCount = tabs.size,
            pageTargetUrls = tabs.mapNotNull { it.url },
            createdTab = createdDriver != null,
        )

        logger.info(
            "Attached session {} to the browser WebSocket {} (port {})",
            sessionId, browserWebSocketUrl, port
        )
        return session
    }

    /**
     * Refuse an attach whose requested channel names a different browser family
     * than the endpoint reports, before anything is bound.
     *
     * Runs after verification and before the session is created, so the refusal
     * leaves no session, no browser wrapper and no claimed tab behind. The
     * decision itself is in [Companion.channelMismatch] so it is unit-testable.
     */
    private fun requireAttachChannelMatches(
        requestedChannel: String?,
        actualBrowser: String?,
        endpointDescription: String,
    ) {
        val refusal = channelMismatch(requestedChannel, actualBrowser, endpointDescription) ?: return
        throw AttachFailureException(refusal, ToolErrorCode.ENDPOINT_WRONG_BROWSER)
    }

    /**
     * The loud, actionable message for a browser WebSocket that cannot be
     * attached to, keeping the underlying cause visible.
     */
    private fun webSocketAttachFailure(browserWebSocketUrl: String, cause: Exception): String =
        "CDP endpoint $browserWebSocketUrl could not be attached over its browser-level WebSocket: " +
            "${cause.message ?: cause.javaClass.simpleName}. Check that the browser is still running and " +
            "that DevToolsActivePort still names this socket, then retry attach."

    /**
     * Result of a CDP endpoint verification probe.
     *
     * @property versionStatus HTTP status of `GET /json/version` when an HTTP
     *   response was received, `null` when the request never completed. Chrome's
     *   built-in remote debugging (chrome://inspect/#remote-debugging) answers
     *   every `/json*` path with 404 and is diagnosed from this field.
     * @property pageTargetUrls the addresses of the page targets the endpoint
     *   advertised, in discovery order. Observed evidence: a failure (or a
     *   mis-bind) is reported with the targets that were actually there, so the
     *   caller can tell which browser it really reached.
     * @property browserWebSocketUrl the browser-level socket `GET /json/version`
     *   advertised, or `null` when the endpoint published none. A browser on
     *   another host is driven over this socket: the port-only wrapper
     *   (`PulsarBrowser(port)`) binds `localhost`, which would drive this machine
     *   instead of the browser that was verified.
     */
    data class CdpEndpointVerification(
        val reachable: Boolean,
        val browser: String?,
        val pageTargetCount: Int,
        val detail: String,
        val versionStatus: Int? = null,
        val pageTargetUrls: List<String> = emptyList(),
        val browserWebSocketUrl: String? = null,
    )

    /**
     * Normalize a CDP endpoint into an HTTP base URL for verification.
     * Accepts `http://host:port`, `ws://host:port/path`, and bare `host:port`.
     */
    companion object {
        /** Default idle timeout before a non-default session is reaped. */
        val DEFAULT_IDLE_SESSION_TIMEOUT: Duration = Duration.ofHours(4)

        /** Delay before the first idle-session scan after manager startup (minutes). */
        private const val IDLE_REAP_INITIAL_DELAY_MINUTES = 30L

        /** Interval between idle-session scans (minutes). */
        private const val IDLE_REAP_INTERVAL_MINUTES = 30L

        /** Capability key: open tabs per browser context. */
        private const val MAX_OPEN_TABS_CAPABILITY = "maxOpenTabs"

        /** Capability key [PulsarSettings.parse] reads for the browser-context count. */
        private const val MAX_BROWSERS_CAPABILITY = "maxBrowsers"

        /** Capability key the CLI sends and the session report shows for the context count. */
        private const val MAX_BROWSER_CONTEXTS_CAPABILITY = "maxBrowserContexts"

        /** A bare `swarm create` ends up with these (they are the CLI's documented defaults). */
        private const val DEFAULT_SWARM_MAX_OPEN_TABS = 8
        private const val DEFAULT_SWARM_MAX_BROWSER_CONTEXTS = 2

        /** The context group that holds dedicated named-session profiles. */
        private const val NAMED_CONTEXT_GROUP = "named"

        /**
         * Status Chrome's built-in remote debugging answers every `/json*` path
         * with — the signature of a WebSocket-only CDP endpoint.
         */
        private const val HTTP_NOT_FOUND = 404

        /**
         * Status a DevTools endpoint answers when it refuses the request outright;
         * Chrome uses it for a `Host` header that is a name rather than an IP
         * literal (its DNS-rebinding protection).
         */
        private const val HTTP_SERVER_ERROR = 500

        /**
         * The endpoint when it is a browser-level CDP WebSocket URL
         * (`ws://host:port/devtools/browser/<uuid>` or a bare root socket
         * `ws://host:port/`), else `null`.
         *
         * A bare root socket is browser-level for engines that serve their whole
         * CDP there (lightpanda). Page-level sockets (`ws://…/devtools/page/<id>`)
         * are deliberately excluded: they carry a single tab and cannot answer
         * browser-level commands such as `Target.getTargets`. They keep going
         * through the HTTP-discovery path, which reuses their host:port.
         *
         * @param cdpFormat explicit classification (`attach --cdp-format`):
         *   [CDP_FORMAT_BROWSER] drives any `ws(s)://` value over its socket —
         *   which is how a hosted provider's browser-level socket under a
         *   provider-specific path is attached — and [CDP_FORMAT_PAGE] forces
         *   the HTTP-discovery path even when the path looks like a browser
         *   socket. `null`/`auto` keeps the path heuristic.
         */
        fun browserLevelWebSocketUrl(endpoint: String, cdpFormat: String? = null): String? {
            val trimmed = endpoint.trim()
            if (!trimmed.startsWith("ws://") && !trimmed.startsWith("wss://")) return null
            return when (normalizeCdpFormat(cdpFormat)) {
                CDP_FORMAT_BROWSER -> trimmed
                CDP_FORMAT_PAGE -> null
                else -> {
                    if (trimmed.contains("/devtools/browser")) trimmed else null
                }
            }
        }

        /** `auto`: classify a WebSocket by its path. */
        const val CDP_FORMAT_AUTO = "auto"

        /** `browser`: drive the WebSocket itself as a browser-level socket. */
        const val CDP_FORMAT_BROWSER = "browser"

        /** `page`: reduce the WebSocket to host:port and discover over HTTP. */
        const val CDP_FORMAT_PAGE = "page"

        /**
         * Normalize the `cdpFormat` argument (`attach --cdp-format`).
         *
         * A typo must not silently mean `auto`: the difference decides whether
         * the caller's URL is driven or discarded, so an unknown word is an
         * error that names the accepted ones.
         */
        fun normalizeCdpFormat(cdpFormat: String?): String {
            val value = cdpFormat?.trim()?.lowercase().orEmpty()
            if (value.isEmpty()) return CDP_FORMAT_AUTO
            return when (value) {
                CDP_FORMAT_AUTO, CDP_FORMAT_BROWSER, CDP_FORMAT_PAGE -> value
                else -> throw IllegalArgumentException(
                    "attach_browser: 'cdpFormat' must be one of " +
                        "$CDP_FORMAT_AUTO, $CDP_FORMAT_BROWSER, $CDP_FORMAT_PAGE — received '$cdpFormat'"
                )
            }
        }

        /**
         * The hint appended to a failed attach whose WebSocket URL was
         * classified by path alone.
         *
         * Providers hand out browser-level sockets under their own routes
         * (`wss://provider/browser-run?token=…`). Classified as page-level, such
         * a URL is reduced to its host:port and probed over HTTP, so the attach
         * times out with nothing pointing at the real cause.
         *
         * @return the hint, or `null` when the classification was explicit or
         *   the URL is a Chrome route the heuristic knows
         */
        fun opaqueBrowserSocketHint(endpoint: String?, cdpFormat: String? = null): String? {
            val trimmed = endpoint?.trim() ?: return null
            if (normalizeCdpFormat(cdpFormat) != CDP_FORMAT_AUTO) return null
            if (!trimmed.startsWith("ws://") && !trimmed.startsWith("wss://")) return null
            // Already driven by the path heuristic (Chrome's /devtools/browser route) —
            // the classification is not the reason it failed.
            if (browserLevelWebSocketUrl(trimmed, CDP_FORMAT_AUTO) != null) return null
            return "The value was a WebSocket URL without Chrome's /devtools/browser/<id> path, so it " +
                "was treated as a page-level socket and reduced to its host:port for HTTP " +
                "discovery. If it is your provider's browser-level socket, attach over it " +
                "explicitly with --cdp-format $CDP_FORMAT_BROWSER (attach_browser cdpFormat=" +
                "$CDP_FORMAT_BROWSER)"
        }

        /**
         * The port a browser-level WebSocket names, or its scheme default.
         *
         * A hosted endpoint can omit the port entirely (`wss://provider/browser-run`),
         * and the port is only session bookkeeping here — the socket URL is what
         * gets driven — so a missing port must not fail the attach.
         */
        fun webSocketPort(socketUrl: String): Int {
            val trimmed = socketUrl.trim()
            val uri = runCatching { URI(trimmed) }.getOrNull()
            val explicit = uri?.port ?: -1
            if (explicit > 0) return explicit
            return if (trimmed.startsWith("wss://", ignoreCase = true)) 443 else 80
        }

        fun normalizeCdpEndpoint(endpoint: String, port: Int): String {
            val trimmed = endpoint.trim()
            // A bare port names no host, so it means loopback — the same rule the
            // CLI applies before it sends the value. Without this, "9222" reads as
            // a host called "9222" and the endpoint is probed as http://9222:9222,
            // which then looks like a browser on another machine.
            if (trimmed.isNotEmpty() && trimmed.all { it.isDigit() }) {
                return "http://127.0.0.1:${trimmed.toIntOrNull() ?: port}"
            }
            return when {
                trimmed.startsWith("http://") || trimmed.startsWith("https://") ->
                    trimmed.trimEnd('/')
                // A WebSocket endpoint's discovery URL shares its TLS setting: a
                // `wss://` service was previously probed as `http://wss://…`
                // (host "wss"), which only ever timed out.
                trimmed.startsWith("ws://") -> "http://" + trimmed.removePrefix("ws://").substringBefore('/')
                trimmed.startsWith("wss://") -> "https://" + trimmed.removePrefix("wss://").substringBefore('/')
                else -> "http://$trimmed"
            }.let { base ->
                // Ensure a port is present; ws/http endpoints may omit it.
                val uri = URI(base)
                if (uri.port > 0) base else "${uri.scheme ?: "http"}://${uri.host ?: "127.0.0.1"}:$port"
            }
        }

        /**
         * The host an attached browser's CDP service must talk to: the host of
         * the endpoint that was verified.
         *
         * `PulsarBrowser(port = port)` builds `ChromeImpl(port)`, whose host is
         * always `localhost`. That was silently wrong for the remote form the CLI
         * documents (`attach --endpoint http://browser4-server:18182 --cdp
         * http://browser-host:9222`): the probe reached the endpoint, then the
         * driver bound THIS machine's loopback — a browser nobody verified (or
         * nothing at all). The verified host is the host that gets driven.
         *
         * Loopback keeps the exact previous behaviour, because `localhost` is what
         * the port-only constructor used.
         */
        fun attachEndpointHost(endpoint: String, port: Int): String {
            val normalized = normalizeCdpEndpoint(endpoint, port)
            return runCatching { URI(normalized).host }.getOrNull()
                ?.takeIf { it.isNotBlank() }
                ?: "127.0.0.1"
        }

        /**
         * Whether two CDP endpoint hosts denote the same machine.
         *
         * The loopback spellings are interchangeable — `localhost` (the wrapper's
         * default), `127.0.0.1` and `::1` — so a re-attach that merely spelled the
         * same endpoint differently keeps its healthy driver instead of rebuilding
         * one, while a re-attach to a DIFFERENT host is a different browser and
         * must never keep the old driver.
         */
        fun sameCdpHost(left: String?, right: String?): Boolean {
            fun normalize(value: String?): String? = value?.trim()?.lowercase()?.let { host ->
                when (host) {
                    "localhost", "127.0.0.1", "::1", "[::1]" -> "loopback"
                    else -> host
                }
            }
            return normalize(left) == normalize(right)
        }

        /** Whether [host] is a loopback spelling, i.e. this machine. */
        fun isLoopbackHost(host: String?): Boolean = host != null && sameCdpHost(host, "127.0.0.1")

        /**
         * Whether [host] is an IP literal, which needs no name resolution and is
         * the only non-loopback `Host` a Chrome DevTools endpoint accepts.
         */
        fun isIpLiteralHost(host: String?): Boolean {
            val value = host?.trim()?.removeSurrounding("[", "]") ?: return false
            if (value.isEmpty()) return false
            if (value.contains(':')) {
                // IPv6 literal: hex groups and at most one "::".
                return value.matches(Regex("^[0-9a-fA-F:]+$")) && value.count { it == ':' } >= 2
            }
            return value.split('.').let { parts ->
                parts.size == 4 && parts.all { part ->
                    part.isNotEmpty() && part.length <= 3 && part.toIntOrNull()?.let { it in 0..255 } == true
                }
            }
        }

        /**
         * Probe a CDP HTTP endpoint: `GET /json/version` proves the browser is
         * reachable and identifies it; `GET /json` counts page targets so we never
         * attach to a browser that has nothing to navigate.
         */
        fun verifyCdpEndpoint(baseUrl: String): CdpEndpointVerification {
            val client = HttpClient.newBuilder()
                .connectTimeout(Duration.ofSeconds(3))
                .build()

            val version = try {
                val request = HttpRequest.newBuilder(URI.create("$baseUrl/json/version"))
                    .timeout(Duration.ofSeconds(3))
                    .GET()
                    .build()
                client.send(request, HttpResponse.BodyHandlers.ofString())
            } catch (e: Exception) {
                return CdpEndpointVerification(
                    reachable = false,
                    browser = null,
                    pageTargetCount = 0,
                    detail = e.message ?: e.javaClass.simpleName
                )
            }
            if (version.statusCode() !in 200..299) {
                return CdpEndpointVerification(
                    reachable = false,
                    browser = null,
                    pageTargetCount = 0,
                    detail = "GET /json/version → HTTP ${version.statusCode()}",
                    versionStatus = version.statusCode()
                )
            }

            val browser = runCatching {
                val body = com.fasterxml.jackson.databind.ObjectMapper().readTree(version.body())
                body.path("Browser").asText("").takeIf { it.isNotBlank() }
                    ?: body.path("browser").asText("")
            }.getOrNull()

            // The browser-level socket the endpoint advertises. It is the only
            // transport that carries a host of its own (the HTTP wrapper of a
            // port-only browser is bound to `localhost`), so an endpoint on
            // another machine is attached over it.
            val browserWebSocketUrl = runCatching {
                val body = com.fasterxml.jackson.databind.ObjectMapper().readTree(version.body())
                body.path("webSocketDebuggerUrl").asText("").takeIf { it.isNotBlank() }
            }.getOrNull()

            val pageTargets = try {
                val request = HttpRequest.newBuilder(URI.create("$baseUrl/json"))
                    .timeout(Duration.ofSeconds(3))
                    .GET()
                    .build()
                val response = client.send(request, HttpResponse.BodyHandlers.ofString())
                if (response.statusCode() !in 200..299) {
                    return CdpEndpointVerification(
                        reachable = true,
                        browser = browser,
                        pageTargetCount = 0,
                        detail = "GET /json → HTTP ${response.statusCode()}",
                        versionStatus = version.statusCode(),
                        browserWebSocketUrl = browserWebSocketUrl,
                    )
                }
                val array = com.fasterxml.jackson.databind.ObjectMapper().readTree(response.body())
                // Count only page targets; ignore browser_ui / service_worker etc.
                // Their addresses are kept as the observed evidence a failure or a
                // mis-bind is reported with, so the caller sees which browser it
                // really reached.
                val urls = mutableListOf<String>()
                for (node in array) {
                    if (node.path("type").asText("") == "page") {
                        urls += node.path("url").asText("")
                    }
                }
                urls
            } catch (e: Exception) {
                return CdpEndpointVerification(
                    reachable = true,
                    browser = browser,
                    pageTargetCount = 0,
                    detail = "GET /json failed: ${e.message ?: e.javaClass.simpleName}",
                    versionStatus = version.statusCode(),
                    browserWebSocketUrl = browserWebSocketUrl,
                )
            }

            return CdpEndpointVerification(
                reachable = true,
                browser = browser,
                pageTargetCount = pageTargets.size,
                detail = "browser=$browser pages=${pageTargets.size}",
                versionStatus = version.statusCode(),
                pageTargetUrls = pageTargets,
                browserWebSocketUrl = browserWebSocketUrl,
            )
        }

        /**
         * Describe why a probed CDP endpoint cannot host an attached session, or
         * `null` when it can.
         *
         * Kept separate from [createAttachedSession] so the guidance for the
         * WebSocket-only endpoint Chrome's built-in remote debugging exposes
         * (chrome://inspect/#remote-debugging) is unit-testable without a browser.
         */
        fun describeAttachFailure(
            normalizedEndpoint: String,
            verification: CdpEndpointVerification,
            createTab: Boolean = false,
        ): String? {
            if (!verification.reachable) {
                // An HTTP 404 means SOMETHING answered HTTP, just not on the
                // CDP discovery path. A plain file server returns exactly this
                // 404, so we must not claim it IS Chrome's built-in remote
                // debugging. State the certain fact first; mention built-in
                // mode only as one possible cause.
                if (verification.versionStatus == HTTP_NOT_FOUND) {
                    return "CDP endpoint $normalizedEndpoint is reachable but is not a Chrome DevTools " +
                        "discovery endpoint (GET /json/version → HTTP 404). Any non-CDP web server answers " +
                        "the same way. One possibility is Chrome's built-in remote debugging " +
                        "(chrome://inspect/#remote-debugging), which exposes only a browser-level WebSocket " +
                        "with no /json page targets; if that is the browser you mean, attach through the " +
                        "extension instead: browser4-cli attach --extension"
                }
                // A remote Chrome answers 500 to a Host header that is a NAME:
                // DevTools' DNS-rebinding protection accepts only an IP literal or
                // localhost, so `--cdp http://browser-host:9222` can never work and
                // must say so instead of reading as "nothing is listening".
                if (verification.versionStatus == HTTP_SERVER_ERROR) {
                    val host = runCatching { URI(normalizedEndpoint).host }.getOrNull()
                    val targetPort = runCatching { URI(normalizedEndpoint).port }.getOrDefault(0)
                    if (!isIpLiteralHost(host) && !isLoopbackHost(host)) {
                        return "CDP endpoint $normalizedEndpoint answered HTTP 500 to GET /json/version. " +
                            "A DevTools endpoint on another machine only accepts an IP literal (or " +
                            "localhost) in the Host header — anything else is a DNS-rebinding attempt it " +
                            "refuses with 500 — so attach by the browser's IP address, e.g. " +
                            "attach --cdp http://<ip>:$targetPort"
                    }
                }
                // Transport-level failure: surface plain language instead of a raw
                // Java exception class name (e.g. "ConnectException").
                val cause = humanizeConnectionFailure(verification.detail)
                return "CDP endpoint $normalizedEndpoint is not reachable: $cause. " +
                    "Start the target browser with --remote-debugging-port and retry attach."
            }
            if (shouldCreateFirstTab(createTab, verification.pageTargetCount)) {
                // The caller explicitly allowed the visible side effect: the bind
                // path creates exactly one blank tab. Not a failure.
                return null
            }
            if (verification.pageTargetCount == 0) {
                return "CDP endpoint $normalizedEndpoint is reachable but has no page targets " +
                    "(${verification.detail}). Open a tab in the target browser, then retry attach — " +
                    "or attach through the extension: browser4-cli attach --extension. Pass " +
                    "`--create-tab` to have Browser4 open one blank tab instead"
            }
            return null
        }

        /**
         * Whether an attach must create the first page tab.
         *
         * Deliberately small and unit-testable, because it is the whole decision
         * behind `--create-tab`: Browser4 mutates a browser it does NOT own only
         * when the caller said so (`createTab`), and only when the verified
         * endpoint really advertised nothing to drive. A browser that already
         * has a page never gets another one from this flag.
         */
        fun shouldCreateFirstTab(createTab: Boolean, observedPageTargets: Int): Boolean =
            createTab && observedPageTargets == 0

        /**
         * The code for the condition [describeAttachFailure] just described.
         *
         * Kept beside the message so the two can never disagree about which
         * endpoint condition was observed — a client that branches on the code
         * must land in the same branch a human reading the sentence would.
         */
        fun attachFailureCode(verification: CdpEndpointVerification): ToolErrorCode = when {
            // An HTTP 404 proves something answered, just not on the CDP
            // discovery path — a different condition from "nothing is listening".
            !verification.reachable && verification.versionStatus == HTTP_NOT_FOUND ->
                ToolErrorCode.ENDPOINT_NOT_CDP

            !verification.reachable -> ToolErrorCode.ENDPOINT_UNREACHABLE
            verification.pageTargetCount == 0 -> ToolErrorCode.ENDPOINT_NO_PAGE_TARGETS
            // The endpoint answered with at least one page target, so there is no
            // attach failure to classify; a transport failure after that point is
            // the generic upstream/CDP case.
            else -> ToolErrorCode.CDP_ERROR
        }

        /**
         * The browser family a channel name selects: `"edge"`, `"brave"`,
         * `"chrome"`, or null for a name that selects neither (a raw endpoint,
         * a custom name).
         *
         * Token-based like the CLI's own channel parser, so `msedge-dev` and
         * `edge` are Edge while `chrome-canary` is Chrome and `brave-beta`
         * is Brave. The backend does not import the CLI's channel enum:
         * the wire value is a plain string.
         *
         * Order matters: "edge" before "chrome" (Chrome substring is in
         * "msedge"), and "brave" before "chrome" (same reason).
         */
        fun channelFamily(channel: String): String? {
            val lower = channel.trim().lowercase()
            return when {
                "edge" in lower -> "edge"
                "brave" in lower -> "brave"
                "chrome" in lower || "chromium" in lower -> "chrome"
                else -> null
            }
        }

        /**
         * Why a requested channel does not match the browser that answered, or
         * `null` when there is nothing to object to.
         *
         * Chrome, Edge, and Brave all share the conventional debugging port
         * 9222, so a channel name can resolve another family's browser —
         * the attach must say so instead of binding it. Family matching
         * rules:
         *
         * - Edge request → Edge only
         * - Brave request → Brave only
         * - Chrome request → Chrome + generic Chromium forks (Opera/Vivaldi)
         *   but NOT Edge or Brave (each has its own channel now)
         *
         * Pure so the decision is unit-testable without a browser.
         */
        fun channelMismatch(
            requestedChannel: String?,
            actualBrowser: String?,
            endpointDescription: String,
        ): String? {
            val channel = requestedChannel?.trim()?.takeIf { it.isNotEmpty() } ?: return null
            val requestedFamily = channelFamily(channel) ?: return null
            val identity = BrowserIdentity.parse(actualBrowser)
            // No identity reported (an older endpoint, or a socket that refused
            // Browser.getVersion): nothing was observed, so nothing is refused.
            if (identity.family == "unknown") return null
            val matches = when (requestedFamily) {
                "edge" -> identity.family == "edge"
                "brave" -> identity.family == "brave"
                "chrome" -> identity.family in setOf("chrome", "chromium-other")
                else -> true // unknown requested family = no constraint
            }
            if (matches) return null
            val reported = identity.name ?: identity.family
            return "attach refused: channel '$channel' was requested, but $endpointDescription " +
                "reports $reported (${actualBrowser ?: identity.family}) — a different browser family. " +
                "Chrome, Edge, and Brave share the conventional debugging port, so a channel name can resolve " +
                "the wrong browser. Name the channel you meant (`--cdp brave` / `--cdp chrome` / `--cdp msedge`), " +
                "or pass that browser's exact endpoint so the wrong instance cannot be picked."
        }

        /**
         * Why a swarm session's requested channel cannot be honoured, or `null` when it can.
         *
         * A known channel is honoured per session: `ChannelAwareBrowserFetcher` builds
         * channel-scoped browser components for pages whose `conf` names another engine, so the
         * request no longer has to match the server's `browser.channel`. Only a name the backend
         * cannot resolve is refused here — with the supported aliases, so the caller can fix the
         * typo without reading the registry.
         *
         * Pure so the decision is unit-testable without a browser (same contract as
         * [channelMismatch]).
         */
        fun swarmChannelRefusal(requestedChannel: String?): String? {
            val requested = requestedChannel?.trim()?.takeIf { it.isNotEmpty() } ?: return null
            if (runCatching { BrowserBinaryResolverRegistry.select(requested) }.isSuccess) return null
            val supported = runCatching {
                BrowserBinaryResolverRegistry.all().flatMap { it.channelAliases }.distinct().sorted()
            }.getOrDefault(emptyList())
            return "swarm channel '$requested' is not a known browser channel. Supported channels: " +
                supported.joinToString(", ") { "'$it'" } +
                ". See https://github.com/platonai/Browser4/issues/664"
        }

        /**
         * The concurrency ceiling the pool engine declares
         * ([BrowserBinaryResolver.maxConcurrentPages]), or `null` when it declares none (or the
         * channel cannot be resolved).
         */
        fun engineMaxConcurrentPages(channel: String?): Int? = runCatching {
            BrowserBinaryResolverRegistry.select(channel).maxConcurrentPages
        }.getOrNull()

        /**
         * Clamp a swarm session's concurrency to the pool engine's page-load ceiling.
         *
         * `maxOpenTabs × maxBrowserContexts` is the number of pages the pool would load at once.
         * An engine that declares [maxConcurrentPages] gets `tabs ≤ cap` and
         * `contexts ≤ max(1, cap / tabs)`, so the product never exceeds the ceiling: moli
         * declaring 1 means one context with one tab, instead of the 6×2 that produced empty
         * pages and a retry storm (issue #664 / I4).
         *
         * Capabilities without either key are treated as the CLI's documented defaults
         * (8 tabs, 2 contexts), because that is what a bare `swarm create` ends up using.
         *
         * Opens both spellings (`maxBrowsers` — what [PulsarSettings.parse] reads — and
         * `maxBrowserContexts` — what the CLI sends and the session report shows) so every
         * reader sees the clamped value.
         *
         * @return the note to log when something was lowered, or `null` when nothing changed.
         * Pure: [maxConcurrentPages] is already resolved by the caller, so no resolver or
         * browser is needed to test the arithmetic.
         */
        fun clampSwarmConcurrency(
            capabilities: MutableMap<String, String?>,
            maxConcurrentPages: Int?,
        ): String? {
            val cap = maxConcurrentPages?.takeIf { it > 0 } ?: return null
            val requestedTabs = capabilities[MAX_OPEN_TABS_CAPABILITY]?.trim()?.toIntOrNull()?.takeIf { it > 0 }
            val requestedContexts = (capabilities[MAX_BROWSERS_CAPABILITY]
                ?: capabilities[MAX_BROWSER_CONTEXTS_CAPABILITY])
                ?.trim()?.toIntOrNull()?.takeIf { it > 0 }

            val tabs = minOf(requestedTabs ?: DEFAULT_SWARM_MAX_OPEN_TABS, cap)
            val contexts = minOf(requestedContexts ?: DEFAULT_SWARM_MAX_BROWSER_CONTEXTS, maxOf(1, cap / tabs))
            if (tabs == requestedTabs && contexts == requestedContexts) return null

            capabilities[MAX_OPEN_TABS_CAPABILITY] = tabs.toString()
            capabilities[MAX_BROWSERS_CAPABILITY] = contexts.toString()
            capabilities[MAX_BROWSER_CONTEXTS_CAPABILITY] = contexts.toString()
            return "engine caps concurrent page loads at $cap: maxOpenTabs " +
                "${requestedTabs ?: "(default)"} -> $tabs, maxBrowserContexts " +
                "${requestedContexts ?: "(default)"} -> $contexts"
        }

        /**
         * The session id whose browser list contains [port], ignoring
         * [excludeSessionId] (the session being attached) — or null.
         *
         * Pure so the wrong-browser decision can be tested without a browser:
         * [bindings] is `sessionId to boundPort` for every live session.
         */
        fun findForeignBrowserOwner(
            port: Int,
            bindings: List<Pair<String, Int>>,
            excludeSessionId: String?,
        ): String? {
            if (port <= 0) return null
            return bindings.firstOrNull { (sessionId, boundPort) ->
                sessionId != excludeSessionId && boundPort == port
            }?.first
        }

        /**
         * Every session id whose bound browser contains [port], ignoring
         * [excludeSessionId] — empty when none does.
         *
         * The list form is what a close needs: one attached endpoint can be
         * shared by more than two sessions, and *any* survivor means the shared
         * browser object must not be torn down (see [closeSession]).
         */
        fun findForeignBrowserOwners(
            port: Int,
            bindings: List<Pair<String, Int>>,
            excludeSessionId: String?,
        ): List<String> {
            if (port <= 0) return emptyList()
            return bindings
                .filter { (sessionId, boundPort) -> sessionId != excludeSessionId && boundPort == port }
                .map { it.first }
        }

        /**
         * Translate transport-level failure detail (often a raw Java exception
         * name such as "ConnectException") into plain language. Unknown causes
         * are returned unchanged so real diagnostics are never lost.
         */
        fun humanizeConnectionFailure(detail: String): String {
            val d = detail.lowercase()
            val nothingListening = d.contains("connection refused") ||
                d.contains("connectexception") ||
                d.contains("no route to host") ||
                d.contains("host is down") ||
                d.contains("unknownhostexception") ||
                d.contains("failed to connect")
            return if (nothingListening) {
                "nothing is listening on that address (connection refused)"
            } else {
                detail
            }
        }
    }

    // ------------------------------------------------------------------
    // Extension-attached sessions (Browser4 Chrome Extension relay)
    // ------------------------------------------------------------------

    /** Sessions waiting for the extension to connect via WebSocket. */
    private val pendingExtensionConnections = ConcurrentHashMap<String, PendingExtensionConnection>()

    /** Active extension browser instances keyed by sessionId. */
    private val extensionBrowsers = ConcurrentHashMap<String, ExtensionChromeService>()

    /**
     * Tracks every session that was created via [createExtensionAttachedSession].
     *
     * Unlike [extensionBrowsers] (which only contains sessions whose WebSocket is
     * currently connected), this set is permanent for the lifetime of the session.
     * It allows [resolveHealthySession] to distinguish "extension-attached but
     * disconnected" from "ordinary Browser4-launched" sessions — the former must
     * never be silently recreated as a Browser4-CDP session.
     */
    private val extensionSessionIds = ConcurrentHashMap.newKeySet<String>()

    /** Injected by [ai.platon.pulsar.rest.config.ExtensionWebSocketConfig]. */
    @Volatile
    var serverPort: Int = 18182

    /**
     * Creates a pending session that will be bound to the Browser4 Chrome
     * Extension once it connects via WebSocket.
     *
     * @param channel Optional browser channel hint (chrome, msedge, etc.) — informational only.
     * @param capabilities Optional session capabilities.
     * @return Info containing the sessionId and the ws:// endpoint URL the extension should connect to.
     */
    fun createExtensionAttachedSession(
        channel: String? = null,
        capabilities: Map<String, String?>? = null,
    ): ExtensionSessionInfo {
        // Clean up stale pending connections (older than 2 minutes)
        val now = System.currentTimeMillis()
        val staleIterator = pendingExtensionConnections.entries.iterator()
        while (staleIterator.hasNext()) {
            val (sid, pending) = staleIterator.next()
            if (now - pending.createdAt > 120_000) {
                logger.info("Cleaning up stale pending extension connection | sessionId={}", sid)
                staleIterator.remove()
            }
        }

        // Generate a unique session ID for each extension connection.
        // Passing an explicit ID prevents the fallback to DEFAULT_SESSION_ID.
        val explicitSessionId = java.util.UUID.randomUUID().toString()
        val normalizedCapabilities = normalizeCapabilities(explicitSessionId, capabilities)
        val sessionId = normalizedCapabilities.getValue(SESSION_ID_CAPABILITY).toString()

        // Create the managed session (without a bound browser yet).
        val session = sessions.computeIfAbsent(sessionId) {
            createManagedSession(sessionId, normalizedCapabilities, SessionKind.EXTENSION_ATTACHED)
        }
        // Remember the REQUESTED channel.  It is informational: the browser
        // that actually connects may differ (wrong-browser attach), which is
        // why the real identity is captured from the WS handshake in
        // onExtensionConnected and surfaced alongside this field.
        session.attachChannel = channel

        // An extension session is not usable until the extension connects via
        // WebSocket — mark it stopped up front (onExtensionConnected flips it
        // to ACTIVE).  Previously this state was derived lazily by the health
        // check inside getSession; with pure-lookup getSession it must be set
        // here explicitly.
        session.status = SessionStatus.STOPPED

        // Track this session as extension-attached so resolveHealthySession
        // never silently recreates it as an ordinary Browser4-CDP session.
        extensionSessionIds.add(sessionId)

        val wsEndpoint = "ws://127.0.0.1:$serverPort/ws/extension/$sessionId"
        pendingExtensionConnections[sessionId] = PendingExtensionConnection(
            sessionId = sessionId,
            wsEndpoint = wsEndpoint,
            createdAt = System.currentTimeMillis()
        )

        logger.info(
            "Created pending extension session {} at {} (channel={})",
            sessionId, wsEndpoint, channel ?: "default"
        )

        return ExtensionSessionInfo(sessionId, wsEndpoint)
    }

    /**
     * Called by [ExtensionWebSocketHandler] when an extension WebSocket
     * connection is established.  Creates an [ExtensionChromeService] wrapping
     * the connection and binds it as the browser for the pending session.
     *
     * @param ua The User-Agent header of the WebSocket handshake — the only
     *   reliable signal of WHICH browser really connected (Chrome vs Edge
     *   both run the same store extension id, so Origin cannot distinguish
     *   them).  Parsed into [BrowserIdentity] and stored on the session for
     *   attach/list/status display; a mismatch with the requested channel
     *   surfaces the "attached to the wrong browser" case.
     */
    fun onExtensionConnected(sessionId: String, sender: ExtensionMessageSender, ua: String? = null) {
        val pending = pendingExtensionConnections.remove(sessionId)
        val isReconnect = pending == null && extensionSessionIds.contains(sessionId)
        if (pending == null && !isReconnect) {
            throw IllegalStateException("No pending extension connection for session $sessionId")
        }

        val managedSession = sessions[sessionId]
            ?: throw IllegalStateException("Session $sessionId not found")

        val identity = BrowserIdentity.parse(ua)
        managedSession.browserIdentity = identity
        logger.info(
            "Extension handshake for session {} | requestedChannel={} | actualBrowser={} {} | ua={}",
            sessionId, managedSession.attachChannel ?: "default",
            identity.name ?: identity.family, identity.version ?: "", identity.rawUa ?: "n/a"
        )
        if (isReconnect) {
            logger.info("Extension reconnected to registered session {} — rebinding relay browser", sessionId)
        }

        // Create the ExtensionChromeService that bridges the WebSocket
        // relay protocol to the internal ChromeService abstraction.
        val extChrome = ExtensionChromeService(sender, sessionId)

        // Wrap it as a PulsarBrowser so the session can use it.
        // The extension browser is an EXTERNAL browser: it is not launched by this JVM and
        // owns its user data dir on the user's machine. Name it with a deterministic
        // external identity keyed by the session id, so every reconnect of the same session
        // (and every restart with the same session id) refers to the same browser identity —
        // no random disposable profile is ever fabricated, and no local directory is created.
        val browser = PulsarBrowser(
            id = BrowserId.external(sessionId),
            chrome = extChrome,
            settings = BrowserSettings(),
            launcher = null
        )

        // Bind the browser to the agentic session.
        managedSession.agenticSession.bindBrowser(browser)
        managedSession.status = SessionStatus.ACTIVE
        extensionBrowsers[sessionId] = extChrome

        // Create and bind a driver from the extension browser in a background
        // thread.  We must NOT block the WebSocket handler thread — the
        // extension.initialized event is delivered on the same Jetty thread that
        // calls afterConnectionEstablished, so blocking here would deadlock event
        // delivery.
        bindExtensionDriver(sessionId, managedSession.agenticSession, browser)

        logger.info(
            "Extension connected and bound to session {} (reconnect={}) | elapsed={}ms",
            sessionId, isReconnect,
            if (pending != null) System.currentTimeMillis() - pending.createdAt else 0L
        )
    }

    /**
     * Binds a driver to the extension browser for the given agentic session in
     * a background thread, preferring a non-about:blank page tab. Both the
     * initial connect and the reconnect paths share this logic.
     */
    private fun bindExtensionDriver(sessionId: String, agenticSession: AgenticSession, browser: PulsarBrowser) {
        Thread {
            try {
                val deadline = System.currentTimeMillis() + 15_000
                var tabs = browser.listTabs()
                while (tabs.isEmpty() && System.currentTimeMillis() < deadline) {
                    Thread.sleep(200)
                    tabs = browser.listTabs()
                }
                if (tabs.isNotEmpty()) {
                    // Prefer a non-about:blank page tab; null when tabs exist
                    // but none is a page target (e.g. devtools windows).
                    val chosen = choosePageTab(tabs.toList())
                    if (chosen != null) {
                        val driver = browser.newDriverForTab(chosen)
                        // Claim the CDP event-listener slots for network tracking
                        // and routing before any navigation runs on this driver
                        // (the base NetworkManager registers its listeners on
                        // navigation, and the dispatcher keeps one listener per
                        // key — a later registration would silently never fire).
                        if (driver is PulsarWebDriver) {
                            NetworkObserver.forProtocol(driver.browserProtocol).preRegister()
                            RouteManager.forProtocol(driver.browserProtocol).preRegister()
                        }
                        driver.free()
                        // Initialize CDP so the driver is operational.
                        runBlocking { driver.browserProtocol.pageEnable() }
                        val b4Driver = toBrowser4Driver(driver)
                        agenticSession.bindDriver(b4Driver)
                        // Track the active tab so switchTab / listTabs work correctly.
                        (browser as? AbstractBrowser)?.frontDriver = b4Driver
                        logger.info(
                            "Created extension driver for session {} (tab: {})",
                            sessionId, driver.chromeTab.url
                        )
                    } else {
                        logger.warn("No page tabs available for extension session {}", sessionId)
                    }
                } else {
                    logger.warn(
                        "No tabs available for extension session {} after waiting",
                        sessionId
                    )
                }
            } catch (e: Exception) {
                logger.error(
                    "Failed to create extension driver for session {}: {}",
                    sessionId, e.message, e
                )
            }
        }.apply {
            name = "extension-driver-binder-$sessionId"
            isDaemon = true
            start()
        }
    }

    /**
     * Routes an incoming text message from the extension WebSocket to the
     * appropriate [ExtensionChromeService].
     *
     * A `Page.windowOpen` event the browser's popup blocker refused is dropped
     * here: the driver reacts to every window-open event by opening a tab, and
     * for a refused call that tab is the stray `about:blank` users see next to
     * the page they are working on (see [ExtensionWindowOpenPolicy]).
     */
    fun routeExtensionMessage(sessionId: String, message: String) {
        if (ExtensionWindowOpenPolicy.isBlockedWindowOpen(message)) {
            logger.debug(
                "Ignoring window.open refused by the browser's popup blocker | sessionId={}", sessionId
            )
            return
        }
        extensionBrowsers[sessionId]?.handleIncomingMessage(message)
    }

    /**
     * Called when the extension WebSocket disconnects.  Closes the
     * [ExtensionChromeService] and marks the session stopped.
     */
    fun onExtensionDisconnected(sessionId: String) {
        val browser = extensionBrowsers.remove(sessionId)
        browser?.close()
        pendingExtensionConnections.remove(sessionId)

        logger.info("Extension disconnected from session {}", sessionId)

        // Mark the session as stopped so health checks reflect the state.
        sessions[sessionId]?.let { session ->
            if (session.status != SessionStatus.STOPPED) {
                session.status = SessionStatus.STOPPED
            }
        }
    }

    /**
     * Returns true if the extension has connected and the session has a bound
     * extension browser.
     */
    fun isExtensionSessionReady(sessionId: String): Boolean {
        return extensionBrowsers.containsKey(sessionId)
    }

    /**
     * 所有已连接 Extension 浏览器的汇总 —— 供 UI 面板展示。
     *
     * 每条记录来自一个 [ManagedSession]（SessionKind.EXTENSION_ATTACHED）：
     * - 是否已建立 WebSocket 连接
     * - 连接后观察到的浏览器身份（family / name / version）
     * - 用户请求的 channel hint
     * - 对应 sessionId 和当前状态
     *
     * 同时包含仍在等待 Extension 连接的 pending session。
     */
    fun listExtensionBrowserInfo(): ExtensionBrowserInfoSummary {
        val connected = extensionBrowsers.keys.mapNotNull { sid -> sessions[sid] }.map { s ->
            ExtensionBrowserInfo(
                sessionId = s.sessionId,
                status = s.status.wire,
                connected = true,
                family = s.browserIdentity?.family,
                name = s.browserIdentity?.name,
                version = s.browserIdentity?.version,
                attachChannel = s.attachChannel,
                createdAt = s.createdAt,
            )
        }
        val pending = pendingExtensionConnections.keys.mapNotNull { sid -> sessions[sid] }.map { s ->
            ExtensionBrowserInfo(
                sessionId = s.sessionId,
                status = s.status.wire,
                connected = false,
                family = s.browserIdentity?.family,
                name = s.browserIdentity?.name,
                version = s.browserIdentity?.version,
                attachChannel = s.attachChannel,
                createdAt = s.createdAt,
            )
        }
        return ExtensionBrowserInfoSummary(
            connectedCount = connected.size,
            pendingCount = pending.size,
            items = connected + pending,
        )
    }

    data class ExtensionBrowserInfo(
        val sessionId: String,
        val status: String,
        val connected: Boolean,
        val family: String?,
        val name: String?,
        val version: String?,
        val attachChannel: String?,
        val createdAt: Long,
    )

    data class ExtensionBrowserInfoSummary(
        val connectedCount: Int,
        val pendingCount: Int,
        val items: List<ExtensionBrowserInfo>,
    )

    // ------------------------------------------------------------------
    // Internal data classes
    // ------------------------------------------------------------------

    data class ExtensionSessionInfo(
        val sessionId: String,
        val wsEndpoint: String
    )

    private data class PendingExtensionConnection(
        val sessionId: String,
        val wsEndpoint: String,
        val createdAt: Long
    )

    /**
     * Extracts the port number from a CDP endpoint URL.
     * Handles formats: http://host:port, ws://host:port/path, host:port
     * IPv6 addresses are supported when bracketed (e.g. [::1]:9222).
     */
    private fun parsePortFromEndpoint(endpoint: String): Int {
        // Try parsing as-is first, then with an http:// scheme prepended.
        val uri = try {
            URI(endpoint)
        } catch (_: Exception) {
            URI.create("http://$endpoint")
        }

        if (uri.port > 0) return uri.port

        // Fallback: extract host:port from the authority-like portion.
        // Strip scheme and path, then parse the remaining host:port.
        val hostPort = endpoint
            .substringAfter("://")       // drop scheme (http://, ws://, etc.)
            .substringBefore('/')        // drop path / query / fragment
            .substringBefore('?')
            .substringBefore('#')

        // IPv6: the port follows the closing bracket, e.g. [::1]:9222
        if (hostPort.contains(']')) {
            val afterBracket = hostPort.substringAfterLast(']')
            if (afterBracket.startsWith(':')) {
                return afterBracket.removePrefix(":").toIntOrNull()
                    ?: throw IllegalArgumentException(
                        "Could not parse CDP port from endpoint: $endpoint")
            }
            throw IllegalArgumentException(
                "IPv6 address must be followed by :port in endpoint: $endpoint")
        }

        // Plain host:port (IPv4 or hostname)
        val lastColon = hostPort.lastIndexOf(':')
        if (lastColon >= 0) {
            return hostPort.substring(lastColon + 1).toIntOrNull()
                ?: throw IllegalArgumentException(
                    "Could not parse CDP port from endpoint: $endpoint")
        }

        throw IllegalArgumentException(
            "Could not parse CDP port from endpoint: $endpoint")
    }

    private fun recreateUnhealthySession(
        sessionId: String,
        capabilities: Map<String, String?>,
        staleSession: ManagedSession,
    ): ManagedSession {
        return sessions.compute(sessionId) { _, existingSession ->
            when {
                existingSession == null -> createManagedSession(sessionId, capabilities)
                checkHealthyBlocking(existingSession).isOK -> {
                    if (existingSession.status != SessionStatus.ACTIVE) {
                        existingSession.status = SessionStatus.ACTIVE
                    }
                    existingSession
                }

                else -> {
                    markSessionInactive(existingSession)
                    if (existingSession === staleSession) {
                        logger.warn("Cached session {} is unhealthy, creating a replacement", sessionId)
                    } else {
                        logger.warn("Concurrent cached session {} is unhealthy, creating a replacement", sessionId)
                    }
                    // The replacement must keep what the session was CREATED with —
                    // above all its browser channel. Rebuilding it from the current
                    // request alone silently turned a moli session into a Chrome one
                    // whenever a caller addressed the session only by id (a crawl
                    // does exactly that), so the crawl ran on the wrong engine while
                    // the moli session was reported as the fetch session. Requested
                    // capabilities still win, so an explicit override on the
                    // re-creating call is honored.
                    val inherited = LinkedHashMap<String, String?>()
                    existingSession.capabilities?.let { inherited.putAll(it) }
                    inherited.putAll(capabilities)
                    createManagedSession(sessionId, inherited)
                }
            }
        }!!
    }

    /**
     * Tries to recover a session whose browser process is healthy but whose
     * driver link (the CDP connection to the browser's backend tab) is lost —
     * e.g. after the machine slept and the websocket died, or the backend tab
     * was closed.
     *
     * Recovery prefers an in-place [WebDriver.reconnect] of the SAME driver
     * (same tab — pulsar 4.11.5+ re-establishes the CDP link and re-enables
     * the protocol agents). When that is not supported or fails, a fresh
     * driver is created on the SAME [Browser] instance and bound to the
     * session, so the Chrome profile (cookies, manual logins) is preserved
     * either way. The stale driver is unbound but its tab is left open — it
     * may be the user's visible page. Returns true when recovery succeeds;
     * the caller then proceeds with the normal recreate-with-fresh-profile
     * path otherwise.
     */
    private fun recoverLostDriverLink(session: ManagedSession): Boolean {
        val agenticSession = session.agenticSession
        val browser = agenticSession.boundBrowser ?: return false
        val staleDriver = agenticSession.boundDriver ?: return false

        // Browser itself is dead → the normal recreate path applies.
        if (!browser.healthy().isOK) return false
        // Driver link is fine → nothing to recover.
        if (runBlocking { staleDriver.healthy() }.isOK) return false

        return runCatching {
            // Preferred: reconnect the SAME driver (and the same tab) in place.
            if (runBlocking { staleDriver.reconnect() }) {
                return@runCatching true
            }

            // Fallback: bind a fresh driver on the SAME browser instance.
            // Plain field read on the stale driver — no CDP call, so this
            // cannot hang on the dead link. The new tab opens at the last
            // known URL to mirror what the user was looking at.
            val lastUrl = (staleDriver as? PulsarWebDriver)?.navigateUrl
            val rawDriver = browser.newDriver(lastUrl ?: "about:blank")
            val replacement = when (rawDriver) {
                is Browser4WebDriver -> rawDriver
                is PulsarWebDriver -> Browser4WebDriver.from(rawDriver)
                else -> rawDriver
            }

            // Unbind the stale driver before binding the replacement so
            // boundDriver (the first WebDriver bean) resolves to the new one.
            agenticSession.unbindDriver(staleDriver)
            agenticSession.bindDriver(replacement)

            runBlocking { replacement.healthy().isOK }
        }.getOrElse { e ->
            logger.warn("Failed to recover driver link for session {}: {}", session.sessionId, e.message)
            false
        }
    }

    private fun markSessionActive(session: ManagedSession): ManagedSession {
        if (session.status != SessionStatus.ACTIVE) {
            session.status = SessionStatus.ACTIVE
        }
        return session
    }

    private fun markSessionInactive(session: ManagedSession) {
        session.status = SessionStatus.STOPPED
    }

    private fun normalizeCapabilities(
        explicitSessionId: String? = null,
        capabilities: Map<String, String?>?,
    ): Map<String, String?> {
        val normalizedCapabilities = LinkedHashMap(capabilities.orEmpty())
        val hasExplicitSessionId = !explicitSessionId.isNullOrBlank()
        val requestedSessionId = normalizedCapabilities[SESSION_ID_CAPABILITY]?.trim()
        val sessionId = when {
            explicitSessionId.equals(DEFAULT_SESSION_ID, ignoreCase = true) -> generateDefaultSessionId()
            explicitSessionId.equals(SWARM_SESSION_ID, ignoreCase = true) -> SWARM_SESSION_ID
            hasExplicitSessionId -> resolveSessionId(explicitSessionId.trim())
            requestedSessionId.isNullOrBlank() || requestedSessionId.equals(
                DEFAULT_SESSION_ID,
                ignoreCase = true
            ) -> generateDefaultSessionId()

            requestedSessionId.equals(SWARM_SESSION_ID, ignoreCase = true) -> SWARM_SESSION_ID
            else -> resolveSessionId(requestedSessionId)
        }

        val requestedProfileMode = BrowserProfileMode.fromString(
            normalizedCapabilities[PROFILE_MODE_CAPABILITY]?.toString()
        )

        // The stable UUID that DEFAULT resolves to (if it has been resolved
        // already). Both the literal "DEFAULT" and this UUID address the
        // default session slot and must never be treated as named.
        val defaultSessionUuid = displayNameToSessionId[DEFAULT_SESSION_ID]

        // A named session is any session explicitly addressed by a display
        // name or id other than DEFAULT/SWARM (by literal name or by the
        // resolved default UUID). Named sessions bind a dedicated, stable
        // chrome user data dir keyed by the resolved session id, so
        // reopening the session never rotates to another profile (and never
        // silently clobbers another session's state).
        val isNamedSession = if (hasExplicitSessionId) {
            !explicitSessionId.equals(DEFAULT_SESSION_ID, ignoreCase = true) &&
                !explicitSessionId.equals(SWARM_SESSION_ID, ignoreCase = true) &&
                !explicitSessionId.equals(defaultSessionUuid, ignoreCase = true)
        } else {
            !requestedSessionId.isNullOrBlank() &&
                !requestedSessionId.equals(DEFAULT_SESSION_ID, ignoreCase = true) &&
                !requestedSessionId.equals(SWARM_SESSION_ID, ignoreCase = true) &&
                !requestedSessionId.equals(defaultSessionUuid, ignoreCase = true)
        }

        normalizedCapabilities[SESSION_ID_CAPABILITY] = sessionId
        // Resolve "is this a DEFAULT session?" BEFORE the profileMode tree,
        // because `sessionId` has already been rewritten from the literal
        // "DEFAULT" to a stable UUID (line 1722-1731) — comparing `sessionId`
        // against DEFAULT_SESSION_ID here would always be false, making the
        // three DEFAULT branches below dead code. Checking both the explicit
        // single-arg path and the capabilities-map path covers every caller.
        // Also resolve "no session id given" (null / blank) as the DEFAULT
        // slot — the capabilities-only overload (no explicitSessionId arg,
        // no SESSION_ID_CAPABILITY) addresses the same DEFAULT session as
        // getOrCreateSession("DEFAULT"). Without this branch the two entry
        // points diverge: explicit DEFAULT is an isDefaultSession (and falls
        // through to DEFAULT/SEQUENTIAL guard rails below) but a blank one
        // looked like a named session and always got SEQUENTIAL.
        val isDefaultSession = when {
            hasExplicitSessionId && explicitSessionId.equals(
                DEFAULT_SESSION_ID, ignoreCase = true
            ) -> true
            !requestedSessionId.isNullOrBlank() &&
                requestedSessionId.equals(DEFAULT_SESSION_ID, ignoreCase = true) -> true
            // Only the capabilities-only (no explicitSessionId) overload with
            // a blank/null SESSION_ID_CAPABILITY is the DEFAULT slot. If the
            // caller passed an explicit sessionId (even "team-f") we must
            // not absorb that into DEFAULT — it was a deliberate choice.
            !hasExplicitSessionId && requestedSessionId.isNullOrBlank() -> true
            else -> false
        }
        val profileMode = when {
            sessionId.equals(SWARM_SESSION_ID, ignoreCase = true) -> when (requestedProfileMode) {
                BrowserProfileMode.TEMPORARY -> BrowserProfileMode.TEMPORARY
                BrowserProfileMode.SEQUENTIAL -> BrowserProfileMode.SEQUENTIAL
                else -> BrowserProfileMode.SEQUENTIAL
            }

            // DEFAULT sessions honor an explicit SEQUENTIAL override (so the
            // named-session-style pool can be used as a fallback), but any
            // other mode (TEMPORARY, PROTOTYPE, SYSTEM_DEFAULT, null) reverts
            // to DEFAULT — the caller must not silently turn a long-lived
            // shared session into a disposable TEMPORARY or a deprecated
            // SYSTEM_DEFAULT by passing a capability.
            isDefaultSession && requestedProfileMode == BrowserProfileMode.SEQUENTIAL -> BrowserProfileMode.SEQUENTIAL
            isDefaultSession -> BrowserProfileMode.DEFAULT

            // Named sessions below: honor an explicit TEMPORARY request;
            // otherwise keep SEQUENTIAL as the mode marker while `contextDir`
            // pins the session's dedicated profile.
            requestedProfileMode == BrowserProfileMode.TEMPORARY -> BrowserProfileMode.TEMPORARY
            requestedProfileMode == BrowserProfileMode.SEQUENTIAL -> BrowserProfileMode.SEQUENTIAL
            else -> BrowserProfileMode.SEQUENTIAL
        }
        normalizedCapabilities[PROFILE_MODE_CAPABILITY] = profileMode.name
        if (isNamedSession && profileMode == BrowserProfileMode.SEQUENTIAL) {
            normalizedCapabilities[CONTEXT_DIR_CAPABILITY] = computeNamedSessionContextDir(sessionId).toString()
        }

        return normalizedCapabilities
    }

    /**
     * Resolve a session id to its stable UUID.
     *
     * A display name that has not been seen before is registered in
     * [displayNameToSessionId] and gets a fresh UUID; a name that is already
     * registered returns its existing UUID; an id that is already a resolved
     * session UUID (a registered value) is returned as-is — so addressing a
     * session by display name, by UUID, or through either API entry point
     * always lands on the same session.
     */
    private fun resolveSessionId(sessionId: String): String {
        val trimmed = sessionId.trim()
        // Already a resolved session UUID (registered as a display-name
        // value, or already a live session key)? Keep it as-is instead of
        // wrapping it in a new UUID — otherwise addressing an existing
        // session by its UUID would silently create a different session.
        if (displayNameToSessionId.containsValue(trimmed) || sessions.containsKey(trimmed)) {
            return trimmed
        }
        // Register the display name and persist the mapping (persistence
        // happens after insertion — never from inside computeIfAbsent).
        return resolveOrCreateDisplayNameMapping(trimmed)
    }

    /**
     * Compute the dedicated chrome context directory for a named session.
     *
     * The directory is derived deterministically from the resolved session id
     * (the stable UUID persisted in the session registry), so reopening the
     * same named session always binds the same chrome user data dir — across
     * reopens and across server restarts. Named profiles live in their own
     * group ("named"), separated from the rotating SEQUENTIAL pool.
     *
     * The directory itself is NOT created here: it is materialized lazily at
     * browser launch ([AbstractPulsarSession.createBoundDriver] calls
     * `Files.createDirectories` before binding the profile), so an unused
     * named session costs nothing on disk.
     */
    private fun computeNamedSessionContextDir(sessionId: String): Path {
        val safeName = sessionId.replace(Regex("[^A-Za-z0-9._-]"), "_")
        return AppPaths.getContextBaseDir(NAMED_CONTEXT_GROUP, BrowserType.PULSAR_CHROME)
            .resolve("cx.$safeName")
    }

    /**
     * Generates a stable UUID for the default session slot.  The first call
     * creates a new UUID and records the mapping; subsequent calls return the
     * same UUID so that repeated {@code open_session} calls reuse the same
     * session instead of creating a new one each time.
     */
    private fun generateDefaultSessionId(): String {
        return resolveOrCreateDisplayNameMapping(DEFAULT_SESSION_ID)
    }

    /**
     * Resolves a display name to its stable UUID, creating (and persisting)
     * the mapping on first use.
     *
     * Note: this must NOT persist from inside `ConcurrentHashMap.computeIfAbsent`
     * — the mapping function runs *before* the entry is inserted, so a
     * snapshot taken there would miss the new mapping.
     */
    private fun resolveOrCreateDisplayNameMapping(name: String): String {
        displayNameToSessionId[name]?.let { return it }
        val newId = UUID.randomUUID().toString()
        val raced = displayNameToSessionId.putIfAbsent(name, newId)
        if (raced == null) {
            persistSessionRegistry()
            return newId
        }
        return raced
    }

    /**
     * Retrieves a session by ID — **pure lookup**, no side effects.
     *
     * Unlike [getOrRecoverSession], this never creates the default session on
     * demand and never runs health checks / recreation.  Use it for read-only
     * paths (listing, readiness checks) where a stale or missing session must
     * surface as-is instead of being silently repaired.
     *
     * @param sessionId The session identifier (display name or UUID).
     * @return The managed session, or null if not found.
     */
    fun getSession(sessionId: String): ManagedSession? {
        val resolvedId = displayNameToSessionId.getOrDefault(sessionId, sessionId)
        val session = sessions[resolvedId]
        if (session == null) {
            logger.debug("getSession: {} not found in sessions (resolvedId={})", sessionId, resolvedId)
        }
        session?.lastAccessedAt = System.currentTimeMillis()
        return session
    }

    /**
     * Retrieves a session for use, recovering it when needed.
     *
     * Full previous [getSession] semantics: resolves display names, creates
     * the default session on demand, runs a health check and transparently
     * recreates unhealthy Browser4-launched sessions (same session ID, fresh
     * browser).  Use this on execution paths where a command must succeed
     * against a live browser.
     *
     * @param sessionId The session identifier (display name or UUID).
     * @return The managed session (possibly recreated), or null if not found.
     */
    fun getOrRecoverSession(sessionId: String): ManagedSession? {
        val resolvedId = displayNameToSessionId.getOrDefault(sessionId, sessionId)
        val session = if (resolvedId != sessionId) {
            // Look up by resolved UUID
            sessions[resolvedId]?.let { existingSession ->
                val normalizedCapabilities = normalizeCapabilities(
                    resolvedId,
                    existingSession.capabilities ?: mapOf(SESSION_ID_CAPABILITY to existingSession.sessionId)
                )
                resolveHealthySession(resolvedId, normalizedCapabilities, existingSession)
            }.also { if (it == null) logger.warn("getOrRecoverSession: resolvedId={} not found in sessions (displayName path, input={})", resolvedId, sessionId) }
        } else if (sessionId.equals(DEFAULT_SESSION_ID, ignoreCase = true)) {
            getOrCreateSession(mapOf(SESSION_ID_CAPABILITY to DEFAULT_SESSION_ID))
        } else {
            sessions[sessionId]?.let { existingSession ->
                val normalizedCapabilities = normalizeCapabilities(
                    sessionId,
                    existingSession.capabilities ?: mapOf(SESSION_ID_CAPABILITY to existingSession.sessionId)
                )
                resolveHealthySession(sessionId, normalizedCapabilities, existingSession)
            }.also { if (it == null) logger.warn("getOrRecoverSession: sessionId={} not found in sessions (direct path). known keys={}", sessionId, sessions.keys().toList().take(10)) }
        }
        session?.lastAccessedAt = System.currentTimeMillis()
        return session
    }

    /**
     * Deletes a session and cleans up resources.
     *
     * The session ID may be a display name (e.g. "team-a") or the resolved
     * UUID — both are accepted, mirroring [getSession].
     *
     * @param sessionId The session identifier (display name or UUID).
     * @return True if the session was deleted, false if not found.
     */
    fun deleteSession(sessionId: String): Boolean {
        return closeSession(sessionId) != null
    }

    /**
     * Closes a session and reports what actually happened to the browser process
     * and the profile directory it owned.
     *
     * The report exists because the previous contract could only say "closed": a
     * browser process whose session row was gone, or a kill that did not take,
     * was indistinguishable from a clean shutdown — the CLI then printed
     * "Browser terminated" over a live process. [SessionCloseReport] carries the
     * verified outcome instead.
     *
     * @param sessionId The session identifier (display name or UUID).
     * @return the report, or null when no such session exists.
     */
    fun closeSession(sessionId: String): SessionCloseReport? {
        // Resolve display names to their UUID, matching getSession.  Without
        // this, closing by display name silently "fails" and leaks the session.
        val resolvedId = displayNameToSessionId.getOrDefault(sessionId, sessionId)
        val session = sessions.remove(resolvedId) ?: return null

        // The context dir must be read BEFORE closing: a destroyed browser may
        // no longer answer `id`, and it is the only handle on the pid marker and
        // the profile that has to be reclaimed.
        var contextDir: Path? = null
        var processReport: ProcessTerminationReport? = null
        var profileReport: ProfileCleanupReport? = null
        var sharedWith: List<String> = emptyList()
        // Non-fatal failures the caller must surface: the session record is
        // removed before the resource teardown, so swallowing these made a
        // failed close look like a clean one.
        val warnings = mutableListOf<String>()

        try {
            val pulsarSession = session.agenticSession
            val browser = pulsarSession.boundBrowser
            contextDir = ownsBrowser(session, browser)?.let { browserContextDir(it) }

            // logger.info("---------------------DELETE MANAGED SESSION BEGIN----------------------------")
            logger.info(
                "---- Deleting session `{}`, closing pulsar session #{} {}",
                resolvedId, pulsarSession.id, pulsarSession.display
            )

            // Sessions attached to the SAME CDP endpoint drive one shared browser
            // object, and closing that object retires every driver registered on
            // it. Closing it for one attached session therefore also killed a
            // sibling session's driver and the tab it was driving, contradicting
            // the documented "closing one name never tears down a different name's
            // session" (attach-remote-debug#3). When a sibling is still attached,
            // this close DETACHES: the session's own driver goes — with the tab it
            // drove — and the shared browser object stays for the survivor.
            // Only attached sessions can share a browser object: a Browser4-launched
            // session owns its own, on its own port.
            //
            // "Same endpoint" includes the HOST: a session may now attach to a
            // browser on another machine, and two machines routinely use the same
            // DevTools port. A different host means a different browser, which this
            // close must not mistake for a shared one.
            sharedWith = if (session.kind == SessionKind.CDP_ATTACHED) {
                findSessionsOwningBrowserPort(
                    (browser as? PulsarBrowser)?.port ?: 0,
                    resolvedId,
                    (browser as? PulsarBrowser)?.host,
                )
            } else {
                emptyList()
            }
            if (sharedWith.isNotEmpty()) {
                detachFromSharedAttachedBrowser(pulsarSession, browser, sharedWith, resolvedId)
            }

            // Close the session AND deregister it from the context's session
            // registry. A plain close() leaves a zombie session in
            // context.sessions; `ensureSwarmSession` looks sessions up by label
            // and would otherwise return the closed swarm session forever,
            // leaving every new swarm task "queued" and never consumed.
            runCatching { pulsarSession.context.closeSession(pulsarSession) }
                .onFailure { e ->
                    logger.warn("Failed to deregister session {}, falling back to plain close: {}", sessionId, e.message)
                    pulsarSession.close()
                }
            // Close the companion browser if it exists — but never the one a
            // sibling session is still driving.
            if (browser != null && sharedWith.isEmpty()) {
                // A CDP-attached browser is OWNED BY THE USER, not by Browser4.
                // closeBrowser() below closes every tab the session holds a
                // driver for; when those are the browser's only tabs the headed
                // Chrome exits with its last window. To honour the documented
                // "close disconnects, the browser keeps running" contract, open
                // a standalone about:blank tab (not enrolled as a session
                // driver) BEFORE tearing down, so a window always survives.
                if (session.kind == SessionKind.CDP_ATTACHED) {
                    (browser as? PulsarBrowser)?.let { preserveAttachedBrowserWithBlankTab(it) }
                }
                // might be already closed by the session, but we ensure it's closed here to release resources
                // TODO: remove this redundant close call after confirming that session.close() always closes the browser
                pulsarSession.context.browserManager.closeBrowser(browser)
            }

            logger.info("---- Deleted session `{}` and released resources", resolvedId)
            // logger.info("----------------------DELETE MANAGED SESSION END---------------------------")
        } catch (e: Exception) {
            val chain = exceptionChainText(e)
            val message = e.message ?: e.javaClass.simpleName
            if (session.kind == SessionKind.EXTENSION_ATTACHED && isExtensionDetachRace(chain)) {
                // Removing an extension session's tab detaches the debugger, and
                // that detach cancels the pending `chrome.tabs.remove` future, so
                // a NORMAL disconnect surfaced as "closeTab timed out or failed …
                // CancellationException".  The detach is the success signal: log
                // it at debug and keep the session close successful.
                logger.debug(
                    "Extension session {} detached; the tab close raced the debugger detach: {}",
                    resolvedId, message
                )
            } else {
                // Anything else is a real failure the caller must hear about —
                // the session record is already gone, so a silent catch here
                // would report success for a close that left resources behind.
                logger.error("Error closing session {}: {}", resolvedId, message, e)
                warnings += "closing the session resources failed: $message"
            }
        }

        // The browser this session LAUNCHED is ours to reap: closeBrowser() asks
        // it to exit, and this verifies it — a process that survives a close is
        // the orphan leak the session table cannot see any more.
        if (contextDir != null) {
            processReport = browserProcessReaper.terminate(contextDir)
            if (!processReport.isGone && processReport.outcome != ProcessTermination.NO_PID_FILE) {
                logger.warn(
                    "Session {} closed but its browser process is not confirmed gone: {}",
                    resolvedId, processReport.summary
                )
            }
            // Deleting a profile whose browser may still be alive would break it,
            // so the directory goes only once the process is gone (or when there
            // was no pid marker to check and the browser was closed normally).
            profileReport = if (processReport.isGone || processReport.outcome == ProcessTermination.NO_PID_FILE) {
                SessionProfileReaper.deleteIfDisposable(contextDir, protectedProfileDirs(session))
            } else {
                ProfileCleanupReport(
                    ProfileCleanup.RETAINED,
                    path = contextDir,
                    reason = "browser process not confirmed gone (${processReport.outcome})",
                )
            }
        }

        // Clean up extension-related resources for this session
        extensionBrowsers.remove(resolvedId)?.close()
        pendingExtensionConnections.remove(resolvedId)
        extensionSessionIds.remove(resolvedId)

        // Clean up the display-name mapping if this session was a default session
        if (displayNameToSessionId.values.remove(resolvedId)) {
            persistSessionRegistry()
        }

        return SessionCloseReport(
            sessionId = resolvedId,
            kind = session.kind,
            process = processReport,
            profile = profileReport,
            sharedWith = sharedWith,
            warnings = warnings.toList(),
        )
    }

    /**
     * `Throwable javaClass+message` for the first few causes, so a transport
     * failure can be classified without matching on one library's message shape.
     */
    private fun exceptionChainText(e: Throwable): String = buildString {
        var current: Throwable? = e
        var depth = 0
        while (current != null && depth < 6) {
            append(current.javaClass.simpleName).append(' ').append(current.message.orEmpty()).append(" | ")
            current = current.cause
            depth++
        }
    }

    /**
     * True for the benign extension-detach race described in [closeSession]:
     * the session tab's removal detaches the debugger, which cancels the pending
     * `chrome.tabs.remove` request (`closeTab … CancellationException`).
     */
    private fun isExtensionDetachRace(chain: String): Boolean {
        val lower = chain.lowercase()
        return "closetab" in lower &&
            ("cancellationexception" in lower || "detached" in lower)
    }

    /**
     * Detach one session from a CDP-attached browser that other sessions still drive.
     *
     * Closing a session closes the browser object it holds, and every session
     * attached to the same endpoint holds the *same* object — so a plain close
     * retired the surviving sessions' drivers and the tabs they were driving.
     * This path takes back only what belongs to the closing session:
     *
     * - the driver and browser are **unbound first**, because the close that
     *   follows ([AbstractPulsarContext.closeSession]) closes everything the
     *   session still holds;
     * - the session's own driver is then closed, which closes the tab it drove
     *   and drops the browser's reference to it — the documented
     *   close-on-attached behaviour — without touching the shared browser
     *   object or any other session's driver;
     * - the browser object itself, its other tabs and the browser process are
     *   left exactly as they were.
     *
     * @param pulsarSession the session being closed
     * @param browser its bound browser, the object shared with [sharedWith]
     * @param sharedWith the live sessions that keep driving that browser
     * @param sessionId the resolved session id, for logging
     */
    private fun detachFromSharedAttachedBrowser(
        pulsarSession: AgenticSession,
        browser: ai.platon.pulsar.api.Browser?,
        sharedWith: List<String>,
        sessionId: String,
    ) {
        val driver = pulsarSession.boundDriver

        runCatching { driver?.let { pulsarSession.unbindDriver(it) } }
            .onFailure {
                logger.warn(
                    "Close of session {} could not unbind its driver from the shared attached browser: {}",
                    sessionId, it.message
                )
            }
        runCatching { browser?.let { pulsarSession.unbindBrowser(it) } }
            .onFailure {
                logger.warn(
                    "Close of session {} could not unbind the shared attached browser: {}",
                    sessionId, it.message
                )
            }

        runCatching { driver?.close() }
            .onFailure {
                logger.warn("Close of session {} could not close its own driver: {}", sessionId, it.message)
            }

        logger.info(
            "Session {} detached from the CDP-attached browser still driven by {}; " +
                "the shared browser, its tabs and its process are left untouched",
            sessionId, sharedWith.joinToString(", ")
        )
    }

    /**
     * The [Browser] of [session] when this session OWNS it (Browser4 launched it),
     * else null — a CDP/extension-attached browser belongs to the user and must
     * never be killed or have its profile deleted by a close.
     */
    private fun ownsBrowser(session: ManagedSession, browser: ai.platon.pulsar.api.Browser?): ai.platon.pulsar.api.Browser? =
        browser?.takeIf { session.kind.ownsBrowser }

    /** The chrome context dir of [browser], or null when it cannot be read. */
    private fun browserContextDir(browser: ai.platon.pulsar.api.Browser): Path? =
        runCatching { browser.id.profile.contextDir }.getOrNull()

    /**
     * Directories this session pinned explicitly and that therefore survive the
     * close: a named session's `contextDir` capability (its dedicated profile is
     * stable across restarts) and an `--profile <path>` opened by the user.
     */
    private fun protectedProfileDirs(session: ManagedSession): Set<Path> {
        val capabilities = session.capabilities ?: return emptySet()
        return listOf(CONTEXT_DIR_CAPABILITY, PROFILE_PATH_CAPABILITY)
            .mapNotNull { key -> capabilities[key]?.toString()?.takeIf { it.isNotBlank() } }
            .mapNotNull { value -> runCatching { Path.of(value).toAbsolutePath().normalize() }.getOrNull() }
            .toSet()
    }

    /** Closes every session, returning one report per session. */
    fun closeAllSessions(): List<SessionCloseReport> {
        return sessions.keys.toList().mapNotNull { sessionId -> closeSession(sessionId) }
    }

    /**
     * Where the browser behind [sessionId] actually runs.
     *
     * Everything a check about "this session's window" needs, answered from the
     * session's OWN binding: the chrome context dir (which holds the launcher's
     * pid marker) and the CDP port. No process enumeration is involved — a
     * session browser is launched with a temp context-group profile that carries
     * no workspace token, so a machine-wide scan can only ever describe *other*
     * browsers.
     *
     * @return the facts, or null when the session does not exist or drives no browser
     */
    fun sessionBrowserFacts(sessionId: String): SessionBrowserFacts? {
        val session = getSession(sessionId) ?: return null
        val browser = session.agenticSession.boundBrowser ?: return null
        return SessionBrowserFacts(
            contextDir = browserContextDir(browser),
            port = runCatching { browser.port }.getOrDefault(0),
            ownsBrowser = session.kind.ownsBrowser,
        )
    }

    /**
     * Open a standalone `about:blank` tab in a CDP-attached browser BEFORE the
     * session's own tabs are closed, so the headed browser does not exit with
     * its last window.
     *
     * The new tab is created over Chrome's HTTP CDP endpoint
     * (`PUT /json/new?about:blank`) and is never bound to a session driver, so
     * the subsequent `closeBrowser()` does not close it. This is what makes
     * `close` on an attached session a disconnect that leaves the user's
     * browser running, as documented.
     *
     * Best-effort: WebSocket-only endpoints (built-in `chrome://inspect`, which
     * answers 404 on `/json`) and already-dead browsers are skipped; the caller
     * then proceeds with normal teardown and the CLI reports actual survival.
     */
    private fun preserveAttachedBrowserWithBlankTab(browser: PulsarBrowser) {
        val port = browser.port
        if (port <= 0) return
        val endpoint = "http://127.0.0.1:$port/json/new?about:blank"
        try {
            val client = java.net.http.HttpClient.newBuilder()
                .connectTimeout(java.time.Duration.ofSeconds(2))
                .build()
            val request = java.net.http.HttpRequest.newBuilder(java.net.URI.create(endpoint))
                .PUT(java.net.http.HttpRequest.BodyPublishers.noBody())
                .timeout(java.time.Duration.ofSeconds(3))
                .build()
            val response = client.send(request, java.net.http.HttpResponse.BodyHandlers.ofString())
            if (response.statusCode() in 200..299) {
                logger.info(
                    "Opened about:blank before closing CDP-attached session so the browser at port {} survives",
                    port
                )
            } else {
                logger.info(
                    "Could not open keep-alive about:blank on attached browser port {} (HTTP {}); " +
                        "the browser may exit when its last tab closes",
                    port, response.statusCode()
                )
            }
        } catch (e: Exception) {
            logger.info(
                "CDP /json/new unavailable on attached browser port {} ({}); skipping keep-alive",
                port, e.message
            )
        }
    }

    /**
     * Returns all active sessions.
     *
     * @return A list of all managed sessions.
     */
    fun getAllSessions(): List<ManagedSession> {
        return sessions.values.toList()
    }

    /**
     * Deletes all active sessions and releases their resources.
     *
     * @return The number of sessions deleted.
     */
    fun deleteAllSessions(): Int {
        val count = sessions.size
        sessions.keys.toList().forEach { sessionId ->
            deleteSession(sessionId)
        }
        return count
    }
    /**
     * Closes all active sessions managed by this instance.
     */
    fun shutdown() {
        idleReaperExecutor.shutdownNow()
        logger.info("Shutting down SessionManager, closing {} active sessions", sessions.size)
        sessions.keys.toList().forEach { sessionId ->
            deleteSession(sessionId)
        }
    }

    override fun close() {
        shutdown()
    }

    /**
     * Wraps a raw driver into a [Browser4WebDriver] so agentic tool calls see
     * the full Browser4 driver surface (see the curated view of [PulsarWebDriver]).
     */
    private fun toBrowser4Driver(rawDriver: ai.platon.pulsar.api.WebDriver): ai.platon.pulsar.api.WebDriver = when (rawDriver) {
        is Browser4WebDriver -> rawDriver
        is PulsarWebDriver -> Browser4WebDriver.from(rawDriver)
        else -> rawDriver
    }

    /**
     * Create exactly one blank page tab in an attached browser that advertises
     * none, and return a driver for it.
     *
     * Only called when [shouldCreateFirstTab] is true — that is, the caller
     * passed `--create-tab` and the verified endpoint had no page target. The
     * tab is created over the browser's own target-management channel
     * (`Target.createTarget`, or Chrome's `PUT /json/new` over HTTP), so no
     * navigation and no other state change is involved.
     *
     * Fails loudly: a caller that explicitly asked for a drivable browser must
     * not be handed a bound-but-undrivable session.
     */
    private fun createFirstPageTab(browser: PulsarBrowser, endpointDescription: String): WebDriver {
        return try {
            toBrowser4Driver(browser.newDriver("about:blank"))
        } catch (e: Exception) {
            runCatching { browser.close() }
            throw AttachFailureException(
                "Attach to $endpointDescription was given --create-tab, but the browser refused to " +
                    "create a tab: ${e.message ?: e.javaClass.simpleName}. Open a tab in that browser " +
                    "and retry attach without --create-tab, or use a browser that allows target creation.",
                ToolErrorCode.ENDPOINT_NO_PAGE_TARGETS,
            )
        }
    }

    /**
     * Binds a driver to an existing page tab on [browser].
     *
     * A tab whose URL starts with [preferUrl] wins — the page the session was
     * last driving, so a re-attach or an in-place recovery lands back where the
     * task was instead of on whichever tab happens to be first. Without it (or
     * when the URL is gone) the preference is a non-about:blank page tab, then
     * the first page tab.
     *
     * [staleDriver] is unbound only after the replacement driver has been built,
     * so a rebind that cannot succeed leaves the session exactly as it was (see
     * [rebindCdpAttachedDriverToLiveTab]).
     *
     * Sets [AbstractBrowser.frontDriver] so switchTab / listTabs track the active
     * tab correctly after attach or reconnect.
     *
     * Returns the bound driver, or null when the browser has no page tab yet.
     */
    private fun bindToExistingPageTab(
        browser: PulsarBrowser,
        agenticSession: AgenticSession,
        preferUrl: String? = null,
        staleDriver: WebDriver? = null,
    ): WebDriver? {
        val tabs = runCatching { browser.listTabs() }.getOrNull()?.toList().orEmpty()
        val chosen = choosePageTab(tabs, preferUrl = preferUrl) ?: return null

        // Build the replacement BEFORE touching the session's bindings: if the
        // driver cannot be created (the tab vanished in between), the session must
        // not be left without one.
        val replacement = toBrowser4Driver(browser.newDriverForTab(chosen))

        if (staleDriver != null) {
            runCatching { agenticSession.unbindDriver(staleDriver) }
                .onFailure {
                    logger.warn(
                        "attach: could not unbind the previous driver ({}); the replacement is bound next",
                        it.message
                    )
                }
        }

        agenticSession.bindDriver(replacement)
        (browser as? AbstractBrowser)?.frontDriver = replacement
        return replacement
    }

    /**
     * Makes a re-attach usable by replacing the driver the previous binding left behind.
     *
     * `boundDriver` is a bean lookup on the session, so a driver bound *before*
     * the re-attach keeps answering every tool call even after a new browser
     * wrapper was bound: the session then drives the old browser object while
     * [AgenticSession.boundBrowser] reports the new one, and
     * [cdpAttachedSessionUnavailable] reads that stale driver's `INIT` state
     * forever — attach prints success while every following command fails with
     * "no longer reachable", and the documented recovery cannot recover
     * (attach-remote-debug#1). Unbinding the stale driver first is what makes
     * the lookup resolve to the replacement, exactly as [recoverLostDriverLink]
     * does it.
     *
     * The replacement is built here, at attach time, rather than lazily on the
     * caller's next command, so a rebuild that cannot work is visible to the
     * attach report instead of surfacing later as an unrelated failure. The
     * stale driver's tab is deliberately left open — it may be the user's visible
     * page, and a re-attach must not cost them a tab; its DevTools connection is
     * released when the session closes.
     *
     * The tab at the stale driver's last address is preferred: a re-attach is
     * how a task recovers from a closed tab, so it must not silently land on some
     * other page of the same browser. The address is a plain field read on the
     * stale driver — the dead link is never used.
     *
     * @return the replacement driver, or null when the browser offers no page tab
     *   to drive (the normal lazy path then creates one on first use, as it does
     *   after a first attach).
     */
    private fun rebuildDriverAfterReattach(
        session: ManagedSession,
        browser: PulsarBrowser,
        staleDriver: WebDriver,
    ): WebDriver? {
        val agenticSession = session.agenticSession
        val lastUrl = (staleDriver as? PulsarWebDriver)?.navigateUrl

        runCatching { agenticSession.unbindDriver(staleDriver) }
            .onFailure {
                logger.warn(
                    "attach: could not unbind the previous driver of session {} ({}); " +
                        "the replacement is bound next",
                    session.sessionId, it.message
                )
            }

        return runCatching { bindToExistingPageTab(browser, agenticSession, preferUrl = lastUrl) }
            .onFailure {
                logger.warn(
                    "attach: session {} rebound to a browser but no driver could be bound to its page " +
                        "tab; the next command will try again: {}",
                    session.sessionId, it.message
                )
            }
            .getOrNull()
    }
}

/**
 * Where the browser behind one session actually runs.
 *
 * @property contextDir the chrome context dir (`<contextDir>/launcher.pid` names
 *   the process, `<contextDir>/PULSAR_CHROME` is the user data dir), or null when
 *   the browser does not expose one (e.g. a CDP-attached external browser)
 * @property port the CDP port the session's browser listens on, 0 when unknown
 * @property ownsBrowser whether Browser4 launched this browser (an attached
 *   browser belongs to the user and is never reaped)
 */
data class SessionBrowserFacts(
    val contextDir: Path?,
    val port: Int,
    val ownsBrowser: Boolean,
)

/**
 * What closing one session actually did to the browser process and the
 * temporary profile directory it owned.
 *
 * A close used to be a `Boolean`, so "the session row is gone" was the only
 * thing a caller could learn — a browser process that survived the kill (or a
 * profile directory left in `%TEMP%`) looked exactly like a clean shutdown, and
 * clients printed "Browser terminated" over a live Chrome. Every field here is
 * an observation, not an assumption; [browserTerminated] is `null` when the
 * question could not be answered at all.
 *
 * @property sessionId the resolved session id that was closed
 * @property kind the session kind — an attached browser is never reaped
 * @property process the process-tree outcome, or null for a session that owns no browser
 * @property profile the context-directory outcome, or null for a session that owns no browser
 * @property sharedWith the live sessions that were still driving the same attached
 *   browser, so this close detached instead of tearing that browser down. Empty
 *   for a close that owned its browser outright.
 * @property warnings non-fatal failures during teardown (e.g. a resource that
 *   could not be released). Empty for a clean close. The benign extension
 *   detach race is not a warning: it is the expected outcome of removing the
 *   session tab.
 */
data class SessionCloseReport(
    val sessionId: String,
    val kind: SessionKind,
    val process: ProcessTerminationReport? = null,
    val profile: ProfileCleanupReport? = null,
    val sharedWith: List<String> = emptyList(),
    val warnings: List<String> = emptyList(),
) {
    /**
     * Whether this close left a browser running that other sessions still drive,
     * rather than closing the shared object — the fact a client needs before it
     * prints "the browser keeps running" or blames itself for a dead session.
     */
    val detachedOnly: Boolean get() = sharedWith.isNotEmpty()

    /**
     * Whether the browser process the session launched is verified gone:
     * `true` (observed gone), `false` (observed alive), `null` (unverifiable —
     * there was no pid marker, so nothing was proven either way).
     */
    val browserTerminated: Boolean?
        get() = process?.let {
            when (it.outcome) {
                ProcessTermination.TERMINATED, ProcessTermination.ALREADY_GONE -> true
                ProcessTermination.NO_PID_FILE -> null
                else -> false
            }
        }

    /** The [ProcessTermination] wire name, for clients that branch on it. */
    val termination: String get() = process?.outcome?.name ?: "NOT_APPLICABLE"

    /** The [ProfileCleanup] wire name, for clients that branch on it. */
    val profileCleanup: String get() = profile?.outcome?.name ?: "NOT_APPLICABLE"

    /** Bytes of temporary profile reclaimed by this close. */
    val reclaimedBytes: Long get() = profile?.freedBytes ?: 0

    /** One honest line about the browser process. */
    val processSummary: String get() = process?.summary ?: "session owns no Browser4 browser"

    /** One honest line about the profile directory. */
    val profileSummary: String get() = profile?.summary ?: "no profile directory"
}
