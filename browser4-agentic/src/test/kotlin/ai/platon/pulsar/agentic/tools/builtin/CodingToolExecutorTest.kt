package ai.platon.pulsar.agentic.tools.builtin

import ai.platon.pulsar.coding.CodingAgentFileSystem
import ai.platon.pulsar.coding.CodingAgentShell
import ai.platon.pulsar.coding.ShellResult
import ai.platon.pulsar.agentic.model.ToolCall
import io.mockk.coEvery
import io.mockk.coVerify
import io.mockk.every
import io.mockk.mockk
import io.mockk.verify
import kotlinx.coroutines.runBlocking
import org.junit.jupiter.api.Assertions.*
import org.junit.jupiter.api.BeforeEach
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Nested
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir

class CodingToolExecutorTest {

    private lateinit var shell: CodingAgentShell
    private lateinit var fs: CodingAgentFileSystem
    private lateinit var target: CodingToolExecutor.Target
    private lateinit var executor: CodingToolExecutor

    @BeforeEach
    fun setUp() {
        shell = mockk(relaxed = true)
        fs = mockk(relaxed = true)
        target = CodingToolExecutor.Target(shell, fs)
        executor = CodingToolExecutor()
    }

    // ==================== Shell methods ====================

    @Nested
    @DisplayName("Shell methods")
    inner class ShellMethods {

        @Test
        @DisplayName("shell calls shell.execute with correct args")
        fun testShellExecute() = runBlocking {
            coEvery { shell.execute(any(), any(), any(), any(), any()) } returns "command output"

            val tc = ToolCall(
                domain = "coding",
                method = "shell",
                arguments = mutableMapOf("command" to "mvn test", "timeoutSeconds" to "60", "workingDir" to "/project")
            )

            val result = executor.callFunctionOn(tc, target)
            coVerify { shell.execute("mvn test", 60L, "/project", emptyMap(), false) }
            assertEquals("command output", result.value)
        }

        @Test
        @DisplayName("shell uses default timeoutSeconds=120 and workingDir=null")
        fun testShellExecuteDefaults() = runBlocking {
            coEvery { shell.execute(any(), any(), any(), any(), any()) } returns "output"

            val tc = ToolCall(
                domain = "coding",
                method = "shell",
                arguments = mutableMapOf("command" to "cargo build")
            )

            executor.callFunctionOn(tc, target)
            coVerify { shell.execute("cargo build", 120L, null, emptyMap(), false) }
        }

        @Test
        @DisplayName("shell accepts background=true and returns the session handle")
        fun testShellBackground() = runBlocking {
            coEvery { shell.execute(any(), any(), any(), any(), any()) } returns
                "[session: devshell-1] state=RUNNING pid=42 timeout=1800s log=.b4scratch/.shells/devshell-1.out"

            val tc = ToolCall(
                domain = "coding",
                method = "shell",
                arguments = mutableMapOf(
                    "command" to "mvn test",
                    "timeoutSeconds" to 1800L,
                    "background" to true,
                )
            )

            val result = executor.callFunctionOn(tc, target)
            coVerify { shell.execute("mvn test", 1800L, null, emptyMap(), true) }
            assertTrue((result.value as String).contains("state=RUNNING"), "${result.value}")
        }

        @Test
        @DisplayName("background=true without command is refused")
        fun testShellBackgroundRequiresCommand() = runBlocking {
            val tc = ToolCall(
                domain = "coding",
                method = "shell",
                arguments = mutableMapOf("script" to "echo hi", "background" to true)
            )

            val result = executor.callFunctionOn(tc, target)
            assertNotNull(result.exception)
            assertTrue(
                result.exception?.cause?.message?.contains("'background' requires 'command'") == true,
                "${result.exception}",
            )
            coVerify(exactly = 0) { shell.execute(any(), any(), any(), any(), any()) }
        }

        @Test
        @DisplayName("shell still rejects an unknown parameter")
        fun testShellRejectsUnknownParameter() = runBlocking {
            val tc = ToolCall(
                domain = "coding",
                method = "shell",
                arguments = mutableMapOf("command" to "echo hi", "detach" to true)
            )

            val result = executor.callFunctionOn(tc, target)
            assertNotNull(result.exception)
            coVerify(exactly = 0) { shell.execute(any(), any(), any(), any(), any()) }
        }

        @Test
        @DisplayName("shell with script writes through the file system and executes the file")
        fun testShellScriptWritesAndExecutes() = runBlocking {
            coEvery { fs.writeFile(any(), any()) } returns "✓ Wrote 7 chars to .b4scratch/x.sh"
            coEvery { shell.executeFile(any(), any(), any(), any()) } returns "✓ devshell-1"

            val tc = ToolCall(
                domain = "coding",
                method = "shell",
                arguments = mutableMapOf(
                    "script" to "echo hi",
                    "scriptPath" to ".b4scratch/x.sh",
                    "interpreter" to "sh",
                    "timeoutSeconds" to 30,
                    "workingDir" to "/project",
                )
            )

            val result = executor.callFunctionOn(tc, target)

            coVerify { fs.writeFile(".b4scratch/x.sh", "echo hi") }
            coVerify { shell.executeFile(".b4scratch/x.sh", "sh", 30L, "/project") }
            assertEquals("✓ devshell-1", result.value)
        }

        @Test
        @DisplayName("shell with script defaults to a .b4scratch destination")
        fun testShellScriptDefaultPath() = runBlocking {
            coEvery { fs.writeFile(any(), any()) } returns "✓ Wrote"
            coEvery { shell.executeFile(any(), any(), any(), any()) } returns "✓ devshell-2"

            val tc = ToolCall(
                domain = "coding",
                method = "shell",
                arguments = mutableMapOf("script" to "echo hi")
            )

            executor.callFunctionOn(tc, target)

            val windows = System.getProperty("os.name").lowercase().contains("win")
            val expectedSuffix = if (windows) ".cmd" else ".sh"
            coVerify {
                fs.writeFile(
                    match { it.startsWith(".b4scratch/shell-") && it.endsWith(expectedSuffix) },
                    "echo hi",
                )
            }
            coVerify { shell.executeFile(match { it.endsWith(expectedSuffix) }, null, 120L, null) }
        }

        @Test
        @DisplayName("command and script are mutually exclusive")
        fun testShellCommandAndScriptAreExclusive() = runBlocking {
            val tc = ToolCall(
                domain = "coding",
                method = "shell",
                arguments = mutableMapOf("command" to "echo hi", "script" to "echo hi")
            )

            val result = executor.callFunctionOn(tc, target)

            assertNotNull(result.exception)
            assertTrue(result.exception?.cause?.message?.contains("mutually exclusive") == true, "${result.exception}")
            coVerify(exactly = 0) { fs.writeFile(any(), any()) }
        }

        @Test
        @DisplayName("shell requires command or script")
        fun testShellRequiresCommandOrScript() = runBlocking {
            val tc = ToolCall(domain = "coding", method = "shell", arguments = mutableMapOf())

            val result = executor.callFunctionOn(tc, target)

            assertNotNull(result.exception)
            assertTrue(result.exception?.cause?.message?.contains("Missing required parameter 'command'") == true)
        }

        @Test
        @DisplayName("a failed script write is returned and the file is not executed")
        fun testShellScriptWriteFailureShortCircuits() = runBlocking {
            val refusal = "Error: PATH_OUTSIDE_WORKSPACE — path escapes the workspace"
            coEvery { fs.writeFile(any(), any()) } returns refusal

            val tc = ToolCall(
                domain = "coding",
                method = "shell",
                arguments = mutableMapOf("script" to "echo hi", "scriptPath" to "../escape.sh")
            )

            val result = executor.callFunctionOn(tc, target)

            assertEquals(refusal, result.value)
            coVerify(exactly = 0) { shell.executeFile(any(), any(), any(), any()) }
        }

        @Test
        @DisplayName("a leading BOM is stripped before the script is written")
        fun testShellScriptStripsLeadingBom() = runBlocking {
            coEvery { fs.writeFile(any(), any()) } returns "✓ Wrote"
            coEvery { shell.executeFile(any(), any(), any(), any()) } returns "✓"

            val tc = ToolCall(
                domain = "coding",
                method = "shell",
                arguments = mutableMapOf(
                    "script" to "\uFEFFecho hi",
                    "scriptPath" to ".b4scratch/x.sh",
                )
            )

            executor.callFunctionOn(tc, target)

            coVerify { fs.writeFile(".b4scratch/x.sh", "echo hi") }
        }

        @Test
        @DisplayName("scriptPath and interpreter require script, not command")
        fun testShellScriptOnlyParametersRequireScript() = runBlocking {
            val withPath = ToolCall(
                domain = "coding",
                method = "shell",
                arguments = mutableMapOf("command" to "echo hi", "scriptPath" to ".b4scratch/x.sh")
            )
            val pathResult = executor.callFunctionOn(withPath, target)
            assertNotNull(pathResult.exception)
            assertTrue(
                pathResult.exception?.cause?.message?.contains("require 'script'") == true,
                "${pathResult.exception}",
            )

            val withInterpreter = ToolCall(
                domain = "coding",
                method = "shell",
                arguments = mutableMapOf("command" to "echo hi", "interpreter" to "sh")
            )
            val interpreterResult = executor.callFunctionOn(withInterpreter, target)
            assertNotNull(interpreterResult.exception)
            assertTrue(
                interpreterResult.exception?.cause?.message?.contains("require 'script'") == true,
                "${interpreterResult.exception}",
            )

            coVerify(exactly = 0) { shell.execute(any(), any(), any(), any(), any()) }
        }

        @Test
        @DisplayName("shellOutput calls shell.readOutput with sessionId and offset")
        fun testShellOutput() = runBlocking {
            every { shell.readOutput(any(), any()) } returns "session output"

            val tc = ToolCall(
                domain = "coding",
                method = "shellOutput",
                arguments = mutableMapOf("sessionId" to "shell-42")
            )

            val result = executor.callFunctionOn(tc, target)
            verify { shell.readOutput("shell-42", 0L) }
            assertEquals("session output", result.value)
        }

        @Test
        @DisplayName("shellOutput passes a byte offset for background sessions")
        fun testShellOutputWithOffset() = runBlocking {
            every { shell.readOutput(any(), any()) } returns "[session: devshell-1] nextOffset=120"

            val tc = ToolCall(
                domain = "coding",
                method = "shellOutput",
                arguments = mutableMapOf("sessionId" to "devshell-1", "offset" to 100L)
            )

            executor.callFunctionOn(tc, target)
            verify { shell.readOutput("devshell-1", 100L) }
        }

        @Test
        @DisplayName("shellKill calls shell.kill with sessionId")
        fun testShellKill() = runBlocking {
            every { shell.kill(any()) } returns "Session 'devshell-2': state=KILLED, treeGone=true"

            val tc = ToolCall(
                domain = "coding",
                method = "shellKill",
                arguments = mutableMapOf("sessionId" to "devshell-2")
            )

            val result = executor.callFunctionOn(tc, target)
            verify { shell.kill("devshell-2") }
            assertTrue((result.value as String).contains("KILLED"))
        }

        @Test
        @DisplayName("shellKill of an unknown session becomes a failed call")
        fun testShellKillUnknownSessionFails() = runBlocking {
            every { shell.kill(any()) } returns
                "Error: No session found with ID 'nope' — nothing was killed."

            val tc = ToolCall(
                domain = "coding",
                method = "shellKill",
                arguments = mutableMapOf("sessionId" to "nope")
            )

            val result = executor.callFunctionOn(tc, target)
            assertNotNull(result.exception)
            assertTrue(
                result.exception?.cause?.message?.contains("No session found") == true,
                "${result.exception}",
            )
        }

        @Test
        @DisplayName("shellWait calls shell.waitFor with the given timeout")
        fun testShellWait() = runBlocking {
            coEvery { shell.waitFor(any(), any()) } returns "state=COMPLETED exitCode=0"

            val tc = ToolCall(
                domain = "coding",
                method = "shellWait",
                arguments = mutableMapOf("sessionId" to "devshell-3", "timeoutSeconds" to 30L)
            )

            val result = executor.callFunctionOn(tc, target)
            coVerify { shell.waitFor("devshell-3", 30L) }
            assertEquals("state=COMPLETED exitCode=0", result.value)
        }

        @Test
        @DisplayName("shellWait defaults to a 120s bound")
        fun testShellWaitDefaultTimeout() = runBlocking {
            coEvery { shell.waitFor(any(), any()) } returns "state=RUNNING"

            val tc = ToolCall(
                domain = "coding",
                method = "shellWait",
                arguments = mutableMapOf("sessionId" to "devshell-4")
            )

            executor.callFunctionOn(tc, target)
            coVerify { shell.waitFor("devshell-4", 120L) }
        }

        @Test
        @DisplayName("shellStatus calls shell.getStatus with sessionId")
        fun testShellStatus() = runBlocking {
            every { shell.getStatus(any()) } returns "running"

            val tc = ToolCall(
                domain = "coding",
                method = "shellStatus",
                arguments = mutableMapOf("sessionId" to "shell-7")
            )

            val result = executor.callFunctionOn(tc, target)
            verify { shell.getStatus("shell-7") }
            assertEquals("running", result.value)
        }

        @Test
        @DisplayName("shellList calls shell.listSessions")
        fun testShellList() = runBlocking {
            every { shell.listSessions() } returns "2 active sessions"

            val tc = ToolCall(
                domain = "coding",
                method = "shellList",
                arguments = mutableMapOf()
            )

            val result = executor.callFunctionOn(tc, target)
            verify { shell.listSessions() }
            assertEquals("2 active sessions", result.value)
        }

        @Test
        @DisplayName("shellSetEnv calls shell.setEnv and returns confirmation")
        fun testShellSetEnv() = runBlocking {
            every { shell.setEnv(any(), any()) } returns Unit

            val tc = ToolCall(
                domain = "coding",
                method = "shellSetEnv",
                arguments = mutableMapOf("name" to "JAVA_HOME", "value" to "/usr/lib/jvm/java-17")
            )

            val result = executor.callFunctionOn(tc, target)
            verify { shell.setEnv("JAVA_HOME", "/usr/lib/jvm/java-17") }
            assertTrue((result.value as String).contains("Environment variable set"))
        }

        @Test
        @DisplayName("toolsDetect returns available tools when found")
        fun testToolsDetect() = runBlocking {
            every { shell.detectAvailableTools() } returns setOf("git", "mvn", "node", "cargo")

            val tc = ToolCall(
                domain = "coding",
                method = "toolsDetect",
                arguments = mutableMapOf()
            )

            val result = executor.callFunctionOn(tc, target)
            verify { shell.detectAvailableTools() }
            assertEquals("Available tools: cargo, git, mvn, node", result.value)
        }

        @Test
        @DisplayName("toolsDetect returns message when no tools found")
        fun testToolsDetectEmpty() = runBlocking {
            every { shell.detectAvailableTools() } returns emptySet()

            val tc = ToolCall(
                domain = "coding",
                method = "toolsDetect",
                arguments = mutableMapOf()
            )

            val result = executor.callFunctionOn(tc, target)
            assertEquals("No dev tools detected on PATH", result.value)
        }

        @Test
        @DisplayName("projectType calls shell.detectProjectType")
        fun testProjectType() = runBlocking {
            every { shell.detectProjectType() } returns "maven"

            val tc = ToolCall(
                domain = "coding",
                method = "projectType",
                arguments = mutableMapOf()
            )

            val result = executor.callFunctionOn(tc, target)
            verify { shell.detectProjectType() }
            assertEquals("Project type: maven", result.value)
        }
    }

