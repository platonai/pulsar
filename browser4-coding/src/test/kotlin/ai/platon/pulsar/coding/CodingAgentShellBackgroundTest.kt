package ai.platon.pulsar.coding

import kotlinx.coroutines.runBlocking
import org.junit.jupiter.api.AfterEach
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Tag
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import java.nio.file.Path

/**
 * The background execution path (spec FR-2/4/5/6/7/8, AC-2/3/4/6/7).
 *
 * These tests drive the real process launcher, so they also prove the two properties a mock cannot:
 * the handle comes back while the command is still writing, and a timeout or kill leaves no process
 * behind.
 */
@Tag("Fast")
@DisplayName("coding.shell background sessions")
class CodingAgentShellBackgroundTest {

    @TempDir
    lateinit var workspace: Path

    private val isWindows = System.getProperty("os.name", "").lowercase().contains("win")

    private val started = mutableListOf<Pair<CodingAgentShell, String>>()

    @AfterEach
    fun cleanUp() {
        for ((shell, id) in started) {
            runCatching { shell.kill(id) }
        }
        started.clear()
    }

    private fun shell(
        settings: ShellBackgroundSettings = ShellBackgroundSettings(maxSessions = 4),
    ) = CodingAgentShell(
        baseDir = workspace,
        allowDevTools = true,
        allowNetwork = false,
        allowDestructive = false,
        backgroundSettings = settings,
    )

    /** A command that keeps running for a while and prints early, platform by platform. */
    private fun slowEchoingCommand(): String =
        if (isWindows) "ping -n 60 127.0.0.1" else "sh -c 'echo starting; sleep 60'"

    /** A command that exits on its own after a short delay. */
    private fun shortCommand(): String =
        if (isWindows) "ping -n 3 127.0.0.1" else "sh -c 'echo starting; sleep 2'"

    private fun sessionIdOf(handle: String): String {
        val match = Regex("\\[session: ([\\w-]+)]").find(handle)
        assertNotNull(match, "the start reply must carry a session id: $handle")
        return match!!.groupValues[1]
    }

    private fun longField(text: String, name: String): Long {
        val match = Regex("$name=(\\d+)").find(text)
        assertNotNull(match, "expected '$name=' in: $text")
        return match!!.groupValues[1].toLong()
    }

    private fun totalBytesOf(text: String): Long {
        val match = Regex("bytes=\\d+/(\\d+)").find(text)
        assertNotNull(match, "expected 'bytes=<n>/<total>' in: $text")
        return match!!.groupValues[1].toLong()
    }

    private fun stateOf(text: String): String {
        val match = Regex("state=([A-Z_]+)").find(text)
        assertNotNull(match, "expected 'state=' in: $text")
        return match!!.groupValues[1]
    }

    private fun awaitTerminal(shell: CodingAgentShell, id: String, timeoutMs: Long = 15_000): String {
        val deadline = System.currentTimeMillis() + timeoutMs
        var status = shell.getStatus(id)
        while (System.currentTimeMillis() < deadline) {
            status = shell.getStatus(id)
            if (stateOf(status) != "RUNNING") return status
            Thread.sleep(50)
        }
        return status
    }

    private fun pidOf(status: String): Long? = Regex("pid=(\\d+)").find(status)?.groupValues?.get(1)?.toLong()

    private fun alive(pid: Long): Boolean = ProcessHandle.of(pid).map { it.isAlive }.orElse(false)

    @Test
    @DisplayName("a background start returns a RUNNING handle and output is readable while it runs")
    fun startReturnsRunningHandle() = runBlocking {
        val shell = shell()
        val handle = shell.execute(slowEchoingCommand(), background = true)
        val id = sessionIdOf(handle)
        started += shell to id

        assertTrue(handle.contains("state=RUNNING"), handle)
        assertTrue(handle.contains("log="), handle)
        assertEquals("RUNNING", stateOf(shell.getStatus(id)))
        // The census `coding.permissions` reports must see the live session, not just "recorded".
        assertTrue(shell.sessionSummary().startsWith("1 running"), shell.sessionSummary())

        // AC-2: output produced so far is readable without waiting for the process to finish.
        var output = ""
        val deadline = System.currentTimeMillis() + 10_000
        while (System.currentTimeMillis() < deadline) {
            output = shell.readOutput(id)
            if (longField(output, "bytes") > 0) break
            Thread.sleep(50)
        }
        assertTrue(longField(output, "bytes") > 0, "no output was readable while running: $output")
        assertTrue(output.contains("state=RUNNING"), output)

        val next = longField(output, "nextOffset")
        val second = shell.readOutput(id, next)
        assertTrue(
            longField(second, "nextOffset") >= next,
            "a read at the reported offset must not rewind: $second",
        )
    }

