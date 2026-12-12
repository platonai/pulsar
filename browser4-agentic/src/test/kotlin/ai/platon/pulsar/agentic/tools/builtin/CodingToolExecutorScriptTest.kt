package ai.platon.pulsar.agentic.tools.builtin

import ai.platon.pulsar.agentic.model.ToolCall
import ai.platon.pulsar.coding.CodingAgentFileSystem
import ai.platon.pulsar.coding.CodingAgentShell
import kotlinx.coroutines.runBlocking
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
 * End-to-end `coding.shell(script=…)`: the real file system writes the script and the real shell
 * executes the file. Complements the mocked dispatch tests in [CodingToolExecutorTest].
 */
@DisplayName("coding.shell(script=…): write and run a script in one call")
class CodingToolExecutorScriptTest {

    @TempDir
    lateinit var workspace: Path

    private val isWindows = System.getProperty("os.name", "").lowercase().contains("win")
    private val scriptName = if (isWindows) "job.cmd" else "job.sh"

    private fun target(): CodingToolExecutor.Target {
        val shell = CodingAgentShell(
            baseDir = workspace,
            allowDevTools = true,
            allowNetwork = false,
            allowDestructive = false,
        )
        return CodingToolExecutor.Target(shell, CodingAgentFileSystem(workspace))
    }

    private fun scriptCall(script: String, scriptPath: String? = null): ToolCall {
        val args = mutableMapOf<String, Any?>("script" to script)
        if (scriptPath != null) args["scriptPath"] = scriptPath
        return ToolCall(domain = "coding", method = "shell", arguments = args)
    }

    private fun multiLineScript() = if (isWindows) {
        "echo AAA>one.txt\r\necho BBB>two.txt\r\n"
    } else {
        "printf AAA > one.txt\nprintf BBB > two.txt\n"
    }

    @Test
    @DisplayName("multi-line script writes every line and lands in .b4scratch by default")
    fun multiLineScriptViaDefaultPath() = runBlocking {
        val executor = CodingToolExecutor()

        val result = executor.callFunctionOn(scriptCall(multiLineScript()), target())

        assertNull(result.exception)
        assertTrue(result.value.toString().startsWith("✓"), "${result.value}")
        assertTrue(Files.exists(workspace.resolve("one.txt")), "first line did not run")
        assertTrue(Files.exists(workspace.resolve("two.txt")), "second line did not run")
        val scratch = workspace.resolve(".b4scratch")
        assertTrue(Files.exists(scratch), "the script should be written to .b4scratch")
        Files.list(scratch).use { stream ->
            assertTrue(
                stream.anyMatch { it.fileName.toString().startsWith("shell-") },
                "expected a generated shell-* script in .b4scratch",
            )
        }
    }

    @Test
    @DisplayName("an explicit scriptPath is written as a deliverable and executed")
    fun explicitScriptPathIsWrittenAndRun() = runBlocking {
        val executor = CodingToolExecutor()
        val path = "scripts/$scriptName"
        val body = if (isWindows) "echo deliverable>ran.txt\r\n" else "printf deliverable > ran.txt\n"

        val result = executor.callFunctionOn(scriptCall(body, path), target())

        assertNull(result.exception)
        assertTrue(result.value.toString().startsWith("✓"), "${result.value}")
        assertTrue(Files.exists(workspace.resolve(path)), "the script file should exist")
        assertTrue(Files.exists(workspace.resolve("ran.txt")), "the script should have run")
    }

    @Test
    @DisplayName("a large script is not limited by the command-line length")
    fun largeScriptRuns() = runBlocking {
        val executor = CodingToolExecutor()
        val line = if (isWindows) {
            "echo xxxxxxxxxxxxxxxxxxxxxxxxxxxxxx>>large.txt"
        } else {
            "printf xxxxxxxxxxxxxxxxxxxxxxxxxxxxxx >> large.txt"
        }
        val separator = if (isWindows) "\r\n" else "\n"
        val body = (1..400).joinToString(separator) { line } + separator
        assertTrue(body.length > 12_000, "the script must exceed the Windows command-line limit")

        val result = executor.callFunctionOn(scriptCall(body), target())

        assertNull(result.exception)
        assertTrue(result.value.toString().startsWith("✓"), "${result.value}")
        assertTrue(
            Files.size(workspace.resolve("large.txt")) > 11_000,
            "every line should have appended to the output file",
        )
    }

