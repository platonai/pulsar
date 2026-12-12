package ai.platon.pulsar.coding

import kotlinx.coroutines.runBlocking
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.Assumptions.assumeTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import java.nio.file.Files
import java.nio.file.Path

/**
 * `CodingAgentShell.executeFile` — the file-based counterpart of [CodingAgentShell.execute].
 *
 * Origin: `coding.shell` handed the whole command to `cmd.exe /c`, so a multi-line string executed
 * only its first line and still reported `exit 0`, and a script over ≈8 KB failed with a localized
 * "command line too long" (see `docs-dev/copilot/coding-shell-large-script-evaluation-2026-11-22.md`).
 * A file has neither limit; these tests pin the behaviour on both platforms.
 */
@DisplayName("script file execution: multi-line, large, and refused paths")
class CodingAgentShellScriptFileTest {

    @TempDir
    lateinit var workspace: Path

    @TempDir
    lateinit var outside: Path

    private val isWindows = System.getProperty("os.name", "").lowercase().contains("win")

    private fun shell() = CodingAgentShell(
        baseDir = workspace,
        allowDevTools = true,
        allowNetwork = false,
        allowDestructive = false,
    )

    @Test
    @DisplayName("a multi-line script runs every line, not just the first")
    fun multiLineScriptRunsEveryLine() = runBlocking {
        val name = if (isWindows) "job.cmd" else "job.sh"
        val body = if (isWindows) {
            "echo AAA>one.txt\r\necho BBB>two.txt\r\n"
        } else {
            "printf AAA > one.txt\nprintf BBB > two.txt\n"
        }
        Files.writeString(workspace.resolve(name), body)

        val output = shell().executeFile(name)

        assertTrue(output.startsWith("✓"), output)
        assertEquals("AAA", Files.readString(workspace.resolve("one.txt")).trim())
        assertEquals("BBB", Files.readString(workspace.resolve("two.txt")).trim())
    }

    @Test
    @DisplayName("missing script is an explicit error, not a silent success")
    fun missingScriptIsRefused() = runBlocking {
        val output = shell().executeFile("does-not-exist.sh")

        assertTrue(output.startsWith("Error:"), output)
        assertTrue(output.contains("not found", ignoreCase = true), output)
    }

    @Test
    @DisplayName("a script outside the workspace is refused")
    fun scriptOutsideWorkspaceIsRefused() = runBlocking {
        val script = outside.resolve("outside.sh")
        Files.writeString(script, "echo hi\n")

        val output = shell().executeFile(script.toString())

        assertTrue(output.startsWith("Error:"), output)
        assertTrue(output.contains("outside the allowed workspace"), output)
    }

    @Test
    @DisplayName("a script under a protected directory is refused")
    fun protectedDirectoryIsRefused() = runBlocking {
        val dir = workspace.resolve(".browser4")
        Files.createDirectories(dir)
        Files.writeString(dir.resolve("evil.sh"), "echo hi\n")

        val output = shell().executeFile(".browser4/evil.sh")

        assertTrue(output.startsWith("Error:"), output)
        assertTrue(output.contains("protected directory"), output)
    }

    @Test
    @DisplayName("the interpreter is derived from the extension unless given explicitly")
    fun interpreterDerivesFromExtension() {
        val s = shell()

        assertEquals("python", s.interpreterPrefixFor(Path.of("job.py"), null))
        assertEquals("node", s.interpreterPrefixFor(Path.of("job.js"), null))
        assertEquals("sh", s.interpreterPrefixFor(Path.of("job.sh"), null))
        assertEquals("bash", s.interpreterPrefixFor(Path.of("job.bash"), null))
        assertEquals("pwsh -NoProfile -File", s.interpreterPrefixFor(Path.of("job.ps1"), null))
        assertEquals("python3 -u", s.interpreterPrefixFor(Path.of("job.py"), "python3 -u"))
        assertEquals(if (isWindows) "cmd.exe /c" else "sh", s.interpreterPrefixFor(Path.of("job"), null))
    }

    @Test
    @DisplayName("a .cmd script cannot run outside Windows")
    fun windowsScriptIsRefusedOnPosix() {
        assumeTrue(!isWindows, "the refusal only applies outside Windows")

        assertNull(shell().interpreterPrefixFor(Path.of("job.cmd"), null))
        val output = runBlocking {
            Files.writeString(workspace.resolve("job.cmd"), "echo hi\r\n")
            shell().executeFile("job.cmd")
        }
        assertTrue(output.startsWith("Error:"), output)
        assertTrue(output.contains("needs Windows"), output)
    }

    @Test
    @DisplayName("an interpreter outside the command tier is refused before it runs")
    fun unknownInterpreterIsRefused() = runBlocking {
        Files.writeString(workspace.resolve("job.sh"), "echo hi\n")

        val output = shell().executeFile("job.sh", interpreter = "definitely-not-a-real-dev-command")

        assertTrue(output.startsWith("Error:"), output)
        assertTrue(output.contains("not allowed") || output.contains("Command blocked"), output)
    }

    @Test
    @DisplayName("a non-ASCII batch script is refused instead of being corrupted by the OEM code page")
    fun nonAsciiBatchScriptIsRefused() = runBlocking {
        assumeTrue(isWindows, "only cmd.exe decodes batch files with the console OEM code page")
        Files.writeString(workspace.resolve("cn.cmd"), "echo \u4f60\u597d>cn.txt\r\n")

        val output = shell().executeFile("cn.cmd")

        assertTrue(output.startsWith("Error:"), output)
        assertTrue(output.contains("non-ASCII"), output)
        assertFalse(Files.exists(workspace.resolve("cn.txt")), "a refused script must not run")
    }

    @Test
    @DisplayName("a CRLF shell script is refused on POSIX instead of failing on the stray CR")
    fun crlfShellScriptIsRefusedOnPosix() = runBlocking {
        assumeTrue(!isWindows, "CR is only part of the token for POSIX sh")
        Files.writeString(workspace.resolve("crlf.sh"), "echo one\r\necho two\r\n")

        val output = shell().executeFile("crlf.sh")

        assertTrue(output.startsWith("Error:"), output)
        assertTrue(output.contains("carriage return", ignoreCase = true), output)
    }
}