    // ==================== File system methods ====================

    @Nested
    @DisplayName("File system methods")
    inner class FileSystemMethods {

        // --- suspend FS methods use coEvery / coVerify ---

        @Test
        @DisplayName("read calls fs.readFile with path")
        fun testRead() = runBlocking {
            coEvery { fs.readFileText(any()) } returns CodingAgentFileSystem.TextRead("file content")

            val tc = ToolCall(
                domain = "coding",
                method = "read",
                arguments = mutableMapOf("path" to "src/main.kt")
            )

            val result = executor.callFunctionOn(tc, target)
            coVerify { fs.readFileText("src/main.kt") }
            assertEquals("file content", result.value)
        }

        @Test
        @DisplayName("read announces a lenient decode in the tool output, not in the file content")
        fun testReadAnnouncesLenientDecode() = runBlocking {
            // A GBK log (a Chinese `拒绝访问。` from cmd.exe) is decoded leniently, so the model has
            // to know the non-ASCII part may be re-coded. The note belongs to this layer: `readFile`
            // also feeds parsers (VERSION / pom.xml / verify's trap check), where a leading note
            // would corrupt the value.
            coEvery { fs.readFileText(any()) } returns CodingAgentFileSystem.TextRead("拒绝访问。", recoded = true)

            val tc = ToolCall(
                domain = "coding",
                method = "read",
                arguments = mutableMapOf("path" to "dump.err")
            )

            val text = executor.callFunctionOn(tc, target).value as String
            assertTrue(text.contains("not valid UTF-8"), "the decode must be announced: $text")
            assertTrue(text.endsWith("拒绝访问。"), "the note leads, the decoded content follows: $text")
        }

        @Test
        @DisplayName("readLines calls fs.readFileLines with defaults")
        fun testReadLinesDefaults() = runBlocking {
            coEvery { fs.readFileLinesText(any(), any(), any()) } returns CodingAgentFileSystem.TextRead("lines 1-10")

            val tc = ToolCall(
                domain = "coding",
                method = "readLines",
                arguments = mutableMapOf("path" to "log.txt")
            )

            val result = executor.callFunctionOn(tc, target)
            coVerify { fs.readFileLinesText("log.txt", 1, -1) }
            assertEquals("lines 1-10", result.value)
        }

        @Test
        @DisplayName("readLines calls fs.readFileLines with explicit line range")
        fun testReadLinesWithRange() = runBlocking {
            coEvery { fs.readFileLinesText(any(), any(), any()) } returns CodingAgentFileSystem.TextRead("lines 5-15")

            val tc = ToolCall(
                domain = "coding",
                method = "readLines",
                arguments = mutableMapOf("path" to "log.txt", "startLine" to "5", "endLine" to "15")
            )

            val result = executor.callFunctionOn(tc, target)
            coVerify { fs.readFileLinesText("log.txt", 5, 15) }
            assertEquals("lines 5-15", result.value)
        }

        @Test
        @DisplayName("read with startLine/endLine routes to fs.readFileLines")
        fun testReadWithLineRange() = runBlocking {
            coEvery { fs.readFileLinesText(any(), any(), any()) } returns CodingAgentFileSystem.TextRead("lines 5-15")

            val tc = ToolCall(
                domain = "coding",
                method = "read",
                arguments = mutableMapOf("path" to "src/main.kt", "startLine" to "5", "endLine" to "15")
            )

            val result = executor.callFunctionOn(tc, target)
            coVerify { fs.readFileLinesText("src/main.kt", 5, 15) }
            assertEquals("lines 5-15", result.value)
        }

        @Test
        @DisplayName("scaffold plugin maps 'name' to pluginName")
        fun testScaffoldPluginNameMapping() = runBlocking {
            // Fixed, version-independent sample — tests must not track the
            // repo's current project version.
            coEvery { fs.readFile(any()) } returns "4.13.4-SNAPSHOT"

            val tc = ToolCall(
                domain = "coding",
                method = "scaffold",
                arguments = mutableMapOf(
                    "type" to "plugin",
                    "name" to "browser4-pageinfo",
                    "domain" to "pageinfo",
                    "basePackage" to "ai.platon.pulsar.pageinfo",
                    "toolMethod" to "extractPageInfo",
                    "toolDescription" to "Extract page info"
                )
            )

            val result = executor.callFunctionOn(tc, target)
            val output = result.value.toString()
            assertTrue(output.contains("=== File: pom.xml ==="))
            assertTrue(output.contains("<artifactId>browser4-pageinfo</artifactId>"))
            assertTrue(output.contains("PageinfoAutoConfiguration"))
        }

        @Test
        @DisplayName("scaffold plugin fails loudly when the repo VERSION file is unreadable")
        fun testScaffoldPluginFailsLoudlyWithoutVersion() = runBlocking {
            // No hardcoded fallback version: when the caller cannot determine the
            // project version (VERSION unreadable), scaffolding must fail loudly
            // instead of emitting a plugin pinned to a stale version.
            coEvery { fs.readFile(any()) } returns ""

            val tc = ToolCall(
                domain = "coding",
                method = "scaffold",
                arguments = mutableMapOf(
                    "type" to "plugin",
                    "name" to "browser4-pageinfo",
                    "domain" to "pageinfo",
                    "basePackage" to "ai.platon.pulsar.pageinfo",
                    "toolMethod" to "extractPageInfo",
                    "toolDescription" to "Extract page info"
                )
            )

            val result = executor.callFunctionOn(tc, target)
            val exception = result.exception
            assertNotNull(exception, "scaffold must fail when VERSION is unreadable")
            assertTrue(
                exception!!.message.orEmpty().contains("pdkVersion"),
                "error must point at the missing pdkVersion: ${exception.message}"
            )
        }

        @Test
        @DisplayName("scaffoldToDir writes scaffold files into the workspace dir")
        fun testScaffoldToDirWritesFiles() = runBlocking {
            coEvery { fs.readFile(any()) } returns "4.13.4-SNAPSHOT"
            coEvery { fs.writeFile(any(), any()) } returns "written"

            val tc = ToolCall(
                domain = "coding",
                method = "scaffoldToDir",
                arguments = mutableMapOf(
                    "type" to "plugin",
                    "dir" to "browser4-plugins/browser4-wordcount",
                    "name" to "browser4-wordcount",
                    "domain" to "wordcount",
                    "basePackage" to "ai.platon.pulsar.wordcount",
                    "toolMethod" to "countWords",
                    "toolDescription" to "Count words"
                )
            )

            val result = executor.callFunctionOn(tc, target)
            val output = result.value.toString()
            assertTrue(output.contains("✓ Scaffolded plugin into browser4-plugins/browser4-wordcount"), output)
            assertTrue(output.contains("browser4-plugins/browser4-wordcount/pom.xml"), output)
            coVerify { fs.writeFile("browser4-plugins/browser4-wordcount/pom.xml", any()) }
            coVerify { fs.writeFile(match { it.endsWith("META-INF/browser4-plugin.json") }, any()) }
        }

        @Test
        @DisplayName("scaffoldToDir registers the module in the aggregator pom and verifies when asked")
        fun testScaffoldToDirRegistersModuleAndVerifies() = runBlocking {
            coEvery { fs.readFile(any()) } returnsMany listOf(
                "4.13.4-SNAPSHOT", // VERSION
                "<modules>\n    </modules>" // browser4-plugins/pom.xml
            )
            coEvery { fs.writeFile(any(), any()) } returns "✓ Wrote 10 chars"
            coEvery { fs.resolvePathString(any()) } returns "/workspace/browser4-plugins/browser4-wordcount"

            val tc = ToolCall(
                domain = "coding",
                method = "scaffoldToDir",
                arguments = mutableMapOf(
                    "type" to "plugin",
                    "dir" to "browser4-plugins/browser4-wordcount",
                    "name" to "browser4-wordcount",
                    "domain" to "wordcount",
                    "basePackage" to "ai.platon.pulsar.wordcount",
                    "toolMethod" to "countWords",
                    "toolDescription" to "Count words",
                    "verify" to "true"
                )
            )

            val result = executor.callFunctionOn(tc, target)
            val output = result.value.toString()
            assertTrue(output.contains("✓ Scaffolded plugin into browser4-plugins/browser4-wordcount"), output)
            // The new module is appended to the browser4-plugins aggregator pom.
            coVerify { fs.writeFile("browser4-plugins/pom.xml", match { it.contains("<module>browser4-wordcount</module>") }) }
            assertTrue(output.contains("✓ Registered module browser4-wordcount in browser4-plugins/pom.xml"), output)
            // verify=true runs the plugin validator and appends its report.
            assertTrue(output.contains("--- Plugin validation ---"), output)
        }

        @Test
        @DisplayName("scaffoldToDir copies the FIRST module line indent instead of creeping +4 per scaffold")
        fun testScaffoldToDirUsesFirstModuleIndent() = runBlocking {
            // P2.1 regression: taking the LAST module line made the indent creep
            // 8 → 12 → 16 spaces on every scaffold.
            coEvery { fs.readFile(any()) } returnsMany listOf(
                "4.13.4-SNAPSHOT", // VERSION
                "<modules>\n        <module>browser4-captcha</module>\n    </modules>", // aggregator (8-space base)
                "Error: unreadable", // ModuleMap.kt
            )
            coEvery { fs.writeFile(any(), any()) } returns "✓ Wrote"

            val tc = ToolCall(
                domain = "coding",
                method = "scaffoldToDir",
                arguments = mutableMapOf(
                    "type" to "plugin",
                    "dir" to "browser4-plugins/browser4-wordcount",
                    "name" to "browser4-wordcount",
                )
            )

            executor.callFunctionOn(tc, target)
            coVerify {
                fs.writeFile(
                    "browser4-plugins/pom.xml",
                    match {
                        it.contains("\n        <module>browser4-wordcount</module>\n    </modules>") &&
                            !it.contains("            <module>") &&
                            !it.contains("                <module>")
                    }
                )
            }
        }

        @Test
        @DisplayName("scaffoldToDir auto-completes all four DEPENDENTS reverse edges in ModuleMap")
        fun testScaffoldToDirCompletesDependentsEdges() = runBlocking {
            // P2.4 regression: DEPENDENTS was left to the agent to hand-edit, so
            // any -am build failed on ModuleMapDriftE2ETest in the window between
            // aggregator registration and the manual edit.
            val moduleMap = """
                object ModuleMap {
                    val MODULES = listOf(
                        "browser4-agentic",
                        "browser4-plugins",
                    )
                    val DEPENDENTS: Map<String, List<String>> = mapOf(
                        "browser4-agentic" to listOf(
                            "browser4-rest",
                        ),
                        "browser4-core/browser4-protocol" to listOf(
                            "browser4-rest",
                        ),
                        "browser4-core/browser4-skeleton" to listOf(
                            "browser4-rest",
                        ),
                        "browser4-pdk" to listOf(
                            "browser4-pdk/browser4-pdk-test-plugin",
                        ),
                    )
                }
            """.trimIndent()
            coEvery { fs.readFile(any()) } returnsMany listOf(
                "4.13.4-SNAPSHOT", // VERSION
                "<modules>\n    </modules>", // aggregator
                moduleMap, // ModuleMap.kt
            )
            coEvery { fs.writeFile(any(), any()) } returns "✓ Wrote"

            val tc = ToolCall(
                domain = "coding",
                method = "scaffoldToDir",
                arguments = mutableMapOf(
                    "type" to "plugin",
                    "dir" to "browser4-plugins/browser4-wordcount",
                    "name" to "browser4-wordcount",
                )
            )

            val result = executor.callFunctionOn(tc, target)
            val output = result.value.toString()
            assertTrue(
                output.contains("Added browser4-plugins/browser4-wordcount to 4 DEPENDENTS reverse edges"),
                output
            )
            coVerify {
                fs.writeFile(
                    match { it.endsWith("ModuleMap.kt") },
                    match { written ->
                        Regex("\"browser4-plugins/browser4-wordcount\",").findAll(written).count() == 5
                    }
                )
            }
        }

        @Test
        @DisplayName("scaffold with verify does not treat verify as a template param")
        fun testScaffoldAcceptsVerifyFlag() = runBlocking {
            coEvery { fs.readFile(any()) } returns ""

            val tc = ToolCall(
                domain = "coding",
                method = "scaffold",
                arguments = mutableMapOf(
                    "type" to "skill",
                    "name" to "demo",
                    "verify" to "true"
                )
            )

            val result = executor.callFunctionOn(tc, target)
            val output = result.value.toString()
            // The skill scaffold is returned as single content, verify is ignored.
            assertTrue(output.contains("name: demo"), output)
        }

        @Test
        @DisplayName("write calls fs.writeFile with path and content")
        fun testWrite() = runBlocking {
            coEvery { fs.writeFile(any(), any()) } returns "written"

            val tc = ToolCall(
                domain = "coding",
                method = "write",
                arguments = mutableMapOf("path" to "out.txt", "content" to "hello world")
            )

            val result = executor.callFunctionOn(tc, target)
            coVerify { fs.writeFile("out.txt", "hello world") }
            assertEquals("written", result.value)
        }

        @Test
        @DisplayName("write(mode=append) calls fs.appendFile with path and content")
        fun testWriteAppendMode() = runBlocking {
            coEvery { fs.appendFile(any(), any()) } returns "appended"

            val tc = ToolCall(
                domain = "coding",
                method = "write",
                arguments = mutableMapOf(
                    "path" to "log.txt",
                    "content" to "new entry\n",
                    "mode" to "append",
                )
            )

            val result = executor.callFunctionOn(tc, target)
            coVerify { fs.appendFile("log.txt", "new entry\n") }
            assertEquals("appended", result.value)
        }

        @Test
        @DisplayName("write rejects an unknown mode instead of silently overwriting")
        fun testWriteUnknownMode() = runBlocking {
            val tc = ToolCall(
                domain = "coding",
                method = "write",
                arguments = mutableMapOf(
                    "path" to "log.txt",
                    "content" to "new entry\n",
                    "mode" to "prepend",
                )
            )

            val result = executor.callFunctionOn(tc, target)
            assertTrue(result.exception?.cause is IllegalArgumentException, "result: $result")
            assertTrue(
                result.exception?.cause?.message?.contains("Unknown mode 'prepend'") == true,
                result.exception?.cause?.message,
            )
        }

        @Test
        @DisplayName("replace calls fs.replaceInFile with all args")
        fun testReplace() = runBlocking {
            coEvery { fs.replaceInFile(any(), any(), any(), any()) } returns "3 replacements"

            val tc = ToolCall(
                domain = "coding",
                method = "replace",
                arguments = mutableMapOf(
                    "path" to "config.yaml",
                    "oldStr" to "localhost",
                    "newStr" to "prod.example.com",
                    "count" to "1"
                )
            )

            val result = executor.callFunctionOn(tc, target)
            coVerify { fs.replaceInFile("config.yaml", "localhost", "prod.example.com", 1) }
            assertEquals("3 replacements", result.value)
        }

        @Test
        @DisplayName("replace defaults count to -1 (replace all)")
        fun testReplaceDefaultCount() = runBlocking {
            coEvery { fs.replaceInFile(any(), any(), any(), any()) } returns "all replaced"

            val tc = ToolCall(
                domain = "coding",
                method = "replace",
                arguments = mutableMapOf(
                    "path" to "file.txt",
                    "oldStr" to "foo",
                    "newStr" to "bar"
                )
            )

            executor.callFunctionOn(tc, target)
            coVerify { fs.replaceInFile("file.txt", "foo", "bar", -1) }
        }

        @Test
        @DisplayName("delete calls fs.delete with path, recursive defaults to false")
        fun testDeleteDefaults() = runBlocking {
            coEvery { fs.delete(any(), any()) } returns "deleted"

            val tc = ToolCall(
                domain = "coding",
                method = "delete",
                arguments = mutableMapOf("path" to "temp.txt")
            )

            val result = executor.callFunctionOn(tc, target)
            coVerify { fs.delete("temp.txt", false) }
            assertEquals("deleted", result.value)
        }

        @Test
        @DisplayName("delete calls fs.delete with recursive=true")
        fun testDeleteRecursive() = runBlocking {
            coEvery { fs.delete(any(), any()) } returns "deleted recursively"

            val tc = ToolCall(
                domain = "coding",
                method = "delete",
                arguments = mutableMapOf("path" to "build/", "recursive" to "true")
            )

            executor.callFunctionOn(tc, target)
            coVerify { fs.delete("build/", true) }
        }

        @Test
        @DisplayName("mkdir calls fs.mkdir with path")
        fun testMkdir() = runBlocking {
            coEvery { fs.mkdir(any()) } returns "created"

            val tc = ToolCall(
                domain = "coding",
                method = "mkdir",
                arguments = mutableMapOf("path" to "src/main/kotlin")
            )

            val result = executor.callFunctionOn(tc, target)
            coVerify { fs.mkdir("src/main/kotlin") }
            assertEquals("created", result.value)
        }

        @Test
        @DisplayName("copy calls fs.copy with source and dest")
        fun testCopy() = runBlocking {
            coEvery { fs.copy(any(), any()) } returns "copied"

            val tc = ToolCall(
                domain = "coding",
                method = "copy",
                arguments = mutableMapOf("source" to "a.txt", "dest" to "b.txt")
            )

            val result = executor.callFunctionOn(tc, target)
            coVerify { fs.copy("a.txt", "b.txt") }
            assertEquals("copied", result.value)
        }

        @Test
        @DisplayName("move calls fs.move with source and dest")
        fun testMove() = runBlocking {
            coEvery { fs.move(any(), any()) } returns "moved"

            val tc = ToolCall(
                domain = "coding",
                method = "move",
                arguments = mutableMapOf("source" to "old.txt", "dest" to "new.txt")
            )

            val result = executor.callFunctionOn(tc, target)
            coVerify { fs.move("old.txt", "new.txt") }
            assertEquals("moved", result.value)
        }

        @Test
        @DisplayName("listDir calls fs.listDir with defaults")
        fun testListDirDefaults() = runBlocking {
            coEvery { fs.listDir(any(), any(), any(), any()) } returns "4 items"

            val tc = ToolCall(
                domain = "coding",
                method = "listDir",
                arguments = mutableMapOf()
            )

            val result = executor.callFunctionOn(tc, target)
            coVerify { fs.listDir(".", 1, any(), any()) }
            assertEquals("4 items", result.value)
        }

        @Test
        @DisplayName("listDir calls fs.listDir with explicit path and maxDepth")
        fun testListDirWithArgs() = runBlocking {
            coEvery { fs.listDir(any(), any(), any(), any()) } returns "12 items"

            val tc = ToolCall(
                domain = "coding",
                method = "listDir",
                arguments = mutableMapOf("path" to "src/", "maxDepth" to "3")
            )

            val result = executor.callFunctionOn(tc, target)
            coVerify { fs.listDir("src/", 3, any(), any()) }
            assertEquals("12 items", result.value)
        }

        @Test
        @DisplayName("glob calls fs.glob with pattern")
        fun testGlob() = runBlocking {
            coEvery { fs.glob(any()) } returns "5 matches"

            val tc = ToolCall(
                domain = "coding",
                method = "glob",
                arguments = mutableMapOf("pattern" to "src/**/*.kt")
            )

            val result = executor.callFunctionOn(tc, target)
            coVerify { fs.glob("src/**/*.kt") }
            assertEquals("5 matches", result.value)
        }

        @Test
        @DisplayName("grep calls fs.grep with defaults")
        fun testGrepDefaults() = runBlocking {
            coEvery { fs.grep(any(), any(), any(), any(), any()) } returns "3 matches"

            val tc = ToolCall(
                domain = "coding",
                method = "grep",
                arguments = mutableMapOf("pattern" to "TODO")
            )

            val result = executor.callFunctionOn(tc, target)
            coVerify { fs.grep("TODO", ".", "*", false, CodingAgentFileSystem.DEFAULT_GREP_LIMIT) }
            assertEquals("3 matches", result.value)
        }

        @Test
        @DisplayName("grep calls fs.grep with all args")
        fun testGrepWithArgs() = runBlocking {
            coEvery { fs.grep(any(), any(), any(), any(), any()) } returns "1 match"

            val tc = ToolCall(
                domain = "coding",
                method = "grep",
                arguments = mutableMapOf(
                    "pattern" to "class\\s+\\w+",
                    "path" to "src/",
                    "filePattern" to "*.kt",
                    "ignoreCase" to "true"
                )
            )

            executor.callFunctionOn(tc, target)
            coVerify { fs.grep("class\\s+\\w+", "src/", "*.kt", true, CodingAgentFileSystem.DEFAULT_GREP_LIMIT) }
        }

        @Test
        @DisplayName("grep passes an explicit match limit")
        fun testGrepLimit() = runBlocking {
            coEvery { fs.grep(any(), any(), any(), any(), any()) } returns "1 match"

            val tc = ToolCall(
                domain = "coding",
                method = "grep",
                arguments = mutableMapOf("pattern" to "TODO", "limit" to 25)
            )

            executor.callFunctionOn(tc, target)
            coVerify { fs.grep("TODO", ".", "*", false, 25) }
        }

        @Test
        @DisplayName("diff calls fs.diff with path")
        fun testDiff() = runBlocking {
            coEvery { fs.diff(any()) } returns "--- a/file.txt\n+++ b/file.txt"

            val tc = ToolCall(
                domain = "coding",
                method = "diff",
                arguments = mutableMapOf("path" to "file.txt")
            )

            val result = executor.callFunctionOn(tc, target)
            coVerify { fs.diff("file.txt") }
            assertEquals("--- a/file.txt\n+++ b/file.txt", result.value)
        }

        // --- non-suspend FS methods use every / verify ---

        @Test
        @DisplayName("stat calls fs.fileInfo with path")
        fun testStat() = runBlocking {
            every { fs.fileInfo(any()) } returns "size: 1024 bytes"

            val tc = ToolCall(
                domain = "coding",
                method = "stat",
                arguments = mutableMapOf("path" to "pom.xml")
            )

            val result = executor.callFunctionOn(tc, target)
            verify { fs.fileInfo("pom.xml") }
            assertEquals("size: 1024 bytes", result.value)
        }

        @Test
        @DisplayName("changeSummary calls fs.changeSummary")
        fun testChangeSummary() = runBlocking {
            every { fs.changeSummary() } returns "2 files changed"

            val tc = ToolCall(
                domain = "coding",
                method = "changeSummary",
                arguments = mutableMapOf()
            )

            val result = executor.callFunctionOn(tc, target)
            verify { fs.changeSummary() }
            assertEquals("2 files changed", result.value)
        }

        @Test
        @DisplayName("languages calls fs.detectLanguages and formats output")
        fun testLanguages() = runBlocking {
            every { fs.detectLanguages() } returns mapOf("Kotlin" to 42, "Rust" to 15, "Java" to 8)

            val tc = ToolCall(
                domain = "coding",
                method = "languages",
                arguments = mutableMapOf()
            )

            val result = executor.callFunctionOn(tc, target)
            verify { fs.detectLanguages() }
            val value = result.value as String
            assertTrue(value.contains("Kotlin: 42 files"))
            assertTrue(value.contains("Rust: 15 files"))
            assertTrue(value.contains("Java: 8 files"))
        }

        @Test
        @DisplayName("languages returns message when no source files")
        fun testLanguagesEmpty() = runBlocking {
            every { fs.detectLanguages() } returns emptyMap()

            val tc = ToolCall(
                domain = "coding",
                method = "languages",
                arguments = mutableMapOf()
            )

            val result = executor.callFunctionOn(tc, target)
            assertEquals("No source files detected", result.value)
        }

        @Test
        @DisplayName("workspaceRoot calls fs.getWorkspaceRoot")
        fun testWorkspaceRoot() = runBlocking {
            every { fs.getWorkspaceRoot() } answers { "/home/user/project" }

            val tc = ToolCall(
                domain = "coding",
                method = "workspaceRoot",
                arguments = mutableMapOf()
            )

            val result = executor.callFunctionOn(tc, target)
            verify { fs.getWorkspaceRoot() }
            assertEquals("/home/user/project", result.value)
        }
    }