    @Test
    @DisplayName("workingDir is honored exactly like an inline command")
    fun workingDirIsHonored() = runBlocking {
        val executor = CodingToolExecutor()
        Files.createDirectories(workspace.resolve("sub"))
        val body = if (isWindows) "echo wd>wd.txt\r\n" else "printf wd > wd.txt\n"
        val args = mutableMapOf<String, Any?>(
            "script" to body,
            "workingDir" to "sub",
        )

        val result = executor.callFunctionOn(ToolCall("coding", "shell", args), target())

        assertNull(result.exception)
        assertTrue(result.value.toString().startsWith("✓"), "${result.value}")
        assertTrue(Files.exists(workspace.resolve("sub/wd.txt")), "the script must run in workingDir")
    }

    @Test
    @DisplayName("a leading BOM is stripped so the first line runs")
    fun leadingBomIsStripped() = runBlocking {
        val executor = CodingToolExecutor()
        val body = "\uFEFF" + if (isWindows) "echo bom>ok.txt\r\n" else "printf bom > ok.txt\n"

        val result = executor.callFunctionOn(scriptCall(body), target())

        assertNull(result.exception)
        assertTrue(result.value.toString().startsWith("✓"), "${result.value}")
        assertTrue(Files.exists(workspace.resolve("ok.txt")), "the BOM must not break the first line")
    }

    @Test
    @DisplayName("a non-ASCII batch script is refused on Windows instead of being corrupted")
    fun nonAsciiBatchScriptIsRefused() = runBlocking {
        assumeTrue(isWindows, "only cmd.exe decodes batch files with the console OEM code page")
        val executor = CodingToolExecutor()

        val result = executor.callFunctionOn(
            scriptCall("echo \u4f60\u597d>cn.txt\r\n", ".b4scratch/cn.cmd"),
            target(),
        )

        assertNull(result.exception)
        assertTrue(result.value.toString().startsWith("Error:"), "${result.value}")
        assertTrue(result.value.toString().contains("non-ASCII"), "${result.value}")
        assertFalse(Files.exists(workspace.resolve("cn.txt")), "a refused script must not run")
    }

    @Test
    @DisplayName("CRLF is normalized to LF for a POSIX shell script")
    fun crlfIsNormalizedForPosixShell() = runBlocking {
        assumeTrue(!isWindows, "POSIX sh treats CR as part of the token")
        val executor = CodingToolExecutor()
        val body = "printf AAA > one.txt\r\nprintf BBB > two.txt\r\n"

        val result = executor.callFunctionOn(scriptCall(body, ".b4scratch/crlf.sh"), target())

        assertNull(result.exception)
        assertTrue(result.value.toString().startsWith("✓"), "${result.value}")
        assertTrue(Files.exists(workspace.resolve("one.txt")), "the first line must run")
        assertTrue(Files.exists(workspace.resolve("two.txt")), "the second line must run")
        assertFalse(
            Files.readString(workspace.resolve(".b4scratch/crlf.sh")).contains("\r"),
            "the executor must write LF for a POSIX shell script",
        )
    }

    @Test
    @DisplayName("a refused write is returned and nothing is executed")
    fun refusedWriteDoesNotExecute() = runBlocking {
        val executor = CodingToolExecutor()
        val body = if (isWindows) "echo hit>hit.txt\r\n" else "printf hit > hit.txt\n"

        val result = executor.callFunctionOn(scriptCall(body, ".browser4/evil.${
            if (isWindows) "cmd" else "sh"
        }"), target())

        assertNull(result.exception)
        assertFalse(result.value.toString().startsWith("✓"), "${result.value}")
        assertTrue(result.value.toString().contains("Error") || result.value.toString().contains("DENIED"), "${result.value}")
        assertFalse(Files.exists(workspace.resolve("hit.txt")), "a refused write must not run the script")
    }
}
