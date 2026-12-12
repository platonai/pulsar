package ai.platon.pulsar.loop.impl

import ai.platon.browser4.common.B4Constants.SWARM_SESSION_LABEL
import ai.platon.pulsar.common.config.ImmutableConfig
import ai.platon.pulsar.common.urls.UrlAware
import ai.platon.pulsar.core.api.WebDriver
import ai.platon.pulsar.skeleton.context.support.AbstractPulsarContext
import ai.platon.pulsar.skeleton.session.AbstractPulsarSession
import ai.platon.pulsar.skeleton.session.BasicPulsarSession
import io.mockk.every
import io.mockk.mockk
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertSame
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.BeforeEach
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test
import java.util.concurrent.ConcurrentSkipListMap

/**
 * The crawl loop keeps fetching after `swarm close` + `swarm create --channel <engine>`.
 *
 * The loop fetches every submitted URL through *its* session, and the session
 * config decides which browser engine serves the page (`browser.channel`). A
 * loop that keeps the closed session therefore silently keeps driving the old
 * engine — the reported symptom is a `--channel moli` swarm whose pages land in
 * the Chrome target list.
 * */
class StreamingTaskLoopFetchSessionTest {

    private val context = mockk<AbstractPulsarContext>(relaxed = true)
    private val sessions = ConcurrentSkipListMap<Long, AbstractPulsarSession>()

    @BeforeEach
    fun setUp() {
        every { context.isActive } returns true
        every { context.sessions } returns sessions
    }

    private fun newSession(swarm: Boolean = true, tabBound: Boolean = false): BasicPulsarSession {
        val session = BasicPulsarSession(context, ImmutableConfig().toVolatileConfig())
        if (swarm) {
            session.label = SWARM_SESSION_LABEL
        }
        if (tabBound) {
            session.sessionConfig.putBean(mockk<WebDriver>(relaxed = true))
        }
        sessions[session.id] = session
        return session
    }

    @Test
    @DisplayName("a live tab-free swarm session is the fetch session")
    fun liveSwarmSessionIsUsed() {
        val swarm = newSession()

        assertSame(swarm, StreamingTaskLoop.liveSwarmSession(context))
    }

    @Test
    @DisplayName("a closed swarm session is never the fetch session")
    fun closedSwarmSessionIsSkipped() {
        val swarm = newSession()
        swarm.close()

        assertFalse(swarm.isActive)
        assertTrue(StreamingTaskLoop.liveSwarmSession(context) == null)
    }

    @Test
    @DisplayName("a tab-bound swarm session is not adopted by the loop")
    fun tabBoundSwarmSessionIsSkipped() {
        newSession(tabBound = true)

        assertTrue(StreamingTaskLoop.liveSwarmSession(context) == null)
    }

    @Test
    @DisplayName("the runner keeps its session while it is the live swarm session")
    fun runnerSessionIsNotStaleWhileLive() {
        val swarm = newSession()
        val runner = StreamingTaskRunner(emptySequence<UrlAware>(), swarm, autoClose = false)

        assertFalse(runner.isFetchSessionStale())
    }

    @Test
    @DisplayName("the runner stops fetching once its session is closed")
    fun runnerSessionIsStaleWhenClosed() {
        val swarm = newSession()
        val runner = StreamingTaskRunner(emptySequence<UrlAware>(), swarm, autoClose = false)

        swarm.close()

        assertTrue(runner.isFetchSessionStale())
    }

    @Test
    @DisplayName("the runner stops fetching once a new swarm session replaced its session")
    fun runnerSessionIsStaleWhenReplaced() {
        val old = newSession()
        val runner = StreamingTaskRunner(emptySequence<UrlAware>(), old, autoClose = false)

        // `swarm close` removed the old session, `swarm create --channel moli`
        // created a fresh one; the runner still holds the old session object.
        sessions.remove(old.id)
        val fresh = newSession()

        assertTrue(old.isActive, "the replaced session object itself is still active")
        assertTrue(runner.isFetchSessionStale(), "a replaced session must not keep serving fetches")
        assertSame(fresh, StreamingTaskLoop.liveSwarmSession(context))
    }
}