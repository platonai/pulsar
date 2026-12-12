package ai.platon.pulsar.agentic.tools.advanced.crawl.common

import ai.platon.pulsar.agentic.context.sql.AbstractBrowser4SQLContext
import ai.platon.pulsar.agentic.tools.advanced.crawl.ScrapeRequest
import ai.platon.pulsar.agentic.tools.advanced.crawl.ScrapeResponse
import ai.platon.pulsar.common.AppContext
import ai.platon.pulsar.common.ResourceStatus
import ai.platon.pulsar.common.brief
import ai.platon.pulsar.common.getLogger
import ai.platon.pulsar.persist.WebPage
import ai.platon.pulsar.ql.common.ResultSets
import ai.platon.pulsar.ql.h2.utils.ResultSetUtils
import ai.platon.pulsar.skeleton.event.PageEventHandlers
import ai.platon.pulsar.skeleton.session.PulsarSession
import ai.platon.pulsar.skeleton.workflow.common.url.CompletableListenableHyperlink
import org.h2.jdbc.JdbcSQLException
import java.sql.Connection
import java.sql.ResultSet
import java.time.Instant
import java.util.*
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.system.measureTimeMillis

open class ScrapeHyperlink(
    url: String,
    val uuid: String = UUID.randomUUID().toString()
) : CompletableListenableHyperlink<ScrapeResponse>(url) {
    val response = ScrapeResponse()
}

abstract class AbstractScrapeHyperlink(
    val request: ScrapeRequest,
    val sql: NormXSQL,
    val session: PulsarSession,
    uuid: String
) : ScrapeHyperlink(sql.url, uuid) {

    private val logger = getLogger(AbstractScrapeHyperlink::class)

    protected val sqlContext get() = session.context as AbstractBrowser4SQLContext
    protected val connectionPool get() = sqlContext.connectionPool
    protected val randomConnection get() = sqlContext.randomConnection
    private val isCompleted = AtomicBoolean()

    abstract override var eventHandlers: PageEventHandlers

    open fun executeQuery(): ResultSet = executeQuery(request, response)

    open fun complete(page: WebPage) {
        response.id = uuid
        val now = Instant.now()
        // A worker that finishes after the swarm reaper already declared a
        // timeout (or after the session was closed) carries real rows but kept
        // the terminal failure message: the result then looked like a failure
        // whose payload happened to be populated.  Clear that message when the
        // task actually completes successfully.
        if (response.statusCode == ResourceStatus.SC_OK &&
            STALE_TERMINAL_MESSAGE_PREFIXES.any { response.message?.startsWith(it) == true }
        ) {
            response.message = null
        }
        response.isDone = true
        response.lastModifiedTime = now
        response.finishTime = now
        if (response.startedTime == null) {
            response.startedTime = now
        }

        if (isCompleted.compareAndSet(false, true)) {
            super.complete(response)
        }

        // logger.info("Completed | {}", page.url)
    }

    companion object {
        /**
         * Message prefixes written by a *terminal transition that raced the
         * task*, not by the task itself: the swarm reaper's timeout notices and
         * the session-close abort.  [complete] clears them, because a task that
         * finishes with SC_OK contradicts them — see the swarm reaper in
         * `SwarmService.reapStaleTasks` and `abortPendingTasks`.
         */
        private val STALE_TERMINAL_MESSAGE_PREFIXES = listOf(
            "Task timed out: no progress for",
            "Task was never picked up: the swarm pipeline made no progress for",
            "Swarm session was closed",
        )
    }

    /**
     * Execute the hyperlink's own statement.
     *
     * This is the degenerate path: no page is involved, so nothing inside the statement can make
     * the engine load one. A query whose page *is* resolved by a UDF load goes through
     * [XSqlExecutor] instead, after the url inside it has been sealed read-only.
     * */
    protected open fun executeQuery(request: ScrapeRequest, response: ScrapeResponse): ResultSet {
        var rs: ResultSet = ResultSets.newSimpleResultSet()

        try {
            rs = executeQuery(sql.sql)
            // Only a statement that actually ran is a success.  The previous order
            // stamped SC_OK *before* the query, so a failure raised afterwards (the
            // result-set conversion, a broken connection) left the task looking like
            // a 200 response with no rows.  The inner executor records its own
            // 4xx/5xx for H2 rejections, which must not be overwritten here.
            if (response.statusCode < ResourceStatus.SC_BAD_REQUEST) {
                response.statusCode = ResourceStatus.SC_OK
            }
        } catch (e: JdbcSQLException) {
            response.statusCode = ResourceStatus.SC_EXPECTATION_FAILED
            // Capture the SQL error message so the CLI can display it
            // instead of the misleading "scrape session closed" default.
            response.message = e.message ?: e.toString()
            logger.warn("Failed to execute X-SQL #${response.id} | state: ${response.statusCode} | \n{}", e.brief())
        } catch (e: Throwable) {
            response.statusCode = ResourceStatus.SC_EXPECTATION_FAILED
            response.message = e.message ?: e.toString()
            logger.warn("[Unexpected] Failed to execute X-SQL #${response.id}\n{}", e.brief())
        }

        return rs
    }

    private fun executeQuery(sql: String): ResultSet {
        val connection = connectionPool.poll() ?: randomConnection
        return executeQuery(sql, connection).also { connectionPool.offer(connection) }
    }

    private fun executeQuery(sql: String, conn: Connection): ResultSet {
        var result: ResultSet? = null
        val millis = measureTimeMillis {
            conn.createStatement(ResultSet.TYPE_SCROLL_SENSITIVE, ResultSet.CONCUR_READ_ONLY)?.use { st ->
                try {
                    st.executeQuery(sql)?.use { rs ->
                        result = ResultSetUtils.copyResultSet(rs)
                    }
                } catch (e: JdbcSQLException) {
                    val message = e.toString()
                    if (message.contains("Syntax error in SQL statement")) {
                        response.statusCode = ResourceStatus.SC_BAD_REQUEST
                        response.message = "X-SQL syntax error: ${e.message}"
                        logger.warn("Syntax error in SQL statement #${response.id}>>>\n{}\n<<<", e.sql)
                    } else {
                        response.statusCode = ResourceStatus.SC_EXPECTATION_FAILED
                        response.message = e.message ?: message
                        if (AppContext.isActive) {
                            logger.warn("Failed to execute scrape task #${response.id}", e)
                        }
                    }
                }
            }
        }

        return result ?: ResultSets.newResultSet()
    }
}