    // ==================== Error handling ====================

    @Nested
    @DisplayName("Error handling")
    inner class ErrorHandling {

        @Test
        @DisplayName("wrong domain throws IllegalArgumentException")
        fun testWrongDomain() = runBlocking {
            val tc = ToolCall(
                domain = "wrong",
                method = "shell",
                arguments = mutableMapOf("command" to "echo hello")
            )

            val result = executor.callFunctionOn(tc, target)
            assertNotNull(result.exception)
        }

        @Test
        @DisplayName("blank function name throws IllegalArgumentException")
        fun testBlankFunctionName() = runBlocking {
            val tc = ToolCall(
                domain = "coding",
                method = "",
                arguments = mutableMapOf()
            )

            val result = executor.callFunctionOn(tc, target)
            assertNotNull(result.exception)
        }

        @Test
        @DisplayName("wrong receiver type throws IllegalArgumentException")
        fun testWrongReceiverType() = runBlocking {
            val tc = ToolCall(
                domain = "coding",
                method = "shell",
                arguments = mutableMapOf("command" to "echo hello")
            )

            val result = executor.callFunctionOn(tc, "wrong receiver type")
            assertNotNull(result.exception)
        }

        @Test
        @DisplayName("unsupported method returns exception with help")
        fun testUnsupportedMethod() = runBlocking {
            val tc = ToolCall(
                domain = "coding",
                method = "nonExistentMethod",
                arguments = mutableMapOf()
            )

            val result = executor.callFunctionOn(tc, target)
            assertNotNull(result.exception)
            assertTrue(result.exception?.cause?.message?.contains("Unsupported") == true)
        }

        @Test
        @DisplayName("missing required parameter for shell returns exception")
        fun testMissingRequiredShellParam() = runBlocking {
            val tc = ToolCall(
                domain = "coding",
                method = "shell",
                arguments = mutableMapOf() // missing "command"
            )

            val result = executor.callFunctionOn(tc, target)
            assertNotNull(result.exception)
            assertTrue(result.exception?.cause?.message?.contains("command") == true)
        }

        @Test
        @DisplayName("missing required parameter for read returns exception")
        fun testMissingRequiredReadParam() = runBlocking {
            val tc = ToolCall(
                domain = "coding",
                method = "read",
                arguments = mutableMapOf() // missing "path"
            )

            val result = executor.callFunctionOn(tc, target)
            assertNotNull(result.exception)
            assertTrue(result.exception?.cause?.message?.contains("path") == true)
        }

        @Test
        @DisplayName("missing required parameter for write returns exception")
        fun testMissingRequiredWriteParam() = runBlocking {
            val tc = ToolCall(
                domain = "coding",
                method = "write",
                arguments = mutableMapOf("path" to "out.txt") // missing "content"
            )

            val result = executor.callFunctionOn(tc, target)
            assertNotNull(result.exception)
            assertTrue(result.exception?.cause?.message?.contains("content") == true)
        }

        @Test
        @DisplayName("extraneous parameter returns exception")
        fun testExtraneousParameter() = runBlocking {
            val tc = ToolCall(
                domain = "coding",
                method = "read",
                arguments = mutableMapOf("path" to "f.txt", "unknown" to "value")
            )

            val result = executor.callFunctionOn(tc, target)
            assertNotNull(result.exception)
            assertTrue(result.exception?.cause?.message?.contains("Extraneous") == true)
        }
    }

