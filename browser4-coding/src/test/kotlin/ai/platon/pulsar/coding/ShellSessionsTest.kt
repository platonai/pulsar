package ai.platon.pulsar.coding

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Tag
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import java.nio.file.Files
import java.nio.file.Path
import java.util.concurrent.TimeUnit

/**
 * The bounded registry (spec FR-11): concurrency is capped with an actionable refusal, and finished
 * sessions are evicted by age and count together with their spools.
 *
 * The unbounded map this replaces kept every result string for the lifetime of the backend process;
 * the cap and the retention window are what make a task that starts many background commands safe.
 */
@Tag("Fast")
@DisplayName("bounded shell session registry")
class ShellSessionsTest {

    @TempDir
    lateinit var workspace: Path

    private fun running(id: String) = ShellSession(id, "npm run dev", workspace, background = true)

    @Test
    @DisplayName("a session beyond maxSessions is refused with an actionable hint")
    fun runningSessionsAreCapped() {
        val registry = ShellSessions(ShellBackgroundSettings(maxSessions = 2))

        assertNull(registry.register(running("s1")))
        assertNull(registry.register(running("s2")))
        val refusal = registry.register(running("s3"))

        assertNotNull(refusal, "the third running session must be refused")
        assertTrue(refusal!!.startsWith("Error:"), refusal)
        assertTrue(refusal.contains("shellKill"), refusal)
        assertTrue(refusal.contains("shellWait"), refusal)
        assertEquals(2, registry.size)
        assertEquals(2, registry.runningCount())
    }

    @Test
    @DisplayName("a finished session frees its running slot")
    fun finishingFreesTheSlot() {
        val registry = ShellSessions(ShellBackgroundSettings(maxSessions = 1))
        val first = running("s1")
        assertNull(registry.register(first))

        assertNotNull(registry.register(running("s2")), "the slot is still taken")

        first.finish(ShellSessionState.COMPLETED, 0)

        assertNull(registry.register(running("s2")), "a finished session must not hold the slot")
        assertEquals(2, registry.size)
        assertEquals(1, registry.runningCount())
    }

    @Test
    @DisplayName("the oldest finished session is evicted past maxRetained")
    fun retentionCountEvictsTheOldest() {
        val registry = ShellSessions(ShellBackgroundSettings(maxRetained = 2))

        repeat(3) { index ->
            registry.record(ShellResult("devshell-$index", "echo $index", 0, "", "", index.toLong()))
            // Distinct completion times: eviction is FIFO by finishedAt, and two sessions finished in
            // the same millisecond would make the order depend on map iteration.
            Thread.sleep(2)
        }

        assertEquals(2, registry.size)
        assertNull(registry.get("devshell-0"), "the oldest finished session must be gone")
        assertNotNull(registry.get("devshell-1"))
        assertNotNull(registry.get("devshell-2"))
    }

    @Test
    @DisplayName("a running session is never evicted by retention")
    fun retentionKeepsRunningSessions() {
        val registry = ShellSessions(
            ShellBackgroundSettings(retainMinutes = 1, maxRetained = 1),
        )
        val live = running("live")
        assertNull(registry.register(live))
        registry.record(ShellResult("devshell-done", "echo done", 0, "", "", 1))

        registry.prune(System.currentTimeMillis() + TimeUnit.MINUTES.toMillis(10))

        assertNotNull(registry.get("live"), "a running session has no finishedAt and must survive")
        assertNull(registry.get("devshell-done"), "a finished session past its window must be evicted")
    }

    @Test
    @DisplayName("eviction deletes the spool of the session it drops")
    fun evictionDeletesTheSpool() {
        val registry = ShellSessions(ShellBackgroundSettings(maxRetained = 1))

        val evicted = ShellSession("devshell-spooled", "npm run dev", workspace, background = true)
        val spool = ShellSpool(workspace, evicted.id).open()
        spool.startPump("stdout", "hello".byteInputStream(), spool.stdoutFile).join(10_000)
        evicted.attachSpool(spool)
        registry.register(evicted)
        evicted.finish(ShellSessionState.COMPLETED, 0)
        assertTrue(Files.exists(spool.stdoutFile))

        // Make the eviction order unambiguous: the spooled session finished first.
        Thread.sleep(2)
        registry.record(ShellResult("devshell-newer", "echo newer", 0, "", "", 1))

        assertNull(registry.get("devshell-spooled"))
        assertFalse(Files.exists(spool.stdoutFile), "the evicted session's spool must be deleted")
        assertTrue(Files.exists(spool.dir), "the spool directory itself is shared, not per session")
    }

    @Test
    @DisplayName("a synchronous result is listed with its verdict")
    fun synchronousResultsAreRecorded() {
        val registry = ShellSessions()

        val session = registry.record(ShellResult("devshell-7", "cat missing.txt", 2, "", "no such file", 12))

        assertEquals(ShellSessionState.FAILED, session.state)
        assertEquals(2, session.exitCode)
        assertEquals(1, registry.size)
        assertEquals(0, registry.runningCount())
    }
}