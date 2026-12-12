package ai.platon.pulsar.agentic.tools.advanced.crawl.common

import ai.platon.pulsar.agentic.tools.advanced.crawl.ScrapeRequest
import ai.platon.pulsar.common.ResourceStatus
import ai.platon.pulsar.common.urls.DegenerateUrl
import ai.platon.pulsar.common.warnUnexpected
import ai.platon.pulsar.persist.WebPage
import ai.platon.pulsar.persist.model.GoraWebPage
import ai.platon.pulsar.ql.h2.utils.ResultSetUtils
import ai.platon.pulsar.skeleton.event.PageEventHandlers
import ai.platon.pulsar.skeleton.event.impl.DefaultPageEventHandlers
import ai.platon.pulsar.skeleton.session.PulsarSession
import org.slf4j.LoggerFactory
import java.util.*

/**
 * Never go to load phase, `LoadComponent.load()` is never used for a degenerate link
 * */
open class DegenerateXSQLScrapeHyperlink(
    request: ScrapeRequest,
    session: PulsarSession,
    uuid: String = UUID.randomUUID().toString(),
) : AbstractScrapeHyperlink(request, DegenerateXSQL(uuid, sql = request.sql), session, uuid), DegenerateUrl {

    private val logger = LoggerFactory.getLogger(DegenerateXSQLScrapeHyperlink::class.java)
    override var args: String? = "-taskId $uuid ${sql.args}"
    override var eventHandlers: PageEventHandlers = createPageEventHandlers()

    override fun complete(page: WebPage) {
        try {
            require(page.isNil)
            response.pageContentBytes = 1
            response.pageStatusCode = 200
        } catch (t: Throwable) {
            logger.warn("Unexpected exception", t)
            throw t
        } finally {
            val now = java.time.Instant.now()
            if (response.startedTime == null) {
                response.startedTime = now
            }
            response.isDone = true
            super.complete(page)
        }
    }

    private fun createPageEventHandlers(): PageEventHandlers {
        return DefaultPageEventHandlers().also {
            it.crawlEventHandlers.onLoaded.addLast { url, page ->
                executeQueryAndComplete(page)
            }
        }
    }

    private fun executeQueryAndComplete(page: WebPage?) {
        try {
            val rs = executeQuery()
            response.resultSet = ResultSetUtils.getTextEntitiesFromResultSet(rs)
        } catch (t: Throwable) {
            // The query or the row conversion failed: mark the task failed before
            // completing it.  `complete()` only records isDone, so without this the
            // finally block published a successful 200 task with an empty resultSet.
            response.statusCode = ResourceStatus.SC_EXPECTATION_FAILED
            response.message = response.message ?: (t.message ?: t.toString())
            warnUnexpected(this, t, "Failed to execute query")
            throw t
        } finally {
            // Ensure resultSet is never null when isDone becomes true.
            // Without this guard, a ResultSetUtils failure above would leave
            // resultSet=null while complete() sets isDone=true, creating a
            // race where the CLI fetches an empty resultSet.
            if (response.resultSet == null) {
                response.resultSet = emptyList()
            }
            this.complete(page ?: GoraWebPage.NIL)
        }
    }
}
