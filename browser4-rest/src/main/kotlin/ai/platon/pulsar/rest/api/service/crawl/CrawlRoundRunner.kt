package ai.platon.pulsar.rest.api.service.crawl

import ai.platon.pulsar.api.Browser
import ai.platon.pulsar.common.browser.BrowserProfileMode
import ai.platon.pulsar.dom.FeaturedDocument
import ai.platon.pulsar.persist.WebPage
import ai.platon.pulsar.rest.session.PulsarSessionManager
import ai.platon.pulsar.skeleton.PulsarSettings
import ai.platon.pulsar.skeleton.common.options.LoadOptions
import ai.platon.pulsar.skeleton.session.PulsarSession
import ai.platon.pulsar.skeleton.workflow.common.url.ParsableHyperlink
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.withTimeout
import org.slf4j.LoggerFactory
import java.time.Instant
import java.util.Collections
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicInteger
import kotlin.time.Duration.Companion.milliseconds

/**
 * Where a round reports the progress it made, without knowing that a task store
 * exists.  [CrawlService] backs it with the in-memory task records, so the
 * execution of a round stays independent of the bookkeeping around it.
 *
 * One sink belongs to **one round** (one task, one seed): publishing is a
 * read-modify-write of the task record under the task's lock, and only a sink
 * bound to that task can take it.  A sink shared by every round of every crawl
 * could not do this — it would have to look the task up by id, and the publish
 * would race the seed bookkeeping it has to merge with.
 */
internal interface CrawlProgressSink {

    /**
     * Publish the pages one round has collected so far, so a poller sees real
     * page counts while the crawl is still running.
     *
     * [diagnostic] is set when the round has something to explain (e.g. the
     * seed page had no followable out-links) and must be preserved otherwise.
     */
    fun publishPages(pages: List<CrawlPageResult>, linksDiscovered: Int, diagnostic: String? = null)

    /** Record a diagnostic-only outcome, for a round that produced no pages at all. */
    fun publishDiagnostic(diagnostic: String)

    /**
     * Publish the *submission* of new work: the URLs a round has just handed to the
     * session, with the depth they were discovered at.
     *
     * Settled work is published by [publishPages] (a row appears) and [publishWorkState]
     * (the whole state, on a cadence); this is the third edge of the same triangle, and
     * the one that cannot wait for a cadence: a URL that was submitted but never
     * recorded is work a resume cannot know about — and if the page that discovered it
     * is itself restored as already fetched, that work is lost silently.  It is
     * incremental (one item per newly queued URL, no scanning), so it can be called on
     * every submission.
     */
    fun publishSubmitted(items: List<CrawlWorkItem>)

    /**
     * Publish the round's *work state* — what it submitted, settled, lost, and left
     * for later — so an interrupted crawl has something to resume from.
     *
     * Separate from [publishPages] because it is a different promise: the pages are
     * what a poller watches, the work state is what has to survive a `SIGKILL`.  The
     * round calls this on every settled URL; the implementation owns both policies —
     * how often the checkpoint is really written, and whether it wants the snapshot
     * at all — which is why it is handed [settled] and a [build] lambda rather than a
     * value: building a snapshot is linear in the pages recorded so far, and declining
     * it before it is built is what keeps publishing cheap on a large crawl.
     */
    fun publishWorkState(settled: Int, build: () -> CrawlWorkSnapshot)
}

/**
 * Executes one *round* of a crawl: everything that happens for a single seed
 * URL from the moment it is picked up until every page it submitted has been
 * settled.
 *
 * Three strategies live here, and the depth of the request picks one:
 *
 *  * [crawlDepth0] — bulk fetch: load the seed, optionally extract with X-SQL,
 *    no link discovery;
 *  * [crawlDepth1] — load the seed as a portal page, discover its out-links and
 *    fetch each of them;
 *  * [crawlDepthN] — breadth-first crawl, where every parsed page discovers and
 *    submits its own children.
 *
 * The runner owns no crawl state: the task record, the seed budget and the
 * incremental publishing all belong to [CrawlService], which hands each round its
 * own [CrawlProgressSink].  That is what makes a round's lifetime exactly one
 * call and lets several seeds run their rounds concurrently — and it is why the
 * sink is a parameter of the depth>=1 rounds rather than a field: a publish is a
 * read-modify-write of the record of *its* task, under *that* task's lock.
 *
 * Every round reports what it lost, not only what it collected: a submitted URL
 * that never produced a page is settled through [CrawlLedger] and comes back in
 * [CrawlRound.failedPages].
 */