    // ==================== Help methods ====================

    @Nested
    @DisplayName("Help methods")
    inner class HelpMethods {

        @Test
        @DisplayName("help() returns all tool descriptions")
        fun testHelp() {
            val help = executor.help()

            assertNotNull(help)
            assertTrue(help.isNotBlank())
            assertTrue(help.contains("Execute a shell command"))
            assertTrue(help.contains("Read a file's content"))
        }

        @Test
        @DisplayName("help(shell) returns shell tool help")
        fun testHelpShell() {
            val help = executor.help("shell")

            assertNotNull(help)
            assertTrue(help.contains("Execute a shell command"))
        }

        @Test
        @DisplayName("help(read) returns read tool help")
        fun testHelpRead() {
            val help = executor.help("read")

            assertNotNull(help)
            assertTrue(help.contains("Read a file's content"))
        }

        @Test
        @DisplayName("help(write) returns write tool help")
        fun testHelpWrite() {
            val help = executor.help("write")

            assertNotNull(help)
            assertTrue(help.contains("Write content to a file"))
        }

        @Test
        @DisplayName("help for all registered methods is non-blank")
        fun testHelpForAllMethods() {
            val methods = listOf(
                "shell", "shellOutput", "shellStatus", "shellKill", "shellWait", "shellList", "shellSetEnv",
                "toolsDetect", "projectType",
                "read", "readLines", "write", "replace", "delete", "mkdir", "checksum",
                "copy", "move", "listDir", "glob", "grep", "stat", "diff",
                "changeSummary", "languages", "workspaceRoot",
                "scaffold", "scaffoldToDir",
            )

            methods.forEach { method ->
                val help = executor.help(method)
                assertNotNull(help, "Help for '$method' should not be null")
                assertTrue(help.isNotBlank(), "Help for '$method' should not be blank")
            }
        }

        @Test
        @DisplayName("help(unknownMethod) returns empty string")
        fun testHelpUnknown() {
            assertEquals("", executor.help("unknownMethod"))
        }
    }