    @Test
    @DisplayName("offsets are monotonic and the text is complete for CJK output")
    fun offsetsAreMonotonicAndLossless() = runBlocking {
        val shell = shell()
        val handle = shell.execute("echo 中文abc中", background = true)
        val id = sessionIdOf(handle)
        started += shell to id

        val status = awaitTerminal(shell, id)
        assertEquals("COMPLETED", stateOf(status), status)

        val first = shell.readOutput(id, 0)
        val total = totalBytesOf(first)
        val next = longField(first, "nextOffset")
        assertEquals(total, next, "one bounded read must consume the whole short output")
        assertTrue(first.contains("中文abc中"), first)

        val again = shell.readOutput(id, next)
        assertTrue(again.contains("nextOffset=$next"), again)
        assertFalse(again.contains("中文abc中"), "a read at EOF must not repeat the text: $again")
    }

    @Test
    @DisplayName("a refused command creates no session, spool or process")
    fun refusalCreatesNothing() = runBlocking {
        val shell = shell()
        val before = shell.listSessions()

        val denied = shell.execute("rm -rf build", background = true)
        assertTrue(denied.startsWith("Error:"), denied)

        // The protected tree is refused as a redirection target on every platform. A sandbox refusal
        // comes through the same pre-launch seam ([buildProcessSpec]), so it cannot create a spool
        // either — but it needs a confined backend to reproduce, which unit tests do not have.
        val protectedWrite = shell.execute("echo forged > .browser4/data/agent/agent-tasks.jsonl", background = true)
        assertTrue(protectedWrite.startsWith("Error:"), protectedWrite)

        assertEquals(before, shell.listSessions(), "a refused background start must not register a session")
    }

    @Test
    @DisplayName("the hard timeout ends the session as TIMED_OUT and kills the tree")
    fun timeoutKillsTheTree() = runBlocking {
        val shell = shell()
        val handle = shell.execute(slowEchoingCommand(), timeoutSeconds = 1, background = true)
        val id = sessionIdOf(handle)
        started += shell to id
        val pid = pidOf(shell.getStatus(id))
        assertNotNull(pid, "the start reply must expose the pid")

        val status = awaitTerminal(shell, id)
        assertTrue(status.contains("state=TIMED_OUT"), status)
        assertTrue(status.contains("exitCode=-1"), status)

        val output = shell.readOutput(id)
        assertTrue(output.contains("timeout"), "the tail must explain the timeout: $output")

        val deadline = System.currentTimeMillis() + 5_000
        while (alive(pid!!) && System.currentTimeMillis() < deadline) Thread.sleep(50)
        assertFalse(alive(pid), "the process tree must be gone after the timeout")
    }

    @Test
    @DisplayName("kill addresses one session only and unknown ids are answered, not thrown")
    fun killIsScoped() = runBlocking {
        val shell = shell()
        val a = sessionIdOf(shell.execute(slowEchoingCommand(), background = true))
        started += shell to a
        val b = sessionIdOf(shell.execute(slowEchoingCommand(), background = true))
        started += shell to b
        val pidA = pidOf(shell.getStatus(a))
        assertNotNull(pidA)

        val unknown = shell.kill("devshell-does-not-exist")
        assertTrue(unknown.startsWith("Error:"), unknown)
        assertEquals("RUNNING", stateOf(shell.getStatus(a)), "an unknown id must not touch a live session")
        assertEquals("RUNNING", stateOf(shell.getStatus(b)))

        val killed = shell.kill(a)
        assertTrue(killed.contains("state=KILLED"), killed)
        assertTrue(killed.contains("treeGone=true"), killed)
        assertEquals("RUNNING", stateOf(shell.getStatus(b)), "the other session must survive")

        val deadline = System.currentTimeMillis() + 5_000
        while (alive(pidA!!) && System.currentTimeMillis() < deadline) Thread.sleep(50)
        assertFalse(alive(pidA), "the killed session's process tree must be gone")
    }

    @Test
    @DisplayName("output past the log cap is dropped and marked, and the spool stays bounded")
    fun outputIsBoundedAndMarked() = runBlocking {
        val cap = 4_096L
        val shell = shell(ShellBackgroundSettings(maxSessions = 4, logCapBytes = cap))
        val chatty = if (isWindows) {
            "for /l %i in (1,1,2000) do @echo 0123456789"
        } else {
            "seq 1 2000"
        }
        val handle = shell.execute(chatty, background = true)
        val id = sessionIdOf(handle)
        started += shell to id

        val status = awaitTerminal(shell, id)
        assertTrue(stateOf(status) in setOf("COMPLETED", "FAILED"), status)

        val stdoutBytes = Regex("stdout=(\\d+)B").find(status)?.groupValues?.get(1)?.toLong()
        assertNotNull(stdoutBytes, "the status must report the spooled size: $status")
        assertTrue(stdoutBytes!! <= cap, "the spool must not exceed the cap: $stdoutBytes > $cap")

        val output = shell.readOutput(id)
        assertTrue(output.contains("dropped="), "the reply must mark the dropped output: $output")
        assertTrue(output.contains("not recoverable"), output)
    }

    @Test
    @DisplayName("waitFor returns the terminal state and its tail")
    fun waitForReturnsTerminalState() = runBlocking {
        val shell = shell()
        val id = sessionIdOf(shell.execute(shortCommand(), background = true))
        started += shell to id

        val reply = shell.waitFor(id, timeoutSeconds = 30)

        assertTrue(reply.contains("state=COMPLETED"), reply)
        assertTrue(reply.contains("exitCode=0"), reply)
    }
}