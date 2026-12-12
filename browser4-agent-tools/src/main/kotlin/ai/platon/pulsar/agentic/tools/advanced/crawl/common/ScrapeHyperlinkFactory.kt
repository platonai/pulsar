package ai.platon.pulsar.agentic.tools.advanced.crawl.common

import ai.platon.pulsar.agentic.AgenticSession
import ai.platon.pulsar.agentic.GenericAgenticSession
import ai.platon.pulsar.agentic.tools.advanced.crawl.ScrapeRequest
import ai.platon.pulsar.agentic.tools.advanced.crawl.touch
import ai.platon.pulsar.skeleton.workflow.common.FetchWaitListener

/**
 * Creates [ScrapeHyperlink] instances with the shared logic for X-SQL vs degenerate
 * hyperlink selection and onLoaded event registration.
 *
 * Shared by the crawl backend (`ScrapeService`) and the swarm backend
 * (`browser4-swarm` plugin) to eliminate duplication.
 */
object ScrapeHyperlinkFactory {

    /**
     * Create a [ScrapeHyperlink] for the given request and session.
     *
     * @param request The scrape request containing the SQL/X-SQL.
     * @param session The agentic session (must be a [GenericAgenticSession]).
     * @param onLoaded Callback invoked when the hyperlink's page is loaded.
     *        Receives the hyperlink's UUID and response for caching/indexing.
     * @return The created hyperlink, ready for submission.
     */
    fun create(
        request: ScrapeRequest,
        session: AgenticSession,
        onLoaded: (ScrapeHyperlink) -> Unit = {},
    ): ScrapeHyperlink {
        require(session is GenericAgenticSession) {
            "Session must be a GenericAgenticSession, but was ${session::class.simpleName} (uuid=${session.uuid})"
        }

        val sql = request.sql
        val link = if (ScrapeAPIUtils.isScrapeUDF(sql)) {
            val xSQL = ScrapeAPIUtils.normalize(sql)
            XSQLHyperlink(request, xSQL, session)
        } else {
            DegenerateXSQLScrapeHyperlink(request, session)
        }

        link.eventHandlers.crawlEventHandlers.onLoaded.addLast { _, _ ->
            onLoaded(link)
            null
        }

        // A channel-scoped engine can serialise pages inside the fetch layer (moli serves
        // one page at a time). That wait starts after `onWillLoad` has already stamped the
        // task as started, so a queued page would look stuck and be reaped by the swarm
        // stale-task timeout. Hand the fetcher a heartbeat it can call while waiting.
        link.eventHandlers.loadEventHandlers.onWillFetch.addLast { page ->
            page.putBean(FetchWaitListener { link.response.touch() })
            null
        }

        return link
    }
}
