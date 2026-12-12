package ai.platon.pulsar.coding

import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Assumptions.assumeTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Tag
import org.junit.jupiter.api.Test
import java.util.concurrent.TimeUnit

/**
 * Process-tree termination (spec FR-6): the children of the launched command die with it.
 *
 * `destroyForcibly()` on the root alone is what left dev servers and detached `cmd /c …` helpers
 * running after a timeout or a kill; the test therefore checks a real grandchild, not just the root.
 */
@Tag("Fast")
@DisplayName("process tree termination")
class ProcessTreesTest {

    private val isWindows = System.getProperty("os.name", "").lowercase().contains("win")

    @Test
    @DisplayName("kill terminates the whole child chain and is idempotent")
    fun killTerminatesTheTree() {
        val command = if (isWindows) {
            // cmd → cmd → ping: a two-level chain, so a root-only kill would leave work running.
            listOf("cmd.exe", "/c", "cmd.exe /c ping -n 60 127.0.0.1")
        } else {
            listOf("sh", "-c", "sh -c 'sleep 60'")
        }
        val process = ProcessBuilder(command)
            .redirectOutput(ProcessBuilder.Redirect.DISCARD)
            .redirectError(ProcessBuilder.Redirect.DISCARD)
            .start()

        try {
            val descendants = awaitDescendants(process, 5_000)
            assumeTrue(descendants.isNotEmpty(), "could not observe a child process to kill")

            assertTrue(ProcessTrees.kill(process), "the whole tree must be gone after the kill")
            assertFalse(process.isAlive, "the root must be dead")
            assertTrue(descendants.none { it.isAlive }, "no descendant may survive the kill")
            assertTrue(process.waitFor(5, TimeUnit.SECONDS) || !process.isAlive)

            // Idempotent: a second kill on a dead tree is a no-op that still reports the tree is gone.
            assertTrue(ProcessTrees.kill(process))
        } finally {
            runCatching { process.destroyForcibly() }
        }
    }

    private fun awaitDescendants(process: Process, timeoutMs: Long): List<ProcessHandle> {
        val deadline = System.currentTimeMillis() + timeoutMs
        while (System.currentTimeMillis() < deadline) {
            val handles = ArrayList<ProcessHandle>()
            runCatching { process.descendants().use { stream -> stream.forEach { handles.add(it) } } }
            if (handles.isNotEmpty()) return handles
            Thread.sleep(50)
        }
        return emptyList()
    }
}