    // ==================== Properties ====================

    @Nested
    @DisplayName("Properties")
    inner class Properties {

        @Test
        @DisplayName("domain is 'coding'")
        fun testDomain() {
            assertEquals("coding", executor.domain)
        }

        @Test
        @DisplayName("receiverClass is CodingToolExecutor.Target")
        fun testReceiverClass() {
            assertEquals(CodingToolExecutor.Target::class, executor.receiverClass)
        }

        @Test
        @DisplayName("getToolSpecs returns 59 registered specs")
        fun testToolSpecsCount() {
            val specs = executor.getToolSpecs()
            assertEquals(59, specs.size)
        }

        @Test
        @DisplayName("getToolSpecs contains all expected methods")
        fun testToolSpecsKeys() {
            val specs = executor.getToolSpecs()
            val expectedMethods = setOf(
                "shell", "shellOutput", "shellStatus", "shellKill", "shellWait", "shellList", "shellSetEnv",
                "toolsDetect", "projectType", "permissions", "explain", "requestAccess",
                // `readFiles` (bounded multi-file read) belongs in the middle of the read family:
                // it was added by 9dd0cc0c5f and this golden list was not updated with it, which
                // left the module suite red until the assertion was told the truth.
                "read", "readLines", "readFiles", "write", "replace", "delete", "mkdir", "checksum",
                "copy", "move", "listDir", "glob", "grep", "stat", "diff",
                "changeSummary", "languages", "workspaceRoot",
                "scaffold", "scaffoldToDir", "validate",
                "replaceRegex", "editLines", "insertAfter", "revert",
                "diagnostics", "symbols", "references", "lspServers",
                "runCode", "runCodeLanguages",
                "mvnBuild", "scaffoldFromExample", "scaffoldFlow", "ktSymbols", "ktReferences", "ktInheritance",
                "impact", "trapCheck", "verify", "resumeDevTask", "devTask", "moduleGraph", "protect",
                "tokenStats", "estimateTokens", "classInfo"
            )
            assertEquals(expectedMethods, specs.keys)
        }

        @Test
        @DisplayName("each toolSpec has non-blank description")
        fun testToolSpecsDescriptions() {
            executor.getToolSpecs().forEach { (method, spec) ->
                assertNotNull(spec.description, "Description for '$method' should not be null")
                assertTrue(spec.description?.isNotBlank() == true, "Description for '$method' should not be blank")
            }
        }
    }

