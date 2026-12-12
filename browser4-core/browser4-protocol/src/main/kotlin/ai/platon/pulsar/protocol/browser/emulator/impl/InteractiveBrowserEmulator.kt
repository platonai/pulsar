/**
 * Copyright (c) Vincent Zhang, ivincent.zhang@gmail.com, Platon.AI.
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 * http://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */
package ai.platon.pulsar.protocol.browser.emulator.impl

import ai.platon.pulsar.chrome.Browser4WebDriver
import ai.platon.pulsar.chrome.PulsarWebDriver
import ai.platon.pulsar.api.AbstractWebDriver
import ai.platon.pulsar.api.DomSettlePolicy
import ai.platon.pulsar.api.model.*
import ai.platon.pulsar.common.*
import ai.platon.pulsar.common.config.AppConstants
import ai.platon.pulsar.common.config.AppConstants.VAR_CAPTURE
import ai.platon.pulsar.common.config.ImmutableConfig
import ai.platon.pulsar.common.event.AbstractEventEmitter
import ai.platon.pulsar.common.serialize.json.pulsarObjectMapper
import ai.platon.pulsar.api.WebDriver
import ai.platon.pulsar.persist.AbstractWebPage
import ai.platon.pulsar.persist.ProtocolStatus
import ai.platon.pulsar.persist.RetryScope
import ai.platon.pulsar.persist.WebPage
import ai.platon.pulsar.persist.metadata.ProtocolStatusCodes
import ai.platon.pulsar.persist.model.ActiveDOMMessage
import ai.platon.pulsar.protocol.browser.driver.WebDriverPoolManager
import ai.platon.pulsar.protocol.browser.emulator.*
import ai.platon.pulsar.skeleton.common.metrics.MetricsSystem
import ai.platon.pulsar.skeleton.common.persist.ext.browseEventHandlers
import ai.platon.pulsar.skeleton.common.persist.ext.options
import ai.platon.pulsar.skeleton.event.PulsarEventBus
import ai.platon.pulsar.skeleton.workflow.fetch.FetchResult
import ai.platon.pulsar.skeleton.workflow.fetch.FetchTask
import ai.platon.pulsar.skeleton.workflow.protocol.ForwardingResponse
import ai.platon.pulsar.skeleton.workflow.protocol.Response
import ai.platon.pulsar.skeleton.workflow.protocol.browser.BrowserEmulator
import ai.platon.pulsar.skeleton.workflow.protocol.browser.EmulateEvents
import ai.platon.pulsar.skeleton.workflow.protocol.http.ProtocolStatusTranslator
import com.fasterxml.jackson.module.kotlin.readValue
import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.delay
import java.nio.charset.StandardCharsets
import java.time.Duration
import java.time.Instant
import kotlin.time.Duration.Companion.milliseconds

/**
 * Created by Vincent on 18-1-1.
 * Copyright @ 2013-2023 Platon AI. All rights reserved.
 */
