package ai.platon.pulsar.agentic.tools.advanced.crawl

import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test

@DisplayName("QueryRequest.toSQL")
class QueryRequestTest {

    private fun request(args: String) = QueryRequest(
        url = "https://example.com/p",
        args = args,
        query = "select dom_first_text(dom, 'h1') as t from load_and_select('@url', ':root')",
    )

    @Test
    @DisplayName("binds the url only: the LoadOptions are a structured field, not part of the url")
    fun bindsTheUrlOnly() {
        val sql = request("-refresh -requireNotBlank '#productTitle'").toSQL()

        assertTrue(sql.contains("'https://example.com/p'"), sql)
        // `#` in a statement's url starts its fragment: the parser would drop the value and every
        // option after it, and the job would run without the gate.
        assertFalse(sql.contains("#productTitle"), sql)
        assertFalse(sql.contains("-refresh"), sql)
    }

    @Test
    @DisplayName("keeps the caller's args available for the load, '#' included")
    fun keepsTheArgsForTheLoad() {
        val args = "-cbc '#show-reviews' -requireNotBlank '#reviewText'"

        // ScrapeRequest.args is the channel the load reads them from (see XSQLHyperlink.args).
        val task = ScrapeRequest(request(args).toSQL()).also { it.args = request(args).args }

        assertTrue(task.args!!.contains("#show-reviews"), task.args)
        assertFalse(task.sql.contains("#show-reviews"), task.sql)
    }
}