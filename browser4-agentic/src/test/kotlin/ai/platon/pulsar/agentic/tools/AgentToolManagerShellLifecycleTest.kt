package ai.platon.pulsar.agentic.tools

import ai.platon.pulsar.agentic.AgenticSession
import ai.platon.pulsar.agentic.agents.BasicBrowserAgent
import io.mockk.every
import io.mockk.mockk
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Tag
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import java.nio.file.Files
import java.nio.file.Path

/**
 * Lifecycle wiring of the coding shell (spec FR-10, AC-8).
 *
 * A coding shell owns background sessions; whenever the manager drops the reference it must stop
 * them first, otherwise dev servers and watchers keep running in a shell nobody can address.
 */
@Tag("Fast")
@DisplayName("agent tool manager: coding shell lifecycle")
class AgentToolManagerShellLifecycleTest {

    @TempDir
    lateinit var workspace: Path

    private fun manager(): AgentToolManager {
        val session = mockk<AgenticSession>(relaxed = true)
        val agent = mockk<BasicBrowserAgent>(relaxed = true)
        every { agent.session } returns session
        return AgentToolManager(workspace, agent)
    }

    @Test
    @DisplayName("closeCliJobs closes the coding shell and is idempotent")
    fun closeCliJobsClosesTheCodingShell() {
        val manager = manager()
        val shell = manager.codingShell
        assertFalse(shell.isClosed)

        manager.closeCliJobs()

        assertTrue(shell.isClosed, "closeCliJobs must stop the coding shell's background sessions")
        manager.closeCliJobs()  // a second teardown in a shutdown path must not throw
        assertTrue(manager.codingShell.isClosed)
    }

    @Test
    @DisplayName("rebindWorkspace stops the previous shell before replacing it")
    fun rebindWorkspaceClosesThePreviousShell() {
        val manager = manager()
        val previous = manager.codingShell
        val next = workspace.resolve("next").also { Files.createDirectories(it) }

        manager.rebindWorkspace(next)

        assertTrue(previous.isClosed, "the previous shell must be stopped before it is dropped")
        assertFalse(manager.codingShell.isClosed, "the replacement must start usable")
        assertTrue(manager.codingShell !== previous)
    }
}