    // ==================== Governance tools (trapCheck, repo-consistency) ====================

    @Nested
    @DisplayName("Governance tools")
    inner class GovernanceTools {

        @TempDir
        lateinit var tempDir: java.nio.file.Path

        @Test
        @DisplayName("trapCheck flags CDP pitfalls in driver code")
        fun testTrapCheckFlags() = runBlocking {
            coEvery { fs.readFile(any()) } returns
                "session.send(Input.dispatchMouseEvent, mapOf(\"type\" to \"mouseWheel\"))"

            val tc = ToolCall(
                domain = "coding",
                method = "trapCheck",
                arguments = mutableMapOf("path" to "PulsarWebDriver.kt")
            )

            val result = executor.callFunctionOn(tc, target)
            val value = result.value as String
            assertTrue(value.contains("[crbug-444929150]"), value)
            coVerify { fs.readFile("PulsarWebDriver.kt") }
        }

        @Test
        @DisplayName("explain reports ALLOW for an in-workspace path and DENY for an outside path")
        fun testExplainBoundary() = runBlocking {
            val realFs = CodingAgentFileSystem(tempDir)
            val realTarget = CodingToolExecutor.Target(shell, realFs)

            val inside = executor.callFunctionOn(
                ToolCall("coding", "explain", mutableMapOf("path" to "src/main.kt")),
                realTarget,
            )
            assertNull(inside.exception, "explain failed: ${inside.exception}")
            val insideValue = inside.value as String
            assertTrue(insideValue.contains("File-system boundary") && insideValue.contains("ALLOW"), insideValue)
            assertTrue(insideValue.contains("Shell boundary") && insideValue.contains("ALLOW"), insideValue)

            val outsidePath = tempDir.parent.resolve("outside-workspace.kt").toString()
            val outside = executor.callFunctionOn(
                ToolCall("coding", "explain", mutableMapOf("path" to outsidePath, "method" to "write")),
                realTarget,
            )
            assertNull(outside.exception, "explain failed: ${outside.exception}")
            val outsideValue = outside.value as String
            assertTrue(outsideValue.contains("Effect: fs.write"), outsideValue)
            assertTrue(outsideValue.contains("File-system boundary") && outsideValue.contains("DENY"), outsideValue)
        }

        @Test
        @DisplayName("trapCheck passes through file read errors")
        fun testTrapCheckReadError() = runBlocking {
            coEvery { fs.readFile(any()) } returns "Error: File not found: missing.kt"

            val tc = ToolCall(
                domain = "coding",
                method = "trapCheck",
                arguments = mutableMapOf("path" to "missing.kt")
            )

            val result = executor.callFunctionOn(tc, target)
            assertEquals("Error: File not found: missing.kt", result.value)
        }

        @Test
        @DisplayName("validate repo-consistency passes for a consistent workspace")
        fun testValidateRepoConsistencyPass() = runBlocking {
            val root = tempDir
            java.nio.file.Files.writeString(root.resolve("VERSION"), "4.13.4-SNAPSHOT\n")
            java.nio.file.Files.writeString(root.resolve("pom.xml"), rootPomXml)
            java.nio.file.Files.createDirectories(root.resolve("browser4-dependencies"))
            java.nio.file.Files.writeString(root.resolve("browser4-dependencies/pom.xml"), bomPomXml)
            for (m in listOf("browser4-core", "browser4-rest")) {
                java.nio.file.Files.createDirectories(root.resolve(m))
                java.nio.file.Files.writeString(root.resolve("$m/pom.xml"), "<project/>\n")
            }

            val realFs = CodingAgentFileSystem(root)
            val realTarget = CodingToolExecutor.Target(shell, realFs)
            val tc = ToolCall(
                domain = "coding",
                method = "validate",
                arguments = mutableMapOf("type" to "repo-consistency")
            )

            val result = executor.callFunctionOn(tc, realTarget)
            assertNull(result.exception, "executor failed: ${result.exception}")
            val value = result.value as String
            assertTrue(value.contains("All checks passed"), value)
        }

        @Test
        @DisplayName("validate repo-consistency reports version drift")
        fun testValidateRepoConsistencyDrift() = runBlocking {
            val root = tempDir
            java.nio.file.Files.writeString(root.resolve("VERSION"), "4.13.4-SNAPSHOT\n")
            java.nio.file.Files.writeString(
                root.resolve("pom.xml"), rootPomXml.replace("4.13.4-SNAPSHOT", "4.99.0"))
            java.nio.file.Files.createDirectories(root.resolve("browser4-dependencies"))
            java.nio.file.Files.writeString(root.resolve("browser4-dependencies/pom.xml"), bomPomXml)
            for (m in listOf("browser4-core", "browser4-rest")) {
                java.nio.file.Files.createDirectories(root.resolve(m))
                java.nio.file.Files.writeString(root.resolve("$m/pom.xml"), "<project/>\n")
            }

            val realFs = CodingAgentFileSystem(root)
            val realTarget = CodingToolExecutor.Target(shell, realFs)
            val tc = ToolCall(
                domain = "coding",
                method = "validate",
                arguments = mutableMapOf("type" to "repo-consistency")
            )

            val result = executor.callFunctionOn(tc, realTarget)
            assertNull(result.exception, "executor failed: ${result.exception}")
            val value = result.value as String
            assertTrue(value.contains("Root pom version"), value)
            assertTrue(value.contains("does not match VERSION"), value)
        }

        @Test
        @DisplayName("devTask renders an executable plan from a task description")
        fun testDevTaskPlan() = runBlocking {
            val tc = ToolCall(
                domain = "coding",
                method = "devTask",
                arguments = mutableMapOf(
                    "task" to "fix the mouseWheel race in PulsarWebDriver.kt " +
                        "under browser4-core/browser4-browser/src/main/kotlin")
            )

            val result = executor.callFunctionOn(tc, target)
            val value = result.value as String
            assertTrue(value.contains("Dev task plan"), value)
            assertTrue(value.contains("coding.trapCheck"), value)
            assertTrue(value.contains("coding.mvnBuild"), value)
            assertTrue(value.contains("repo-consistency"), value)
            assertFalse(value.contains("Verification"), "verify=false must not run checks")
        }

        @Test
        @DisplayName("devTask with verify runs compile and repo-consistency checks")
        fun testDevTaskVerify() = runBlocking {
            val root = tempDir
            java.nio.file.Files.writeString(root.resolve("VERSION"), "4.13.4-SNAPSHOT\n")
            java.nio.file.Files.writeString(root.resolve("pom.xml"), rootPomXml)
            java.nio.file.Files.createDirectories(root.resolve("browser4-dependencies"))
            java.nio.file.Files.writeString(root.resolve("browser4-dependencies/pom.xml"), bomPomXml)
            for (m in listOf("browser4-core", "browser4-rest")) {
                java.nio.file.Files.createDirectories(root.resolve(m))
                java.nio.file.Files.writeString(root.resolve("$m/pom.xml"), "<project/>\n")
            }
            coEvery { shell.executeRaw(any(), any(), any(), any()) } returns
                ShellResult("s1", "mvn -pl browser4-rest -am compile -DskipTests -q", 0, "compiled", "", 100)

            val realFs = CodingAgentFileSystem(root)
            val realTarget = CodingToolExecutor.Target(shell, realFs)
            val tc = ToolCall(
                domain = "coding",
                method = "devTask",
                arguments = mutableMapOf(
                    "task" to "change the controller in browser4-rest/src/main/kotlin/XController.kt",
                    "verify" to "true")
            )

            val result = executor.callFunctionOn(tc, realTarget)
            assertNull(result.exception, "executor failed: ${result.exception}")
            val value = result.value as String
            assertTrue(value.contains("Verification"), value)
            assertTrue(value.contains("compile browser4-rest"), value)
            // The machine verdict is the contract (plan P0.1/P0.2).
            val verdictJson = ai.platon.pulsar.coding.VerificationReport.extractJson(value)
            assertNotNull(verdictJson, value)
            val verdict = com.fasterxml.jackson.databind.ObjectMapper().readTree(verdictJson)
            assertEquals(true, verdict["passed"].asBoolean(), value)
            val names = verdict["checks"].map { it["name"].asText() }
            assertFalse(names.contains("test"), "runTests=false must not run tests: $names")
            assertFalse(value.contains("tests on"), "runTests=false must not run tests")
        }

        @Test
        @DisplayName("devTask verify builds the new plugin module, not a same-depth DEPENDENTS key")
        fun testDevTaskVerifyTargetsNewPluginModule() = runBlocking {
            // P1.1 execution-phase regression: verify previously compiled
            // browser4-core/browser4-protocol (a DEPENDENTS key) and reported a
            // false-positive "Build succeeded" for a plugin that did not exist yet.
            // The workspace is an EMPTY temp dir, so the live pom scan finds
            // nothing and planning falls back to the static ModuleMap snapshot.
            coEvery { shell.executeRaw(any(), any(), any(), any()) } returns
                ShellResult("s1", "compile", 0, "compiled", "", 100)

            val realFs = CodingAgentFileSystem(tempDir)
            val realTarget = CodingToolExecutor.Target(shell, realFs)
            val tc = ToolCall(
                domain = "coding",
                method = "devTask",
                arguments = mutableMapOf(
                    "task" to "在 browser4-agentic、browser4-core/browser4-protocol、browser4-core/browser4-skeleton、" +
                        "browser4-pdk 的 DEPENDENTS 补 browser4-plugins/browser4-testprobe，并补 TestprobeConfigTest",
                    "verify" to "true",
                    "runTests" to "true",
                )
            )

            val result = executor.callFunctionOn(tc, realTarget)
            assertNull(result.exception, "executor failed: ${result.exception}")
            val value = result.value as String
            assertTrue(value.contains("compile browser4-plugins/browser4-testprobe"), value)
            assertFalse(
                value.contains("compile browser4-core/browser4-protocol"),
                "verification must not compile a DEPENDENTS key: $value"
            )
            // runTests captures the actual command line.
            coVerify {
                shell.executeRaw(
                    match { it.contains("-pl browser4-plugins/browser4-testprobe") &&
                        !it.contains("browser4-core/browser4-protocol") },
                    any(), any(), any()
                )
            }
        }

        @Test
        @DisplayName("devTask with runTests executes the module test suite")
        fun testDevTaskRunTests() = runBlocking {
            val root = tempDir
            java.nio.file.Files.writeString(root.resolve("VERSION"), "4.13.4-SNAPSHOT\n")
            java.nio.file.Files.writeString(root.resolve("pom.xml"), rootPomXml)
            java.nio.file.Files.createDirectories(root.resolve("browser4-dependencies"))
            java.nio.file.Files.writeString(root.resolve("browser4-dependencies/pom.xml"), bomPomXml)
            for (m in listOf("browser4-core", "browser4-rest")) {
                java.nio.file.Files.createDirectories(root.resolve(m))
                java.nio.file.Files.writeString(root.resolve("$m/pom.xml"), "<project/>\n")
            }
            coEvery { shell.executeRaw(any(), any(), any(), any()) } answers {
                val cmd = firstArg<String>()
                ShellResult("s1", cmd, 0,
                    if (cmd.contains("mvn test")) "Tests run: 12, Failures: 0" else "compiled", "", 100)
            }

            val realFs = CodingAgentFileSystem(root)
            val realTarget = CodingToolExecutor.Target(shell, realFs)
            val tc = ToolCall(
                domain = "coding",
                method = "devTask",
                arguments = mutableMapOf(
                    "task" to "change the controller in browser4-rest/src/main/kotlin/XController.kt " +
                        "and add a regression test XControllerTest",
                    "verify" to "true",
                    "runTests" to "true")
            )

            val result = executor.callFunctionOn(tc, realTarget)
            assertNull(result.exception, "executor failed: ${result.exception}")
            val value = result.value as String
            assertTrue(value.contains("test browser4-rest"), value)
            assertTrue(value.contains("-Dtest=XControllerTest"),
                "test run must scope to the named test class: $value")
            coVerify {
                shell.executeRaw(
                    match { it.contains("mvn test") && it.contains("-Dtest=XControllerTest") },
                    any(), any(), any()
                )
            }
        }

        @Test
        @DisplayName("scaffoldFromExample with a directory extracts a multi-file skeleton")
        fun testScaffoldFromExampleDir() = runBlocking {
            val root = tempDir
            val pluginDir = root.resolve("browser4-plugins/browser4-seo")
            java.nio.file.Files.createDirectories(pluginDir.resolve("src/main/kotlin/a/b/tools"))
            java.nio.file.Files.createDirectories(pluginDir.resolve("src/main/kotlin/a/b/config"))
            java.nio.file.Files.writeString(pluginDir.resolve("pom.xml"),
                "<project>\n  <artifactId>browser4-seo</artifactId>\n</project>\n")
            java.nio.file.Files.writeString(
                pluginDir.resolve("src/main/kotlin/a/b/tools/SeoToolExecutor.kt"),
                "package a.b.tools\n\nopen class SeoToolExecutor {\n    override val domain = \"seo\"\n}\n")
            java.nio.file.Files.writeString(
                pluginDir.resolve("src/main/kotlin/a/b/config/SeoAutoConfiguration.kt"),
                "package a.b.config\n\nimport a.b.tools.SeoToolExecutor\n\n" +
                    "open class SeoAutoConfiguration {\n    fun executors() = listOf(SeoToolExecutor())\n}\n")

            val realFs = CodingAgentFileSystem(root)
            val realTarget = CodingToolExecutor.Target(shell, realFs)
            val tc = ToolCall(
                domain = "coding",
                method = "scaffoldFromExample",
                arguments = mutableMapOf(
                    "path" to "browser4-plugins/browser4-seo",
                    "className" to "WeatherToolExecutor",
                    "basePackage" to "a.b")
            )

            val result = executor.callFunctionOn(tc, realTarget)
            assertNull(result.exception, "executor failed: ${result.exception}")
            val value = result.value as String
            assertTrue(value.contains("Multi-file skeleton generated"), value)
            assertTrue(value.contains("=== File: pom.xml ==="), value)
            assertTrue(value.contains("<artifactId>"), value)
            assertTrue(value.contains("open class WeatherToolExecutor"), value)
            assertTrue(value.contains("listOf(WeatherToolExecutor())"),
                "cross-file reference must follow the rename: $value")
        }

        @Test
        @DisplayName("moduleGraph reports the live pom graph and drift")
        fun testModuleGraph() = runBlocking {
            val root = tempDir
            java.nio.file.Files.writeString(root.resolve("pom.xml"),
                "<project>\n  <artifactId>browser4</artifactId>\n  <packaging>pom</packaging>\n</project>\n")
            java.nio.file.Files.createDirectories(root.resolve("browser4-coding"))
            java.nio.file.Files.writeString(root.resolve("browser4-coding/pom.xml"),
                "<project>\n  <artifactId>browser4-coding</artifactId>\n</project>\n")
            java.nio.file.Files.createDirectories(root.resolve("browser4-agentic"))
            java.nio.file.Files.writeString(root.resolve("browser4-agentic/pom.xml"),
                "<project>\n  <artifactId>browser4-agentic</artifactId>\n  <dependencies>\n" +
                    "    <dependency>\n      <groupId>ai.platon.pulsar</groupId>\n      <artifactId>browser4-coding</artifactId>\n" +
                    "    </dependency>\n  </dependencies>\n</project>\n")

            val realFs = CodingAgentFileSystem(root)
            val realTarget = CodingToolExecutor.Target(shell, realFs)
            val tc = ToolCall(
                domain = "coding",
                method = "moduleGraph",
                arguments = mutableMapOf("module" to "browser4-coding")
            )

            val result = executor.callFunctionOn(tc, realTarget)
            assertNull(result.exception, "executor failed: ${result.exception}")
            val value = result.value as String
            assertTrue(value.contains("Module: browser4-coding"), value)
            assertTrue(value.contains("browser4-agentic"), "dependent must be reported: $value")
            assertTrue(value.contains("affects (transitively)"), value)
        }

        @Test
        @DisplayName("moduleGraph without module lists the whole graph")
        fun testModuleGraphAll() = runBlocking {
            val root = tempDir
            java.nio.file.Files.createDirectories(root.resolve("browser4-coding"))
            java.nio.file.Files.writeString(root.resolve("browser4-coding/pom.xml"),
                "<project>\n  <artifactId>browser4-coding</artifactId>\n</project>\n")

            val realFs = CodingAgentFileSystem(root)
            val realTarget = CodingToolExecutor.Target(shell, realFs)
            val tc = ToolCall(
                domain = "coding",
                method = "moduleGraph",
                arguments = mutableMapOf()
            )

            val result = executor.callFunctionOn(tc, realTarget)
            assertNull(result.exception, "executor failed: ${result.exception}")
            val value = result.value as String
            assertTrue(value.contains("Module graph: 1 modules"), value)
            assertTrue(value.contains("browser4-coding"), value)
        }

        @Test
        @DisplayName("protect toggles session protection through the executor")
        fun testProtect() = runBlocking {
            val root = tempDir
            java.nio.file.Files.writeString(root.resolve("secret.txt"), "hidden\n")
            val realFs = CodingAgentFileSystem(root)
            val realTarget = CodingToolExecutor.Target(shell, realFs)

            val on = ToolCall("coding", "protect", mutableMapOf("path" to "secret.txt", "on" to "true"))
            val onResult = executor.callFunctionOn(on, realTarget)
            assertTrue((onResult.value as String).contains("Protected"), "result: ${onResult.value}")
            assertTrue(realFs.replaceInFile("secret.txt", "hidden", "x").contains("protected"))

            val list = ToolCall("coding", "protect", mutableMapOf())
            val listResult = executor.callFunctionOn(list, realTarget)
            assertTrue((listResult.value as String).contains("secret.txt"), "result: ${listResult.value}")

            val off = ToolCall("coding", "protect", mutableMapOf("path" to "secret.txt", "on" to "false"))
            executor.callFunctionOn(off, realTarget)
            assertTrue(realFs.replaceInFile("secret.txt", "hidden", "ok").contains("Replaced"))
        }

        @Test
        @DisplayName("ktReferences scope=module scans cross-file usages")
        fun testKtReferencesModuleScope() = runBlocking {
            val root = tempDir
            java.nio.file.Files.createDirectories(root.resolve("src/main/kotlin/a/b"))
            java.nio.file.Files.writeString(root.resolve("src/main/kotlin/a/b/Executor.kt"),
                "package a.b\n\nopen class Executor {\n    fun doWork() { }\n}\n")
            java.nio.file.Files.writeString(root.resolve("src/main/kotlin/a/b/Caller.kt"),
                "package a.b\n\nclass Caller {\n    fun run() {\n        Executor().doWork()\n    }\n}\n")

            val realFs = CodingAgentFileSystem(root)
            val realTarget = CodingToolExecutor.Target(shell, realFs)
            val tc = ToolCall(
                domain = "coding",
                method = "ktReferences",
                arguments = mutableMapOf(
                    "path" to "src/main/kotlin/a/b/Executor.kt",
                    "symbol" to "doWork",
                    "scope" to "module")
            )

            val result = executor.callFunctionOn(tc, realTarget)
            assertNull(result.exception, "executor failed: ${result.exception}")
            val value = result.value as String
            assertTrue(value.contains("Caller.kt"), value)
            assertTrue(value.contains("doWork()"), value)
            assertFalse(value.contains("Executor.kt:"), "declaring file must be excluded: $value")
        }

        @Test
        @DisplayName("ktInheritance walks the chain across the module")
        fun testKtInheritance() = runBlocking {
            val root = tempDir
            java.nio.file.Files.createDirectories(root.resolve("src/main/kotlin/a/b"))
            java.nio.file.Files.writeString(root.resolve("src/main/kotlin/a/b/Base.kt"),
                "package a.b\n\nopen class Base { }\n")
            java.nio.file.Files.writeString(root.resolve("src/main/kotlin/a/b/Child.kt"),
                "package a.b\n\nopen class Child : Base() {\n    override val domain = \"x\"\n}\n")

            val realFs = CodingAgentFileSystem(root)
            val realTarget = CodingToolExecutor.Target(shell, realFs)
            val tc = ToolCall(
                domain = "coding",
                method = "ktInheritance",
                arguments = mutableMapOf("path" to "src/main/kotlin/a/b/Child.kt")
            )

            val result = executor.callFunctionOn(tc, realTarget)
            assertNull(result.exception, "executor failed: ${result.exception}")
            val value = result.value as String
            assertTrue(value.contains("Child → Base"), value)
        }

        private val rootPomXml = """
            <project>
                <artifactId>browser4</artifactId>
                <version>4.13.4-SNAPSHOT</version>
                <packaging>pom</packaging>
                <modules>
                    <module>browser4-dependencies</module>
                    <module>browser4-core</module>
                    <module>browser4-rest</module>
                </modules>
            </project>
        """.trimIndent()

        private val bomPomXml = """
            <project>
                <artifactId>browser4-dependencies</artifactId>
                <version>4.13.4-SNAPSHOT</version>
                <packaging>pom</packaging>
            </project>
        """.trimIndent()
    }
}



