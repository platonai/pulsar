package ai.platon.pulsar.skeleton.workflow.common

/**
 * Reports that a page is waiting for a free engine slot instead of being stuck.
 *
 * A channel-scoped engine can serialise pages inside the fetch layer (moli serves
 * one page at a time).  That wait begins **after** the load pipeline has already
 * marked the task as started, so a healthy queued page looks exactly like a hung
 * one and would be reaped by the swarm stale-task timeout.  The fetch layer looks
 * this listener up on the page and calls it while the page is queued; the producer
 * (for example a scrape task) refreshes its own activity timestamp.
 *
 * Deliberately a concrete class, not a SAM interface: `WebPage.putBean` keys beans
 * by `bean.javaClass.name`, so a lambda would be stored under a synthetic class
 * name and could not be found by `getBeanOrNull(FetchWaitListener::class.java)`.
 */
class FetchWaitListener(private val callback: (elapsedMillis: Long) -> Unit) {

    /**
     * Invoked periodically while the page waits for an engine slot.
     *
     * @param elapsedMillis how long the page has been waiting so far
     */
    fun onWaiting(elapsedMillis: Long) = callback(elapsedMillis)
}
