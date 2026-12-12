package ai.platon.pulsar.coding

import kotlinx.coroutines.TimeoutCancellationException
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Tag
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import java.nio.file.Path

/**
 * Cancellation and teardown (spec FR-9/FR-10, AC-5/AC-8).
 *
 * `Process.waitFor` is not interruptible by coroutine cancellation, so a cancelled command used to
 * keep running: resolve timeouts, CLI interrupts and operator cancels all left orphans. These tests
 * prove the process tree is gone, and that closing the shell stops its sessions.
 */
@Tag("Fast")
@DisplayName("coding.shell cancellation and close")
class CodingAgentShellCancellationTest {

    @TempDir
    lateinit var workspace: Path

    private val isWindows = System.getProperty("os.name", "").lowercase().contains("win")

    private fun shell() = CodingAgentShell(
        baseDir = workspace,
        allowDevTools = true,
        allowNetwork = false,
        allowDestructive = false,
        backgroundSettings = ShellBackgroundSettings(maxSessions = 2),
    )

    private fun sessionIdOf(handle: String): String {
        val match = Regex("\\[session: ([\\w-]+)]").find(handle)
        assertNotNull(match, "the start reply must carry a session id: $handle")
        return match!!.groupValues[1]
    }

    /**
     * A marker unique to this test appears in the command line of the process and its children, so
     * a survivor can be found through the OS rather than through the shell that lost it.
     */
    private fun markerCommand(): Pair<String, String> =
        if (isWindows) {
            "ping -n 60 127.0.0.99" to "127.0.0.99"
        } else {
            "sleep 5999" to "5999"
        }

    private fun processesMatching(marker: String): List<ProcessHandle> {
        val found = mutableListOf<ProcessHandle>()
        ProcessHandle.allProcesses().use { stream ->
            stream.forEach { handle ->
                if (handle.info().commandLine().map { it.contains(marker) }.orElse(false)) {
                    found += handle
                }
            }
        }
        return found
    }

    @Test
    @DisplayName("cancelling a synchronous command kills its process tree")
    fun cancellationKillsTheTree() = runBlocking {
        val shell = shell()
        val (command, marker) = markerCommand()

        val started = System.currentTimeMillis()
        val outcome = runCatching { withTimeout(1_500) { shell.execute(command) } }
        val elapsed = System.currentTimeMillis() - started

        assertTrue(
            outcome.exceptionOrNull() is TimeoutCancellationException,
            "cancellation must propagate instead of being wrapped: ${outcome.exceptionOrNull()}",
        )
        assertTrue(elapsed < 15_000, "the cancelled call must return promptly, took ${elapsed}ms")

        val deadline = System.currentTimeMillis() + 5_000
        var survivors = processesMatching(marker)
        while (survivors.isNotEmpty() && System.currentTimeMillis() < deadline) {
            Thread.sleep(100)
            survivors = processesMatching(marker)
        }
        assertTrue(survivors.isEmpty(), "orphaned processes survived the cancellation: $survivors")
    }

    @Test
    @DisplayName("close() kills running background sessions and is idempotent")
    fun closeKillsBackgroundSessions() = runBlocking {
        val shell = shell()
        val command = if (isWindows) "ping -n 60 127.0.0.1" else "sleep 60"
        val id = sessionIdOf(shell.execute(command, background = true))
        val pid = Regex("pid=(\\d+)").find(shell.getStatus(id))?.groupValues?.get(1)?.toLong()
        assertNotNull(pid, "the start reply must expose the pid")

        shell.close()

        assertTrue(shell.isClosed)
        val listed = shell.listSessions()
        assertFalse(listed.contains("state=RUNNING"), "close() must leave no running session: $listed")
        assertTrue(listed.contains("state=KILLED"), listed)

        val deadline = System.currentTimeMillis() + 5_000
        var alive = ProcessHandle.of(pid!!).map { it.isAlive }.orElse(false)
        while (alive && System.currentTimeMillis() < deadline) {
            Thread.sleep(50)
            alive = ProcessHandle.of(pid).map { it.isAlive }.orElse(false)
        }
        assertFalse(alive, "the process tree must be gone after close()")

        shell.close()  // idempotent: a second teardown must not throw
        assertTrue(shell.isClosed)
    }
}