internal class CrawlRoundRunner(
    private val sessionManager: PulsarSessionManager,
) {
    private val logger = LoggerFactory.getLogger(CrawlRoundRunner::class.java)

    /**
     * Fetch a single seed URL at depth=0 and optionally run X-SQL extraction.
     *
     * @param sharedSession When provided, this session is reused instead of
     *   creating a new one, and it is NOT closed when the method returns.
     *   This eliminates protocol-handler deregistration races when processing
     *   multiple depth=0 seeds in sequence.
     */
    internal suspend fun crawlDepth0(
        taskId: String,
        request: CrawlRequest,
        sharedSession: PulsarSession? = null,
        run: Int = 1,
        pinnedBrowser: Browser? = null,
    ): List<CrawlPageResult> {
        // Depth=0 bulk-fetch: the round's own args, refreshed by default so that internal HTTP
        // caches and protocol-level state from prior sessions don't cause 0-byte responses for URLs
        // after the first — unless the caller asked for a read-only crawl, see resolveRoundArgs.
        val effectiveArgs = resolveRoundArgs(request.args)
        // The identity a row reports and the X-SQL reads back, and the address the seed is opened
        // by.  Both halves stay available to the failure rows below, so a failed seed reports the
        // same identity a successful one would.
        val transport = resolveLinkTransport(request.url, hasOption(effectiveArgs, "noNorm"))

        var lastError: Exception? = null
        repeat(MAX_FETCH_RETRIES) { attempt ->
            // Reuse the shared session if provided; otherwise create a private one.
            // Only private (owned) sessions are closed in the finally block.
            val ownsSession = sharedSession == null
            val session: PulsarSession = sharedSession ?: sessionManager.agenticContext
                .createSession(PulsarSettings(label = crawlSessionLabel(taskId)))

            try {
                val options = parseOptions(session, effectiveArgs, pinnedBrowser)
                val page = loadOnOwnTab(session, request.url, options, pinnedBrowser)

                // If the page loaded but content is empty, retry after a delay.
                // When using a shared session the protocol handler shouldn't be
                // an issue, but transient network problems can still cause this.
                // The message reports the real protocol-level cause instead of
                // guessing at the protocol handler.
                if (page.contentLength == 0L) {
                    val msg = buildZeroByteDiagnostic(page)
                    if (attempt < MAX_FETCH_RETRIES - 1) {
                        val retryDelay = FETCH_RETRY_DELAY_MS * (1L shl attempt)
                        logger.warn("Crawl {}: {} for '{}', retrying in {}ms (attempt {}/{})",
                            taskId, msg, request.url, retryDelay, attempt + 1, MAX_FETCH_RETRIES)
                        if (ownsSession) releaseSession(taskId, session)
                        delay(retryDelay)
                        return@repeat
                    }
                    logger.error("Crawl {}: {} for '{}' after {} attempts", taskId, msg, request.url, MAX_FETCH_RETRIES)
                    return listOf(CrawlPageResult(
                        url = transport.url, requestedUrl = transport.href,
                        title = null, contentLength = 0, depth = 0,
                        extractionError = msg,
                        fetchedAt = Instant.now(), run = run
                    ))
                }

                val document = session.parse(page)

                val extractionResult = if (request.sql != null) {
                    // The page and its document travel with the query: they are what makes the
                    // read-only X-SQL a local read instead of a hidden re-fetch.
                    executeCrawlSqlQuery(session, transport.url, request.sql, page, document)
                } else Pair(null, null)

                // Fallback: if document.title is blank, try extracting <title>
                // from the raw HTML. The parse pipeline may skip title extraction
                // on cached/stale content, leaving document.title null/empty even
                // though the raw HTML has a valid <title> tag.
                val title = document.title.takeIf { !it.isNullOrBlank() }
                    ?: extractTitleFromHtml(document.html)

                val (servedFromStore, storeAgeSeconds) = storeServeMarkers(page)
                val result = CrawlPageResult(
                    url = transport.url,
                    requestedUrl = transport.href,
                    title = title,
                    contentLength = page.contentLength,
                    depth = 0,
                    httpStatus = page.protocolStatus.minorCode,
                    extracted = extractionResult.first,
                    extractionError = extractionResult.second,
                    servedFromStore = servedFromStore,
                    storeAgeSeconds = storeAgeSeconds,
                    fetchedAt = Instant.now(),
                    run = run
                )
                logger.info("Crawl {}: fetched seed URL {} ({} bytes)", taskId, request.url, page.contentLength)
                return listOf(result)
            } catch (e: Exception) {
                lastError = e
                val isProtocolError = e.message?.contains("Protocol not found", ignoreCase = true) == true
                    || e.javaClass.simpleName.contains("ProtocolNotFound")
                if (attempt < MAX_FETCH_RETRIES - 1 && isProtocolError) {
                    val retryDelay = FETCH_RETRY_DELAY_MS * (1L shl attempt)
                    logger.warn("Crawl {}: protocol error for '{}', retrying in {}ms (attempt {}/{})",
                        taskId, request.url, retryDelay, attempt + 1, MAX_FETCH_RETRIES)
                    if (ownsSession) releaseSession(taskId, session)
                    delay(retryDelay)
                    return@repeat
                }
                logger.error("Crawl {}: failed to fetch seed URL {}", taskId, request.url, e)
                return listOf(
                    CrawlPageResult(
                        url = transport.url,
                        requestedUrl = transport.href,
                        title = null,
                        contentLength = null,
                        depth = 0,
                        fetchedAt = Instant.now(),
                        run = run
                    )
                )
            } finally {
                if (ownsSession) releaseSession(taskId, session)
            }
        }

        // All retries exhausted with 0-byte results
        logger.error("Crawl {}: all {} fetch attempts returned 0 bytes for '{}'", taskId, MAX_FETCH_RETRIES, request.url)
        return listOf(CrawlPageResult(
            url = transport.url, requestedUrl = transport.href, title = null, contentLength = 0, depth = 0,
            extractionError = lastError?.message ?: "All fetch attempts returned 0 bytes",
            fetchedAt = Instant.now(), run = run
        ))
    }

    /**
     * Depth=1 round: extract the out-links of the portal page and load each one.
     *
     * The portal page itself is not part of the result — this strategy answers
     * "what does this listing page link to".
     *
     * @param roundTimeoutMs how long this round may wait for its URLs to settle
     *   before reporting what it has, derived from the task budget by
     *   [resolveRoundTimeoutMs].  It is a parameter rather than a constant on
     *   purpose: a fixed budget that outlives the task-level limit only ever gets
     *   the round killed, and a killed round cannot report the URLs it knows are
     *   missing.
     * @param progress where this round publishes what it collects; bound to the
     *   task it belongs to, so the publish can take that task's lock.
     * @param resume the work an interrupted run left behind for this seed, or null
     *   when the seed is run from its own URL.  A *continuation*
     *   ([CrawlSeedResume.isContinuation]) never touches the portal page — it was
     *   fetched by the run this one continues and its out-links are in the
     *   checkpoint — and submits the restored work queue instead.
     * @param run which run of this task is executing; recorded on every row so a
     *   merged result can tell the first run's rows from the resume's.
     */
    internal suspend fun crawlDepth1(
        taskId: String,
        request: CrawlRequest,
        linksDiscovered: AtomicInteger,
        roundTimeoutMs: Long,
        progress: CrawlProgressSink,
        resume: CrawlSeedResume? = null,
        run: Int = 1,
        sharedSession: PulsarSession? = null,
        pinnedBrowser: Browser? = null,
    ): CrawlRound {
        logger.info(
            "Crawl {}: depth=1 round budget {}ms (drawn from what the task has left)",
            taskId, roundTimeoutMs
        )
        // A borrowed session belongs to the caller (it carries the browser the crawl was
        // told to read the site with) and is never closed here; a private one is labelled
        // so it is identifiable in logs and context dumps, and the round owns its lifetime.
        val ownsSession = sharedSession == null
        val session = sharedSession
            ?: sessionManager.agenticContext.createSession(PulsarSettings(label = crawlSessionLabel(taskId)))
        val results = Collections.synchronizedList(mutableListOf<CrawlPageResult>())
        // Per-crawl settle bookkeeping: a round is complete only when every
        // submitted URL produced a page or a reported failure, and no parse
        // handler is still running.  A bare `pendingCount == 0` comparison
        // cannot see a fetch that failed (issue #592), and lets a handler
        // that is still discovering links be overtaken by the others.
        val ledger = CrawlLedger(taskId)
        try {
            // The round's args, refreshed unless the caller asked for a read-only crawl: without a
            // refresh, cached empty/malformed pages make link discovery return 0 elements even when
            // the page has many anchors in the live DOM (see resolveRoundArgs for the trade-off).
            val effectiveArgs = resolveRoundArgs(request.args)
            val options = parseOptions(session, effectiveArgs, pinnedBrowser)
            // A continuation does not touch the portal page: the run this one
            // continues already fetched it, and the URLs it left unsettled are the
            // round's whole work queue.  Re-extracting its out-links would re-parse
            // a page the crawl already has (and could not even work for a page that
            // is no longer reachable).
            val continuation = resume?.isContinuation == true
            val restoredDepths = resume?.depths ?: emptyMap()
            val outLinks: List<String> = if (continuation) {
                logger.info(
                    "Crawl {}: continuing this seed from {} checkpointed URL(s); " +
                        "the portal page is not fetched again",
                    taskId, resume!!.work.size
                )
                resume.work.map { it.url }
            } else {
                if (options.outLinkSelector.isNullOrBlank()) {
                    // If X-SQL extraction was requested but no out-link selector is configured,
                    // auto-switch to depth=0 behavior (bulk fetch + extraction).  This prevents
                    // the silent "0 pages returned" UX trap where users specify --sql without
                    // --depth 0 (which defaults to depth=1 link-discovery mode).
                    if (request.sql != null) {
                        logger.info(
                            "Crawl {}: X-SQL extraction requested without --out-link-selector; " +
                            "auto-switching to depth=0 (bulk fetch + extraction mode)",
                            taskId
                        )
                        if (ownsSession) releaseSession(taskId, session)
                        return CrawlRound(
                            pages = crawlDepth0(taskId, request, sharedSession, run, pinnedBrowser)
                        )
                    }
                    logger.warn("Crawl {}: no outLinkSelector provided, returning empty result", taskId)
                    return CrawlRound(pages = emptyList(), pagesExpected = 0)
                }
                val discovered = extractOutLinks(session, request.url, options)

                if (discovered.isEmpty()) {
                    // Build a diagnostic that checks document health before blaming the selector.
                    // extractOutLinks already logged document.select("a").size and html.length;
                    // produce a user-facing diagnostic that distinguishes "page was empty" from
                    // "page had content but selector didn't match".
                    val diagnostic = try {
                        val normOptions = session.normalize(options)
                        val document = session.loadDocument(request.url, normOptions)
                        emptyOutLinksDiagnostic(document, options.outLinkSelector, options.outLinkPattern)
                    } catch (e: Exception) {
                        "Failed to load portal page: ${e.message}. " +
                        "Verify the URL is accessible and retry."
                    }
                    logger.info("Crawl {}: {}", taskId, diagnostic)
                    progress.publishDiagnostic(diagnostic)
                    return CrawlRound(pages = emptyList(), pagesExpected = 0)
                }

                logger.info("Crawl {}: found {} out-links, submitting...", taskId, discovered.size)
                linksDiscovered.addAndGet(discovered.size)
                discovered
            }

            // Per-crawl settle bookkeeping: a round is complete only when every
            // submitted URL produced a page or a reported failure, and no parse
            // handler is still running.  A bare `pendingCount == 0` comparison
            // cannot see a fetch that failed (issue #592), and lets a handler
            // that is still discovering links be overtaken by the others.
            // onHTMLDocumentParsed can fire more than once for a single page
            // (re-parse after refresh, shared-session reloads).  Only the first
            // event may add the result or settle the URL — otherwise one page
            // can appear twice in the listing and the crawl can complete
            // before every page has been collected.
            val recorded = ConcurrentHashMap.newKeySet<String>()
            // Submitted URLs whose parse event carried no document.  The parse event
            // is where a delivery failure becomes visible, but not where the loss is
            // decided: the attempt may be worth one more load, and the load event of
            // *that* attempt carries the attempt token and the protocol status the
            // decision needs.  Nothing is settled here — the marker only tells the
            // load event that a parse event fired and delivered nothing.
            val emptyDeliveries = ConcurrentHashMap.newKeySet<String>()

            // Submit each out-link as a ParsableHyperlink so we can collect results.
            // Include -refresh so each out-link is fetched fresh — without it, internal
            // HTTP caches or stale protocol state can cause 0-byte responses.  The
            // other fetch-shaping options (-readonly, -ignoreUrlQuery, -noNorm) are
            // forwarded by buildLinkArgs for the same reason: a discovered page is
            // loaded by the session, which only knows what these args tell it.
            val linkArgs = buildLinkArgs(options, expandable = false)

            /**
             * Load [linkUrl] once, under [token] — the first attempt, or the retry a
             * failed attempt was granted.  Local so the load event can submit the same
             * URL again under the token that retry claimed ([resolveDeliveryAttempt]).
             */
            fun submitAttempt(linkUrl: String, token: Long) {
                // The identity the row and the X-SQL are keyed by, and the raw spelling that is
                // opened (see resolveLinkTransport).  They differ while the load normalizes the
                // url, which is the engine's default and the crawl's too.
                val transport = resolveLinkTransport(linkUrl, options.noNorm)
                val onParse = parse@{ _page: WebPage, _document: FeaturedDocument ->
                    if (!ledger.enter()) {
                        logger.debug(
                            "Crawl {}: ignoring a late parse event for '{}' — the round is already complete",
                            taskId, linkUrl
                        )
                        return@parse null
                    }
                    try {
                        // A load that returned no document of its own is a lost
                        // page, not a row — the depth>1 handler documents why (a
                        // failed fetch is papered over by `-ignoreFailure`, which a
                        // refreshed round implies) — unless this is a read-only
                        // round answering from the page store, which is what
                        // `--readonly` asked for.
                        if (!isDocumentDelivered(
                                _page.isFetched, _document.html, isReadOnlyStoreServe(_page, options.readonly)
                            )
                        ) {
                            logger.debug(
                                "Crawl {}: the load of '{}' returned no document (fetched={}, status={}, " +
                                    "contentLength={}); leaving this attempt to its load event",
                                taskId, linkUrl, _page.isFetched, _page.protocolStatus.minorCode, _page.contentLength
                            )
                            emptyDeliveries.add(normalizeForVisit(linkUrl))
                            return@parse null
                        }
                        // Only the first parse event for a URL records the result
                        // and settles the URL; duplicates are dropped.
                        emptyDeliveries.remove(normalizeForVisit(linkUrl))
                        if (recorded.add(normalizeForVisit(linkUrl))) {
                            val extractionResult = if (request.sql != null) {
                                executeCrawlSqlQuery(session, transport.url, request.sql, _page, _document)
                            } else Pair(null, null)
                            val (servedFromStore, storeAgeSeconds) = storeServeMarkers(_page)
                            // A continued round re-fetches URLs the first run queued, so
                            // each row keeps the depth the first run discovered it at
                            // instead of a hardcoded 1 (a depth-1 crawl queues everything
                            // at depth 1, but a resumed queue may carry deeper work).
                            val rowDepth = restoredDepths[normalizeForVisit(linkUrl)] ?: 1
                            val published = synchronized(results) {
                                results.add(
                                    CrawlPageResult(
                                        url = transport.url,
                                        requestedUrl = transport.href,
                                        title = _document.title.takeIf { !it.isNullOrBlank() }
                                            ?: extractTitleFromHtml(_document.html),
                                        contentLength = _page.contentLength,
                                        depth = rowDepth,
                                        httpStatus = _page.protocolStatus.minorCode,
                                        extracted = extractionResult.first,
                                        extractionError = extractionResult.second,
                                        servedFromStore = servedFromStore,
                                        storeAgeSeconds = storeAgeSeconds,
                                        fetchedAt = Instant.now(),
                                        run = run
                                    )
                                )
                                results.toList()
                            }
                            // Publish outside the list's monitor: the *snapshot* is what
                            // has to be consistent, and publishing also appends the row
                            // to the durable row log — disk I/O has no business blocking
                            // this round's other parse handlers.
                            progress.publishPages(published, linksDiscovered.get())
                            ledger.recordSuccess(linkUrl)
                            publishWorkIfDue(progress, ledger, results, linksDiscovered.get())
                        } else {
                            logger.debug("Crawl {}: duplicate parse event for {}; already recorded", taskId, linkUrl)
                        }
                    } catch (t: Throwable) {
                        // A page whose parse handler died is a lost page, not a
                        // page that is still coming: report it, then keep the
                        // original propagation semantics.
                        ledger.recordFailure(
                            linkUrl, 1, _page.protocolStatus.minorCode,
                            "the parse handler failed for this page: ${t.message}"
                        )
                        publishWorkIfDue(progress, ledger, results, linksDiscovered.get())
                        throw t
                    } finally {
                        ledger.leave()
                    }
                    null
                }
                // The url is the identity and the args/href are fields: appending the args to the
                // url string would let the url parser truncate a selector that contains '#'.
                val hyperlink = ParsableHyperlink(transport.url, linkArgs, transport.href, onParse)
                // A fetch that never fires a parse event (retry budget exhausted,
                // dropped task, terminal 4xx/5xx) is settled here instead of
                // vanishing from the result — and a load that delivered nothing gets
                // its one retry here, while the URL is still outstanding.
                hyperlink.eventHandlers.crawlEventHandlers.onLoaded.addLast { _, loaded ->
                    // This event can submit the retry, so it holds the round open exactly
                    // like a parse handler does: a round that completed here would report
                    // the loss and then refuse the retry it had just decided on.
                    if (ledger.enter()) {
                        try {
                            val attemptDepth = restoredDepths[normalizeForVisit(linkUrl)] ?: 1
                            resolveDeliveryAttempt(ledger, linkUrl, attemptDepth, token, loadedPageFacts(loaded), emptyDeliveries)?.let { next ->
                                submitAttempt(linkUrl, next)
                            }
                        } finally {
                            ledger.leave()
                        }
                    }
                    null
                }
                session.submit(hyperlink)
            }

            // The whole queue is recorded as submitted before it is handed over: a URL
            // this round queued must be resumable even if the process dies in the same
            // millisecond, and the page that discovered it may itself be restored as
            // already fetched (in which case it is never parsed again).
            progress.publishSubmitted(outLinks.map { CrawlWorkItem(it, restoredDepths[normalizeForVisit(it)] ?: 1) })
            outLinks.forEach { linkUrl ->
                val depth = restoredDepths[normalizeForVisit(linkUrl)] ?: 1
                // Register before submitting: a page that settles faster than it is
                // counted would end the round.
                if (ledger.submit(linkUrl, depth)) {
                    submitAttempt(linkUrl, ledger.beginAttempt(linkUrl))
                } else {
                    logger.debug("Crawl {}: not submitting '{}' — the URL is already queued", taskId, linkUrl)
                }
            }

            // Wait until every submitted out-page settled (per-crawl, not global).
            // The budget is the caller's, derived from what the task has left, so
            // this round hits its timeout while it can still report the URLs that
            // never came back instead of being killed mid-flight by the task limit.
            withTimeout(roundTimeoutMs.milliseconds) {
                ledger.awaitAllSettled()
            }

            // Deterministic ordering: identical runs over an unchanged site
            // produce identical listings.
            return CrawlRound(
                pages = snapshotResults(results).sortedBy { it.url },
                failedPages = ledger.failedPages(),
                pagesExpected = ledger.pagesExpected,
                frontier = ledger.frontier()
            )
        } catch (e: TimeoutCancellationException) {
            // The round ran out of time.  Report it as a timed-out round with its
            // outstanding URLs instead of re-throwing: the throw used to be
            // swallowed by the per-seed catch, which then let the terminal write
            // replace the TIMEOUT record with OK — a truncated crawl that looked
            // successful.
            val partial = snapshotResults(results)
            logger.warn("Crawl {}: depth=1 timed out after collecting {} pages; saving partial results", taskId, partial.size)
            return CrawlRound(
                pages = partial.sortedBy { it.url },
                failedPages = ledger.failedPages() + ledger.outstanding(),
                pagesExpected = ledger.pagesExpected,
                timedOut = true,
                timeoutError = "Crawl timed out after collecting ${partial.size} pages (partial results saved)",
                // The URLs this round never settled are exactly what a resume
                // re-submits, so they travel out of the round separately from the
                // losses the report carries.
                outstanding = ledger.outstanding(),
                frontier = ledger.frontier()
            )
        } finally {
            ledger.close()
            if (ownsSession) releaseSession(taskId, session)
        }
    }

    /**
     * Depth>1 round: breadth-first continuous crawl using ParsableHyperlink
     * parse handlers, where each parsed page discovers and submits its children.
     *
     * @param roundTimeoutMs how long this round may wait for its URLs to settle
     *   before reporting what it has, derived from the task budget by
     *   [resolveRoundTimeoutMs] (see [crawlDepth1] for why it is a parameter).
     * @param progress where this round publishes what it collects (see
     *   [crawlDepth1]).
     * @param resume the work an interrupted run left behind for this seed, or null
     *   when the seed is run from its own URL.  A *continuation*
     *   ([CrawlSeedResume.isContinuation]) skips the seed submission — the seed
     *   page is already in the checkpoint when it was fetched — and starts the
     *   breadth-first walk from the restored work queue instead, which is what lets
     *   a `--depth >= 1` crawl continue where it stopped rather than re-walking
     *   every page it already has.
     * @param run which run of this task is executing; recorded on every row (see
     *   [CrawlPageResult.run]).
     */
    internal suspend fun crawlDepthN(
        taskId: String,
        request: CrawlRequest,
        linksDiscovered: AtomicInteger,
        roundTimeoutMs: Long,
        progress: CrawlProgressSink,
        resume: CrawlSeedResume? = null,
        run: Int = 1,
        sharedSession: PulsarSession? = null,
        pinnedBrowser: Browser? = null,
    ): CrawlRound {
        logger.info(
            "Crawl {}: depth={} round budget {}ms (drawn from what the task has left)",
            taskId, request.depth, roundTimeoutMs
        )
        // A borrowed session belongs to the caller (it carries the browser the crawl was
        // told to read the site with) and is never closed here.  A private one is labelled
        // so it is identifiable in logs and context dumps, its lifetime belongs to this
        // round, and it never goes through PulsarSessionManager, so this is the only place
        // that can release it.
        val ownsSession = sharedSession == null
        val session = sharedSession ?: run {
            val settings = PulsarSettings(
                profileMode = BrowserProfileMode.SEQUENTIAL,
                label = crawlSessionLabel(taskId)
            )
            sessionManager.agenticContext.createSession(settings = settings)
        }
        val results = Collections.synchronizedList(mutableListOf<CrawlPageResult>())
        // Per-round settle bookkeeping.  The round can only complete when every
        // URL it submitted produced a page or a reported failure *and* no parse
        // handler is still running: the old `completed == submitted` counter let
        // handler A's children be submitted after the counters of the other
        // handlers had already caught up, and could not see a fetch that failed
        // at all (issue #592: "expected 10 pages, got 8", status=OK).
        val ledger = CrawlLedger(taskId)
        // A continued round starts from the URLs the interrupted run left behind:
        // `visited` keeps its cross-page memory (so a link to an already-fetched page
        // is not queued again) and `depths` its queue-time depths (so a child of a
        // resumed page is labelled one level deeper than its parent, not one level
        // deeper than the seed).
        val continuation = resume?.isContinuation == true
        try {
            val effectiveArgs = resolveRoundArgs(request.args)
            val options = parseOptions(session, effectiveArgs, pinnedBrowser)
            val maxDepth = request.depth
            val visited = ConcurrentHashMap.newKeySet<String>().apply {
                resume?.visited?.forEach { add(it) }
            }

            // Per-URL crawl bookkeeping.  Both maps are keyed by the URL this
            // crawl *submitted*, which is the only identity it controls:
            //  - recorded: submitted URLs whose parse event already produced a
            //    result entry.  onHTMLDocumentParsed can fire more than once per
            //    page (re-parse after refresh, shared-session reloads); only the
            //    first event may add a result or settle the URL — otherwise a
            //    single page appears twice in the listing and the crawl can
            //    complete early (nondeterministic totals across runs).
            //  - depths: discovery depth captured at submission time, before the
            //    URL is handed to the session.  This is the source of truth for a
            //    page's depth: the '-depth N' marker this used to embed in the URL
            //    args never reaches page.configuredUrl (it is not a LoadOptions
            //    option, so LoadOptions.toString() drops it), and the URL a
            //    document is served under can differ from the URL it was submitted
            //    under (redirect, '<base href>').
            val recorded = ConcurrentHashMap.newKeySet<String>()
            val depths = ConcurrentHashMap<String, Int>().apply {
                resume?.depths?.forEach { (k, v) -> put(k, v) }
            }
            // The raw spelling each queued identity was submitted under.  A row reports the
            // normalized url (the store/cache key) and, when it differs, the address that was
            // actually opened — the difference is what `-noNorm` used to hide by turning
            // normalization off for the whole crawl.  See resolveLinkTransport.
            val spellings = ConcurrentHashMap<String, String>()
            // Serializes the visited-check + visited-mark + submit sequence so two
            // pages that discover the same child cannot both pass the check and
            // submit it twice.
            val discoveryLock = Any()
            // Submitted URLs whose parse event carried no document.  The parse event is
            // where a delivery failure becomes visible, but not where the loss is
            // decided: the attempt may be worth one more load, and the load event of
            // *that* attempt carries the attempt token and the protocol status the
            // decision needs.  Nothing is settled here — the marker only tells the load
            // event that a parse event fired and delivered nothing.
            val emptyDeliveries = ConcurrentHashMap.newKeySet<String>()

            // Use lateinit to allow recursive reference within the parse handler
            lateinit var parseHandler: (WebPage, FeaturedDocument) -> Any?
            // (url, depth, attempt token) -> one load of that URL.  Both the parse
            // handler (children) and the seed submit through it, and so does the load
            // event that re-submits a page whose attempt delivered nothing.
            lateinit var submitAttempt: (String, Int, Long) -> Unit

            parseHandler = crawlParse@{ page: WebPage, document: FeaturedDocument ->
                // The submission is the identity this crawl owns: `page.url` is the
                // URL the hyperlink was handed to the session under, it is the key
                // `recorded` dedupes on, and it is what the result row reports — so
                // a row is always a URL this crawl queued, and one URL never yields
                // two rows.
                //
                // `baseURI` is where the document was served from and may differ
                // (a redirect, and equally a `<base href>`, which jsoup copies into
                // the document base URI — on such a site every page's base URI can
                // be the same root).  It is therefore only a *fallback* key for the
                // depth lookup and the diagnosis text, never the row identity.
                val servedUrl = document.baseURI?.takeIf { it.isNotBlank() } ?: page.url
                val key = normalizeForVisit(page.url)
                // The identity this round queued the page under.  It differs from `key` whenever the
                // document was served under another url (a redirect, or a `<base href>`), and it is
                // the key the ledger settles the submission with — see `resolveQueueDepthKey`.
                val queueKey = resolveQueueDepthKey(page.url, servedUrl, depths)
                // Refuse everything once the round is terminal: a duplicate parse
                // event arriving minutes later used to keep submitting links for a
                // task the caller had already been told was finished (issue #592).
                if (!ledger.enter()) {
                    logger.debug(
                        "Crawl {}: ignoring a late parse event for '{}' — the round is already complete",
                        taskId, servedUrl
                    )
                    return@crawlParse null
                }
                try {
                // Depth resolution is queue-time bookkeeping, never a guess: every
                // URL this crawl submits is registered in `depths` before it is
                // submitted (seed = 0, each link = discovering page's depth + 1).
                // A miss means URL drift, not a foreign page — this handler only
                // fires for hyperlinks this round submitted — so the document is
                // recorded with an unknown depth rather than dropped: losing a page
                // the round did fetch is the one outcome the ledger exists to
                // prevent.  It is not expanded either, because a depth that cannot
                // be bounded is exactly how a crawl runs away.
                val currentDepth = queueKey?.let { depths[it] }

                // Only a load that delivered a document of its own may become a
                // row.  A fetch that failed here is not an error the caller sees:
                // a refreshed round implies `-ignoreFailure`, and the engine then
                // hands back whatever the page store holds — a page object with a
                // content length, an empty document and no title.  Recording that
                // produced a listing row for a page the crawl never received, under
                // the URL it was supposed to have.  It is settled as a loss instead,
                // so the crawl says "not delivered" rather than showing a hollow row.
                //
                // A read-only round is the exception, and the only one: it asked for
                // the stored copy (`-readonly` wins over `-refresh`, see
                // resolveRoundArgs), so a page the store answered counts as delivered
                // and is recorded with its age (see storeServeMarkers).
                if (!isDocumentDelivered(page.isFetched, document.html, isReadOnlyStoreServe(page, options.readonly))) {
                    logger.debug(
                        "Crawl {}: the load of '{}' (submitted as '{}') returned no document " +
                        "(fetched={}, status={}, contentLength={}); leaving this attempt to its load event",
                        taskId, servedUrl, page.url, page.isFetched,
                        page.protocolStatus.minorCode, page.contentLength
                    )
                    emptyDeliveries.add(key)
                    return@crawlParse null
                }
                emptyDeliveries.remove(key)

                // First parse event for this URL owns the result entry and the
                // completion tick.  Later events (re-parses of the same page) only
                // re-run discovery, which finds every link already visited and
                // therefore does nothing.
                val firstEvent = recorded.add(key)

                if (firstEvent) {
                    if (currentDepth == null) {
                        logger.warn(
                            "Crawl {}: page served at '{}' (submitted as '{}', configuredUrl='{}') has no " +
                            "queue-time depth record; recording it with depth {} and following no links from it",
                            taskId, servedUrl, page.url, page.configuredUrl, UNKNOWN_DEPTH
                        )
                    }
                    // Record this page
                    val extractionResult = if (request.sql != null) {
                        executeCrawlSqlQuery(session, page.url, request.sql, page, document)
                    } else Pair(null, null)
                    val (servedFromStore, storeAgeSeconds) = storeServeMarkers(page)
                    val published = synchronized(results) {
                        results.add(
                            CrawlPageResult(
                                url = page.url,
                                requestedUrl = queueKey?.let { spellings[it] }?.takeIf { it != page.url },
                                title = document.title.takeIf { !it.isNullOrBlank() }
                                    ?: extractTitleFromHtml(document.html),
                                contentLength = page.contentLength,
                                depth = currentDepth ?: UNKNOWN_DEPTH,
                                httpStatus = page.protocolStatus.minorCode,
                                extracted = extractionResult.first,
                                extractionError = extractionResult.second,
                                servedFromStore = servedFromStore,
                                storeAgeSeconds = storeAgeSeconds,
                                fetchedAt = Instant.now(),
                                run = run
                            )
                        )
                        results.toList()
                    }
                    // Publish outside the list's monitor (see crawlDepth1): the row log
                    // append it triggers is disk I/O, and the snapshot is already taken.
                    progress.publishPages(published, linksDiscovered.get())
                    // Both identities: the row reports `key`, the submission is tracked as
                    // `queueKey`, and settling only the first would leave a redirected page in
                    // `outstanding()` beside its own row.
                    ledger.recordSuccess(key, queueKey)
                    publishWorkIfDue(progress, ledger, results, linksDiscovered.get())
                    logger.debug("Crawl {}: depth={} page={}", taskId, currentDepth, servedUrl)
                } else {
                    logger.debug(
                        "Crawl {}: duplicate parse event for {} (depth={}); already recorded",
                        taskId, servedUrl, currentDepth
                    )
                }

                // If we haven't reached max depth, extract and submit more links.
                // An unknown depth must not be read as depth 0: a page whose depth
                // could not be resolved is recorded but never expanded.
                if (currentDepth != null && currentDepth < maxDepth) {
                    val selector = options.outLinkSelector
                    if (selector.isNotBlank()) {
                        val hrefs = document.selectHyperlinks(selector).map { it.url }.toList()
                        // Check-and-mark must be atomic with submission, so two
                        // pages discovering the same link cannot both submit it.
                        // The selection is shared with crawlDepth1 (see
                        // selectDiscoveredLinks): repeats on one page must not
                        // spend the -top-links budget, and a discovered href is
                        // shaped here — not by the load path, which never sees
                        // -ignoreUrlQuery for these links.
                        val selection = synchronized(discoveryLock) {
                            selectDiscoveredLinks(
                                hrefs = hrefs,
                                visited = visited,
                                outLinkPattern = options.outLinkPattern,
                                topLinks = options.topLinks,
                                ignoreUrlQuery = options.ignoreUrlQuery
                            ).also { chosen ->
                                chosen.links.forEach { link -> visited.add(normalizeForVisit(link)) }
                            }
                        }
                        val newLinks = selection.links
                        if (selection.skipped > 0) {
                            logger.debug(
                                "Crawl {}: {} of {} anchor(s) on this page were not queued at depth {} " +
                                    "({} did not match -outLinkPattern, {} repeated on the page, " +
                                    "{} already visited, {} beyond -top-links {})",
                                taskId, selection.skipped, hrefs.size, currentDepth,
                                selection.filtered, selection.repeated, selection.alreadyVisited,
                                selection.overBudget, options.topLinks
                            )
                        }

                        if (newLinks.isNotEmpty()) {
                            linksDiscovered.addAndGet(newLinks.size)
                            val childDepth = currentDepth + 1
                            // Recorded as submitted before they are handed over: a child
                            // this crawl queued must be resumable even if the process
                            // dies before the next state write — and its parent, once
                            // restored as already fetched, is never parsed again.
                            progress.publishSubmitted(newLinks.map { CrawlWorkItem(it, childDepth) })
                            newLinks.forEach { link ->
                                depths[normalizeForVisit(link)] = childDepth
                                spellings[normalizeForVisit(link)] = link
                                // Register before submitting: a page that settles
                                // faster than it is counted would end the round.
                                // `submit` refuses once the round is terminal and
                                // for a URL that is already queued — nothing may be
                                // handed to the session for a task the caller has
                                // already been told is finished (issue #592).
                                if (ledger.submit(link, childDepth)) {
                                    submitAttempt(link, childDepth, ledger.beginAttempt(link))
                                } else {
                                    // The round had already ended: the link is not lost,
                                    // it is work for a resume.  Recording it here is what
                                    // makes "continue this crawl" possible without
                                    // re-parsing the page it came from — a refused
                                    // *duplicate* is not frontier (it is already queued).
                                    if (ledger.isTerminal) {
                                        ledger.registerFrontier(link, childDepth)
                                    }
                                    logger.debug(
                                        "Crawl {}: not submitting '{}' — the round is complete or the URL is already queued",
                                        taskId, link
                                    )
                                }
                            }
                            logger.debug(
                                "Crawl {}: submitted {} links at depth {}",
                                taskId,
                                newLinks.size,
                                childDepth
                            )
                        } else if (currentDepth == 0 && ledger.pagesExpected == 1) {
                            // The seed page's round produced no followable
                            // out-links (nothing but the seed has been submitted),
                            // so this crawl will only report the seed page.
                            // Explain why instead of letting it pass as a silent
                            // '1 pages found' success (mirrors crawlDepth1).
                            val diagnostic = runCatching {
                                emptyOutLinksDiagnostic(
                                    document, options.outLinkSelector, options.outLinkPattern
                                )
                            }.getOrNull()
                            if (diagnostic != null) {
                                logger.info("Crawl {}: {}", taskId, diagnostic)
                                progress.publishPages(
                                    synchronized(results) { results.toList() },
                                    linksDiscovered.get(),
                                    diagnostic
                                )
                            }
                        }
                    }
                }

                } catch (t: Throwable) {
                    // A page whose parse handler died is a lost page, not a page
                    // that is still coming — but only when it never produced a row.
                    // This event, or an earlier duplicate one, may already have
                    // settled this submission as a success, and settling one
                    // submission twice makes CrawlLedger absorb the over-count by
                    // completing the round while other handlers are still fetching.
                    if (!ledger.isRecordedSuccess(key)) {
                        ledger.recordFailure(
                            key, depths[key] ?: UNKNOWN_DEPTH, page.protocolStatus.minorCode,
                            "the parse handler failed for this page: ${t.message}"
                        )
                        publishWorkIfDue(progress, ledger, results, linksDiscovered.get())
                    }
                    throw t
                } finally {
                    // The round may only complete once no handler is in flight:
                    // this is what stops handler A's children from being lost
                    // after the other handlers have already settled everything.
                    ledger.leave()
                }
            } // parseHandler defined

            submitAttempt = { url, depth, token ->
                // The identity is the row's url and the X-SQL's key; the raw spelling is the
                // address.  Both travel as fields, so a '#' in the options survives.
                val transport = resolveLinkTransport(url, options.noNorm)
                val hyperlink = ParsableHyperlink(
                    transport.url, buildLinkArgs(options, expandable = true), transport.href, parseHandler
                )
                // A fetch that never fires a parse event (retry budget exhausted,
                // dropped task, terminal 4xx/5xx) is settled here instead of vanishing
                // from the result — and a load that delivered nothing is retried here
                // once, while its URL is still outstanding.
                hyperlink.eventHandlers.crawlEventHandlers.onLoaded.addLast { _, loaded ->
                    // This event can submit the retry, so it holds the round open exactly
                    // like a parse handler does: a round that completed here would report
                    // the loss and then refuse the retry it had just decided on.
                    if (ledger.enter()) {
                        try {
                            resolveDeliveryAttempt(ledger, url, depth, token, loadedPageFacts(loaded), emptyDeliveries)?.let { next ->
                                submitAttempt(url, depth, next)
                            }
                        } finally {
                            ledger.leave()
                        }
                    }
                    null
                }
                session.submit(hyperlink)
            }

            if (continuation) {
                // Continue where the interrupted run stopped: submit the URLs it
                // left unsettled (in flight at the kill) and the links it discovered
                // but never queued.  The seed page itself is already in the
                // checkpoint, so it is not fetched again — that is the whole point of
                // resuming instead of re-running.
                val work = resume!!.work
                logger.info(
                    "Crawl {}: continuing this seed from {} checkpointed URL(s) at depth {}",
                    taskId, work.size, work.minOfOrNull { it.depth } ?: 0
                )
                var queued = 0
                progress.publishSubmitted(work)
                work.forEach { item ->
                    depths.putIfAbsent(item.key, item.depth)
                    spellings.putIfAbsent(item.key, item.url)
                    if (ledger.submit(item.url, item.depth)) {
                        queued++
                        submitAttempt(item.url, item.depth, ledger.beginAttempt(item.url))
                    }
                }
                if (queued == 0) {
                    logger.info(
                        "Crawl {}: every checkpointed URL of this seed was already queued; ending the round",
                        taskId
                    )
                    return CrawlRound(pages = emptyList(), pagesExpected = 0)
                }
            } else {
                // Submit the seed URL (depth 0 — it is the starting page).
                val seedKey = normalizeForVisit(request.url)
                visited.add(seedKey)
                depths[seedKey] = 0
                spellings[seedKey] = request.url
                progress.publishSubmitted(listOf(CrawlWorkItem(request.url, 0)))
                // A refused seed submission must not be followed by a wait for a page
                // that was never queued.  (Nothing can make the ledger terminal this
                // early, so this is a guard, not a path.)
                if (!ledger.submit(request.url, 0)) {
                    logger.warn("Crawl {}: the seed URL '{}' was not queued; ending the round", taskId, request.url)
                    return CrawlRound(pages = emptyList(), pagesExpected = 0)
                }
                submitAttempt(request.url, 0, ledger.beginAttempt(request.url))
            }

            // Wait until every submitted URL settled (per-crawl completion, not
            // global).  The budget is the task's remaining budget, never
            // `depth * 5 min`: for depth >= 3 that product exceeds the whole task
            // limit, so the round could only ever be killed by it — and a killed
            // round reports nothing, which is how a timed-out deep crawl used to
            // come back with fewer pages and no losses.
            withTimeout(roundTimeoutMs.milliseconds) {
                ledger.awaitAllSettled()
            }

            // Deterministic ordering: identical runs over an unchanged site
            // produce identical listings.
            return CrawlRound(
                pages = snapshotResults(results).sortedWith(compareBy({ it.depth }, { it.url })),
                failedPages = ledger.failedPages(),
                pagesExpected = ledger.pagesExpected,
                frontier = ledger.frontier()
            )
        } catch (e: TimeoutCancellationException) {
            // The round ran out of time.  Report it as a timed-out round with its
            // outstanding URLs instead of re-throwing: the throw used to be
            // swallowed by the per-seed catch, which then let the terminal write
            // replace the TIMEOUT record with OK — a truncated crawl that looked
            // successful.
            val partial = snapshotResults(results)
            logger.warn("Crawl {}: depth>1 timed out after collecting {} pages; saving partial results", taskId, partial.size)
            return CrawlRound(
                pages = partial.sortedWith(compareBy({ it.depth }, { it.url })),
                failedPages = ledger.failedPages() + ledger.outstanding(),
                pagesExpected = ledger.pagesExpected,
                timedOut = true,
                timeoutError = "Crawl timed out after collecting ${partial.size} pages (partial results saved)",
                // What a resume continues from: the URLs left in flight, and the
                // links this round discovered after it stopped handing work out.
                outstanding = ledger.outstanding(),
                frontier = ledger.frontier()
            )
        } finally {
            ledger.close()
            if (ownsSession) releaseSession(taskId, session)
        }
    }

    /**
     * Republish this round's resumable work state after a settled URL.
     *
     * Unlike the checkpoint's own write cadence, this is called on *every* settle:
     * the publish is what keeps the in-memory work state current, and the sink
     * decides whether it wants the (linear-in-pages) snapshot built at all.  Doing
     * the throttling there rather than here is what lets a hard kill cost at most the
     * write window instead of a fixed number of URLs.
     */
    private fun publishWorkIfDue(
        progress: CrawlProgressSink,
        ledger: CrawlLedger,
        results: MutableList<CrawlPageResult>,
        linksDiscovered: Int,
    ) {
        val settled = ledger.settled
        if (settled == 0) return
        progress.publishWorkState(settled) { ledger.workSnapshot(snapshotResults(results), linksDiscovered) }
    }

    /**
     * Close a round-owned session **and** deregister it from its context.
     *
     * Closing alone would leave the closed session in
     * `AbstractPulsarContext.sessions` for the lifetime of the process (one dead
     * entry per round; only `closeSession` removes it), and
     * `getOrCreateSession()` returns `sessions.values.firstOrNull()` — so a
     * finished round's dead session could be handed to a caller that asked for a
     * live one.
     *
     * A failure here is a real leak — the close is what unbinds the browser and
     * driver — so it is reported instead of swallowed, and it is worth reporting
     * precisely because nothing else tracks this session.
     */
    private fun releaseSession(taskId: String, session: PulsarSession) {
        releaseCrawlSession(session, sessionManager.agenticContext)?.let { failure ->
            logger.warn(
                "Crawl {}: session {} could not be closed and deregistered; " +
                "the browser resources it holds are no longer tracked by anything",
                taskId, session.id, failure
            )
        }
    }

    /**
     * A consistent snapshot of the pages recorded so far.
     *
     * `Collections.synchronizedList` requires holding the list's own monitor to
     * iterate it, and the timeout path reads the list while parse handlers may
     * still be appending to it.
     */
    private fun snapshotResults(results: MutableList<CrawlPageResult>): List<CrawlPageResult> =
        synchronized(results) { results.toList() }

    /**
     * Load the portal page and extract out-links using the same logic as
     * [ai.platon.pulsar.skeleton.session.AbstractPulsarSession.submitForOutPages0].
     */
    private suspend fun extractOutLinks(
        session: PulsarSession,
        portalUrl: String,
        options: LoadOptions
    ): List<String> {
        val normOptions = session.normalize(options)
        val rawSelector = normOptions.outLinkSelector.orEmpty()
        if (rawSelector.isBlank()) return emptyList()

        // Diagnostic: log the selector as-provided; normalize() already
        // calls correctOutLinkSelector() internally, so outLinkSelector is corrected.
        val correctedSelector = normOptions.outLinkSelector
        logger.debug(
            "extractOutLinks: rawSelector='{}' correctedSelector='{}' ignoreUrlQuery={}",
            rawSelector, correctedSelector, normOptions.ignoreUrlQuery
        )

        val document = session.loadDocument(portalUrl, normOptions)

        // Diagnostic: verify the document has meaningful content
        val docHtmlLength = document.html.length
        val allAnchors = document.select("a").size
        logger.debug(
            "extractOutLinks: document.html.length={} document.select('a').size={}",
            docHtmlLength, allAnchors
        )

        val selector = correctedSelector ?: rawSelector
        val matchedElements = document.select(selector)
        if (matchedElements.isEmpty() && allAnchors > 0) {
            logger.warn(
                "extractOutLinks: document has {} anchors but selector '{}' matched 0 elements. " +
                "Verify the CSS selector targets the correct elements.",
                allAnchors, selector
            )
        }
        logger.debug(
            "extractOutLinks: selector='{}' matched {} element(s)",
            selector, matchedElements.size
        )

        val hrefs = matchedElements.mapNotNull { element ->
            val href = element.attr("href").takeIf { it.isNotBlank() }
                ?: element.attr("src").takeIf { it.isNotBlank() }
                ?: return@mapNotNull null
            // Fragment-only anchors (href='#', '#section') can never navigate to
            // a new document — resolving them yields the portal page itself with
            // a fragment, which then masquerades as a discovered out-link (it can
            // even match --out-link-pattern after resolution and produce a hollow
            // 'discovered but nothing new' crawl).  Skip them before resolution.
            if (href.trimStart().startsWith("#")) {
                return@mapNotNull null
            }
            // Resolve relative URLs against the portal; the query is stripped
            // later, by the selection, where -ignoreUrlQuery is applied.
            runCatching {
                java.net.URI(portalUrl).resolve(href).toString()
            }.getOrElse { href }
        }

        // The same selection as a depth>=2 round's discovery: dedupe before the
        // budget, shape the spelling once.  A single-level round has no
        // cross-page memory to hand it, which is why `visited` is empty.
        return selectDiscoveredLinks(
            hrefs = hrefs,
            visited = emptySet(),
            outLinkPattern = normOptions.outLinkPattern,
            topLinks = normOptions.topLinks,
            ignoreUrlQuery = normOptions.ignoreUrlQuery
        ).links
    }

    /**
     * The load options of one page of a crawl.
     *
     * The requested browser travels in the options' config: the fetch layer resolves a
     * `Browser` bean from the page's config *before* it falls back to the driver pool
     * (`PrivacyManagedBrowserFetcher.getSpecifiedBrowser`), so putting it here is what
     * keeps every page of the round in the caller's profile — its cookies, locale and
     * delivery location — while each load still leases its own tab from that browser.
     *
     * @param pinnedBrowser the browser the crawl was asked to fetch with, or null to
     *   keep the historical pool-driven choice
     */
    private fun parseOptions(session: PulsarSession, args: String, pinnedBrowser: Browser? = null): LoadOptions {
        val options = if (args.isBlank()) {
            session.options()
        } else {
            session.options(args)
        }
        pinnedBrowser?.let { options.conf.putBean(it) }
        return options
    }

    /**
     * Load [url] on **its own tab of the crawl's browser**.
     *
     * A crawl works inside one browser context: the profile (cookies, locale, delivery
     * location, login) is the reason it is one context at all, and more *contexts* is what
     * `swarm` is for.  Its parallelism is therefore **tab-level inside that context** —
     * which the fetch layer does not give for free: when a browser bean is the only hint,
     * `PrivacyManagedBrowserFetcher.getWebDriver` answers with one of that browser's
     * *existing* drivers and takes a per-driver lease, so two units take turns on the same
     * tab (measured: 6 pages at `--parallel 6` took as long as serial).
     *
     * Handing each load its own `newDriver()` makes the units concurrent *as tabs of the
     * one context*.  The tab is closed as soon as the page's content is captured: parse
     * and X-SQL work on the frozen page, never on the live tab.
     *
     * @return the loaded page; if a tab cannot be created the load falls back to the
     *   session's own driver (correct, merely serialized)
     */
    private suspend fun loadOnOwnTab(
        session: PulsarSession,
        url: String,
        options: LoadOptions,
        pinnedBrowser: Browser?,
    ): WebPage {
        val browser = pinnedBrowser ?: return session.load(url, options)
        // A driver that already existed before we asked is the caller's tab: use it, but
        // never close it.  Only a tab this call opened is ours to close.
        val existingIds: Set<String> = runCatching { browser.drivers.keys.map { it.toString() }.toSet() }
            .getOrDefault(emptySet())
        val driver = runCatching { browser.newDriver() }.getOrNull()
            ?: return session.load(url, options)
        val leased = driver.id.toString() !in existingIds
        options.conf.putBean(driver)
        try {
            return session.load(url, options)
        } finally {
            if (leased) {
                runCatching { driver.close() }.onFailure {
                    logger.debug("Crawl: could not close the leased tab for '{}': {}", url, it.message)
                }
            }
        }
    }

    private companion object {
        /** Maximum fetch retries when content is 0 bytes or protocol error occurs. */
        const val MAX_FETCH_RETRIES = 3

        /** Base delay in ms between fetch retries; doubles each attempt (exponential backoff). */
        const val FETCH_RETRY_DELAY_MS = 1000L

        /**
         * Depth reported for a page whose queue-time depth could not be resolved:
         * both the URL it was submitted under and the URL it was served under
         * differ from every URL this round queued.
         *
         * `-1` is the project-wide "unknown depth" marker (see
         * [CrawlFailedPage.depth]).  The page is still recorded: an unresolvable
         * label is a reporting gap, and must never cost the page itself.
         */
        const val UNKNOWN_DEPTH = -1
    }
}
