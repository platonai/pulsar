package ai.platon.pulsar.coding

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Tag
import org.junit.jupiter.api.Test

/**
 * The session state machine (spec FR-5/FR-8): a session is [ShellSessionState.RUNNING] until the
 * first terminal report wins, and nothing may rewrite that verdict afterwards.
 *
 * The property matters because completion, timeout and kill are observed by different threads; a
 * late report that overwrote the first one would show `COMPLETED` for a command the operator killed.
 */
@Tag("Fast")
@DisplayName("shell session state machine")
class ShellSessionTest {

    @Test
    @DisplayName("RUNNING moves to one terminal state and keeps it")
    fun terminalStateIsFinal() {
        val session = ShellSession("devshell-1", "echo hi")

        assertEquals(ShellSessionState.RUNNING, session.state)
        assertFalse(session.isTerminal)
        assertNull(session.finishedAt)

        assertTrue(session.finish(ShellSessionState.COMPLETED, 0))
        assertEquals(ShellSessionState.COMPLETED, session.state)
        assertTrue(session.isTerminal)
        assertEquals(0, session.exitCode)
        assertNotNull(session.finishedAt)

        assertFalse(session.finish(ShellSessionState.KILLED), "a late kill must not rewrite the verdict")
        assertEquals(ShellSessionState.COMPLETED, session.state)
        assertEquals(0, session.exitCode)
    }

    @Test
    @DisplayName("RUNNING is not an acceptable target state")
    fun runningIsNotATerminalTarget() {
        val session = ShellSession("devshell-2", "echo hi")

        assertFalse(session.finish(ShellSessionState.RUNNING))
        assertFalse(session.isTerminal)
        assertNull(session.finishedAt)
    }

    @Test
    @DisplayName("the terminal state is derived from the result")
    fun stateIsDerivedFromResult() {
        assertEquals(
            ShellSessionState.COMPLETED,
            finishedStateOf(ShellResult("s", "true", 0, "", "", 5)),
        )
        assertEquals(
            ShellSessionState.FAILED,
            finishedStateOf(ShellResult("s", "false", 3, "", "boom", 5)),
        )
        assertEquals(
            ShellSessionState.TIMED_OUT,
            finishedStateOf(ShellResult("s", "sleep 99", -1, "", "", 120_000, timedOut = true)),
        )
    }

    private fun finishedStateOf(result: ShellResult): ShellSessionState {
        val session = ShellSession(result.sessionId, result.command)
        assertTrue(session.finishFrom(result))
        return session.state
    }
}