package ai.platon.pulsar.coding

import kotlinx.coroutines.runBlocking
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Assumptions.assumeTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test
import java.nio.file.Path

/**
 * The execution-shape gate for inline `command` strings.
 *
 * The evaluation (`coding-shell-large-script-evaluation-2026-11-22.md`) measured two silent
 * failures: Windows truncates a multi-line `cmd.exe /c` command at the first line (exit 0), and a
 * command over ≈8,191 characters fails with a localized OS error no one can act on. Both are now
 * refused *before* anything runs, with a pointer at `coding.shell(script=…)`.
 */
@DisplayName("inline command shape gate: length and Windows line breaks")
class CodingAgentShellCommandLimitTest {

    private val isWindows = System.getProperty("os.name", "").lowercase().contains("win")

    private fun shell() = CodingAgentShell(
        baseDir = Path.of(System.getProperty("user.dir")).toAbsolutePath(),
        allowDevTools = true,
        allowNetwork = false,
        allowDestructive = false,
    )

    private fun overLimitCommand(): String {
        val limit = if (isWindows) {
            CodingAgentShell.WINDOWS_COMMAND_LINE_SOFT_LIMIT
        } else {
            CodingAgentShell.POSIX_COMMAND_LINE_SOFT_LIMIT
        }
        return "echo " + "x".repeat(limit + 10)
    }

    @Test
    @DisplayName("an over-limit inline command is refused and nothing runs")
    fun overLimitCommandIsRefused() = runBlocking {
        val output = shell().execute(overLimitCommand())

        assertTrue(output.startsWith("Error:"), output)
        assertTrue(output.contains("command-line limit"), output)
        assertTrue(output.contains("nothing was executed"), output)
        assertTrue(output.contains("script="), output)
    }

    @Test
    @DisplayName("the shape gate does not change the policy verdict")
    fun isAllowedKeepsItsPolicyMeaning() {
        val command = overLimitCommand()

        assertTrue(shell().isAllowed(command), "isAllowed is a policy query, not an execution-shape check")
    }

    @Test
    @DisplayName("a multi-line inline command is refused on Windows")
    fun multiLineCommandIsRefusedOnWindows() = runBlocking {
        assumeTrue(isWindows, "cmd.exe /c stops at the first line")

        val output = shell().execute("echo AAA\necho BBB")

        assertTrue(output.startsWith("Error:"), output)
        assertTrue(output.contains("line break"), output)
        assertTrue(output.contains("nothing was executed"), output)
        assertTrue(output.contains("script="), output)
    }

    @Test
    @DisplayName("a normal short command still runs")
    fun shortCommandStillRuns() = runBlocking {
        val output = shell().execute("echo b4-shape-ok")

        assertTrue(output.startsWith("✓"), output)
        assertTrue(output.contains("b4-shape-ok"), output)
    }
}