open class InteractiveBrowserEmulator(
    /**
     * The driver pool manager
     * */
    val driverPoolManager: WebDriverPoolManager,
    /**
     * The response handler
     * */
    responseHandler: BrowserResponseHandler,
    /**
     * The immutable config
     * */
    immutableConfig: ImmutableConfig,
) : BrowserEmulator,
    BrowserEmulatorImplBase(responseHandler, immutableConfig) {
    private val logger = getLogger(InteractiveBrowserEmulator::class)
    private val tracer = getTracerOrNull(InteractiveBrowserEmulator::class)
    private val taskLogger = getLogger(InteractiveBrowserEmulator::class, ".Task")

    private val numDeferredNavigates by lazy { MetricsSystem.reg.meter(this, "deferredNavigates") }

    override var eventExceptionHandler: (Throwable) -> Unit = {
        warnInterruptible(AbstractEventEmitter::class, it)
    }

    init {
        // Attach event handlers
        attach()
    }

    /**
     * Fetch a page using a browser which can render the DOM and execute scripts.
     *
     * @param task The task to fetch
     * @param driver The web driver
     * @return The result of this fetch
     * */
    @Throws(WebDriverException::class)
    override suspend fun visit(task: FetchTask, driver: WebDriver): FetchResult {
        return takeIf { isActive }?.browseWithDriver(task, driver)
            ?: FetchResult.canceled(task, "Inactive browser emulator")
    }

    /**
     * Cancel a task immediately
     *
     * @param task The task to cancel
     * */
    override fun cancelNow(task: FetchTask) {
        counterCancels.inc()
        task.cancel()
        // driverPoolManager.cancel(task.url)
    }

    /**
     * Cancel a task
     *
     * @param task The task to cancel
     * */
    override suspend fun cancel(task: FetchTask) {
        counterCancels.inc()
        task.cancel()
        // driverPoolManager.cancel(task.url)
    }

    /**
     * Attach event handlers
     * */
    private fun attach() {
        on1(EmulateEvents.willNavigate) { page: WebPage, driver: WebDriver ->
            this.onWillNavigate(page, driver)
        }
        on1(EmulateEvents.willInteract) { page: WebPage, driver: WebDriver ->
            this.onWillInteract(page, driver)
        }
        on1(EmulateEvents.willCheckDocumentState) { page: WebPage, driver: WebDriver ->
            this.onWillCheckDocumentState(page, driver)
        }
        on1(EmulateEvents.documentFullyLoaded) { page: WebPage, driver: WebDriver ->
            this.onDocumentFullyLoaded(page, driver)
        }
        on1(EmulateEvents.willScroll) { page: WebPage, driver: WebDriver ->
            this.onWillScroll(page, driver)
        }
        on1(EmulateEvents.didScroll) { page: WebPage, driver: WebDriver ->
            this.onDidScroll(page, driver)
        }
        on1(EmulateEvents.documentSteady) { page: WebPage, driver: WebDriver ->
            this.onDocumentSteady(page, driver)
        }
        on1(EmulateEvents.willComputeFeature) { page: WebPage, driver: WebDriver ->
            this.onWillComputeFeature(page, driver)
        }
        on1(EmulateEvents.featureComputed) { page: WebPage, driver: WebDriver ->
            this.onFeatureComputed(page, driver)
        }
        on1(EmulateEvents.didInteract) { page: WebPage, driver: WebDriver ->
            this.onDidInteract(page, driver)
        }
        on1(EmulateEvents.navigated) { page: WebPage, driver: WebDriver ->
            this.onNavigated(page, driver)
        }
        on1(EmulateEvents.willStopTab) { page: WebPage, driver: WebDriver ->
            this.onWillStopTab(page, driver)
        }
        on1(EmulateEvents.tabStopped) { page: WebPage, driver: WebDriver ->
            this.onTabStopped(page, driver)
        }
    }

    private fun detach() {
        EmulateEvents.entries.forEach { off(it) }
    }

    override suspend fun onWillNavigate(page: WebPage, driver: WebDriver) {
        PulsarEventBus.emitBrowseEvent("onWillNavigate", page)
        PulsarEventBus.pageEventHandlers?.browseEventHandlers?.onWillNavigate?.invoke(page, driver)
        // The more specific handlers has the opportunity to override the result of more general handlers.
        page.browseEventHandlers?.onWillNavigate?.invoke(page, driver)
    }

    override suspend fun onNavigated(page: WebPage, driver: WebDriver) {
        PulsarEventBus.emitBrowseEvent("onNavigated", page)
        PulsarEventBus.pageEventHandlers?.browseEventHandlers?.onNavigated?.invoke(page, driver)
        // The more specific handlers has the opportunity to override the result of more general handlers.
        page.browseEventHandlers?.onNavigated?.invoke(page, driver)
    }

    override suspend fun onWillInteract(page: WebPage, driver: WebDriver) {
        PulsarEventBus.emitBrowseEvent("onWillInteract", page)
        PulsarEventBus.pageEventHandlers?.browseEventHandlers?.onWillInteract?.invoke(page, driver)
        // The more specific handlers has the opportunity to override the result of more general handlers.
        page.browseEventHandlers?.onWillInteract?.invoke(page, driver)
    }

    override suspend fun onWillCheckDocumentState(page: WebPage, driver: WebDriver) {
        PulsarEventBus.emitBrowseEvent("onWillCheckDocumentState", page)
        PulsarEventBus.pageEventHandlers?.browseEventHandlers?.onWillCheckDocumentState?.invoke(page, driver)
        // The more specific handlers has the opportunity to override the result of more general handlers.
        page.browseEventHandlers?.onWillCheckDocumentState?.invoke(page, driver)
    }

    override suspend fun onDocumentFullyLoaded(page: WebPage, driver: WebDriver) {
        PulsarEventBus.emitBrowseEvent("onDocumentFullyLoaded", page)
        PulsarEventBus.pageEventHandlers?.browseEventHandlers?.onDocumentFullyLoaded?.invoke(page, driver)
        page.browseEventHandlers?.onDocumentFullyLoaded?.invoke(page, driver)
    }

    override suspend fun onWillScroll(page: WebPage, driver: WebDriver) {
        PulsarEventBus.emitBrowseEvent("onWillScroll", page)
        PulsarEventBus.pageEventHandlers?.browseEventHandlers?.onWillScroll?.invoke(page, driver)
        // The more specific handlers has the opportunity to override the result of more general handlers.
        page.browseEventHandlers?.onWillScroll?.invoke(page, driver)
    }

    override suspend fun onDidScroll(page: WebPage, driver: WebDriver) {
        PulsarEventBus.pageEventHandlers?.browseEventHandlers?.onDidScroll?.invoke(page, driver)
        // The more specific handlers has the opportunity to override the result of more general handlers.
        page.browseEventHandlers?.onDidScroll?.invoke(page, driver)
        PulsarEventBus.emitBrowseEvent("onDidScroll", page)
    }

    override suspend fun onDocumentSteady(page: WebPage, driver: WebDriver) {
        PulsarEventBus.pageEventHandlers?.browseEventHandlers?.onDocumentSteady?.invoke(page, driver)
        // The more specific handlers has the opportunity to override the result of more general handlers.
        page.browseEventHandlers?.onDocumentSteady?.invoke(page, driver)
        PulsarEventBus.emitBrowseEvent("onDocumentSteady", page)
    }

    override suspend fun onWillComputeFeature(page: WebPage, driver: WebDriver) {
        PulsarEventBus.emitBrowseEvent("onWillComputeFeature", page)
        PulsarEventBus.pageEventHandlers?.browseEventHandlers?.onWillComputeFeature?.invoke(page, driver)
        // The more specific handlers has the opportunity to override the result of more general handlers.
        page.browseEventHandlers?.onWillComputeFeature?.invoke(page, driver)
    }

    override suspend fun onFeatureComputed(page: WebPage, driver: WebDriver) {
        PulsarEventBus.pageEventHandlers?.browseEventHandlers?.onFeatureComputed?.invoke(page, driver)
        // The more specific handlers has the opportunity to override the result of more general handlers.
        page.browseEventHandlers?.onFeatureComputed?.invoke(page, driver)
        PulsarEventBus.emitBrowseEvent("onFeatureComputed", page)
    }

    override suspend fun onDidInteract(page: WebPage, driver: WebDriver) {
        PulsarEventBus.pageEventHandlers?.browseEventHandlers?.onDidInteract?.invoke(page, driver)
        // The more specific handlers has the opportunity to override the result of more general handlers.
        page.browseEventHandlers?.onDidInteract?.invoke(page, driver)
        PulsarEventBus.emitBrowseEvent("onDidInteract", page)
    }

    override suspend fun onWillStopTab(page: WebPage, driver: WebDriver) {
        PulsarEventBus.emitBrowseEvent("onWillStopTab", page)
        // The more specific handlers has the opportunity to override the result of more general handlers.
        PulsarEventBus.pageEventHandlers?.browseEventHandlers?.onWillStopTab?.invoke(page, driver)
        page.browseEventHandlers?.onWillStopTab?.invoke(page, driver)
    }

    override suspend fun onTabStopped(page: WebPage, driver: WebDriver) {
        PulsarEventBus.pageEventHandlers?.browseEventHandlers?.onTabStopped?.invoke(page, driver)
        // The more specific handlers has the opportunity to override the result of more general handlers.
        page.browseEventHandlers?.onTabStopped?.invoke(page, driver)
        PulsarEventBus.emitBrowseEvent("onTabStopped", page)
    }

    override fun close() {
        if (closed.compareAndSet(false, true)) {
            detach()
        }
    }

    @Throws(Exception::class)
    protected open suspend fun browseWithDriver(task: FetchTask, driver: WebDriver): FetchResult {
        require(driver is AbstractWebDriver)
        checkState(driver)

        // page.lastBrowser is used by AppFiles.export, so it has to be set before export
        // TODO: page should not be modified in browser phase, it should only be updated using PageDatum
        task.page.lastBrowser = driver.browserType

        if (task.page.options.isDead()) {
            taskLogger.info("Page is dead, cancel the task | {}", task.page.configuredUrl)
            return FetchResult.canceled(task, "Page deadline exceed")
        }

        var exception: Exception? = null
        var response: Response?
        val settings = driver.browser.settings
        val navigateTask = NavigateTask(task, driver)

        try {
            checkState(task, driver)

            response = if (task.page.isResource) {
                loadResourceWithoutRendering(navigateTask, driver)
            } else browseWithCancellationHandled(navigateTask, driver, settings)
        } catch (e: NavigateTaskCancellationException) {
            // The task is canceled
            response = ForwardingResponse.canceled(task.page)
        } catch (e: WebDriverCancellationException) {
            // The web driver is canceled
            response = ForwardingResponse.canceled(task.page)
        } catch (e: IllegalWebDriverStateException) {
            if (isActive) {
                val browser = driver.browser
                logger.info(
                    "Dismiss illegal driver #{}: {} | browser #{}:{} | {}",
                    driver.id, driver.status, browser.instanceId, browser.readableState, e.brief()
                )
                // e.printStackTrace()
            }

            driver.retire()
            exception = e
            response = ForwardingResponse.privacyRetry(task.page, "Illegal web driver")
        } catch (e: WebDriverException) {
            if (e.cause is java.net.ConnectException) {
                logger.warn("Web driver is disconnected - {}", e.brief())
            } else if (e is TabOriginMismatchException) {
                // The guard already logged the refusal with the document details
                logger.warn("[Handled] {} | driver #{} will be retired", e.brief(), driver.id)
            } else {
                logger.warn("[Unexpected] WebDriverException", e)
            }

            driver.retire()
            exception = e
            // A snapshot-origin refusal is a momentary, local conflict: another fetch advanced
            // the tab between this fetch's navigation and its snapshot. The refused driver is
            // retired here and closed when it is returned to the pool, so the retry runs on a
            // fresh driver/tab, and the conflict has usually cleared by the time the other
            // fetch finishes its own document. The default retry policy, however, is a remote
            // failure backoff (30-45s per retry, see AbstractTaskRunner.retryDelayPolicy), and
            // three retries of it span two minutes - longer than any caller waits for a task -
            // so a fetch refused more than once could only exhaust its retry budget (408) while
            // the caller watched it retry. Come back promptly instead.
            crawlRetryDelayFor(e)?.let { task.page.retryDelay = it }
            // A refusal that keeps repeating is not the momentary conflict the prompt retry
            // was designed for: it is deterministic for this page (an engine that can never
            // satisfy the guard, or a genuinely misattributed tab), and every attempt retires
            // a driver while holding a pool slot. Retrying such a page burned 34 attempts and
            // 46 driver slots in one crawl, after which the pool refused to create drivers and
            // every later fetch in that session stalled. Stop while the failure can still be
            // reported instead.
            if (e is TabOriginMismatchException && task.page.fetchCount >= MAX_TAB_ORIGIN_MISMATCH_FETCHES) {
                logger.warn(
                    "Giving up on '{}' after {} fetch(es): the snapshot origin guard refused " +
                        "its document on every attempt | {}",
                    task.page.url.take(200), task.page.fetchCount, e.brief()
                )
                response = ForwardingResponse.failed(task.page, e)
            } else {
                response = ForwardingResponse.crawlRetry(task.page, e)
            }
        } catch (e: TimeoutCancellationException) {
            logger.warn("[Timeout] Coroutine was cancelled, thrown by [withTimeout] | {}", e.stringify())
            response = ForwardingResponse.crawlRetry(task.page, e)
        } catch (e: InterruptedException) {
            Thread.currentThread().interrupt()
            response = ForwardingResponse.crawlRetry(task.page, e)
        }

        return FetchResult(task, response ?: ForwardingResponse(exception, task.page), exception)
    }

    @Throws(NavigateTaskCancellationException::class, WebDriverCancellationException::class)
    private suspend fun loadResourceWithoutRendering(navigateTask: NavigateTask, driver: WebDriver): Response {
        checkState(navigateTask.fetchTask, driver)

        val page = navigateTask.page
        val referrer = page.referrer
        if (referrer != null && !driver.browser.navigateHistory.contains(referrer)) {
            driver.navigate(referrer)
            driver.waitForSelector("body", Duration.ofSeconds(15))
        }

        val resourceLoader = page.conf["resource.loader", "jsoup"]
        val response = when (resourceLoader) {
            "web.driver" -> driver.loadResource(navigateTask.url)
            else -> NetworkResourceHelper.fromJsoup(driver.loadJsoupResource(navigateTask.url))
        }

        // TODO: transform protocol status in AbstractHttpProtocol
        val protocolStatus = ProtocolStatusTranslator.translateHttpCode(response.httpStatusCode)
        val headers = response.headers ?: mapOf()
        val content = response.stream ?: ""
        // Note: originalContentLength is already set before willComputeFeature event, (if not removed by someone)
        navigateTask.originalContentLength = content.length
        navigateTask.pageSource = preprocessPageContent(content)

        navigateTask.pageDatum.also {
            it.protocolStatus = protocolStatus
            headers.forEach { (t, u) -> it.headers[t] = u.toString() }
//            it.contentType = response.contentType()
            it.content = navigateTask.pageSource.toByteArray(StandardCharsets.UTF_8)
            it.originalContentLength = navigateTask.originalContentLength
        }

        responseHandler.emit(BrowserResponseEvents.willCreateResponse)
        return createResponseWithDatum(navigateTask, navigateTask.pageDatum).also {
            responseHandler.emit(BrowserResponseEvents.responseCreated)
        }
    }

    private suspend fun browseWithCancellationHandled(
        navigateTask: NavigateTask, driver: WebDriver, settings: BrowserSettings
    ): Response? {
        checkState(navigateTask.fetchTask, driver)

        var response: Response?
        val page = navigateTask.page

        try {
            val captureMode = (page as? AbstractWebPage)?.hasVar(VAR_CAPTURE) == true
            response = browseWithWebDriver(navigateTask, driver)

            emit1(EmulateEvents.willStopTab, page, driver)

            // A capture is a READ of the tab the caller is looking at: its contract
            // (see HTMLSnapshotToolExecutor) is that it "never navigates: it serializes the
            // document the tab already shows".  `driver.stop()` is a resource release — it
            // unloads the document and leaves the tab on about:blank — so calling it after a
            // capture moves the page out from under the caller: every `htmlsnapshot get` /
            // `htmlsnapshot` blanked the live tab, and the next read then failed with
            // "the active tab shows <about:blank>" (observed: an agent run had to re-`goto`
            // the same url after each read).  A navigation may release the tab; a capture
            // must leave it exactly as it was.
            if (!settings.isSPA && !captureMode) {
                /**
                 * Force the page stop all navigations and releases all resources.
                 * If a web driver is terminated, it should not be used any more and should be quit
                 * as soon as possible.
                 * */
                driver.stop()
                logger.debug("Tab resources released after navigation | {}", page.url)
            }

            emit1(EmulateEvents.tabStopped, page, driver)
        } catch (e: NavigateTaskCancellationException) {
            if (isActive) {
                logger.info(
                    "{}. Task is canceled {}/{} again later (privacy scope suggested)",
                    page.id, navigateTask.fetchTask.id, navigateTask.fetchTask.batchId
                )
            }
            response = ForwardingResponse.canceled(page)
        }

        return response
    }

    @Throws(NavigateTaskCancellationException::class, WebDriverCancellationException::class)
    private suspend fun browseWithWebDriver(navigateTask: NavigateTask, driver: WebDriver): Response {
        require(driver is AbstractWebDriver)

        // TODO: a better flag to specify whether to capture or navigate
        val page = navigateTask.fetchTask.page
        require(page is AbstractWebPage)
        val capture = page.hasVar(VAR_CAPTURE)

        // `ignoreDOMFeatures` lives on the DRIVER, and only a capture wants it: it suppresses the
        // driver-side DOM feature computation (`willComputeFeature`) and the HTML integrity check for
        // the load being built — a capture serializes the live document itself and the DOM may already
        // be mutated by the interactions that ran before it.  It must not outlive this load: leaving it
        // set made every later navigation on the same driver silently skip both, so a tab that captured
        // a snapshot once kept navigating pages whose elements carry no `vi` features.  (The base
        // library's pulsar-protocol copy carries the same fix; this module is the one browser4 runs.)
        val previousIgnoreDOMFeatures = driver.ignoreDOMFeatures
        if (capture) {
            driver.ignoreDOMFeatures = true
        }
        try {
            return browseAndCreateResponse(navigateTask, driver, capture)
        } finally {
            driver.ignoreDOMFeatures = previousIgnoreDOMFeatures
        }
    }

    @Throws(NavigateTaskCancellationException::class, WebDriverCancellationException::class)
    private suspend fun browseAndCreateResponse(
        navigateTask: NavigateTask,
        driver: AbstractWebDriver,
        capture: Boolean,
    ): Response {
        val fetchTask = navigateTask.fetchTask
        checkState(navigateTask.fetchTask, driver)

        val browserSettings = driver.browser.settings
        val interactResult = if (capture) {
            captureLivePage(navigateTask, driver, browserSettings)
        } else {
            navigateAndInteract(navigateTask, driver, browserSettings)
        }

        // TODO: separate status code of pulsar system and the status code from browser
        val httpCode = driver.mainResponseStatus
        val finalProtocolStatus =
            if (httpCode < 0 || interactResult.protocolStatus.minorCode >= ProtocolStatusCodes.INCOMPATIBLE_CODE_START) {
                // Browser4 status
                interactResult.protocolStatus
            } else {
                // HTTP status
                ProtocolStatusTranslator.translateHttpCode(httpCode)
            }

        navigateTask.pageDatum.apply {
            protocolStatus = finalProtocolStatus
            activeDOMStatTrace = interactResult.activeDOMMessage?.trace
            activeDOMUrls = interactResult.activeDOMMessage?.urls
            activeDomMetadata = interactResult.activeDOMMessage?.metadata
        }

        // Per-fetch snapshot guard: read the document origin and its content in
        // ONE CDP evaluation, so the content recorded and stored below is the
        // content of the document this navigation produced.  Verifying the tab
        // origin and reading the page source in two separate evaluations leaves
        // a window in which a concurrent fetch on a shared tab can advance the
        // document — the fetch would silently record and store another page's
        // title and content under this URL.  A snapshot whose origin is an
        // earlier fetch's document fails the fetch loudly (driver retired +
        // crawl retry) instead of recording or storing anything.  In capture
        // mode the tab may legitimately show a document navigated to outside
        // this call — there, and whenever the snapshot cannot be produced, the
        // page source is read as before, without an origin check.
        var content: String? = null
        if (!capture) {
            content = captureNavigationSnapshot(navigateTask, driver, finalProtocolStatus)
        }
        if (content == null) {
            content = driver.pageSource()
        }
        // Note: originalContentLength is already set before willComputeFeature event, (if not removed by someone)
        navigateTask.originalContentLength = content?.length ?: 0
        navigateTask.pageSource = preprocessPageContent(content)

        responseHandler.onWillCreateResponse(fetchTask, driver)
        return createResponse(navigateTask).also {
            responseHandler.onResponseCreated(fetchTask, driver, it)
        }
    }

    /**
     * Capture the document this fetch produced — origin and content together —
     * and return its serialized HTML only when the snapshot's origin is the
     * document this navigation produced, or an unambiguous redirect of it.
     * A local-file fetch is recognised through the driver's own `file://`
     * translation of the requested path (see [UrlDocumentMatcher.referToSameLocalFile]).
     *
     * Content crossing (page N recorded with page M's title/contentLength)
     * happens when a fetch captures the document of an earlier fetch that is
     * still showing in a shared tab.  Reading the origin and the content in a
     * single CDP evaluation closes the window between a separate origin check
     * and a separate content read, so the returned HTML can never belong to a
     * document that replaced this navigation's document in between.
     *
     * Returns null — and the caller falls back to the driver's own page
     * source, exactly as before this guard existed — in every ambiguous
     * direction: non-successful fetches (their errors are handled downstream),
     * non-navigable targets, unreadable snapshots, and blank or non-navigable
     * origins.  The one loud direction: when the snapshot shows a different
     * HTTP(S) document and no main-document request was issued for this
     * navigation, the document belongs to an earlier fetch and recording it
     * would silently attribute its title and content to this URL — a
     * [TabOriginMismatchException] (a [WebDriverException]) is thrown instead
     * (driver retired + crawl retry, promptly, see
     * [TAB_ORIGIN_MISMATCH_RETRY_DELAY]), so no metadata is recorded and
     * nothing is written to the store under the wrong URL.
     */
    @Throws(WebDriverException::class)
    private suspend fun captureNavigationSnapshot(
        navigateTask: NavigateTask,
        driver: WebDriver,
        protocolStatus: ProtocolStatus,
    ): String? {
        // Non-successful fetches carry their own error handling downstream; the
        // snapshot guard only matters when a fetch that looks successful would
        // otherwise capture foreign content.
        if (!protocolStatus.isSuccess) return null
        val taskUrl = navigateTask.url ?: return null
        if (!isNavigablePageUrl(taskUrl)) return null

        // The snapshot pairs document.URL with the serialized content read in
        // the same evaluation, so both always describe the same document.
        val snapshot = runCatching { atomicPageSnapshot(driver) }.getOrNull()
            ?: return null

        val committedUrl = snapshot.origin.trim()
        if (committedUrl.isEmpty() || committedUrl == "null") return null
        if (urlsReferToSameDocument(committedUrl, taskUrl)) return snapshot.html
        // A local-file fetch is served by the driver's own translation to the
        // file:// URL of the requested path, so the committed document matches
        // it as a URL only through that translation: no redirect, no
        // main-document request.  Accept the snapshot when the committed
        // document is exactly the file this fetch encoded.
        if (urlsReferToSameLocalFile(committedUrl, taskUrl)) {
            logger.debug(
                "Snapshot origin verified: shows '{}' for local-file fetch '{}' — the " +
                    "driver's own file:// translation of the requested path",
                committedUrl, taskUrl
            )
            return snapshot.html
        }
        if (!isNavigablePageUrl(committedUrl)) {
            // The snapshot shows a non-navigable document (e.g. about:blank on a
            // fresh driver).  Its content is empty or an error page, never
            // another crawl's content — fail open; zero-length handling applies
            // downstream.
            return null
        }

        // The snapshot shows a different HTTP(S) document than the requested
        // URL.  Distinguish a redirect committed by this navigation from a tab
        // that still shows an earlier fetch's document by the commit records on
        // the navigation entry this fetch created via driver.navigate(): a real
        // commit (redirect included) fires a main-document request
        // (`Network.requestWillBeSent`) and/or a main-frame commit
        // (`Page.frameNavigated`), and the entry's typed URL is this fetch's URL.
        // A driver retired by an earlier fetch and reused keeps its old entry —
        // its typed URL is the earlier fetch's URL, so it can never be mistaken
        // for this fetch's redirect.
        val entry = driver.navigateEntry
        if (entry.userTypedUrl.isBlank() ||
            !urlsReferToSameDocument(entry.userTypedUrl, taskUrl)
        ) {
            val stale = if (entry.userTypedUrl.isBlank()) {
                "the driver recorded no navigation for it"
            } else {
                "the driver's recorded navigation is '" + entry.userTypedUrl.take(200) +
                    "', not this fetch's URL"
            }
            // Recording the snapshot would silently attribute another
            // document's title and content to this URL; fail loudly instead.
            val message = "Tab origin mismatch: refusing to capture '" +
                committedUrl.take(200) + "' for fetch '" + taskUrl.take(200) +
                "' — the snapshot shows an earlier fetch's document and " + stale
            logger.warn(message)
            throw TabOriginMismatchException(message, driver = driver)
        }
        // Either record is proof that a document committed for this navigation:
        // Chromium reports both, while a non-Chromium CDP engine (moli) reports
        // only `Page.frameNavigated` — its `Network.requestWillBeSent` payload is
        // missing a schema-required field and is dropped before it can reach the
        // entry. Requiring the network record alone refused every redirect such an
        // engine committed, one retry per refusal.
        if (isSnapshotOriginVerified(
                taskUrl, committedUrl, entry.mainRequestId.isNotBlank(), entry.mainFrameReceived
            )
        ) {
            logger.debug(
                "Snapshot origin verified: shows '{}' for fetch '{}' — a main-document " +
                "request or a main-frame commit was recorded for this navigation " +
                "(redirect or committed error page)",
                committedUrl, taskUrl
            )
            return snapshot.html
        }

        // This fetch's navigation entry exists but neither a main-document request
        // nor a main-frame commit was recorded for it, and the snapshot shows
        // another HTTP(S) document — it belongs to an earlier fetch.  Recording its
        // content would silently attribute that document's title and content to
        // this URL; fail loudly instead.
        val message = "Tab origin mismatch: refusing to capture '" +
            committedUrl.take(200) + "' for fetch '" + taskUrl.take(200) +
            "' — the snapshot still shows an earlier fetch's document and no " +
            "main-document request or main-frame commit was recorded for this navigation"
        logger.warn(message)
        throw TabOriginMismatchException(message, driver = driver)
    }

    /** A single document's origin URL and serialized content, read in one evaluation. */
    private data class PageSnapshot(val origin: String, val html: String)

    /**
     * Read document.URL and the serialized document in a single CDP
     * evaluation.  Both values come from the same execution context at the
     * same instant, so the pair always describes one document — never the URL
     * of one fetch's document and the content of another's.  The content is
     * serialized exactly as [pageSource] does (annotated HTML via
     * `__pulsar_utils__`, plain outerHTML when the utils are not injected).
     */
    private suspend fun atomicPageSnapshot(driver: WebDriver): PageSnapshot {
        // The marker is escaped in the JS source (raw control characters are
        // not allowed in JS string literals) and unescaped in the result.
        val jsMarker = "\u0001"
        val marker = ""
        val js = "document.URL + '$jsMarker' + (" +
            "window.__pulsar_utils__ && window.__pulsar_utils__.getAnnotatedHTML ? " +
            "window.__pulsar_utils__.getAnnotatedHTML() : " +
            "(document.documentElement ? document.documentElement.outerHTML : ''))"
        val raw = driver.evaluate(js)
        if (raw == null) return PageSnapshot("", "")
        val parts = raw.toString().split(marker, limit = 2)
        return PageSnapshot(parts[0], parts.getOrElse(1) { "" })
    }

    /** Whether [url] is a plain navigable page URL the origin guard applies to. */
    private fun isNavigablePageUrl(url: String): Boolean {
        return url.startsWith("http://") || url.startsWith("https://") || url.startsWith("file://")
    }

    /**
     * Compare two URLs as referring to the same document (query included).
     *
     * @see UrlDocumentMatcher.referToSameDocument
     */
    private fun urlsReferToSameDocument(a: String, b: String): Boolean =
        UrlDocumentMatcher.referToSameDocument(a, b)

    /**
     * Whether the committed document is the local file a local-file fetch asked
     * for, served by the driver's own `file://` translation of the URL.
     *
     * @see UrlDocumentMatcher.referToSameLocalFile
     */
    private fun urlsReferToSameLocalFile(committedUrl: String, taskUrl: String): Boolean =
        UrlDocumentMatcher.referToSameLocalFile(committedUrl, taskUrl)

    @Throws(NavigateTaskCancellationException::class, WebDriverException::class)
    private suspend fun navigateAndInteract(
        task: NavigateTask,
        driver: WebDriver,
        settings: BrowserSettings,
    ): InteractResult {
        val fetchTask = task.fetchTask
        checkState(fetchTask, driver)

        val page = task.page

        logBeforeNavigate(fetchTask, settings)

        meterNavigates.mark()
        numDeferredNavigates.mark()

        tracer?.trace("{}. Navigating | {}", page.id, task.url)

        checkState(fetchTask, driver)

        // The rule this whole pipeline is built on: **normalize for the key, href for the address.**
        // `FetchTask.url` is the normalized identity (what the page store and the page cache are keyed
        // by); `FetchTask.href` is the url the document carried, unmodified.  The address wins, because
        // normalization has thrown its fragment away — and a fragment is a legitimate part of a
        // request (`…#section`, an SPA route) — and a tracking query or a trailing argument list may be
        // gone with it.  A caller that has no href still navigates by the normalized url, which is what
        // `page.href ?: page.url` does everywhere else.
        require(task.url == page.url)
        val userTypedUrl = fetchTask.href ?: fetchTask.url
        // `userTypedUrl` is the address; `pageUrl` (the normalized url) is the identity the WebPage is
        // filed under — see the pair `NavigateEntry` documents.
        val navigateEntry = NavigateEntry(userTypedUrl, page.id, task.url, pageReferrer = page.referrer)

        emit1(EmulateEvents.willNavigate, page, driver)

        checkState(fetchTask, driver)
        try {
            driver.navigate(navigateEntry)
        } finally {
            emit1(EmulateEvents.navigated, page, driver)
        }

        require(driver is AbstractWebDriver)

        val interactTask = InteractTask(task, settings, driver)

        val result = try {
            emit1(EmulateEvents.willInteract, page, driver)

            interact(interactTask)
        } finally {
            emit1(EmulateEvents.didInteract, page, driver)
        }

        return result
    }

    @Throws(NavigateTaskCancellationException::class, WebDriverException::class)
    private suspend fun captureLivePage(
        task: NavigateTask,
        driver: WebDriver,
        settings: BrowserSettings,
    ): InteractResult {
        val fetchTask = task.fetchTask

        checkState(fetchTask, task.driver)

        val result = InteractResult(ProtocolStatus.STATUS_SUCCESS, null)
        val page = task.page
        require(driver is AbstractWebDriver)

        // The helpers below dereference the Browser4 runtime (__pulsar_utils__),
        // which a driver registers on its tab during navigation.  A tab opened
        // by tab-new and bound to this session afterwards never went through
        // that registration, so the runtime can be missing here.  Re-inject it
        // on demand (bounded); when that is not possible, degrade gracefully
        // instead of letting a ReferenceError break capture for the whole
        // session (until the session is closed, as reported on tab-new).
        val hasPulsarUtils = result.state.isContinue && ensurePulsarUtils(driver, page)

        // Store capture meta links on the JS side so serializeAnnotatedHTML()
        // can inject them into <head> during pageSource() serialization later.
        // This avoids DOM mutation — the <link> elements appear only in the
        // serialized output, not in the live page.
        if (hasPulsarUtils) {
            updateCaptureMetaLinks(page, driver)
        }

        // Fast content-length estimation using native outerHTML.
        // Returns only an integer, avoiding the overhead of transferring
        // the full HTML string over the wire for a simple length check.
        task.originalContentLength = if (hasPulsarUtils) getOriginalContentLength(driver) else 0

        // Compute document features so that the serializer can emit the vi
        // (visual-information) attributes into the captured HTML; the live DOM is not
        // modified.  These attributes contain bounding-box data
        // ("x y w h") and are required by downstream consumers such as
        // html_snapshot_capture (computeInteractiveWeights) and html_snapshot_inspect
        // (PowerCSS :expr() selectors).
        if (hasPulsarUtils) {
            val interactTask = InteractTask(task, settings, driver)
            runCatching { computeDocumentFeatures(interactTask, result) }
                .onFailure { logger.warn("Failed to compute document features during capture: {}", it.message) }
        }

        return result
    }

    @Throws(NavigateTaskCancellationException::class, WebDriverCancellationException::class)
    protected open suspend fun interact(task: InteractTask): InteractResult {
        val fetchTask = task.navigateTask.fetchTask
        checkState(fetchTask, task.driver)

        val result = InteractResult(ProtocolStatus.STATUS_SUCCESS, null)
        val page = task.page
        val driver = task.driver
        require(driver is AbstractWebDriver)

        tracer?.trace("InteractSettings: {}", task.interactSettings)

        emit1(EmulateEvents.willCheckDocumentState, page, driver)

        val hasScript = waitForJavascriptInjected(task, result)
        if (hasScript) {
            // Wait until the document is actually ready, or timeout.
            // wait for document be fully loaded, in another word, the DOM becomes settle
            waitForDocumentSettle(task, result)
        }

        if (result.protocolStatus.isSuccess) {
            task.driver.navigateEntry.documentReadyTime = Instant.now()
            emit1(EmulateEvents.documentFullyLoaded, page, driver)
        }

        if (result.state.isContinue) {
            emit1(EmulateEvents.willScroll, page, driver)

            if (hasScript) {
                scrollOnPage(task, result)
            }

            emit1(EmulateEvents.didScroll, page, driver)
        }

        // Opt-in post-load waits.  `waitAfterLoad` gives a page that renders a final
        // content burst time to finish; `requireNotBlank` then polls the same selector the
        // parser validates later, so a late-rendered block (e.g. a review section) can be
        // captured instead of invalidating and refetching the whole page.
        if (result.state.isContinue && hasScript) {
            // Opt-in interaction: click a reveal control once, then wait for the content it
            // exposes.  A reveal control is what reaches content that scrolling alone never
            // shows (e.g. an "expand reviews" button).
            val clickSelector = task.page.options.clickBeforeCapture.trim()
            if (clickSelector.isNotEmpty()) {
                clickBeforeCapture(task, clickSelector)
            }

            val waitAfterLoad = task.page.options.waitAfterLoad
            if (waitAfterLoad.toMillis() > 0) {
                delay(waitAfterLoad.toMillis().milliseconds)
            }

            val requiredElements = task.page.options.requireNotBlank
                .split(',')
                .map { it.trim() }
                .filter { it.isNotEmpty() }
            if (requiredElements.isNotEmpty()) {
                waitForElementUntilNonBlank(task, requiredElements)
            }
        }

        // `hasScript` is only a snapshot of the wait above.  The on-demand re-injection
        // below can make the runtime available afterwards, and the feature computation
        // has to follow the runtime's *current* availability instead: a cold-launched
        // Chrome (the injection window is 10 s) or a tab whose document committed
        // before the runtime was registered would otherwise record no DOM features at
        // all — an empty `activeDOMStatTrace`, which the `-requireImages` /
        // `-requireAnchors` checks and CaptureIgnoreDomFeaturesE2ETest read.
        var runtimeAvailable = hasScript

        if (result.state.isContinue) {
            // Store capture meta links on the JS side so serializeAnnotatedHTML()
            // can inject them into <head> during pageSource() serialization later.
            // This avoids DOM mutation — the <link> elements appear only in the
            // serialized output, not in the live page.
            //
            // __pulsar_utils__ can still be missing here even after
            // waitForJavascriptInjected timed out — a tab-new target whose
            // document committed before the runtime was registered never gets
            // re-injected (no frame-navigated event follows).  Re-inject on
            // demand (bounded) instead of throwing a ReferenceError that
            // breaks capture for the whole session.
            runtimeAvailable = ensurePulsarUtils(driver, page)
            if (runtimeAvailable) {
                updateCaptureMetaLinks(page, driver)
            }

            emit1(EmulateEvents.documentSteady, page, driver)
        }

        // Fast content-length estimation using native outerHTML.
        // Returns only an integer, avoiding the overhead of transferring
        // the full HTML string over the wire for a simple length check.
        task.navigateTask.originalContentLength = runCatching { getOriginalContentLength(driver) }.getOrDefault(0)
        if (result.state.isContinue) {
            emit1(EmulateEvents.willComputeFeature, page, driver)

            if (runtimeAvailable && !driver.ignoreDOMFeatures) {
                computeDocumentFeatures(task, result)
            }

            emit1(EmulateEvents.featureComputed, page, driver)
        }

        return result
    }

    /**
     * Wait until the document is actually ready, or timeout.
     * */
    @Throws(NavigateTaskCancellationException::class)
    protected open suspend fun waitForDocumentSettle(interactTask: InteractTask, result: InteractResult) {
        val page = interactTask.page
        val driver = interactTask.driver
        require(driver is AbstractWebDriver)

        when (interactTask.interactSettings.domSettlePolicy) {
            DomSettlePolicy.FIELDS_SETTLE -> waitForDocumentSettle1(interactTask, result)
            else -> waitForNetworkIdle(interactTask, result)
        }
    }

    /**
     * Wait until javascript is injected, or timeout.
     * The javascript can be failed to be injected, for example, the resource is an Excel, PDF, etc.
     * */
    protected open suspend fun waitForJavascriptInjected(interactTask: InteractTask, result: InteractResult): Boolean {
        val page = interactTask.page
        val driver = interactTask.driver

        var n = MAX_JAVASCRIPT_INJECTION_RETRIES
        while (n-- > 0 && !isScriptInjected(driver)) {
            delay(JAVASCRIPT_INJECTION_POLL_MS.milliseconds)
            checkState(driver)
            if (n < MAX_JAVASCRIPT_INJECTION_RETRIES / 2) {
                // TODO: Health checks should reside in the driver layer and be managed through a unified strategy
                driver.healthy()
            }
        }

        if (n <= 0) {
            logger.warn("JavaScript is not injected | {}", page.href ?: page.url)
        }

        return n > 0
    }

    /**
     * Check if the script is injected.
     * */
    protected suspend fun isScriptInjected(driver: WebDriver): Boolean {
        // Ensure __pulsar_utils__ is defined. For some type of pages, the script can not be injected.
        val utils = driver.evaluate("typeof($PULSAR_UTILS_FUNCTION)")
        return utils == "function"
    }

    /**
     * Ensure the Browser4 dual-world runtime (__pulsar_utils__) is available on
     * the page of [driver] before capture helpers dereference it.
     *
     * The runtime is registered by the driver that navigated the tab.  When the
     * session's driver was bound to an already-loaded tab afterwards — a tab
     * opened by tab-new and switched to, a driver swap, ... — the runtime can
     * be missing: evaluations then fall back to the main world, where
     * __pulsar_utils__ never exists, and every helper that dereferences it
     * (updateCaptureMetaLinks, getOriginalContentLength, computeDocumentFeatures)
     * throws a ReferenceError that breaks capture until the session is closed.
     *
     * This guard performs a bounded driver-side re-injection
     * (see [Browser4WebDriver.ensurePulsarUtilsInjected]) when the runtime is
     * absent.  When re-injection is not possible — the driver is not a
     * [Browser4WebDriver], or the page refuses isolated worlds (non-HTML
     * resource, internal page) — it reports the problem once and callers must
     * skip the runtime-dependent helpers instead of dereferencing the missing
     * runtime.
     *
     * @return true when __pulsar_utils__ is available for capture afterwards.
     */
    protected open suspend fun ensurePulsarUtils(driver: WebDriver, page: WebPage): Boolean {
        // typeof() reports "undefined" instead of throwing when the runtime is
        // missing, so the probe itself never raises.
        val present = runCatching { isScriptInjected(driver) }.getOrDefault(false)
        if (present) {
            return true
        }

        val recovered = (driver as? Browser4WebDriver)?.let {
            runCatching { it.ensurePulsarUtilsInjected() }.getOrDefault(false)
        } ?: false

        if (!recovered) {
            val reason = if (driver is Browser4WebDriver) {
                "re-injection failed"
            } else {
                "the driver does not support re-injection"
            }
            logger.warn(
                "The Browser4 runtime (__pulsar_utils__) is not available on this page ($reason); " +
                    "capture continues without the runtime-dependent helpers. url={}",
                page.href ?: page.url
            )
        }

        return recovered
    }

    /**
     * Wait until the document is actually ready, or timeout.
     * */
    @Throws(NavigateTaskCancellationException::class)
    protected open suspend fun waitForDocumentSettle1(interactTask: InteractTask, result: InteractResult) {
        val driver = interactTask.driver
        require(driver is AbstractWebDriver)

        var status = ProtocolStatus.STATUS_SUCCESS
        val scriptTimeout = interactTask.interactSettings.scriptTimeout
        val fetchTask = interactTask.navigateTask.fetchTask
        val scrollCount = interactTask.interactSettings.autoScrollCount

        val initialScroll = if (scrollCount > 0) INITIAL_SCROLL_WHEN_SCROLL_ENABLED else 0
        val delayMillis = DOCUMENT_SETTLE_POLL_MS
        val maxRound = (scriptTimeout.toMillis() / delayMillis)
            .toInt().coerceAtMost(MAX_DOCUMENT_SETTLE_ROUNDS)

        // TODO: wait for expected data, ni, na, nn, nst, etc; required element
        val expression = String.format("$PULSAR_UTILS_FUNCTION.waitForReady(%d)", initialScroll)
        var i = 0
        var message: Any? = null
        try {
            var msg: Any? = null
            while ((msg == null || msg == false) && i++ < maxRound && isActive && !fetchTask.isCanceled) {
                msg = try {
                    evaluate(interactTask, expression)
                } catch (e: RuntimeException) {
                    logger.debug("Failed to evaluate '{}' at attempt {}: {}", expression, i, e.message)
                    null
                }

                if (msg == null || msg == false) {
                    delay(delayMillis.milliseconds)
                }
            }
            message = msg
        } finally {
            if (message == null) {
                if (!fetchTask.isCanceled && !driver.isQuit && isActive) {
                    logger.warn(
                        "Timeout to wait for document ready after ${i.dec()} round, retry is supposed | {}",
                        interactTask.url
                    )
                    status = ProtocolStatus.retry(RetryScope.PRIVACY, "Timeout to wait for document ready")
                    result.state = FlowState.BREAK
                }
            } else if (message == "timeout") {
                // this will never happen since 1.10.0
                logger.debug("Hit max round $maxRound to wait for document | {}", interactTask.url)
            } else if (message is String && message.contains("chrome-error://")) {
                val browserError = responseHandler.createBrowserErrorResponse(message)
                status = browserError.status
                result.activeDOMMessage = browserError.activeDOMMessage
                result.state = FlowState.BREAK
            } else {
                if (tracer != null) {
                    val page = interactTask.page
                    val truncatedMessage = message.toString().substringBefore("urls")
                    tracer.trace("{}. DOM is ready after {} evaluation | {}", page.id, i, truncatedMessage)
                }
            }
        }

        result.protocolStatus = status
    }

    suspend fun waitForNetworkIdle(interactTask: InteractTask, result: InteractResult) {
        val driver = interactTask.driver
        require(driver is PulsarWebDriver)

        val pollMillis = NETWORK_IDLE_POLL_MS
        val maxRound = NETWORK_IDLE_TOTAL_MS / pollMillis
        var i = 0
        while (i++ < maxRound && isActive && !interactTask.navigateTask.fetchTask.isCanceled) {
            if (driver.isNetworkIdle) {
                break
            }
            delay(pollMillis.milliseconds)
        }

        if (!isActive || interactTask.navigateTask.fetchTask.isCanceled) {
            result.protocolStatus = ProtocolStatus.retry(RetryScope.PRIVACY, "Task canceled during network idle wait")
            result.state = FlowState.BREAK
            return
        }

        result.protocolStatus = ProtocolStatus.STATUS_SUCCESS
    }

    /**
     * Scroll on page to ensure all the content is loaded, including lazy content.
     * */
    open suspend fun scrollOnPage(interactTask: InteractTask, result: InteractResult) {
        val interactSettings = interactTask.interactSettings
        if (interactSettings.autoScrollCount > 0) {
            val positions = interactTask.interactSettings.buildScrollPositions()
            // some website shows lazy content only when the page is in the front.
            val driver = interactTask.driver
            val bringToFront = interactTask.interactSettings.bringToFront
            if (bringToFront) {
                driver.bringToFront()
            }
            val scrollInterval = interactSettings.scrollInterval.toMillis()
            // evaluate(interactTask, positions, scrollInterval, bringToFront = bringToFront)
            for (position in positions) {
                checkState(interactTask.navigateTask.fetchTask, driver)
                driver.scrollToMiddle(position)
                delay(scrollInterval.milliseconds)
            }
        }
    }

    /**
     * Fast content-length estimation using native outerHTML.
     * Returns only a number (not the full HTML), avoiding the wire-transfer
     * overhead of a full annotated-HTML serialization round-trip.
     * Speed takes priority over accuracy.
     */
    private suspend fun getOriginalContentLength(driver: WebDriver): Int {
        val expression = "__pulsar_utils__.getOriginalContentLength()"
        return (driver.evaluate(expression) as? Number)?.toInt() ?: 0
    }

    /**
     * Store capture meta links on the JS side so that serializeAnnotatedHTML()
     * can inject them as <link> elements into <head> during serialization.
     * This avoids DOM mutation — the links appear only in the serialized output.
     */
    private suspend fun updateCaptureMetaLinks(page: WebPage, driver: WebDriver) {
        val urls = mapOf(AppConstants.PULSAR_DOCUMENT_NORMALIZED_URI to page.url)
        val linksJson = pulsarObjectMapper().writeValueAsString(urls)
        driver.evaluate("__pulsar_utils__._captureMetaLinks = $linksJson")
    }

    @Deprecated(
        message = "Use updateCaptureMetaLinks instead (no DOM mutation)",
        replaceWith = ReplaceWith("updateCaptureMetaLinks(page, driver)")
    )
    private suspend fun updateMetaInfos(page: WebPage, driver: WebDriver) {
        updateCaptureMetaLinks(page, driver)
    }

    /**
     * Pages whose reveal control has already been clicked. Keyed by page identity so a retried
     * interact() on the same page does not click twice (a second click would collapse the very
     * block the first one revealed), while a genuinely new fetch gets a new page and clicks again.
     */
    private val clickedCaptureTargets = java.util.WeakHashMap<WebPage, MutableSet<String>>()

    /**
     * Clicks a reveal control once before capture.
     *
     * The click goes through [WebDriver.click], so it is a trusted CDP input: the target is
     * scrolled into view, and a missing or occluded target fails loudly instead of being
     * silently skipped. A click that navigates to a different path is refused - capturing that
     * page would return an unrelated document.
     */
    private suspend fun clickBeforeCapture(interactTask: InteractTask, selector: String) {
        val page = interactTask.page
        val firstClick = synchronized(clickedCaptureTargets) {
            clickedCaptureTargets.getOrPut(page) { mutableSetOf() }.add(selector)
        }
        if (!firstClick) {
            return
        }

        val before = interactTask.url
        interactTask.driver.click(selector, 1)

        val after = evaluate(interactTask, "location.href", false)?.toString() ?: return
        if (pathOf(after) != pathOf(before)) {
            throw IllegalStateException(
                "clickBeforeCapture('$selector') navigated to $after (was $before); " +
                    "refusing to capture an unrelated page"
            )
        }
    }

    private fun pathOf(url: String): String = url.substringBefore('?').substringBefore('#')

    /**
     * Polls until every required selector resolves to an element whose text is non-blank.
     *
     * The wait is bounded by the smaller of [InteractSettings.pageLoadTimeout] and
     * [InteractSettings.scriptTimeout], so an element that never renders cannot stall a
     * bulk crawl forever. Selectors are JSON-quoted before being embedded in the evaluated
     * expression, so a quote in a selector cannot break the script.
     */
    protected open suspend fun waitForElementUntilNonBlank(
        interactTask: InteractTask, requiredElements: List<String>,
    ) {
        if (requiredElements.isEmpty()) {
            return
        }

        val settings = interactTask.interactSettings
        val pollMillis = settings.scrollInterval.toMillis().coerceIn(200L, 2_000L)
        val budgetMillis = minOf(settings.pageLoadTimeout.toMillis(), settings.scriptTimeout.toMillis())
        val deadline = System.currentTimeMillis() + budgetMillis.coerceAtLeast(pollMillis)

        val expressions = requiredElements.map { selector ->
            val quoted = pulsarObjectMapper().writeValueAsString(selector)
            "(function(){var el=document.querySelector($quoted);" +
                "return !!el && ((el.innerText||el.textContent||'')+'').trim().length>0;})()"
        }

        var ready = false
        var round = 0
        while (!ready && System.currentTimeMillis() < deadline && isActive &&
            !interactTask.navigateTask.fetchTask.isCanceled
        ) {
            round++
            counterJsWaits.inc()
            ready = expressions.all { expression -> true == evaluate(interactTask, expression, false) }
            if (!ready) {
                delay(pollMillis.milliseconds)
            }
        }

        if (!ready) {
            logger.warn(
                "Timeout after {} round(s) waiting for required element(s) to be non-blank: {} | {}",
                round, requiredElements.joinToString(","), interactTask.url
            )
        } else if (round > 1) {
            logger.debug("Required element(s) non-blank after {} round(s) | {}", round, interactTask.url)
        }
    }

    protected open suspend fun computeDocumentFeatures(interactTask: InteractTask, result: InteractResult) {
        val expression = "$PULSAR_UTILS_FUNCTION.compute()"
        val message = evaluate(interactTask, expression)

        if (message is String) {
            result.activeDOMMessage = pulsarObjectMapper().readValue<ActiveDOMMessage>(message)
            if (taskLogger.isDebugEnabled) {
                val page = interactTask.navigateTask.fetchTask.page
                taskLogger.debug("{}. {} | {}", page.id, result.activeDOMMessage?.trace, interactTask.url)
            }
        }
    }

    companion object {
        private const val MAX_JAVASCRIPT_INJECTION_RETRIES = 10
        private const val JAVASCRIPT_INJECTION_POLL_MS = 1000L
        private const val MAX_DOCUMENT_SETTLE_ROUNDS = 60
        private const val DOCUMENT_SETTLE_POLL_MS = 1000L
        private const val NETWORK_IDLE_POLL_MS = 200L
        private const val NETWORK_IDLE_TOTAL_MS = 60_000L
        private const val PULSAR_UTILS_FUNCTION = "__pulsar_utils__"
        private const val INITIAL_SCROLL_WHEN_SCROLL_ENABLED = 5
    }
}

/**
 * Whether a snapshot whose document URL differs from the requested URL may still be
 * recorded as that fetch's document.
 *
 * The two commit records come from different CDP domains and a CDP implementation may
 * report only one of them: [mainRequestReceived] is `Network.requestWillBeSent` for the
 * main document (Chromium always sends it, while an engine whose payload omits a
 * schema-required field has the event dropped before it can reach the entry) and
 * [mainFrameReceived] is `Page.frameNavigated` for the main frame (moli reports this
 * one). Either record rules out the failure this guard exists for — "the tab still shows
 * an earlier fetch's document" — so both are accepted. A page that only differs in its
 * query string is accepted regardless: it is the same document under a variant or
 * tracking redirect.
 */
internal fun isSnapshotOriginVerified(
    taskUrl: String,
    committedUrl: String,
    mainRequestReceived: Boolean,
    mainFrameReceived: Boolean,
): Boolean = mainRequestReceived || mainFrameReceived ||
    UrlDocumentMatcher.referToSamePageIgnoringQuery(committedUrl, taskUrl)
