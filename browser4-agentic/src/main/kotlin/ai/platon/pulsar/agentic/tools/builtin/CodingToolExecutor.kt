package ai.platon.pulsar.agentic.tools.builtin

import ai.platon.pulsar.coding.AccessApprovals
import ai.platon.pulsar.coding.AccessPreset
import ai.platon.pulsar.coding.AccessRequest
import ai.platon.pulsar.coding.AccessState
import ai.platon.pulsar.coding.AdditionalDirs
import ai.platon.pulsar.coding.AgentAccessPolicy
import ai.platon.pulsar.coding.ArtifactScaffolds
import ai.platon.pulsar.coding.ArtifactValidator
import ai.platon.pulsar.coding.Authorizer
import ai.platon.pulsar.coding.CdpTrapCheck
import ai.platon.pulsar.coding.CodeRunner
import ai.platon.pulsar.coding.CodingAgentFileSystem
import ai.platon.pulsar.coding.CodingAgentShell
import ai.platon.pulsar.coding.CodingComponents
import ai.platon.pulsar.coding.CodingWorkspace
import ai.platon.pulsar.coding.Decision
import ai.platon.pulsar.coding.DevFlowScaffolds
import ai.platon.pulsar.coding.DevTaskCheckpoint
import ai.platon.pulsar.coding.DevTaskCheckpointStore
import ai.platon.pulsar.coding.DevTaskStepResult
import ai.platon.pulsar.coding.DevTaskStepSnapshot
import ai.platon.pulsar.coding.DevTaskPlanner
import ai.platon.pulsar.coding.Effect
import ai.platon.pulsar.coding.LanguageServerManager
import ai.platon.pulsar.coding.KotlinSemanticIndexer
import ai.platon.pulsar.coding.MavenBuildSupport
import ai.platon.pulsar.coding.ModuleGraph
import ai.platon.pulsar.coding.ModuleMap
import ai.platon.pulsar.coding.PermissionAudit
import ai.platon.pulsar.coding.ReadablePaths
import ai.platon.pulsar.coding.RepoConsistencyReporter
import ai.platon.pulsar.coding.RepoLock
import ai.platon.pulsar.coding.Request
import ai.platon.pulsar.coding.SkeletonExtractor
import ai.platon.pulsar.coding.TokenEstimator
import ai.platon.pulsar.coding.TaskWorkspaces
import ai.platon.pulsar.coding.ToolAccessDeniedException
import ai.platon.pulsar.coding.CodingTokenStats
import ai.platon.pulsar.coding.ValidationResult
import ai.platon.pulsar.coding.VerificationReport
import ai.platon.pulsar.coding.VerificationRunner
import ai.platon.pulsar.coding.ModuleResolver
import ai.platon.pulsar.coding.WorkspaceIsolation
import ai.platon.pulsar.coding.WorkspaceMirror
import ai.platon.pulsar.coding.Target as CodingTarget
import ai.platon.pulsar.coding.sandbox.ExecutionSandboxes
import ai.platon.pulsar.agentic.model.ToolCall
import ai.platon.pulsar.agentic.model.ToolSpec
import ai.platon.pulsar.agentic.model.TcEvaluate
import ai.platon.pulsar.agentic.tools.CustomToolRegistry
import ai.platon.pulsar.agentic.tools.specs.ToolCallSpecificationRenderer
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.nio.file.Files
import java.nio.file.Path
import kotlin.reflect.KClass

/**
 * Unified coding tool executor that provides an agent with shell access,
 * filesystem access, and code-oriented operations.
 *
 * Domain: `coding`
 *
 * This executor composes [CodingAgentShell] and [CodingAgentFileSystem] to give
 * the agent a complete development environment: run commands, read/write files,
 * search the codebase, manage git, and execute builds/tests.
 *
 * ## Supported Methods
 *
 * ### Shell (via CodingAgentShell)
 * - `shell(command, timeoutSeconds?, workingDir?, background?)` — Execute any allowed dev command;
 *   `background=true` returns a session handle instead of blocking (start → poll → kill/wait)
 * - `shell(script, scriptPath?, interpreter?, timeoutSeconds?, workingDir?)` — Write a script
 *   through [CodingAgentFileSystem] and execute the file (multi-line/large scripts, one call)
 * - `shellOutput(sessionId, offset?)` — Read output of a previous command (from `offset` for a
 *   background session)
 * - `shellStatus(sessionId)` — Get status of a previous command
 * - `shellKill(sessionId)` — Terminate a background session's process tree
 * - `shellWait(sessionId, timeoutSeconds?)` — Block until a background session finishes
 * - `shellList()` — List all shell sessions
 * - `shellSetEnv(name, value)` — Set persistent env var
 * - `toolsDetect()` — Report available dev tools
 * - `projectType()` — Detect project type
 *
 * ### File System (via CodingAgentFileSystem)
 * - `read(path)` — Read a text file
 * - `readLines(path, startLine, endLine)` — Read specific lines
 * - `write(path, content)` — Write/create a file
 * - `append(path, content)` — Append to a file
 * - `replace(path, oldStr, newStr)` — Replace text in a file
 * - `delete(path, recursive?)` — Delete a file or directory
 * - `mkdir(path)` — Create directory
 * - `copy(source, dest)` — Copy file/directory
 * - `move(source, dest)` — Move/rename file/directory
 * - `listDir(path?, maxDepth?)` — List directory contents
 * - `glob(pattern)` — Find files by glob pattern
 * - `grep(pattern, path?, filePattern?, ignoreCase?, limit?)` — Search file contents
 * - `stat(path)` — Get file/directory info
 * - `diff(path)` — Show changes since snapshot
 * - `changeSummary()` — Show all tracked changes
 * - `languages()` — Detect programming languages in workspace
 *
 * ### Artifact Scaffolding & Validation
 * - `scaffold(type, ...)` — Generate template for plugin/skill/js/script
 * - `validate(type, path)` — Validate a plugin dir, skill file, JS file, or script file
 *
 * ### Token Statistics
 * - `tokenStats(reset?)` — Report token usage of coding tool calls (per method)
 * - `estimateTokens(text)` — Estimate the token count of a text
 */
class CodingToolExecutor : AbstractToolExecutor() {

    override val domain = "coding"

    private val logger = org.slf4j.LoggerFactory.getLogger(CodingToolExecutor::class.java)

    override val receiverClass: KClass<*> = CodingToolExecutor.Target::class

    /**
     * Lazily-created LSP client bound to the workspace root of the first fs
     * target it sees. Servers are started on demand and idle-reaped.
     */
    @Volatile
    private var languageServer: LanguageServerManager? = null

    private fun lsp(fs: CodingAgentFileSystem): LanguageServerManager {
        return languageServer ?: synchronized(this) {
            languageServer ?: LanguageServerManager(fs.workspaceRoot).also { languageServer = it }
        }
    }

    /** Sandboxed code runner for `coding.runCode`. Stateless, safe to share. */
    private val codeRunner = CodeRunner()

    /** Maven build wrapper for Browser4 self-development (`coding.mvnBuild`). */
    private val mavenBuild = MavenBuildSupport()

    /**
     * Deterministic verification authority (`coding.verify`): aggregates
     * compile / test / repo-consistency / trapCheck into one structured
     * [VerificationReport] the finish gate and the CLI can consume.
     */
    private val verification = VerificationRunner(mavenBuild)

    /** JSON rendering for structured sidecars (`verdict` / `--json` output). */
    private val jsonMapper = com.fasterxml.jackson.databind.ObjectMapper()

    /** Zero-dependency Kotlin symbol/reference extraction (`coding.ktSymbols`/`ktReferences`). */
    private val kotlinIndexer = KotlinSemanticIndexer()

    /**
     * Token statistics for all coding tool calls executed by this executor
     * (input = serialized arguments, output = result text). Exposed to the
     * agent via `coding.tokenStats`.
     */
    val tokenStats = CodingTokenStats()

    /** Meta tools that must not be recorded (they exist to report on the rest). */
    private val metaMethods = setOf("tokenStats", "estimateTokens")

    /** Sequence for default `.b4scratch/shell-*` script names (unique within this executor). */
    private val scriptSequence = java.util.concurrent.atomic.AtomicLong()

    /**
     * Default destination for `coding.shell(script=…)`: `.b4scratch/` is scratch, so the write
     * is not counted as a deliverable by the finish gate. The platform shell's extension picks
     * the default interpreter (`cmd` on Windows, `sh` elsewhere).
     */
    private fun defaultScriptPath(): String {
        val ext = if (System.getProperty("os.name").lowercase().contains("win")) "cmd" else "sh"
        return ".b4scratch/shell-${System.currentTimeMillis()}-${scriptSequence.incrementAndGet()}.$ext"
    }

    /**
     * Whether the script will be run by a POSIX shell — the only case where CRLF has to be
     * normalized before the write. Mirrors `CodingAgentShell.interpreterPrefixFor`: an explicit
     * interpreter decides by its program name, otherwise `.sh`/`.bash` and any unknown extension
     * fall back to `sh` on POSIX, while `.py`/`.js`/`.ps1` keep their own line-ending tolerance.
     */
    private fun posixShellNeedsLf(scriptPath: String, interpreter: String?): Boolean {
        if (System.getProperty("os.name").lowercase().contains("win")) return false
        val explicit = interpreter?.trim()?.takeIf { it.isNotEmpty() }
        if (explicit != null) {
            val program = explicit.substringBefore(' ').substringAfterLast('/').substringAfterLast('\\')
            return program.lowercase() in setOf("sh", "bash")
        }
        val fileName = scriptPath.trimEnd('/', '\\').substringAfterLast('/').substringAfterLast('\\')
        val ext = fileName.substringAfterLast('.', "").lowercase()
        return ext !in setOf("py", "js", "mjs", "cjs", "ps1", "bat", "cmd")
    }

    /**
     * Record token usage around every tool call, then delegate to the
     * abstract executor. Failed calls (exception carried in [TcEvaluate])
     * are counted with their error text as output.
     */
    override suspend fun callFunctionOn(tc: ToolCall, receiver: Any): TcEvaluate {
        if (tc.domain != domain || tc.method in metaMethods) {
            return super.callFunctionOn(tc, receiver)
        }
        val start = System.currentTimeMillis()
        val result = super.callFunctionOn(tc, receiver)
        tokenStats.record(
            method = tc.method,
            input = tc.arguments.toString(),
            output = result.value?.toString() ?: result.exception?.toString(),
            error = !result.success,
            millis = System.currentTimeMillis() - start,
        )
        return result
    }

    /**
     * Composite target that bundles the enhanced shell, the filesystem and the access policy.
     * Registered as a custom target in [AgentToolManager].
     *
     * Two shells are needed because `read-build` must run the project build while the model-facing
     * shell is disabled ([CodingComponents.buildShell]): [buildShell] backs
     * `mvnBuild`/`verify`/`devTask`, [shell] backs `coding.shell*`. Under [AccessPreset.FULL] they
     * are the same instance, exactly as before the policy existed.
     */
    data class Target(
        val shell: CodingAgentShell,
        val fs: CodingAgentFileSystem,
        /** The policy every dispatch of this target consults (E3 gate). */
        val policy: AgentAccessPolicy = AgentAccessPolicy.serverDefault,
        /** Internal build shell; `null` under [AccessPreset.READ]. Defaults to [shell]. */
        val buildShell: CodingAgentShell? = shell,
        /** Per-task operator approval queue (plan P4-1); `null` when no channel is attached. */
        val approvals: ai.platon.pulsar.coding.AccessApprovals? = null,
    )

    companion object {
        /**
         * Builds a [Target] rooted at [root] under [policy].
         *
         * Single construction point for the three agent entry paths (`AgentToolManager`,
         * `CodingToolExecutor.targetAt`, `MCPToolController`). The FULL profile keeps one shell
         * instance for both the model-facing and the build role.
         */
        fun target(
            root: java.nio.file.Path,
            policy: AgentAccessPolicy = AgentAccessPolicy.serverDefault,
            persistSnapshots: Boolean = false,
        ): Target {
            val shell = CodingComponents.shell(root, policy)
            return Target(
                shell = shell,
                fs = CodingComponents.fs(root, policy, persistSnapshots),
                policy = policy,
                buildShell = CodingComponents.buildShell(root, policy, modelShell = shell),
            )
        }
    }

    init {
        // --- Shell methods ---
        toolSpec["shell"] = ToolSpec(
            domain = domain, method = "shell",
            arguments = listOf(
                ToolSpec.Arg("command", "String", "null"),
                ToolSpec.Arg("timeoutSeconds", "Long", "120"),
                ToolSpec.Arg("workingDir", "String", "null"),
                ToolSpec.Arg(
                    "script", "String", "null",
                    "Script source to write to a file and run as a whole. Use instead of `command` " +
                        "for multi-line or large scripts: the text never travels on the command line, " +
                        "so neither cmd.exe's ~8 KB limit nor its first-line-only multi-line behaviour " +
                        "applies. A leading BOM is stripped; on POSIX, CRLF is normalized to LF for " +
                        "sh/bash. Mutually exclusive with `command`.",
                ),
                ToolSpec.Arg(
                    "scriptPath", "String", "null",
                    "Destination for `script` (default `.b4scratch/shell-<id>.<sh|cmd>`). The " +
                        "extension selects the interpreter (.py, .js, .ps1, .sh, .bat/.cmd). " +
                        "`.cmd`/`.bat` must stay ASCII-only on Windows (cmd.exe decodes batch files " +
                        "with the OEM code page, so non-ASCII is refused). " +
                        "A `.b4scratch/` path is scratch and is not counted as a deliverable.",
                ),
                ToolSpec.Arg(
                    "interpreter", "String", "null",
                    "Interpreter command prefix for `script` (e.g. \"python\", " +
                        "\"pwsh -NoProfile -File\"); default derives from the file extension.",
                ),
                ToolSpec.Arg(
                    "background", "Boolean", "false",
                    "Start the command and return its session handle immediately instead of " +
                        "blocking for the output. Use for long builds/tests/dev servers: the answer " +
                        "is `[session: devshell-N] state=RUNNING pid=… log=…`; then poll with " +
                        "`shellOutput(sessionId, offset)` (pass the previous `nextOffset`) and " +
                        "`shellStatus`, and end it with `shellKill` or block on `shellWait`. " +
                        "`timeoutSeconds` is then the process's maximum lifetime (up to 3600), not " +
                        "one call's budget. Only with `command` (not `script`).",
                ),
            ),
            returnType = "String",
            description = "Execute a shell command or a script file. Supports git, cargo, mvn, npm, python, node, javac, and hundreds more dev tools. Use for building, testing, running scripts, and version control. " +
                "Windows runs the command through cmd.exe (use Windows syntax: dir, type, cd /); Linux/macOS through sh -c. " +
                "Chaining with &&, ; and | is fine (every segment is checked). On Windows a single-line `if` is " +
                "supported — `if [not] exist <path> <cmd>`, `if [/i] [not] <a>==<b> <cmd>`, " +
                "`if [not] defined <var> <cmd>`, `if [not] errorlevel <n> <cmd>`, optionally `(<cmd>)` with one " +
                "`else (<cmd>)` — and the command behind the condition is validated like a top-level one. " +
                "A shape the checker cannot decompose (`for` loops, `else if`, nested blocks, goto/call " +
                "payloads) is handed to the platform shell verbatim, and the shell's own parse error is the " +
                "feedback; the command tier, blocked patterns, credentials/protected paths and the runtime " +
                "vetoes (killing or rebuilding this backend, mklink/ln/mount) still refuse. " +
                "LARGE OR MULTI-LINE SCRIPTS: pass `script` instead of `command` — the text is written " +
                "through the coding file system and executed as a file, so every line runs and the " +
                "command-line length is irrelevant. An inline `command` over the platform limit, or a " +
                "multi-line one on Windows, is refused before anything runs and points here. " +
                "Under `agent run --unrestricted` the command allow-list is lifted as well."
        )
        toolSpec["shellOutput"] = ToolSpec(
            domain = domain, method = "shellOutput",
            arguments = listOf(
                ToolSpec.Arg("sessionId", "String"),
                ToolSpec.Arg(
                    "offset", "Long", "0",
                    "Byte offset to resume from for a background session (`shell` with " +
                        "`background=true`). The answer's header reports `nextOffset` — pass it here " +
                        "to get only new output instead of the same head again. Ignored by " +
                        "synchronous sessions, which return their whole result."
                ),
            ),
            returnType = "String",
            description = "Read output of a shell command session. For a background session the " +
                "answer is a header (`state=`, `bytes=<read>/<total>`, `nextOffset=`, `stderr=`, " +
                "`dropped=` when the log cap was hit) followed by the stdout from `offset`; stderr " +
                "is included on the first read."
        )
        toolSpec["shellStatus"] = ToolSpec(
            domain = domain, method = "shellStatus",
            arguments = listOf(ToolSpec.Arg("sessionId", "String")),
            returnType = "String",
            description = "Get the status of a shell command session: state, exit code, pid, " +
                "duration and stream byte counts — without reading the output"
        )
        toolSpec["shellKill"] = ToolSpec(
            domain = domain, method = "shellKill",
            arguments = listOf(ToolSpec.Arg("sessionId", "String")),
            returnType = "String",
            description = "Terminate a session started with `background=true`: the process tree is " +
                "killed and the session is marked KILLED. Already-finished and unknown sessions " +
                "answer with text and kill nothing, so it is safe to call twice."
        )
        toolSpec["shellWait"] = ToolSpec(
            domain = domain, method = "shellWait",
            arguments = listOf(
                ToolSpec.Arg("sessionId", "String"),
                ToolSpec.Arg("timeoutSeconds", "Long", "120"),
            ),
            returnType = "String",
            description = "Block until a background session finishes or `timeoutSeconds` elapses, " +
                "then return its status and output tail. A timeout does not kill the process — the " +
                "answer stays `RUNNING`, so you can wait again, read more, or `shellKill`."
        )
        toolSpec["shellList"] = ToolSpec(
            domain = domain, method = "shellList",
            arguments = emptyList(),
            returnType = "String",
            description = "List all shell command sessions"
        )
        toolSpec["shellSetEnv"] = ToolSpec(
            domain = domain, method = "shellSetEnv",
            arguments = listOf(
                ToolSpec.Arg("name", "String"),
                ToolSpec.Arg("value", "String"),
            ),
            returnType = "String",
            description = "Set a persistent environment variable for shell commands"
        )
        toolSpec["toolsDetect"] = ToolSpec(
            domain = domain, method = "toolsDetect",
            arguments = emptyList(),
            returnType = "String",
            description = "Detect available development tools on PATH"
        )
        toolSpec["projectType"] = ToolSpec(
            domain = domain, method = "projectType",
            arguments = emptyList(),
            returnType = "String",
            description = "Detect the project type (rust, maven, node, etc.)"
        )
        toolSpec["permissions"] = ToolSpec(
            domain = domain, method = "permissions",
            arguments = emptyList(),
            returnType = "String",
            description = "Report what this run is allowed to read, write and execute: active preset, " +
                "workspace root, whether external paths/network/destructive operations are permitted, " +
                "which coding methods are denied, which files are protected, and whether the workspace " +
                "is mirrored/isolated. Call this before planning work when a tool call was refused — " +
                "it tells you which route is still allowed instead of guessing."
        )
        toolSpec["explain"] = ToolSpec(
            domain = domain, method = "explain",
            arguments = listOf(
                ToolSpec.Arg("path", "String"),
                ToolSpec.Arg("method", "String", "null"),
            ),
            returnType = "String",
            description = "Dry-run the workspace-boundary decision for a path without reading or " +
                "writing it. Reports whether the file-system (canonical, link-following) and the " +
                "shell (lexical, spelling-based) boundary would allow access, plus the audit code if " +
                "denied. Use this when a read/write/shell call was refused with PATH_OUTSIDE_WORKSPACE " +
                "to see exactly which boundary rejected it. Credential and protected-path rails are " +
                "reported separately because they are orthogonal guardrails, not capability scope."
        )
        toolSpec["requestAccess"] = ToolSpec(
            domain = domain, method = "requestAccess",
            arguments = listOf(
                ToolSpec.Arg("effect", "String"),
                ToolSpec.Arg("target", "String"),
                ToolSpec.Arg("reason", "String", "null"),
                ToolSpec.Arg("ttlSeconds", "Long", "null"),
            ),
            returnType = "String",
            description = "Ask the operator for a capability this preset does not grant (e.g. " +
                "effect=\"fs.write\" on a writable path, or \"fs.exec\" on a whitelisted program). " +
                "Returns immediately with {requestId, state:\"pending\", needed, alternatives}; it " +
                "never blocks the task. Same effect+target is deduplicated. When an operator " +
                "approves, the next call to the refused tool succeeds. Guardrails (denyTools, " +
                "protected/credential paths, the workspace boundary, the DEV_COMMANDS whitelist) " +
                "can never be approved away."
        )

        // --- File system methods ---
        toolSpec["read"] = ToolSpec(
            domain = domain, method = "read",
            arguments = listOf(ToolSpec.Arg("path", "String")),
            returnType = "String",
            description = "Read a file's content. Supports all text file types. Binary files show metadata only."
        )
        toolSpec["readLines"] = ToolSpec(
            domain = domain, method = "readLines",
            arguments = listOf(
                ToolSpec.Arg("path", "String"),
                ToolSpec.Arg("startLine", "Int", "1"),
                ToolSpec.Arg("endLine", "Int", "-1"),
            ),
            returnType = "String",
            description = "Read specific line range from a file"
        )
        toolSpec["readFiles"] = ToolSpec(
            domain = domain, method = "readFiles",
            arguments = listOf(
                ToolSpec.Arg(
                    "paths", "List<String>", null,
                    "Files to read, in order. A comma-separated string is accepted too.",
                ),
                ToolSpec.Arg("startLine", "Int", "1", "First line of every file."),
                ToolSpec.Arg(
                    "maxLinesPerFile", "Int", "60",
                    "Lines read per file; -1 reads from startLine to the end.",
                ),
                ToolSpec.Arg(
                    "maxTotalChars", "Int", "4000",
                    "Character budget for the whole reply (clamped to 4600 so the tool envelope never truncates it).",
                ),
            ),
            returnType = "String",
            description = "Read several files in ONE call, bounded per file and in total. " +
                "Use it for ANY batch of 2+ files you can already name — a glob's result, a sample " +
                "of several modules — instead of looping coding.readLines once per file. " +
                "The reply says which files the char budget skipped."
        )
        toolSpec["write"] = ToolSpec(
            domain = domain, method = "write",
            arguments = listOf(
                ToolSpec.Arg("path", "String"),
                ToolSpec.Arg("content", "String"),
                ToolSpec.Arg(
                    "mode", "String", "overwrite",
                    "overwrite (default) replaces the whole file; append adds content to the end " +
                        "and creates the file when it does not exist yet."
                ),
                ToolSpec.Arg("expectedChecksum", "String", "null"),
            ),
            returnType = "String",
            description = "Write content to a file (creates parent directories, overwrites existing). " +
                "Pass mode=\"append\" to append to the end instead of overwriting. Writes are atomic. " +
                "Pass expectedChecksum (from coding.checksum) to make the write optimistic: it fails " +
                "loudly when the file changed since it was read instead of overwriting someone else's edit."
        )
        toolSpec["checksum"] = ToolSpec(
            domain = domain, method = "checksum",
            arguments = listOf(ToolSpec.Arg("path", "String")),
            returnType = "String",
            description = "Content checksum of a file (`sha256:...`). Use it as write(expectedChecksum=…) " +
                "for optimistic concurrency, or to verify that a file really changed."
        )
        toolSpec["replace"] = ToolSpec(
            domain = domain, method = "replace",
            arguments = listOf(
                ToolSpec.Arg("path", "String"),
                ToolSpec.Arg("oldStr", "String"),
                ToolSpec.Arg("newStr", "String"),
                ToolSpec.Arg("count", "Int", "-1"),
            ),
            returnType = "String",
            description = "Replace text occurrences in a file. Use count to limit replacements (-1 = replace all)."
        )
        toolSpec["replaceRegex"] = ToolSpec(
            domain = domain, method = "replaceRegex",
            arguments = listOf(
                ToolSpec.Arg("path", "String"),
                ToolSpec.Arg("regex", "String"),
                ToolSpec.Arg("replacement", "String"),
                ToolSpec.Arg("count", "Int", "-1"),
            ),
            returnType = "String",
            description = "Replace all matches of a regular expression in a file. Supports capture groups via \$1/\${name} in replacement. Use count to limit (-1 = replace all)."
        )
        toolSpec["editLines"] = ToolSpec(
            domain = domain, method = "editLines",
            arguments = listOf(
                ToolSpec.Arg("path", "String"),
                ToolSpec.Arg("startLine", "Int"),
                ToolSpec.Arg("endLine", "Int"),
                ToolSpec.Arg("content", "String"),
            ),
            returnType = "String",
            description = "Replace lines startLine..endLine (1-based, inclusive) with new content. Preferred over replace for whole-block edits."
        )
        toolSpec["insertAfter"] = ToolSpec(
            domain = domain, method = "insertAfter",
            arguments = listOf(
                ToolSpec.Arg("path", "String"),
                ToolSpec.Arg("anchor", "String"),
                ToolSpec.Arg("content", "String"),
            ),
            returnType = "String",
            description = "Insert content after the first line containing anchor (substring match)."
        )
        toolSpec["revert"] = ToolSpec(
            domain = domain, method = "revert",
            arguments = listOf(
                ToolSpec.Arg("path", "String"),
            ),
            returnType = "String",
            description = "Restore a file to its snapshot (state before the first tracked write in this session)."
        )
        toolSpec["delete"] = ToolSpec(
            domain = domain, method = "delete",
            arguments = listOf(
                ToolSpec.Arg("path", "String"),
                ToolSpec.Arg("recursive", "Boolean", "false"),
            ),
            returnType = "String",
            description = "Delete a file or directory"
        )
        toolSpec["mkdir"] = ToolSpec(
            domain = domain, method = "mkdir",
            arguments = listOf(ToolSpec.Arg("path", "String")),
            returnType = "String",
            description = "Create a directory and any missing parents"
        )
        toolSpec["copy"] = ToolSpec(
            domain = domain, method = "copy",
            arguments = listOf(
                ToolSpec.Arg("source", "String"),
                ToolSpec.Arg("dest", "String"),
            ),
            returnType = "String",
            description = "Copy a file or directory"
        )
        toolSpec["move"] = ToolSpec(
            domain = domain, method = "move",
            arguments = listOf(
                ToolSpec.Arg("source", "String"),
                ToolSpec.Arg("dest", "String"),
            ),
            returnType = "String",
            description = "Move or rename a file or directory"
        )
        toolSpec["listDir"] = ToolSpec(
            domain = domain, method = "listDir",
            arguments = listOf(
                ToolSpec.Arg("path", "String", "\".\"", "Directory to list, relative to the workspace root."),
                ToolSpec.Arg("maxDepth", "Int", "1", "Recursion depth (capped at 32)."),
                ToolSpec.Arg(
                    "limit", "Int", "50",
                    "Maximum entries to print (default 50; 0 prints everything). The total and an " +
                        "extension summary are always reported.",
                ),
                ToolSpec.Arg(
                    "summary", "Boolean", "true",
                    "Print the total count + extension breakdown (and the .b4scratch/progress.txt " +
                        "reminder). Set false for the bare listing.",
                ),
            ),
            returnType = "String",
            description = "List directory contents (bounded by default: first 50 entries, then the total " +
                "and an extension summary). Use glob/grep to find a specific file instead of raising the limit."
        )
        toolSpec["glob"] = ToolSpec(
            domain = domain, method = "glob",
            arguments = listOf(ToolSpec.Arg("pattern", "String")),
            returnType = "String",
            description = "Find files matching a glob pattern (e.g., 'src/**/*.kt')"
        )
        toolSpec["grep"] = ToolSpec(
            domain = domain, method = "grep",
            arguments = listOf(
                ToolSpec.Arg("pattern", "String"),
                ToolSpec.Arg("path", "String", "\".\""),
                ToolSpec.Arg(
                    "filePattern", "String", "*",
                    "File name glob (`*.kt`), or a path glob below `path` when it contains a " +
                        "separator (`src/**/*.kt`).",
                ),
                ToolSpec.Arg("ignoreCase", "Boolean", "false"),
                ToolSpec.Arg(
                    "limit", "Int", "100",
                    "Maximum matches to collect (1..1000); the scan stops when it is reached.",
                ),
            ),
            returnType = "String",
            description = "Search file contents for a regex pattern (like grep -r). Collects at most " +
                "`limit` matches (default 100) and stops there; a large tree is scanned under a 10 s " +
                "budget, and a cut-short result says `partial:` — narrow `path`/`filePattern` " +
                "instead of re-running the same search. Recursive scans skip build/dependency dirs " +
                "(target, node_modules, vendor, dist, bin/Debug…) as well as the agent's own " +
                ".b4scratch/.browser4; name one of them as `path` to search it. Non-UTF-8 files are " +
                "searched with replacement characters rather than skipped."
        )
        toolSpec["stat"] = ToolSpec(
            domain = domain, method = "stat",
            arguments = listOf(ToolSpec.Arg("path", "String")),
            returnType = "String",
            description = "Get file/directory metadata"
        )
        toolSpec["diff"] = ToolSpec(
            domain = domain, method = "diff",
            arguments = listOf(
                ToolSpec.Arg("path", "String"),
                ToolSpec.Arg("algorithm", "String", "myers"),
            ),
            returnType = "String",
            description = "Show unified diff between snapshot and current content of a file. " +
                "algorithm: 'myers' (default, fastest) or 'patience' (better for code moves)."
        )
        toolSpec["changeSummary"] = ToolSpec(
            domain = domain, method = "changeSummary",
            arguments = emptyList(),
            returnType = "String",
            description = "Show summary of all file changes since tracking started"
        )
        toolSpec["languages"] = ToolSpec(
            domain = domain, method = "languages",
            arguments = emptyList(),
            returnType = "String",
            description = "Detect programming languages used in the workspace"
        )
        toolSpec["workspaceRoot"] = ToolSpec(
            domain = domain, method = "workspaceRoot",
            arguments = emptyList(),
            returnType = "String",
            description = "Get the workspace root directory path"
        )

        // --- Language server (LSP) tools ---
        toolSpec["diagnostics"] = ToolSpec(
            domain = domain, method = "diagnostics",
            arguments = listOf(ToolSpec.Arg("path", "String")),
            returnType = "String",
            description = "Get compiler/linter diagnostics for a file via its language server (ts, js, py, rs). " +
                "Returns structured errors/warnings with line numbers. Requires the language server to be installed."
        )
        toolSpec["symbols"] = ToolSpec(
            domain = domain, method = "symbols",
            arguments = listOf(
                ToolSpec.Arg("pattern", "String", "null"),
            ),
            returnType = "String",
            description = "Search for symbol definitions (classes, functions, variables) across open documents " +
                "via language servers. pattern filters by name substring."
        )
        toolSpec["references"] = ToolSpec(
            domain = domain, method = "references",
            arguments = listOf(
                ToolSpec.Arg("path", "String"),
                ToolSpec.Arg("symbol", "String"),
            ),
            returnType = "String",
            description = "Find all references to a symbol in a file via its language server. " +
                "Use before refactoring to assess impact."
        )
        toolSpec["lspServers"] = ToolSpec(
            domain = domain, method = "lspServers",
            arguments = emptyList(),
            returnType = "String",
            description = "Report which language servers are installed/available for diagnostics, symbols, and references."
        )

        // --- Browser4 self-development: Maven build with structured diagnostics ---
        toolSpec["mvnBuild"] = ToolSpec(
            domain = domain, method = "mvnBuild",
            arguments = listOf(
                ToolSpec.Arg("module", "String"),
                ToolSpec.Arg("goals", "String", "compile"),
                ToolSpec.Arg("skipTests", "Boolean", "true"),
                ToolSpec.Arg("timeoutSeconds", "Long", "300"),
                ToolSpec.Arg("json", "Boolean", "false"),
            ),
            returnType = "String",
            description = "Build a Browser4 Maven module (-pl <module> -am <goals>) and return structured " +
                "Kotlin/Java compiler diagnostics (file:line:col — message) instead of raw logs. " +
                "module e.g. 'browser4-rest' or 'browser4-plugins/browser4-seo'; goals default 'compile'. " +
                "Use this to check Kotlin code before/after edits — the fast alternative to a JDTLS server. " +
                "json=true returns the same result as a machine-readable object (exitCode/success/diagnostics)."
        )

        // --- Kotlin semantic layer (zero-dependency symbol/reference extraction) ---
        toolSpec["ktSymbols"] = ToolSpec(
            domain = domain, method = "ktSymbols",
            arguments = listOf(
                ToolSpec.Arg("path", "String"),
                ToolSpec.Arg("pattern", "String", "null"),
            ),
            returnType = "String",
            description = "List Kotlin symbol definitions (classes, objects, interfaces, functions, properties) " +
                "in a .kt file via lightweight language-structure analysis (zero dependencies). " +
                "pattern filters by name substring. For Browser4 self-development."
        )
        toolSpec["ktReferences"] = ToolSpec(
            domain = domain, method = "ktReferences",
            arguments = listOf(
                ToolSpec.Arg("path", "String"),
                ToolSpec.Arg("symbol", "String"),
                ToolSpec.Arg("scope", "String", "file"),
            ),
            returnType = "String",
            description = "Find references to a Kotlin symbol in a .kt file — call sites and property usages — " +
                "via lightweight language-structure analysis (zero dependencies). scope='file' (default) scans " +
                "the given file; scope='module' scans all .kt files under the owning module for cross-file " +
                "impact (excludes the declaring file). Use before refactoring Browser4 code to assess impact."
        )
        toolSpec["ktInheritance"] = ToolSpec(
            domain = domain, method = "ktInheritance",
            arguments = listOf(
                ToolSpec.Arg("path", "String"),
                ToolSpec.Arg("className", "String", "null"),
            ),
            returnType = "String",
            description = "Walk the inheritance chain of a Kotlin class across the owning module's files " +
                "(class X : AbstractToolExecutor → AbstractToolExecutor → ...). className defaults to the " +
                "file's main class. Zero-dependency text analysis; generic/interface noise is ignored. " +
                "Use to understand a class hierarchy before editing."
        )

        // --- Extract skeleton from real code (anti-staleness scaffold) ---
        toolSpec["scaffoldFromExample"] = ToolSpec(
            domain = domain, method = "scaffoldFromExample",
            arguments = listOf(
                ToolSpec.Arg("path", "String"),
                ToolSpec.Arg("basePackage", "String", "null"),
                ToolSpec.Arg("className", "String", "null"),
                ToolSpec.Arg("domain", "String", "null"),
                ToolSpec.Arg("toolMethod", "String", "null"),
                ToolSpec.Arg("stem", "String", "null"),
            ),
            returnType = "String",
            description = "Generate a skeleton from EXISTING real code — a single file OR a whole directory " +
                "(plugin/module). For a file: parameterizes package/class/domain/tool method into placeholders. " +
                "For a directory: extracts a MULTI-FILE skeleton set and parameterizes volatile identifiers " +
                "consistently ACROSS files (className renames the executor AND its references in the " +
                "AutoConfiguration/Service files; sibling classes sharing the detected STEM follow the rename — " +
                "renaming SeoToolExecutor → WeatherToolExecutor also derives WeatherAutoConfiguration/WeatherService; " +
                "pass stem=<new-stem> to override; explicit per-class keys always win). " +
                "artifactId from pom.xml, pluginName from plugin.json. " +
                "Provide path (file or directory) plus any of basePackage/className/domain/toolMethod/stem to rename; " +
                "omit to see the discovered parameters."
        )

        // --- Browser4 development-flow scaffolds (multi-file) ---
        toolSpec["scaffoldFlow"] = ToolSpec(
            domain = domain, method = "scaffoldFlow",
            arguments = listOf(
                ToolSpec.Arg("type", "String"),
                ToolSpec.Arg("name", "String"),
                ToolSpec.Arg("description", "String", "null"),
                ToolSpec.Arg("category", "String", "null"),
                ToolSpec.Arg("toolName", "String", "null"),
                ToolSpec.Arg("domain", "String", "null"),
                ToolSpec.Arg("basePackage", "String", "null"),
                ToolSpec.Arg("toolMethod", "String", "null"),
                ToolSpec.Arg("verify", "Boolean", "false"),
            ),
            returnType = "String",
            description = "Generate a multi-file development-flow skeleton for Browser4 self-development. " +
                "type: 'b4-cli-command' (new CLI command → commands.rs CommandDef + MCPToolController alias + " +
                "backend method + test) or 'agent-tool' (new tool domain → ToolExecutor + ToolMount auto-config). " +
                "Identifiers derive from name; cross-file consistency is automatic. " +
                "For b4-cli-command: name=kebab-case, description, category (e.g. Extract/Swarm), toolName (snake). " +
                "For agent-tool: name=plugin name, domain, basePackage, toolMethod, description."
        )

        // --- Impact analysis for Browser4 self-development ---
        toolSpec["impact"] = ToolSpec(
            domain = domain, method = "impact",
            arguments = listOf(ToolSpec.Arg("path", "String")),
            returnType = "String",
            description = "Analyze the impact of changing a file in the Browser4 repo: which Maven module owns " +
                "it, which modules depend on it (transitively, from the LIVE pom graph), and the suggested test " +
                "commands (Rust CLI: cargo test --bin browser4-cli; Kotlin: mvn test -pl <module> -am). " +
                "Use before modifying Browser4's own code."
        )

        // --- Live module graph (anti-staleness: rebuilt from real poms) ---
        toolSpec["moduleGraph"] = ToolSpec(
            domain = domain, method = "moduleGraph",
            arguments = listOf(ToolSpec.Arg("module", "String", "null")),
            returnType = "String",
            description = "Scan the repository's real pom.xml files and report the LIVE module graph: module " +
                "path, artifactId, parent, and internal dependencies. Warns when the graph drifted from the " +
                "static ModuleMap snapshot (new modules the snapshot missed). " +
                "With module=<path> (e.g. browser4-coding): reports its transitive dependents and suggested " +
                "test commands. The same graph powers coding.impact."
        )

        // --- Sandboxed code execution ---
        toolSpec["runCode"] = ToolSpec(
            domain = domain, method = "runCode",
            arguments = listOf(
                ToolSpec.Arg("language", "String"),
                ToolSpec.Arg("code", "String"),
                ToolSpec.Arg("timeoutSeconds", "Long", "30"),
            ),
            returnType = "String",
            description = "Run code in a sandboxed subprocess (private temp dir, hard timeout, output truncation). " +
                "languages: kotlin, js/javascript, ts, python/python3, bash/sh. " +
                "Use for quick snippets; for workspace builds/tests use coding.shell."
        )
        toolSpec["runCodeLanguages"] = ToolSpec(
            domain = domain, method = "runCodeLanguages",
            arguments = emptyList(),
            returnType = "String",
            description = "List languages supported by coding.runCode."
        )

        // --- Artifact scaffolding & validation ---
        toolSpec["scaffold"] = ToolSpec(
            domain = domain, method = "scaffold",
            arguments = listOf(
                ToolSpec.Arg("type", "String"),
                ToolSpec.Arg("pluginName", "String", "null"),
                ToolSpec.Arg("domain", "String", "null"),
                ToolSpec.Arg("basePackage", "String", "null"),
                ToolSpec.Arg("toolMethod", "String", "null"),
                ToolSpec.Arg("toolDescription", "String", "null"),
                ToolSpec.Arg("pdkVersion", "String", "null"),
                ToolSpec.Arg("name", "String", "null"),
                ToolSpec.Arg("description", "String", "null"),
                ToolSpec.Arg("triggers", "String", "null"),
                ToolSpec.Arg("tools", "String", "null"),
                ToolSpec.Arg("purpose", "String", "null"),
                ToolSpec.Arg("scriptType", "String", "null"),
                ToolSpec.Arg("shell", "String", "null"),
            ),
            returnType = "String",
            description = "Generate a scaffold template for a Browser4 plugin, skill, JS script, or shell script. " +
                "type: 'plugin' | 'skill' | 'js' | 'script'. " +
                "For plugin: provide pluginName, domain, basePackage, toolMethod, toolDescription (pdkVersion optional, defaults to current project version). " +
                "For skill: provide name (must match the directory name), description (1-1024 chars), triggers (comma-separated), tools (comma-separated). " +
                "For js: provide name, purpose ('extract'|'inject'|'interact'). " +
                "For script: provide name, scriptType ('build'|'deploy'|'run'), shell ('ps1'|'bash')."
        )
        toolSpec["scaffoldToDir"] = ToolSpec(
            domain = domain, method = "scaffoldToDir",
            arguments = listOf(
                ToolSpec.Arg("type", "String"),
                ToolSpec.Arg("dir", "String"),
                ToolSpec.Arg("pluginName", "String", "null"),
                ToolSpec.Arg("name", "String", "null"),
                ToolSpec.Arg("domain", "String", "null"),
                ToolSpec.Arg("basePackage", "String", "null"),
                ToolSpec.Arg("toolMethod", "String", "null"),
                ToolSpec.Arg("toolDescription", "String", "null"),
                ToolSpec.Arg("description", "String", "null"),
                ToolSpec.Arg("triggers", "String", "null"),
                ToolSpec.Arg("tools", "String", "null"),
                ToolSpec.Arg("purpose", "String", "null"),
                ToolSpec.Arg("scriptType", "String", "null"),
                ToolSpec.Arg("shell", "String", "null"),
            ),
            returnType = "String",
            description = "Generate a scaffold (see scaffold) AND write every generated file directly into the " +
                "workspace under the given dir (relative to the workspace root, e.g. dir=\"browser4-plugins/" +
                "browser4-images\"). Multi-file types (plugin) are fully supported; for single-content types " +
                "use scaffold. This is the reliable way for agents to materialize a new plugin without " +
                "copy-pasting scaffold output."
        )
        toolSpec["validate"] = ToolSpec(
            domain = domain, method = "validate",
            arguments = listOf(
                ToolSpec.Arg("type", "String"),
                ToolSpec.Arg("path", "String", "null"),
                ToolSpec.Arg("json", "Boolean", "false"),
            ),
            returnType = "String",
            description = "Validate a Browser4 plugin directory, skill file, JS file, script file, or repo governance. " +
                "type: 'plugin' (path=plugin dir) | 'skill' | 'js' | 'script' (path=file path) | " +
                "'repo-consistency' (no path — checks VERSION vs root pom vs BOM vs module registration). " +
                "Returns a list of issues with severity (error/warning/info). json=true returns {valid, errorCount, issues} "
                + "as machine-readable JSON."
        )

        // --- Browser4 self-development: CDP pitfall awareness ---
        toolSpec["trapCheck"] = ToolSpec(
            domain = domain, method = "trapCheck",
            arguments = listOf(ToolSpec.Arg("path", "String")),
            returnType = "String",
            description = "Scan a file for known Browser4 CDP pitfalls (AGENTS.md): mouseWheel race " +
                "(crbug.com/444929150), cursor positioning after focus+click, and Input.insertText " +
                "racing. Reminds the agent of the documented fix for each trap. Use before editing " +
                "browser-driver code (PulsarWebDriver.kt and friends)."
        )

        // --- Session-level dynamic file protection ---
        toolSpec["protect"] = ToolSpec(
            domain = domain, method = "protect",
            arguments = listOf(
                ToolSpec.Arg("path", "String", "null"),
                ToolSpec.Arg("on", "Boolean", "true"),
            ),
            returnType = "String",
            description = "Manage session-level file protections: coding.protect(path=\"src/Foo.kt\", on=true) " +
                "blocks delete/replace/editLines/insertAfter on that exact file; on=false removes it. " +
                "Without path: lists the dynamic protections. Repo-governance files (VERSION/AGENTS.md/CLAUDE.md/" +
                "root pom/BOM/CI) are always protected and cannot be unprotected."
        )

        // --- Browser4 self-development: resumable dev task ---
        toolSpec["resumeDevTask"] = ToolSpec(
            domain = domain, method = "resumeDevTask",
            arguments = listOf(ToolSpec.Arg("taskId", "String")),
            returnType = "String",
            description = "Resume a crashed or failed `coding.devTask(execute=true)` run from its checkpoint " +
                "(plan P2.4). Completed steps are skipped and the remaining steps run in order; the " +
                "checkpoint id is printed by every execute run (and again on failure). A run that used " +
                "workspace isolation continues inside the worktree the failed run kept.",
            examples = listOf(
                ai.platon.pulsar.agentic.model.ToolExample(
                    title = "resume a failed run",
                    args = mapOf("taskId" to "dt-20261021190300123"),
                ),
            ),
        )

        // --- Verification authority: deterministic "done" verdict ---
        toolSpec["verify"] = ToolSpec(
            domain = domain, method = "verify",
            arguments = listOf(
                ToolSpec.Arg("module", "String", "null"),
                ToolSpec.Arg("checks", "String", "compile,repo-consistency"),
                ToolSpec.Arg("runTests", "Boolean", "false"),
                ToolSpec.Arg("testClasses", "String", "null"),
                ToolSpec.Arg("files", "String", "null"),
                ToolSpec.Arg("timeoutSeconds", "Long", "300"),
                ToolSpec.Arg("json", "Boolean", "false"),
            ),
            returnType = "String",
            description = "Run the deterministic verification gate and return a structured verdict. Aggregates " +
                "compile (mvn -pl <module> -am compile / cargo check), tests (mvn test / cargo test), " +
                "repo-consistency and trapCheck into {passed, checks:[{name,ran,ok,exitCode,durationMs," +
                "evidence,diagnostics}]}. A check that did not RUN never counts as green. Use this instead of " +
                "narrating completion: the finish gate and the CLI consume the VERDICT_JSON line. " +
                "checks is a comma-separated subset of compile,test,repo-consistency,trapCheck; json=true " +
                "returns the verdict as pure JSON.",
            examples = listOf(
                ai.platon.pulsar.agentic.model.ToolExample(
                    title = "compile a module and validate the repo",
                    args = mapOf("module" to "browser4-coding", "checks" to "compile,repo-consistency"),
                ),
                ai.platon.pulsar.agentic.model.ToolExample(
                    title = "machine-readable verdict",
                    args = mapOf("module" to "browser4-coding", "json" to "true"),
                ),
            ),
        )

        // --- Browser4 self-development: high-level dev task entry ---
        toolSpec["devTask"] = ToolSpec(
            domain = domain, method = "devTask",
            arguments = listOf(
                ToolSpec.Arg("task", "String"),
                ToolSpec.Arg("verify", "Boolean", "false"),
                ToolSpec.Arg("runTests", "Boolean", "false"),
                ToolSpec.Arg("execute", "Boolean", "false"),
                ToolSpec.Arg("module", "String", "null"),
            ),
            returnType = "String",
            description = "High-level entry for a Browser4 self-development task: parse a natural-language task " +
                "into an executable plan following the AGENTS.md dev flow — locate the affected files, impact " +
                "analysis, compile the owning module, smallest-scope tests, CDP trap check for driver code, " +
                "repo-consistency validation, commit guidance. Module mentions resolve against the LIVE pom " +
                "graph (coding.moduleGraph) when available. verify=true additionally RUNS the fast checks " +
                "(mvnBuild compile of the affected module, trapCheck, repo-consistency); runTests=true (with " +
                "verify) also runs the module's test suite (mvn test -pl <module> -am / cargo test). " +
                "execute=true runs the generated plan steps in order (scaffold, build, tests, validation) and " +
                "stops at the first failure. " +
                "module overrides the inferred module.",
            examples = listOf(
                ai.platon.pulsar.agentic.model.ToolExample(
                    title = "plan a module test fix",
                    args = mapOf("task" to "fix a test in browser4-plugins/browser4-seo and run SeoServiceTest"),
                ),
                ai.platon.pulsar.agentic.model.ToolExample(
                    title = "plan and run the deterministic checks",
                    args = mapOf(
                        "task" to "touch browser4-coding/src/main/kotlin/ai/platon/pulsar/coding/DevTaskPlanner.kt",
                        "verify" to "true",
                    ),
                ),
                ai.platon.pulsar.agentic.model.ToolExample(
                    title = "bare driver filename (resolved against the workspace)",
                    args = mapOf(
                        "task" to "fix cursor positioning in Browser4WebDriver.kt and add a test class FillCursorTest in browser4-rest",
                    ),
                ),
            ),
        )

        // --- Token usage statistics ---
        toolSpec["tokenStats"] = ToolSpec(
            domain = domain, method = "tokenStats",
            arguments = listOf(
                ToolSpec.Arg("reset", "Boolean", "false"),
            ),
            returnType = "String",
            description = "Report token usage of coding tool calls so far (per method: calls, errors, " +
                "input/output tokens, avg/max output). reset=true clears the counters after reporting. " +
                "Use to audit which coding tools consume the most context window."
        )
        toolSpec["estimateTokens"] = ToolSpec(
            domain = domain, method = "estimateTokens",
            arguments = listOf(ToolSpec.Arg("text", "String")),
            returnType = "String",
            description = "Estimate the LLM token count of a text (heuristic, ±25%). Use to check a message " +
                "or file chunk before sending it to the model."
        )
        toolSpec["classInfo"] = ToolSpec(
            domain = domain, method = "classInfo",
            arguments = listOf(ToolSpec.Arg("class", "String")),
            returnType = "String",
            description = "Inspect a class on the BACKEND classpath: superclass chain and public method " +
                "signatures (via reflection, no javap needed). Use to learn the real API of external " +
                "library types (e.g. ai.platon.pulsar.common.config.ImmutableConfig) that live outside " +
                "the workspace and cannot be grepped — prevents guessing accessor names like getString."
        )

        // B1: freeze the static capability declaration. A method missing from
        // [CodingToolEffects.TOOL_EFFECTS] keeps `effects = null` and fails
        // `CodingToolEffectsCoverageTest` instead of silently defaulting to "pure" — which is
        // exactly how a declaration rots.
        for (method in toolSpec.keys.toList()) {
            toolSpec[method] = toolSpec.getValue(method).copy(effects = CodingToolEffects.TOOL_EFFECTS[method])
        }
    }

    @Throws(IllegalArgumentException::class)
    override suspend fun callFunctionOn(
        domain: String, functionName: String, args: Map<String, Any?>, receiver: Any
    ): Any? {
        require(domain == this.domain) { "Unsupported domain: $domain" }
        require(functionName.isNotBlank()) { "Function name must not be blank" }
        require(receiver is Target) { "Target must be CodingToolExecutor.Target" }

        // E3 — the single method-level allowlist. Single calls, batch steps and MCP direct calls
        // all end up here, so a denied method cannot be reached through any of them.
        receiver.policy.denial(this.domain, functionName)?.let { throw it }

        // `coding.protect` is listed as a READ method because its no-argument form only lists the
        // current protections, but the form that carries a `path` edits them — so it needs the
        // file-mutation grant as well. Without this, a read-only preset could still widen its own
        // protection set (and, with `on=false`, drop a protection another layer relies on).
        if (functionName == "protect" && args.containsKey("path")) {
            receiver.policy.mutationDenial(this.domain, functionName)?.let { throw it }
        }

        val shell = receiver.shell
        val fs = receiver.fs
        val policy = receiver.policy

        // Build entry points (`mvnBuild`/`verify`/`validate`/`devTask`) run through the build shell:
        // under a preset that forbids execution it is a separate, build-only instance, so
        // `read-build` can still compile the project while `coding.shell` stays disabled. Under
        // `full` it *is* [shell], so session env and history behave exactly as before.
        val buildShell = receiver.buildShell ?: shell

        return when (functionName) {
            // --- Shell ---
            "shell" -> {
                validateArgs(
                    args,
                    allowed = setOf(
                        "command", "timeoutSeconds", "workingDir", "script", "scriptPath",
                        "interpreter", "background",
                    ),
                    required = emptySet(),
                    functionName,
                )
                val timeoutSeconds =
                    paramLong(args, "timeoutSeconds", functionName, required = false, default = 120L) ?: 120L
                val workingDir = paramString(args, "workingDir", functionName, required = false, default = null)
                val background =
                    paramBool(args, "background", functionName, required = false, default = false) ?: false
                val script = paramString(args, "script", functionName, required = false, default = null)
                val command = paramString(args, "command", functionName, required = false, default = null)
                    ?.takeIf { it.isNotBlank() }
                val scriptPathArg = paramString(args, "scriptPath", functionName, required = false, default = null)
                    ?.takeIf { it.isNotBlank() }
                val interpreterArg = paramString(args, "interpreter", functionName, required = false, default = null)
                    ?.takeIf { it.isNotBlank() }
                if (script == null) {
                    if (command == null) {
                        throw IllegalArgumentException(
                            "Missing required parameter 'command' for $functionName — pass a command " +
                                "line, or pass 'script' to write a script file and run it in one call"
                        )
                    }
                    val stray = buildList {
                        if (scriptPathArg != null) add("scriptPath")
                        if (interpreterArg != null) add("interpreter")
                    }
                    if (stray.isNotEmpty()) {
                        throw IllegalArgumentException(
                            "Parameter${if (stray.size == 1) "" else "s"} " +
                                stray.joinToString(", ") { "'$it'" } +
                                " require 'script' for $functionName — they cannot be combined with 'command'"
                        )
                    }
                    shell.execute(command, timeoutSeconds, workingDir, emptyMap(), background)
                } else {
                    if (command != null) {
                        throw IllegalArgumentException(
                            "Parameters 'command' and 'script' are mutually exclusive for $functionName — " +
                                "put the whole script in 'script' (optionally with 'scriptPath'/'interpreter'), " +
                                "or pass a single command line in 'command'"
                        )
                    }
                    if (background) {
                        // `executeFile` is synchronous and has no session handle, so accepting the flag
                        // here would silently block — the caller would think it started a background job.
                        throw IllegalArgumentException(
                            "Parameter 'background' requires 'command' for $functionName — a script " +
                                "runs to completion before returning. Put the invocation in 'command' " +
                                "(e.g. the interpreter plus the script path) if it must run in the background."
                        )
                    }
                    if (script.isBlank()) {
                        throw IllegalArgumentException("Parameter 'script' must not be blank for $functionName")
                    }
                    val scriptPath = scriptPathArg ?: defaultScriptPath()
                    // A BOM at the start is a transport artefact (a UTF-8 file read into a string),
                    // not script text: cmd reports `'ï»¿@echo'` and sh reports a missing `#!/bin/sh`.
                    val body = script.removePrefix("\uFEFF")
                    // sh/bash treat a trailing CR as part of the token (`set -e\r`), so give the
                    // POSIX shell the line endings it can execute instead of failing on `$'\r'`.
                    val normalized = if (posixShellNeedsLf(scriptPath, interpreterArg)) {
                        body.replace("\r\n", "\n")
                    } else {
                        body
                    }
                    // The write goes through the file system, not the shell: it is recorded by the
                    // mutation funnel (a `.b4scratch/` target is scratch, a real path is a
                    // deliverable) and gets the same boundary/protection/read-only checks as
                    // `coding.write`. A failed write must not fall through to executing a stale file.
                    val written = fs.writeFile(scriptPath, normalized)
                    if (!written.startsWith("✓")) return written
                    shell.executeFile(scriptPath, interpreterArg, timeoutSeconds, workingDir)
                }
            }
            "shellOutput" -> {
                validateArgs(
                    args,
                    allowed = setOf("sessionId", "offset"),
                    required = setOf("sessionId"),
                    functionName,
                )
                val offset = paramLong(args, "offset", functionName, required = false, default = null) ?: 0L
                shell.readOutput(paramString(args, "sessionId", functionName)!!, offset)
            }
            "shellStatus" -> {
                validateArgs(args, allowed = setOf("sessionId"), required = setOf("sessionId"), functionName)
                shell.getStatus(paramString(args, "sessionId", functionName)!!)
            }
            "shellKill" -> {
                validateArgs(args, allowed = setOf("sessionId"), required = setOf("sessionId"), functionName)
                // An unknown id is a caller mistake, not a successful answer: throwing surfaces it
                // as a failed call (HTTP 200 + error envelope, `isError` for the CLI) instead of
                // letting "nothing was killed" read as success.
                requireSessionAnswer(shell.kill(paramString(args, "sessionId", functionName)!!), functionName)
            }
            "shellWait" -> {
                validateArgs(
                    args,
                    allowed = setOf("sessionId", "timeoutSeconds"),
                    required = setOf("sessionId"),
                    functionName,
                )
                val timeoutSeconds = paramLong(args, "timeoutSeconds", functionName, required = false, default = null)
                    ?: 120L
                requireSessionAnswer(
                    shell.waitFor(paramString(args, "sessionId", functionName)!!, timeoutSeconds),
                    functionName,
                )
            }
            "shellList" -> {
                validateArgs(args, allowed = emptySet(), required = emptySet(), functionName)
                shell.listSessions()
            }
            "shellSetEnv" -> {
                validateArgs(args, allowed = setOf("name", "value"), required = setOf("name", "value"), functionName)
                shell.setEnv(paramString(args, "name", functionName)!!, paramString(args, "value", functionName)!!)
                "✓ Environment variable set: ${args["name"]}"
            }
            "toolsDetect" -> {
                validateArgs(args, allowed = emptySet(), required = emptySet(), functionName)
                val tools = shell.detectAvailableTools()
                if (tools.isEmpty()) "No dev tools detected on PATH" else "Available tools: ${tools.sorted().joinToString(", ")}"
            }
            "projectType" -> {
                validateArgs(args, allowed = emptySet(), required = emptySet(), functionName)
                "Project type: ${shell.detectProjectType()}"
            }
            "permissions" -> {
                validateArgs(args, allowed = emptySet(), required = emptySet(), functionName)
                describePermissions(policy, fs, receiver.approvals, shell)
            }
            "requestAccess" -> {
                validateArgs(
                    args,
                    allowed = setOf("effect", "target", "reason", "ttlSeconds"),
                    required = setOf("effect", "target"),
                    functionName,
                )
                val approvals = receiver.approvals
                val rawEffect = paramString(args, "effect", functionName)!!
                val effect = Effect.parse(rawEffect)
                    ?: throw IllegalArgumentException(
                        "Unknown effect '$rawEffect'; expected one of ${Effect.entries.joinToString { it.id }}"
                    )
                val rawTarget = paramString(args, "target", functionName)!!
                val target = when (effect) {
                    Effect.FS_EXEC, Effect.PROC_SPAWN -> CodingTarget.CommandTarget(rawTarget)
                    Effect.NET_CONNECT -> CodingTarget.HostTarget(rawTarget)
                    else -> {
                        val lexical = Path.of(rawTarget)
                        CodingTarget.PathTarget(if (lexical.isAbsolute) lexical else fs.workspaceRoot.resolve(lexical))
                    }
                }
                if (approvals == null) {
                    // No approval channel is attached (a task-less `tool call coding_request_access`,
                    // or a run without an operator). A request nobody could decide is not a useful
                    // answer, so say that — but a target the rails forbid is still a *decision*:
                    // answer it with the rail's code, because "no channel" reads as "retry with a
                    // wider preset" to the model.
                    return renderDeniedRequestWithoutChannel(effect, target, policy, fs.workspaceRoot)
                }
                val request = approvals.request(
                    effect = effect,
                    target = target,
                    reason = paramString(args, "reason", functionName, required = false, default = null),
                    ttlSeconds = paramLong(args, "ttlSeconds", functionName, required = false, default = null),
                )
                renderAccessRequest(request)
            }
            "explain" -> {
                validateArgs(args, allowed = setOf("path", "method"), required = setOf("path"), functionName)
                val path = paramString(args, "path", functionName)!!
                val method = paramString(args, "method", functionName, required = false, default = null)
                explainBoundary(fs, path, method)
            }

            // --- File System ---
            "read" -> {
                validateArgs(args, allowed = setOf("path", "startLine", "endLine"), required = setOf("path"), functionName)
                val path = paramString(args, "path", functionName)!!
                val startLine = paramInt(args, "startLine", functionName, required = false, default = null)
                val endLine = paramInt(args, "endLine", functionName, required = false, default = null)
                if (startLine != null || endLine != null) {
                    withEncodingNote(
                        fs.readFileLinesText(
                            path = path,
                            startLine = startLine ?: 1,
                            endLine = endLine ?: -1,
                        )
                    )
                } else {
                    withEncodingNote(fs.readFileText(path))
                }
            }
            "readLines" -> {
                validateArgs(args, allowed = setOf("path", "startLine", "endLine"), required = setOf("path"), functionName)
                withEncodingNote(
                    fs.readFileLinesText(
                        path = paramString(args, "path", functionName)!!,
                        startLine = paramInt(args, "startLine", functionName, required = false, default = 1) ?: 1,
                        endLine = paramInt(args, "endLine", functionName, required = false, default = -1) ?: -1,
                    )
                )
            }
            "readFiles" -> {
                validateArgs(
                    args,
                    allowed = setOf("paths", "startLine", "maxLinesPerFile", "maxTotalChars"),
                    required = setOf("paths"),
                    functionName,
                )
                readFilesBatch(
                    fs = fs,
                    paths = paramStringList(args, "paths", functionName),
                    startLine = paramInt(args, "startLine", functionName, required = false, default = 1) ?: 1,
                    maxLinesPerFile = paramInt(args, "maxLinesPerFile", functionName, required = false, default = 60) ?: 60,
                    maxTotalChars = paramInt(args, "maxTotalChars", functionName, required = false, default = 4000) ?: 4000,
                )
            }
            "write" -> {
                validateArgs(
                    args,
                    allowed = setOf("path", "content", "mode", "expectedChecksum"),
                    required = setOf("path", "content"),
                    functionName,
                )
                val path = paramString(args, "path", functionName)!!
                val content = paramString(args, "content", functionName)!!
                val expectedChecksum =
                    paramString(args, "expectedChecksum", functionName, required = false, default = null)
                when (val mode = paramString(args, "mode", functionName, required = false, default = "overwrite")) {
                    "overwrite" -> fs.writeFile(
                        path = path,
                        content = content,
                        expectedChecksum = expectedChecksum,
                    )
                    "append" -> fs.appendFile(
                        path = path,
                        content = content,
                        expectedChecksum = expectedChecksum,
                    )
                    else -> throw IllegalArgumentException(
                        "Unknown mode '$mode' for $functionName — use 'overwrite' or 'append'"
                    )
                }
            }
            "checksum" -> {
                validateArgs(args, allowed = setOf("path"), required = setOf("path"), functionName)
                val path = paramString(args, "path", functionName)!!
                fs.checksumOf(path)
                    ?: "No checksum available for $path (missing, binary, or outside the workspace)"
            }
            "replace" -> {
                validateArgs(args, allowed = setOf("path", "oldStr", "newStr", "count"), required = setOf("path", "oldStr", "newStr"), functionName)
                fs.replaceInFile(
                    path = paramString(args, "path", functionName)!!,
                    oldStr = paramString(args, "oldStr", functionName)!!,
                    newStr = paramString(args, "newStr", functionName)!!,
                    count = paramInt(args, "count", functionName, required = false, default = -1) ?: -1,
                )
            }
            "replaceRegex" -> {
                validateArgs(args, allowed = setOf("path", "regex", "replacement", "count"), required = setOf("path", "regex", "replacement"), functionName)
                fs.replaceRegexInFile(
                    path = paramString(args, "path", functionName)!!,
                    regex = paramString(args, "regex", functionName)!!,
                    replacement = paramString(args, "replacement", functionName)!!,
                    count = paramInt(args, "count", functionName, required = false, default = -1) ?: -1,
                )
            }
            "editLines" -> {
                validateArgs(args, allowed = setOf("path", "startLine", "endLine", "content"), required = setOf("path", "startLine", "endLine", "content"), functionName)
                fs.editLinesInFile(
                    path = paramString(args, "path", functionName)!!,
                    startLine = paramInt(args, "startLine", functionName)!!,
                    endLine = paramInt(args, "endLine", functionName)!!,
                    content = paramString(args, "content", functionName)!!,
                )
            }
            "insertAfter" -> {
                validateArgs(args, allowed = setOf("path", "anchor", "content"), required = setOf("path", "anchor", "content"), functionName)
                fs.insertAfterInFile(
                    path = paramString(args, "path", functionName)!!,
                    anchor = paramString(args, "anchor", functionName)!!,
                    content = paramString(args, "content", functionName)!!,
                )
            }
            "revert" -> {
                validateArgs(args, allowed = setOf("path"), required = setOf("path"), functionName)
                fs.revert(paramString(args, "path", functionName)!!)
            }
            "delete" -> {
                validateArgs(args, allowed = setOf("path", "recursive"), required = setOf("path"), functionName)
                fs.delete(
                    path = paramString(args, "path", functionName)!!,
                    recursive = paramBool(args, "recursive", functionName, required = false, default = false) ?: false,
                )
            }
            "mkdir" -> {
                validateArgs(args, allowed = setOf("path"), required = setOf("path"), functionName)
                fs.mkdir(paramString(args, "path", functionName)!!)
            }
            "copy" -> {
                validateArgs(args, allowed = setOf("source", "dest"), required = setOf("source", "dest"), functionName)
                fs.copy(
                    source = paramString(args, "source", functionName)!!,
                    dest = paramString(args, "dest", functionName)!!,
                )
            }
            "move" -> {
                validateArgs(args, allowed = setOf("source", "dest"), required = setOf("source", "dest"), functionName)
                fs.move(
                    source = paramString(args, "source", functionName)!!,
                    dest = paramString(args, "dest", functionName)!!,
                )
            }
            "listDir" -> {
                validateArgs(
                    args, allowed = setOf("path", "maxDepth", "limit", "summary"),
                    required = emptySet(), functionName
                )
                fs.listDir(
                    path = paramString(args, "path", functionName, required = false, default = ".") ?: ".",
                    maxDepth = paramInt(args, "maxDepth", functionName, required = false, default = 1) ?: 1,
                    limit = paramInt(
                        args, "limit", functionName, required = false,
                        default = CodingAgentFileSystem.DEFAULT_LIST_LIMIT,
                    ) ?: CodingAgentFileSystem.DEFAULT_LIST_LIMIT,
                    summary = paramBool(args, "summary", functionName, required = false, default = true) ?: true,
                )
            }
            "glob" -> {
                validateArgs(args, allowed = setOf("pattern"), required = setOf("pattern"), functionName)
                fs.glob(paramString(args, "pattern", functionName)!!)
            }
            "grep" -> {
                validateArgs(
                    args, allowed = setOf("pattern", "path", "filePattern", "ignoreCase", "limit"),
                    required = setOf("pattern"), functionName
                )
                fs.grep(
                    pattern = paramString(args, "pattern", functionName)!!,
                    path = paramString(args, "path", functionName, required = false, default = ".") ?: ".",
                    filePattern = paramString(args, "filePattern", functionName, required = false, default = "*") ?: "*",
                    ignoreCase = paramBool(args, "ignoreCase", functionName, required = false, default = false) ?: false,
                    maxResults = paramInt(
                        args, "limit", functionName, required = false,
                        default = CodingAgentFileSystem.DEFAULT_GREP_LIMIT,
                    ) ?: CodingAgentFileSystem.DEFAULT_GREP_LIMIT,
                )
            }
            "stat" -> {
                validateArgs(args, allowed = setOf("path"), required = setOf("path"), functionName)
                fs.fileInfo(paramString(args, "path", functionName)!!)
            }
            "diff" -> {
                validateArgs(args, allowed = setOf("path"), required = setOf("path"), functionName)
                fs.diff(
                    path = paramString(args, "path", functionName)!!,
                    algorithm = paramString(args, "algorithm", functionName, required = false, default = "myers") ?: "myers",
                )
            }
            "changeSummary" -> {
                validateArgs(args, allowed = emptySet(), required = emptySet(), functionName)
                fs.changeSummary()
            }
            "languages" -> {
                validateArgs(args, allowed = emptySet(), required = emptySet(), functionName)
                val langs = fs.detectLanguages()
                if (langs.isEmpty()) "No source files detected" else langs.entries.joinToString("\n") { "${it.key}: ${it.value} files" }
            }
            "workspaceRoot" -> {
                validateArgs(args, allowed = emptySet(), required = emptySet(), functionName)
                fs.getWorkspaceRoot()
            }

            // --- Language server (LSP) tools ---
            "diagnostics" -> {
                validateArgs(args, allowed = setOf("path"), required = setOf("path"), functionName)
                val path = paramString(args, "path", functionName)!!
                val resolved = fs.resolvePathString(path)
                    ?: throw IllegalArgumentException("Path not allowed: $path")
                // Kotlin/Java have no lightweight LSP server configured — route to the
                // Maven compiler passthrough so the agent still gets file:line:col
                // diagnostics (Browser4 self-development path).
                val ext = path.substringAfterLast('.', "").lowercase()
                if (ext in setOf("kt", "kts", "java")) {
                    val module = inferModule(resolved)
                    "Kotlin/Java diagnostics via compiler passthrough: run " +
                        "coding.mvnBuild(module=\"$module\", goals=\"compile\") — no JDTLS server is " +
                        "configured for lightweight diagnostics. (inferred module from path: $module)"
                } else {
                    val diags = lsp(fs).diagnostics(resolved)
                    if (diags.isEmpty()) "✓ No diagnostics reported for $path (or no language server available)"
                    else diags.joinToString("\n") { "[${it.severity}] ${it.file}:${it.line} — ${it.message}" }
                }
            }
            "symbols" -> {
                validateArgs(args, allowed = setOf("pattern"), required = emptySet(), functionName)
                val pattern = paramString(args, "pattern", functionName, required = false, default = "") ?: ""
                val symbols = lsp(fs).symbols(pattern)
                if (symbols.isEmpty()) "No symbols found${if (pattern.isNotBlank()) " for '$pattern'" else ""} (or no language server available)"
                else symbols.joinToString("\n") { "${it.kind} ${it.name} — ${it.file}:${it.line}" }
            }
            "references" -> {
                validateArgs(args, allowed = setOf("path", "symbol"), required = setOf("path", "symbol"), functionName)
                val path = paramString(args, "path", functionName)!!
                val symbol = paramString(args, "symbol", functionName)!!
                val resolved = fs.resolvePathString(path)
                    ?: throw IllegalArgumentException("Path not allowed: $path")
                val refs = lsp(fs).references(resolved, symbol)
                if (refs.isEmpty()) "No references to '$symbol' found in $path"
                else refs.joinToString("\n") { "${it.file}:${it.line}" }
            }
            "lspServers" -> {
                validateArgs(args, allowed = emptySet(), required = emptySet(), functionName)
                val servers = lsp(fs).availableServers()
                servers.entries.joinToString("\n") { "${it.key}: ${if (it.value) "available" else "NOT installed"}" }
            }
            "mvnBuild" -> {
                validateArgs(args, allowed = setOf("module", "goals", "skipTests", "timeoutSeconds", "json"),
                    required = setOf("module"), functionName)
                val module = paramString(args, "module", functionName)!!
                val goals = paramString(args, "goals", functionName, required = false, default = "compile") ?: "compile"
                val skipTests = paramBool(args, "skipTests", functionName, required = false, default = true) ?: true
                val timeout = paramLong(args, "timeoutSeconds", functionName, required = false, default = 300L) ?: 300L
                val json = paramBool(args, "json", functionName, required = false, default = false) ?: false
                val result = mavenBuild.build(
                    shell = buildShell,
                    module = module,
                    goals = goals,
                    skipTests = skipTests,
                    timeoutSeconds = timeout,
                )
                // Structured sidecar (plan P0.2): the human text is unchanged by
                // default, machine consumers opt in with json=true.
                if (json) buildResultJson(result) else mavenBuild.format(result)
            }
            "ktSymbols" -> {
                validateArgs(args, allowed = setOf("path", "pattern"), required = setOf("path"), functionName)
                val path = paramString(args, "path", functionName)!!
                val resolved = fs.resolvePathString(path)
                    ?: throw IllegalArgumentException("Path not allowed: $path")
                val content = fs.readFile(resolved)
                val pattern = paramString(args, "pattern", functionName, required = false, default = "") ?: ""
                val symbols = kotlinIndexer.symbols(content, resolved.substringAfterLast('/').substringAfterLast('\\'))
                    .filter { pattern.isBlank() || it.name.contains(pattern, ignoreCase = true) }
                if (symbols.isEmpty()) "No Kotlin symbols found${if (pattern.isNotBlank()) " for '$pattern'" else ""} in $path"
                else symbols.joinToString("\n") { "${it.kind} ${it.name} — line ${it.line}" }
            }
            "ktReferences" -> {
                validateArgs(args, allowed = setOf("path", "symbol", "scope"), required = setOf("path", "symbol"), functionName)
                val path = paramString(args, "path", functionName)!!
                val symbol = paramString(args, "symbol", functionName)!!
                val scope = paramString(args, "scope", functionName, required = false, default = "file") ?: "file"
                val resolved = fs.resolvePathString(path)
                    ?: throw IllegalArgumentException("Path not allowed: $path")

                if (scope == "module") {
                    // Cross-file scan: all .kt files under the owning module
                    // (fall back to the whole workspace when the module dir
                    // cannot be resolved, e.g. non-Browser4 layouts).
                    val module = inferModule(resolved)
                    val files = fs.collectTextFiles(if (module.isBlank()) "." else module)
                        .filterKeys { it.endsWith(".kt") }
                        .takeIf { it.isNotEmpty() }
                        ?: fs.collectTextFiles(".").filterKeys { it.endsWith(".kt") }
                    if (files.isEmpty()) return "No Kotlin files found${if (module.isBlank()) "" else " under module $module"}"
                    val refs = kotlinIndexer.referencesInFiles(files, symbol)
                    if (refs.isEmpty()) "No references to '$symbol' outside its declaring file${if (module.isBlank()) "" else " in module $module"}"
                    else refs.joinToString("\n") { "${it.path}:${it.line}: ${it.snippet}" }
                } else {
                    val content = fs.readFile(resolved)
                    val refs = kotlinIndexer.references(content, symbol, resolved.substringAfterLast('/').substringAfterLast('\\'))
                    if (refs.isEmpty()) "No references to '$symbol' found in $path"
                    else refs.joinToString("\n") { "line ${it.line}: ${it.snippet}" }
                }
            }
            "ktInheritance" -> {
                validateArgs(args, allowed = setOf("path", "className"), required = setOf("path"), functionName)
                val path = paramString(args, "path", functionName)!!
                val resolved = fs.resolvePathString(path)
                    ?: throw IllegalArgumentException("Path not allowed: $path")
                val module = inferModule(resolved)
                val fileName = resolved.substringAfterLast('/').substringAfterLast('\\')
                val fileContent = fs.readFile(resolved)
                val files = if (module.isBlank()) mapOf(fileName to fileContent)
                else fs.collectTextFiles(module).filterKeys { it.endsWith(".kt") }
                    .takeIf { it.isNotEmpty() }
                    ?: fs.collectTextFiles(".").filterKeys { it.endsWith(".kt") }
                if (files.isEmpty()) return "No Kotlin files found for $path"

                val className = paramString(args, "className", functionName, required = false, default = null)
                    ?: kotlinIndexer.symbols(fileContent, fileName)
                        .firstOrNull { it.kind == "class" || it.kind == "interface" }?.name
                    ?: return "Cannot infer the class of $path — pass className explicitly"

                val chain = kotlinIndexer.inheritanceChain(files, className)
                chain.joinToString(" → ")
            }
            "scaffoldFromExample" -> {
                validateArgs(args, allowed = setOf("path", "basePackage", "className", "domain", "toolMethod", "stem"),
                    required = setOf("path"), functionName)
                val path = paramString(args, "path", functionName)!!
                val resolved = fs.resolvePathString(path)
                    ?: throw IllegalArgumentException("Path not allowed: $path")
                val renameParams: Map<String, String> = mapOf(
                    "basePackage" to paramString(args, "basePackage", functionName, required = false, default = null),
                    "className" to paramString(args, "className", functionName, required = false, default = null),
                    "domain" to paramString(args, "domain", functionName, required = false, default = null),
                    "toolMethod" to paramString(args, "toolMethod", functionName, required = false, default = null),
                    "stem" to paramString(args, "stem", functionName, required = false, default = null),
                ).filterValues { !it.isNullOrBlank() }.mapValues { it.value!! }

                // Directory path → multi-file live template (cross-file consistent).
                if (Files.isDirectory(Path.of(resolved))) {
                    val files = fs.collectTextFiles(resolved)
                    if (files.isEmpty()) return "No text files found under $path"
                    val set = SkeletonExtractor.extractDir(files)

                    if (renameParams.isEmpty()) {
                        // Discovery mode: report parameters found across the directory.
                        buildString {
                            appendLine("Multi-file skeleton extracted from $path (${files.size} files) — " +
                                "discovered parameters:")
                            set.parameters.forEach { (k, v) -> appendLine("  $k = $v") }
                            appendLine("Re-instantiate with: coding.scaffoldFromExample(path=..., " +
                                set.parameters.keys.joinToString(", ") { "$it=<new-value>" } + ")")
                        }
                    } else {
                        val generated = SkeletonExtractor.instantiate(set, renameParams)
                        buildString {
                            appendLine("=== Multi-file skeleton generated from $path (${generated.size} files) ===")
                            generated.forEach { (relPath, content) ->
                                appendLine("\n=== File: $relPath ===")
                                append(content)
                            }
                        }
                    }
                } else {
                    val content = fs.readFile(resolved)
                    val skeleton = SkeletonExtractor.extract(content, resolved.substringAfterLast('/').substringAfterLast('\\'))

                    if (renameParams.isEmpty()) {
                        // Discovery mode: report the parameters found in the reference file.
                        buildString {
                            appendLine("Skeleton extracted from $path — discovered parameters:")
                            skeleton.parameters.forEach { (k, v) -> appendLine("  $k = $v") }
                            appendLine("Re-instantiate with: coding.scaffoldFromExample(path=..., " +
                                skeleton.parameters.keys.joinToString(", ") { "$it=<new-value>" } + ")")
                        }
                    } else {
                        val generated = SkeletonExtractor.instantiate(skeleton, renameParams)
                        buildString {
                            appendLine("=== Generated from $path (skeleton) ===")
                            append(generated)
                        }
                    }
                }
            }
            "scaffoldFlow" -> {
                validateArgs(args, allowed = setOf("type", "name", "description", "category",
                    "toolName", "domain", "basePackage", "toolMethod", "verify"),
                    required = setOf("type", "name"), functionName)
                val type = paramString(args, "type", functionName)!!
                val name = paramString(args, "name", functionName)!!
                val description = paramString(args, "description", functionName, required = false, default = "") ?: ""
                val category = paramString(args, "category", functionName, required = false, default = null)
                val toolName = paramString(args, "toolName", functionName, required = false, default = null)
                val domain = paramString(args, "domain", functionName, required = false, default = null)
                val basePackage = paramString(args, "basePackage", functionName, required = false, default = null)
                val toolMethod = paramString(args, "toolMethod", functionName, required = false, default = null)
                val verify = paramBool(args, "verify", functionName, required = false, default = false) ?: false

                val files: Map<String, String> = when (type) {
                    "b4-cli-command" -> DevFlowScaffolds.b4CliCommand(
                        name = name,
                        description = description,
                        category = category ?: "Extract",
                        toolName = toolName ?: name.replace('-', '_'),
                    )
                    "agent-tool" -> DevFlowScaffolds.agentTool(
                        pluginName = name,
                        domain = domain ?: name.removePrefix("browser4-").replace("-", "_"),
                        basePackage = basePackage ?: "ai.platon.pulsar.${name.removePrefix("browser4-").replace("-", "")}",
                        toolMethod = toolMethod ?: "doAction",
                        toolDescription = description,
                    )
                    "rest-endpoint" -> DevFlowScaffolds.restEndpoint(
                        resource = name,
                        description = description,
                    )
                    "test-class" -> DevFlowScaffolds.testClass(
                        packageName = basePackage ?: "ai.platon.pulsar.agentic.tools",
                        testClass = toolName ?: "${toTestClassName(name)}Test",
                        targetClass = toolName ?: toTestClassName(name),
                        description = description,
                    )
                    "skill" -> DevFlowScaffolds.skill(
                        name = name,
                        description = description,
                        triggers = if (category.isNullOrBlank()) emptyList() else listOf(category),
                        tools = if (toolName.isNullOrBlank()) emptyList() else listOf(toolName),
                    )
                    else -> throw IllegalArgumentException(
                        "Unknown scaffoldFlow type: $type. Supported: b4-cli-command, agent-tool, rest-endpoint, test-class, skill")
                }
                val generated = files.entries.joinToString("\n\n") { (path, content) ->
                    "=== File: $path ===\n$content"
                }
                if (!verify) return generated

                // verify=true: run the type-appropriate build/test check after generating.
                // All of it goes through the build shell, so the check works under
                // `read-build`/`write` where the model-facing shell is disabled.
                val verification: String = when (type) {
                    "b4-cli-command" -> {
                        // Rust CLI side first (fast), then the Kotlin backend compiles.
                        val cargo = buildShell.executeRaw("cargo test --bin browser4-cli", timeoutSeconds = 300)
                        val cargoLine = if (cargo.exitCode == 0) "✓ cargo test --bin browser4-cli" else
                            "✗ cargo test failed (exit ${cargo.exitCode})"
                        "$cargoLine\n${mavenBuild.format(mavenBuild.build(buildShell, "browser4-rest", "compile", true, 300))}"
                    }
                    "agent-tool" -> {
                        val module = name.removePrefix("browser4-").let { "browser4-plugins/browser4-$it" }
                        val pluginDir = if (name.startsWith("browser4-")) "browser4-plugins/$name" else ""
                        val buildLine = mavenBuild.format(mavenBuild.build(buildShell, module, "compile", true, 300))
                        val validateLine = if (pluginDir.isNotEmpty()) {
                            ArtifactValidator.validatePlugin(pluginDir).format()
                        } else "plugin dir not resolved"
                        "$buildLine\n$validateLine"
                    }
                    "rest-endpoint" ->
                        mavenBuild.format(mavenBuild.build(buildShell, "browser4-rest", "compile", true, 300))
                    else -> "No automated verification for type '$type' — verify manually."
                }
                generated + "\n\n--- Verification ---\n$verification"
            }
            "impact" -> {
                validateArgs(args, allowed = setOf("path"), required = setOf("path"), functionName)
                val path = paramString(args, "path", functionName)!!
                val resolved = fs.resolvePathString(path)
                    ?: throw IllegalArgumentException("Path not allowed: $path")
                val module = inferModule(resolved)
                if (module.isBlank()) return "Cannot determine module for $path"

                buildString {
                    appendLine("Impact analysis for $path")
                    appendLine("  module: $module")
                    if (module == ModuleMap.CLI_CRATE || path.contains("/cli/")) {
                        appendLine("  Rust CLI: ${ModuleMap.cargoTestCommand()}")
                        appendLine("  Note: CLI changes may require the Kotlin backend to accept new tools — " +
                            "also run coding.mvnBuild(module=\"browser4-rest\")")
                    } else {
                        // Prefer the LIVE pom graph (anti-staleness); fall back to the static snapshot.
                        val graph = scanModuleGraph(fs)
                        val affected = if (module in graph.nodes) {
                            ModuleGraph.transitiveDependents(graph, module)
                        } else {
                            ModuleMap.transitiveDependents(module)
                        }
                        appendLine("  affects (transitively): ${affected.joinToString(", ")}")
                        appendLine("  test: ${ModuleMap.mavenTestCommand(module)}")
                        appendLine("  also run for dependents: ${affected.drop(1).joinToString(", ")}")
                        if (module !in graph.nodes) {
                            appendLine("  ⚠ module not found in the live pom graph — static snapshot used; " +
                                "run coding.moduleGraph() to check for drift")
                        }
                    }
                }.trimEnd()
            }
            "moduleGraph" -> {
                validateArgs(args, allowed = setOf("module"), required = emptySet(), functionName)
                val module = paramString(args, "module", functionName, required = false, default = null)
                val graph = scanModuleGraph(fs)
                if (module.isNullOrBlank()) {
                    ModuleGraph.format(graph, ModuleMap.MODULES)
                } else {
                    if (module !in graph.nodes) {
                        "Module '$module' not found in the live pom graph. Known: ${graph.nodes.keys.sorted().joinToString(", ")}"
                    } else {
                        val affected = ModuleGraph.transitiveDependents(graph, module)
                        buildString {
                            appendLine("Module: $module [${graph.nodes[module]!!.artifactId}]")
                            appendLine("  directly depends on: ${graph.nodes[module]!!.dependencies.joinToString(", ")}")
                            appendLine("  affects (transitively): ${affected.joinToString(", ")}")
                            appendLine("  test: ${ModuleMap.mavenTestCommand(module)}")
                            val missing = ModuleGraph.drift(graph, ModuleMap.MODULES)
                            if (missing.isNotEmpty()) {
                                appendLine("⚠ static ModuleMap snapshot is missing these real modules: ${missing.joinToString(", ")}")
                            }
                        }.trimEnd()
                    }
                }
            }
            "runCode" -> {
                validateArgs(args, allowed = setOf("language", "code", "timeoutSeconds"), required = setOf("language", "code"), functionName)
                val language = paramString(args, "language", functionName)!!
                val code = paramString(args, "code", functionName)!!
                val timeout = paramLong(args, "timeoutSeconds", functionName, required = false, default = 30L) ?: 30L
                // The method gate is effect-level: an operator grant for `proc.spawn` unlocks
                // `runCode` as a whole. Check the *interpreter* too, so a grant for one program
                // cannot be spent on another. An unsupported language keeps its old answer.
                val interpreter = codeRunner.interpreterFor(language)
                if (interpreter != null && !policy.allowsCommandExecution(interpreter)) {
                    return PermissionAudit.denied(
                        tool = "$domain.runCode",
                        code = PermissionAudit.CODE_TOOL_DENIED,
                        detail = "interpreter '$interpreter' is not covered by an active operator grant",
                        hint = "request operator approval with " +
                            "coding.requestAccess(effect=\"proc.spawn\", target=\"$interpreter\") — the " +
                            "grant covers that program only; the preset's own execution surface stays unaffected",
                        needed = Effect.PROC_SPAWN.id,
                    )
                }
                val result = codeRunner.run(
                    language,
                    code,
                    timeoutSeconds = timeout.coerceIn(1, 120),
                    networkAllowed = policy.allowNetwork || policy.hasActiveNetworkGrant(),
                    // Same seam as `coding.shell` for this task: an unrestricted run is unsandboxed
                    // here too, and every other policy keeps the process-wide backend choice.
                    sandbox = CodingComponents.sandbox(policy),
                )
                buildString {
                    if (result.timedOut) appendLine("⏱ Timed out after ${timeout}s — process killed")
                    if (result.stdout.isNotBlank()) appendLine(result.stdout.trimEnd())
                    if (result.stderr.isNotBlank()) appendLine("stderr: ${result.stderr.trimEnd()}")
                    appendLine("exit code: ${result.exitCode}")
                }.trimEnd()
            }
            "runCodeLanguages" -> {
                validateArgs(args, allowed = emptySet(), required = emptySet(), functionName)
                "Supported: ${codeRunner.supportedLanguages().joinToString(", ")}"
            }

            // --- Artifact scaffolding & validation ---
            "scaffold" -> {
                val allowed = setOf("type", "pluginName", "domain", "basePackage",
                    "toolMethod", "toolDescription", "pdkVersion", "name", "description",
                    "triggers", "tools", "purpose", "scriptType", "shell", "verify")
                validateArgs(args, allowed = allowed, required = setOf("type"), functionName)
                val type = paramString(args, "type", functionName)!!
                val params = args.filterKeys { it !in setOf("type", "verify") }
                    .mapValues { it.value?.toString() ?: "" }
                    .filterValues { it.isNotEmpty() }
                    .toMutableMap()
                // Default the plugin's pdk parent version from the repo VERSION file when available
                if (type == "plugin" && !params.containsKey("pdkVersion")) {
                    val versionFile = fs.readFile("VERSION")
                    if (!versionFile.startsWith("Error:") && versionFile.isNotBlank()) {
                        params["pdkVersion"] = versionFile.trim()
                    }
                }
                // The CLI (and the LLM prompt) use "name"; the plugin template reads
                // "pluginName". Map it so `code scaffold plugin --name X` names the plugin.
                if (type == "plugin" && !params.containsKey("pluginName") && params.containsKey("name")) {
                    params["pluginName"] = params["name"]!!
                }
                val result = ArtifactScaffolds.scaffold(type, params)
                if (result.size == 1 && result.containsKey("_content")) {
                    result["_content"]!!
                } else {
                    result.entries.joinToString("\n\n") { (path, content) ->
                        "=== File: $path ===\n$content"
                    }
                }
            }
            "scaffoldToDir" -> {
                val allowed = setOf("type", "dir", "pluginName", "name", "domain", "basePackage",
                    "toolMethod", "toolDescription", "description",
                    "triggers", "tools", "purpose", "scriptType", "shell", "verify")
                validateArgs(args, allowed = allowed, required = setOf("type", "dir"), functionName)
                val type = paramString(args, "type", functionName)!!
                val dir = paramString(args, "dir", functionName)!!
                val verify = paramBool(args, "verify", functionName, required = false, default = false) ?: false
                val params = args.filterKeys { it !in setOf("type", "dir", "verify") }
                    .mapValues { it.value?.toString() ?: "" }
                    .filterValues { it.isNotEmpty() }
                    .toMutableMap()
                // Same as scaffold: pdk version comes from VERSION (required for
                // plugins — no hardcoded fallback), name → pluginName.
                if (type == "plugin" && !params.containsKey("pdkVersion")) {
                    val versionFile = fs.readFile("VERSION")
                    if (!versionFile.startsWith("Error:") && versionFile.isNotBlank()) {
                        params["pdkVersion"] = versionFile.trim()
                    }
                }
                if (type == "plugin" && !params.containsKey("pluginName") && params.containsKey("name")) {
                    params["pluginName"] = params["name"]!!
                }
                val files = ArtifactScaffolds.scaffold(type, params)
                if (files.size == 1 && files.containsKey("_content")) {
                    "scaffoldToDir materializes multi-file artifacts only (plugin). " +
                        "For type '$type' use scaffold to get the content."
                } else {
                    val written = mutableListOf<String>()
                    for ((relPath, content) in files) {
                        val target = "$dir/${relPath.removePrefix("/")}"
                        fs.writeFile(target, content)
                        written += target
                    }
                    val sb = StringBuilder(
                        "✓ Scaffolded $type into $dir (${written.size} files):\n${written.joinToString("\n")}"
                    )
                    if (type == "plugin") {
                        // Register the new module in the browser4-plugins aggregator
                        // pom so `mvn -pl browser4-plugins/<name> ...` resolves it.
                        val normalizedDir = dir.replace('\\', '/').trimEnd('/')
                        val module = normalizedDir.substringAfterLast('/')
                        if (normalizedDir.startsWith("browser4-plugins/") && module.isNotBlank()) {
                            val aggregator = fs.readFile("browser4-plugins/pom.xml")
                            if (!aggregator.startsWith("Error:") && !aggregator.contains("<module>$module</module>")) {
                                // Match the indentation of the FIRST existing <module>
                                // line so the new entry does not drift the block's style.
                                // The closing-tag line carries its own 4-space indent:
                                // replacing the whole tail (instead of just
                                // "</modules>") keeps the new module line at exactly
                                // `indent` spaces — the old form left those 4 spaces
                                // in place and crept the indent +4 per scaffold
                                // (8 → 12 → 16).
                                val moduleLine = Regex("""(?m)^(\s*)<module>[^<]+</module>\s*$""")
                                val indent = moduleLine.findAll(aggregator).firstOrNull()
                                    ?.groupValues?.get(1) ?: "        "
                                val closing = "    </modules>"
                                val updated = if (aggregator.contains(closing)) {
                                    aggregator.replace(closing, "$indent<module>$module</module>\n$closing")
                                } else {
                                    aggregator.replace("</modules>", "$indent<module>$module</module>\n    </modules>")
                                }
                                if (updated != aggregator) {
                                    val writeResult = fs.writeFile("browser4-plugins/pom.xml", updated)
                                    if (writeResult.startsWith("✓")) {
                                        sb.append("\n✓ Registered module $module in browser4-plugins/pom.xml")
                                    }
                                }
                            }
                        }
                        if (verify) {
                            val resolved = fs.resolvePathString(dir)
                                ?: throw IllegalArgumentException("Path not allowed: $dir")
                            sb.append("\n\n--- Plugin validation ---\n")
                            sb.append(ArtifactValidator.validatePlugin(resolved).format())
                        }
                        // Keep the static ModuleMap snapshot in sync so ModuleMapDriftE2ETest
                        // and `validate repo-consistency` stay green for the new module.
                        syncModuleMapForNewPlugin(fs, module, sb)
                    }
                    sb.toString()
                }
            }
            "validate" -> {
                validateArgs(args, allowed = setOf("type", "path", "json"), required = setOf("type"), functionName)
                val type = paramString(args, "type", functionName)!!
                val path = paramString(args, "path", functionName, required = false, default = null)
                val json = paramBool(args, "json", functionName, required = false, default = false) ?: false
                when (type) {
                    "plugin" -> {
                        // Resolve through the fs sandbox before handing the raw path to the validator
                        val resolved = fs.resolvePathString(path ?: throw IllegalArgumentException("path is required for type 'plugin'"))
                            ?: throw IllegalArgumentException("Path not allowed: $path")
                        val result = ArtifactValidator.validatePlugin(resolved)
                        if (json) validationJson(result) else result.format()
                    }
                    "skill" -> {
                        val content = fs.readFile(path ?: throw IllegalArgumentException("path is required for type 'skill'"))
                        val result = ArtifactValidator.validateSkill(content, path)
                        // Cross-check every domain.method( reference in the skill body
                        // against the tools the agent can actually see/call.
                        val refIssues = ArtifactValidator.validateToolReferences(content, knownTools(), path)
                        val combined = ValidationResult.of(result.issues + refIssues)
                        if (json) validationJson(combined) else combined.format()
                    }
                    "js" -> {
                        val content = fs.readFile(path ?: throw IllegalArgumentException("path is required for type 'js'"))
                        val result = ArtifactValidator.validateJs(content, path)
                        if (json) validationJson(result) else result.format()
                    }
                    "script" -> {
                        val content = fs.readFile(path ?: throw IllegalArgumentException("path is required for type 'script'"))
                        val result = ArtifactValidator.validateScript(content, path)
                        if (json) validationJson(result) else result.format()
                    }
                    "repo-consistency" -> {
                        val outcome = RepoConsistencyReporter.check(fs)
                        if (json) validationJson(outcome.result) else outcome.format()
                    }
                    else -> throw IllegalArgumentException(
                        "Unknown validate type: $type. Supported: plugin, skill, js, script, repo-consistency")
                }
            }
            "trapCheck" -> {
                validateArgs(args, allowed = setOf("path"), required = setOf("path"), functionName)
                val path = paramString(args, "path", functionName)!!
                val content = fs.readFile(path)
                if (content.startsWith("Error:")) return content
                CdpTrapCheck.format(content)
            }
            "protect" -> {
                validateArgs(args, allowed = setOf("path", "on"), required = emptySet(), functionName)
                val path = paramString(args, "path", functionName, required = false, default = null)
                if (path.isNullOrBlank()) return fs.protectedList()
                val on = paramBool(args, "on", functionName, required = false, default = true) ?: true
                fs.protect(path, on)
            }
            "resumeDevTask" -> {
                validateArgs(args, allowed = setOf("taskId"), required = setOf("taskId"), functionName)
                resumeDevTask(paramString(args, "taskId", functionName)!!, receiver as Target)
            }
            "verify" -> {
                validateArgs(
                    args,
                    allowed = setOf("module", "checks", "runTests", "testClasses", "files", "timeoutSeconds", "json"),
                    required = emptySet(),
                    functionName,
                )
                val module = paramString(args, "module", functionName, required = false, default = null)
                val checks = paramStringList(args, "checks", functionName, required = false)
                val runTests = paramBool(args, "runTests", functionName, required = false, default = false) ?: false
                val testClasses = paramStringList(args, "testClasses", functionName, required = false)
                val files = paramStringList(args, "files", functionName, required = false)
                val timeout = paramLong(args, "timeoutSeconds", functionName, required = false, default = 300L) ?: 300L
                val json = paramBool(args, "json", functionName, required = false, default = false) ?: false
                val report = verification.verify(
                    shell = buildShell,
                    fs = fs,
                    module = module,
                    checks = checks,
                    runTests = runTests,
                    testClasses = testClasses,
                    trapCheckFiles = files,
                    timeoutSeconds = timeout,
                )
                // Human summary stays readable; the trailing VERDICT_JSON line
                // is the machine contract (finish gate, CLI --json, eval harness).
                if (json) report.toJson() else report.format()
            }
            "devTask" -> {
                validateArgs(args, allowed = setOf("task", "verify", "runTests", "execute", "module", "json"), required = setOf("task"), functionName)
                val task = paramString(args, "task", functionName)!!
                val verify = paramBool(args, "verify", functionName, required = false, default = false) ?: false
                val runTests = paramBool(args, "runTests", functionName, required = false, default = false) ?: false
                val execute = paramBool(args, "execute", functionName, required = false, default = false) ?: false
                val moduleOverride = paramString(args, "module", functionName, required = false, default = null)
                val json = paramBool(args, "json", functionName, required = false, default = false) ?: false

                // Resolve module mentions against the LIVE pom graph when possible.
                val graph = runCatching { scanModuleGraph(fs) }.getOrNull()
                val knownModules = graph?.nodes?.keys?.toList()?.takeIf { it.isNotEmpty() }
                    ?: ModuleMap.MODULES
                // Bare filenames (e.g. "Browser4WebDriver.kt") have no directory
                // part, so the planner cannot bind them to a module on its own
                // (eval K1). Resolve them against the live workspace first.
                val fileIndex = buildBareFileIndex(fs, task)
                val plan = DevTaskPlanner.plan(task, knownModules, fileIndex)
                val planModules = if (!moduleOverride.isNullOrBlank()) {
                    listOf(moduleOverride)
                } else {
                    plan.modules + plan.newPluginModules
                }
                val planText = buildString {
                    appendLine("Dev task plan (${plan.steps.size} steps):")
                    plan.steps.forEach { s ->
                        appendLine("  ${s.order}. [${s.tool}] ${s.purpose}")
                        appendLine("      ${s.command}")
                    }
                    appendLine("Signals: ${plan.summary}")
                    if (plan.acceptance.isNotEmpty()) {
                        // Rendered by the module's pure helper (single source of the format).
                        appendLine(ai.platon.pulsar.coding.AcceptanceSummary.summarize(plan.acceptance))
                    }
                    if (planModules.isNotEmpty() && moduleOverride.isNullOrBlank()) {
                        appendLine("Inferred modules: ${planModules.joinToString(", ")}")
                    }
                    if (moduleOverride != null) {
                        appendLine("Module override: $moduleOverride")
                    }
                    if (graph == null) {
                        appendLine("⚠ live pom graph unavailable — static ModuleMap used for normalization")
                    }
                }.trimEnd()

                if (execute) {
                    return executeDevTaskPlan(planText, plan, receiver as Target, task)
                }

                if (!verify) return planText

                // verify=true: run the deterministic gate against the live
                // workspace. Same tie-break rule as DevTaskPlanner.buildSteps: a
                // freshly scaffolded plugin module wins over same-depth
                // DEPENDENTS-key mentions, so verify/runTests never compile the
                // wrong module.
                val verifyCandidates = if (moduleOverride.isNullOrBlank()) {
                    plan.newPluginModules + plan.modules
                } else {
                    planModules
                }
                val mavenModule = verifyCandidates.filter { it != ModuleMap.CLI_CRATE }
                    .maxByOrNull { it.count { c -> c == '/' } }
                    ?: verifyCandidates.firstOrNull()
                val fileArg = plan.driverFiles.take(1)
                // The test check must run where the named test class lives — the
                // planner's binding, not the deepest compiled module. Running
                // `-Dtest=` elsewhere executes zero tests and Maven still exits 0
                // (surefire.failIfNoSpecifiedTests=false), i.e. a false green.
                val testModule = if (moduleOverride.isNullOrBlank()) plan.testTarget else mavenModule
                val report = verification.verify(
                    shell = buildShell,
                    fs = fs,
                    module = mavenModule,
                    // repo-consistency always runs; compile is only meaningful
                    // with a module; trapCheck only with a driver file; the test
                    // check is requested explicitly.
                    checks = listOf("compile", "repo-consistency", "trapCheck"),
                    runTests = runTests,
                    testClasses = plan.testClasses,
                    trapCheckFiles = fileArg,
                    timeoutSeconds = 600,
                    testModule = testModule,
                )
                planText + "\n\n--- Verification ---\n" + (if (json) report.toJson() else report.format())
            }

            "tokenStats" -> {
                validateArgs(args, allowed = setOf("reset"), required = emptySet(), functionName)
                val report = tokenStats.report()
                if (paramBool(args, "reset", functionName, required = false, default = false) == true) {
                    tokenStats.reset()
                }
                report
            }
            "estimateTokens" -> {
                validateArgs(args, allowed = setOf("text"), required = setOf("text"), functionName)
                val text = paramString(args, "text", functionName)!!
                "≈ ${TokenEstimator.estimateTokens(text)} tokens (${text.length} chars)"
            }
            "classInfo" -> {
                validateArgs(args, allowed = setOf("class"), required = setOf("class"), functionName)
                val className = paramString(args, "class", functionName)!!
                classInfoReport(className)
            }

            else -> throw IllegalArgumentException("Unsupported coding method: $functionName(${args.keys})")
        }
    }

    /**
     * Execute a [DevTaskPlanner.DevPlan] step by step using the same coding
     * methods exposed to LLM agents. Execution is fail-fast: the first failing
     * step stops the run and reports which step failed.
     *
     * With `-Dbrowser4.agent.workspace.isolation=worktree` (plan P2.1/P2.2) the
     * whole run happens in an isolated git worktree: the steps receive a
     * shell + filesystem rooted there (so build artifacts and shell side effects
     * are isolated too), the change is merged back only when every step
     * succeeded, and an exception discards the worktree — the main tree was
     * never written to.
     */
    private suspend fun executeDevTaskPlan(
        planText: String,
        plan: DevTaskPlanner.DevPlan,
        receiver: Target,
        task: String,
    ): String {
        val store = DevTaskCheckpointStore(receiver.fs.workspaceRoot)
        val now = java.time.Instant.now().toString()
        val checkpoint = DevTaskCheckpoint(
            id = "dt-" + now.replace(Regex("[^0-9]"), "").take(17),
            task = task,
            steps = plan.steps.map {
                DevTaskStepSnapshot(it.order, it.tool, it.purpose, it.command, it.args)
            },
            createdAt = now,
            updatedAt = now,
        )
        store.save(checkpoint)
        return runCheckpointedPlan(planText, plan, receiver, checkpoint, store, resumed = false)
    }

    /**
     * Resume a dev task from its checkpoint (plan P2.4).
     *
     * Completed steps are skipped (their effects are already on disk — or in the
     * retained worktree), the remaining steps run in order, and the checkpoint is
     * updated after each one, so a second crash can be resumed again.
     */
    private suspend fun resumeDevTask(taskId: String, receiver: Target): String {
        val store = DevTaskCheckpointStore(receiver.fs.workspaceRoot)
        val checkpoint = store.load(taskId)
            ?: return "No dev-task checkpoint found for '$taskId' under " +
                "${receiver.fs.workspaceRoot.resolve(DevTaskCheckpointStore.DIR)}"
        if (checkpoint.isDone) {
            return "Dev task ${checkpoint.id} already completed (state=${checkpoint.state}). " +
                "Start a new task instead of resuming it."
        }
        val steps = checkpoint.steps.sortedBy { it.order }.map {
            DevTaskPlanner.PlanStep(it.order, it.tool, it.purpose, it.command, it.args)
        }
        val plan = DevTaskPlanner.DevPlan(
            summary = checkpoint.task,
            modules = emptyList(),
            files = emptyList(),
            driverFiles = emptyList(),
            testClasses = emptyList(),
            newPluginModules = emptyList(),
            steps = steps,
        )
        val header = buildString {
            appendLine("Resuming dev task ${checkpoint.id} (${checkpoint.completed.size}/${checkpoint.steps.size} steps done):")
            checkpoint.steps.forEach { s ->
                val mark = if (checkpoint.completed.any { it.order == s.order }) "✓" else " "
                appendLine("  [$mark] ${s.order}. [${s.tool}] ${s.purpose}")
                appendLine("      ${s.command}")
            }
            if (checkpoint.failureMessage != null) {
                appendLine("Previous failure at step ${checkpoint.failedStep}: ${checkpoint.failureMessage}")
            }
        }.trimEnd()
        return runCheckpointedPlan(header, plan, receiver, checkpoint, store, resumed = true)
    }

    private suspend fun runCheckpointedPlan(
        planText: String,
        plan: DevTaskPlanner.DevPlan,
        receiver: Target,
        checkpointIn: DevTaskCheckpoint,
        store: DevTaskCheckpointStore,
        resumed: Boolean,
    ): String {
        // A dev-task may create a worktree and merge it into the checkout; the checkout
        // lock is what serialises that against an `agent run --coding` merge (another
        // process) or a second dev-task. Null when the workspace is already a managed
        // worktree — a dev-task nested inside an isolated run is covered by its own
        // task's lock, and taking a second one would deadlock against it.
        val lock = acquireDevTaskLock(receiver.fs.workspaceRoot, checkpointIn.id)
        return try {
            runCheckpointedPlanBody(planText, plan, receiver, checkpointIn, store, resumed)
        } finally {
            lock?.release()
        }
    }

    private suspend fun runCheckpointedPlanBody(
        planText: String,
        plan: DevTaskPlanner.DevPlan,
        receiver: Target,
        checkpointIn: DevTaskCheckpoint,
        store: DevTaskCheckpointStore,
        resumed: Boolean,
    ): String {
        var checkpoint = checkpointIn

        // A failed isolated run keeps its worktree; a resume continues inside it.
        val retainedRoot = checkpoint.isolatedRoot
            ?.let { runCatching { java.nio.file.Path.of(it) }.getOrNull() }
            ?.takeIf { java.nio.file.Files.isDirectory(it) }
        val reopened = retainedRoot?.let { WorkspaceIsolation.reopen(it, checkpoint.id) }
        val isolation = reopened ?: if (retainedRoot == null) beginIsolation(receiver) else null
        val effective = when {
            reopened != null -> targetAt(reopened.isolatedRoot, receiver.policy)
            isolation != null -> targetAt(isolation.isolatedRoot, receiver.policy)
            else -> receiver
        }

        val completedOrders = checkpoint.completed.map { it.order }.toSet()
        val lines = mutableListOf<String>()
        var failed = false
        var verdictPassed: Boolean? = null

        try {
            for (step in plan.steps) {
                if (step.order in completedOrders) {
                    lines += "Step ${step.order}. [${step.tool}] skipped (already completed — resume)"
                    continue
                }
                lines += "Step ${step.order}. [${step.tool}] ${step.purpose}"
                if (step.tool == DevTaskPlanner.IMPLEMENT_TOOL) {
                    lines += "⏸ Implementation step — not mechanically executable. " +
                        "An agent must make the change (e.g. `agent run \"<task>\"`), then the " +
                        "verification step decides completion."
                    checkpoint = checkpoint.copy(
                        completed = checkpoint.completed + DevTaskStepResult(
                            step.order, step.tool, true, "contract step (agent implementation)"
                        ),
                        updatedAt = java.time.Instant.now().toString(),
                    )
                    store.save(checkpoint)
                    continue
                }
                try {
                    val method = step.tool.removePrefix("coding.")
                    val stepArgs: Map<String, Any?> = HashMap<String, Any?>().apply {
                        step.args.forEach { (key, value) -> put(key, value) }
                    }
                    val result = callFunctionOn(domain, method, stepArgs, effective)
                    val text = when (result) {
                        null -> "(no output)"
                        is String -> result
                        else -> result.toString()
                    }
                    VerificationReport.extractJson(text)?.let { json ->
                        verdictPassed = runCatching { VerificationReport.fromJson(json)?.passed }.getOrNull()
                            ?: verdictPassed
                    }
                    lines += text.trimEnd()
                    checkpoint = checkpoint.copy(
                        completed = checkpoint.completed + DevTaskStepResult(
                            step.order, step.tool, true, text.take(DevTaskCheckpointStore.MAX_STEP_OUTPUT)
                        ),
                        updatedAt = java.time.Instant.now().toString(),
                    )
                    store.save(checkpoint)
                } catch (e: Exception) {
                    lines += "FAILED: ${e.message}"
                    failed = true
                    checkpoint = checkpoint.copy(
                        state = DevTaskCheckpoint.STATE_FAILED,
                        failedStep = step.order,
                        failureMessage = e.message ?: e.javaClass.simpleName,
                        isolatedRoot = isolation?.isolatedRoot?.toString(),
                        updatedAt = java.time.Instant.now().toString(),
                    )
                    store.save(checkpoint)
                    break
                }
            }
        } catch (e: Exception) {
            // A crash outside a step (isolation failure): keep the worktree for a resume.
            logger.warn("devtask.execution aborted: {}", e.message)
            throw e
        }

        var isolationSection = ""
        if (isolation != null) {
            val outcome = if (failed) {
                // P2.1: the main tree stays clean because every write went to the
                // worktree — and the worktree is KEPT so a resume can continue.
                WorkspaceIsolation.Outcome(
                    true,
                    runCatching { isolation.changedFiles() }.getOrDefault(emptyList()),
                    "Isolated worktree kept for resume at ${isolation.isolatedRoot} (main tree untouched)",
                )
            } else {
                isolation.commit("coding.devTask execute")
            }
            isolationSection = buildString {
                appendLine()
                appendLine("--- Isolation ---")
                appendLine(if (outcome.ok) "✓ ${outcome.message}" else "✗ ${outcome.message}")
                if (outcome.changedFiles.isNotEmpty()) {
                    appendLine("Changed files (${outcome.changedFiles.size}):")
                    outcome.changedFiles.take(50).forEach { appendLine("  $it") }
                }
            }
        }

        if (!failed) {
            checkpoint = checkpoint.copy(
                state = DevTaskCheckpoint.STATE_DONE,
                verificationPassed = verdictPassed,
                isolatedRoot = null,
                updatedAt = java.time.Instant.now().toString(),
            )
            store.save(checkpoint)
        }

        return buildString {
            appendLine(planText)
            appendLine()
            appendLine("--- Execution ---")
            append(lines.joinToString("\n\n"))
            if (failed) {
                appendLine()
                appendLine("Stopped at first failure.")
            }
            append(isolationSection)
            appendLine()
            appendLine("--- Checkpoint ---")
            appendLine("id: ${checkpoint.id}  state: ${checkpoint.state}  " +
                "steps: ${checkpoint.completed.size}/${checkpoint.steps.size}" +
                (checkpoint.verificationPassed?.let { "  verify.passed=$it" } ?: ""))
            if (failed) {
                appendLine("Resume with: coding.resumeDevTask(taskId=\"${checkpoint.id}\")")
            }
            if (resumed) appendLine("Resumed run.")
        }.trimEnd()
    }

    /**
     * A coding target whose shell and filesystem are rooted at [root].
     *
     * Used for isolated dev-task workspaces (a worktree / reopened checkpoint). The receiver's
     * policy travels with it: an isolated workspace is more permissive by accident only if the
     * policy is dropped here, which would make `--fresh-workspace` a way around the preset.
     */
    private fun targetAt(root: java.nio.file.Path, policy: AgentAccessPolicy): Target =
        target(root, policy)

    /**
     * The `coding.permissions` report: what this run may do, in the terms the presets are defined in.
     *
     * A refusal is only useful if it is actionable, so this lists the *allowed* routes next to the
     * denied ones — a model that was refused `coding.shell` learns here that `coding.mvnBuild` is
     * still open under `read-build`, instead of retrying the refused call with different syntax.
     */
    private fun describePermissions(
        policy: AgentAccessPolicy,
        fs: CodingAgentFileSystem,
        approvals: AccessApprovals?,
        shell: CodingAgentShell,
    ): String {
        val yes = "yes"
        val no = "NO (refused with PERMISSION_DENIED)"
        val denied = toolSpec.keys.filter { !policy.allowsTool(domain, it) }.sorted()
        return buildString {
            appendLine("Access preset: ${policy.preset.id}")
            appendLine("Workspace root: ${fs.workspaceRoot}")
            // Background sessions are live processes this run still owns: a report that omitted
            // them would let a task forget a running build it started (see `coding.shellList`).
            appendLine("Shell sessions: ${shell.sessionSummary()}")
            // An unrestricted task must say so before the rest of the report: the rails below are
            // empty because the flag removed them, not because nothing was configured, and the model
            // (or an operator reading over its shoulder) has to be able to tell those apart.
            if (policy.unrestricted) {
                appendLine(
                    "Unrestricted: YES (`agent run --unrestricted`) — this task runs with the current OS " +
                        "user's own permissions: no preset, workspace, protected or sensitive rails and no OS " +
                        "sandbox. The OS credential stores stay refused (see `always refused` below), as do the " +
                        "commands that would destroy or rebuild the runtime this task runs inside."
                )
            }
            // Isolation, in the terms the model needs: an isolated run has a worktree
            // as its workspace and the change lands in the MAIN checkout; an in-place
            // run edits whatever the workspace names.
            val mainCheckout = runCatching { WorkspaceIsolation.resolveMainRepoRoot(fs.workspaceRoot) }.getOrNull()
            val isolationLine = when {
                mainCheckout != null -> "worktree (changes merge into $mainCheckout)"
                CodingWorkspace.isIsolationEnabled() ->
                    "requested, but this workspace is not a linked worktree — running in place"
                else ->
                    "${CodingWorkspace.isolationMode} " +
                        (WorkspaceMirror.defaultSourceRepo()?.let { "(mirror of $it)" } ?: "(no source checkout detected)")
            }
            appendLine("Isolation: $isolationLine")
            // Goals vs enforcement: the mode's profile and the backend that actually exists for it.
            // A refusal is only actionable when the model can tell which layer spoke.
            appendLine(CodingComponents.isolationSummary(policy))
            // Which channels the OS boundary covers. `coding.shell` / `runCode` / the build shell go
            // through the sandbox seam; since P3-6 the **file mutations** do too (a sandboxed child
            // performs the change, so the kernel judges it), while reads stay in the backend by design
            // (coding reads inherit the user; browse reads are workspace-scoped). The report is built
            // from the backend's declared capabilities, so a channel that genuinely cannot run inside
            // the boundary (b4.run in the AppContainer, §14.2.1) is named as uncovered instead of
            // being counted — a refusal is only actionable when the model can tell which layer spoke.
            val sandbox = runCatching { CodingComponents.sandbox(policy) }.getOrNull()
            val sandboxId = sandbox?.id ?: "off"
            val fileMutationsInBoundary = sandbox != null && sandbox.executesFileOps
            val b4RunInBoundary = sandbox != null && sandbox.executesProductCommands
            if (sandboxId == "off") {
                appendLine(
                    "OS boundary: none — every channel (shell, code, file tools, b4.run, skill scripts) " +
                        "is governed by the policy layer only."
                )
            } else {
                val covered = buildList {
                    add("coding.shell")
                    add("coding.runCode")
                    add("coding.mvnBuild/verify")
                    add("skill scripts")
                    if (b4RunInBoundary) add("b4.run")
                    if (fileMutationsInBoundary) {
                        add(
                            "every file mutation (coding.write/append/replace/editLines/delete/mkdir/" +
                                "copy/move/revert is executed by a child inside the boundary)"
                        )
                    }
                }
                val outside = buildList {
                    add("coding.read/glob/grep")
                    if (!b4RunInBoundary) add("b4.run (this backend cannot host browser4-cli)")
                    add("git/worktree/merge")
                    add("LSP/ripgrep")
                }
                appendLine(
                    "OS boundary ($sandboxId) covers: ${covered.joinToString(", ")}. " +
                        "NOT covered (backend process, policy layer only): ${outside.joinToString(", ")}."
                )
            }
            // Reads are not limited by the preset: the readable roots are where Browser4's own
            // data/temp/checkout live, and a model that was refused a workspace write needs to
            // know it can still read them (and where the list comes from).
            appendLine(
                "Readable roots (read-only, outside the workspace): " +
                    ReadablePaths.describe() + " (+ -Dbrowser4.agent.readPaths=...)"
            )
            // `agent run --add-dir`: extra folders this task may read, write and run commands in.
            // Listed separately because they are neither the workspace nor read-only, and the
            // model needs their absolute paths — a relative path can only name the workspace.
            if (policy.additionalDirs.isNotEmpty()) {
                appendLine(
                    "Added folders (read+write scope for this task, --add-dir): " +
                        AdditionalDirs.describe(policy.additionalDirs)
                )
            }
            // Other tasks' workspaces are neither the workspace nor a request: the policy decides
            // whether they are writable at all (`-Dbrowser4.agent.allowTaskWorkspaceWrites`), so the
            // report says which case this task is in instead of listing paths that would be refused.
            if (policy.allowTaskWorkspaceWrites) {
                val siblings = CodingComponents.taskWorkspaceRoots(fs.workspaceRoot, policy)
                appendLine(
                    "Other task workspaces (read+write): " +
                        if (siblings.isEmpty()) {
                            "none in the last ${TaskWorkspaces.writeDays()} day(s) " +
                                "(-Dbrowser4.agent.taskWorkspaceWriteDays=  " +
                                "-Dbrowser4.agent.allowTaskWorkspaceWrites=false)"
                        } else {
                            TaskWorkspaces.describe(siblings) +
                                " (+ -Dbrowser4.agent.allowTaskWorkspaceWrites=false to refuse)"
                        }
                )
            } else {
                appendLine("Other task workspaces (read+write): none (allowTaskWorkspaceWrites=false)")
            }
            appendLine("Files:")
            appendLine("  read workspace           : $yes")
            appendLine("  write workspace          : ${if (policy.allowsFileMutation()) yes else no}")
            // "Outside the workspace" is NOT the whole story: the declared toolchain/cache roots
            // (`~/.m2`, `~/.gradle`, `%TEMP%`, the JDK, SystemRoot) are writable by design, and a
            // report that reads like an absolute fence made a redirect into `%TEMP%` look like a
            // hole (measured 2026-11-20, permission-e2e A04/A15). Name the exception here.
            appendLine(
                "  paths outside workspace  : ${if (policy.allowExternalAccess) yes else no}" +
                    if (policy.allowExternalAccess) "" else
                        " (except the declared toolchain/cache roots — `~/.m2`, `~/.gradle`, `%TEMP%`, the JDK " +
                            "and SystemRoot — which stay writable so a build can run)"
            )
            appendLine("  delete/copy/move         : ${if (policy.allowDestructive) yes else no}")
            appendLine("Build and execution:")
            // Ask the policy, not the preset: an operator grant can unlock the build under `read`,
            // and a report that contradicts the gate is worse than no report.
            appendLine("  project build (mvn/verify): ${if (policy.allowsTool(domain, "mvnBuild")) yes else no}")
            appendLine("  shell + arbitrary code    : ${if (policy.allowsExec()) yes else no}")
            // An active `net.connect` grant enables the network flag the shell passes to the
            // sandbox; the report must follow the gate rather than the raw preset field.
            appendLine(
                "  network shell commands    : " +
                    "${if (policy.allowNetwork || policy.hasActiveNetworkGrant()) yes else no}"
            )
            if (policy.denyTools.isNotEmpty()) {
                appendLine("Explicitly denied by configuration: ${policy.denyTools.sorted().joinToString(", ")}")
            }
            appendLine("Denied coding methods (${denied.size}): ${denied.joinToString(", ").ifEmpty { "none" }}")
            // The rails, not the capabilities: a model that reads this must learn what it can never
            // touch — `protectedList()` alone only shows the session's dynamic protections, which
            // made the report answer "No protections." next to a guarded bookkeeping tree.
            appendLine("Protections:")
            // An empty list next to "Unrestricted: YES" would read as "nothing configured", which is
            // a different statement from "this task dropped the rails" — say which one it is.
            val noProtections = if (policy.unrestricted) "none (unrestricted)" else "none"
            appendLine(
                "  protected files   : " +
                    policy.protectedFiles.sorted().joinToString(", ").ifEmpty { noProtections }
            )
            appendLine(
                "  protected dirs    : " +
                    policy.protectedDirs.sorted().joinToString(", ").ifEmpty { noProtections }
            )
            appendLine(
                "  credential paths  : " + policy.sensitivePaths.sorted().joinToString(", ").ifEmpty {
                    if (policy.unrestricted) {
                        // The policy list is empty on purpose; the hard rail is the static list.
                        "none in this policy — the `always refused` stores below still apply"
                    } else {
                        "none"
                    }
                }
            )
            // A readable root relaxes a credential entry (the data root is on both lists), so the
            // model must know which locations are still refused whatever it configures.
            appendLine("  always refused    : ${ReadablePaths.ALWAYS_REFUSED.sorted().joinToString(", ")}")
            appendLine(
                "  session policies  : " +
                    fs.protectedList().lines().joinToString("; ") { it.trim() }.ifBlank { "none" }
            )
            // B4: the capability view. The preset says what the model may *spell*; these lines say
            // what the run actually reached, which is what an operator needs to decide whether the
            // scope is too wide. Counts are process-wide, like [PermissionAudit] itself.
            appendLine("Capabilities and observed activity:")
            if (policy.unrestricted) {
                // The boundary Authorizer this task was built with is a pass-through: printing the
                // capability ids and their limits would describe a gate that is not there.
                appendLine(
                    "  boundary grants   : none — the boundary authorizer is a pass-through for this task"
                )
                appendLine("  declared effects  : none enforced (no workspace boundary, no capability budget)")
                appendLine("  budget            : unbounded per call")
            } else {
                appendLine(
                    "  boundary grants   : ${CodingComponents.CAP_FS_BOUNDARY} (canonical, file tools), " +
                        "${CodingComponents.CAP_SHELL_BOUNDARY} (lexical, shell)"
                )
                appendLine("  declared effects  : fs.read, fs.write (both boundary grants)")
                appendLine(
                    "  budget            : unbounded per call; the boundary Authorizer enforces limits, " +
                        "preset budget accounting is not wired yet (M2)"
                )
            }
            val events = PermissionAudit.snapshot()
            fun count(tool: String, code: String): Int = events["$tool:$code"] ?: 0
            appendLine(
                "  out-of-scope writes: ${count("coding.fs", PermissionAudit.CODE_OUT_OF_SCOPE_WRITE)} " +
                    "(writes allowed only by allowExternalAccess)"
            )
            appendLine(
                "  network targets   : ${count("coding.shell", PermissionAudit.CODE_NETWORK_TARGET)} " +
                    "(network commands that ran)"
            )
            appendLine(
                "  scope uncertain   : ${count("coding.shell", PermissionAudit.CODE_SCOPE_UNCERTAIN)} " +
                    "(shell commands naming outside paths; the string layer cannot confirm a write)"
            )
            appendLine(
                "  env passthrough   : ${count("coding.env", PermissionAudit.CODE_ENV_PASSTHROUGH)} " +
                    "(secret-shaped variables explicitly passed to a child process)"
            )
            // Shapes the decomposer cannot parse are handed to the platform shell, so they produce
            // no refusal and no counter here: the only refusals this view reports are policy ones.
            appendLine(
                if (policy.unrestricted) {
                    // Report the sandbox THIS task's shell runs under, not the process-wide
                    // configuration: an unrestricted shell is built with the pass-through sandbox,
                    // so echoing ExecutionSandboxes.current() would describe a stricter environment
                    // than the one the task actually has.
                    "  execution sandbox : off (not applied — this task is unrestricted; the OS user's " +
                        "own permissions are the limit)"
                } else {
                    "  execution sandbox : ${ExecutionSandboxes.current().id} (an unknown or unavailable " +
                        "sandbox fails hard instead of running unsandboxed)"
                }
            )
            appendLine(
                "Scope of this policy: the presets bound what the model can *spell* — mutating paths, " +
                    "commands and code. A build still executes the project's own code (Maven plugins, " +
                    "npm scripts), so treat a build as running repository code, not as a sandbox."
            )
            // Plan P4-1: the approval view. Pending requests and operator grants in force explain why
            // a method the preset denies may still work, and what is waiting for an operator.
            appendLine("Operator approval:")
            if (approvals == null) {
                appendLine("  channel: none — coding.requestAccess cannot reach an operator in this run")
            } else {
                approvals.describe().lines().forEach { appendLine("  $it") }
            }
        }.trimEnd()
    }

    /**
     * Answer `coding.requestAccess` when no operator channel is attached.
     *
     * Two very different situations share that shape: the target *is* requestable (nobody can decide
     * it here — say so) and the target crosses a rail (it **is** decided, and the decision is
     * `ACCESS_DENIED`). Returning the "no channel" text for the second case told the model to retry
     * with a wider preset, so the rail decision is answered with its code and reason.
     */
    private fun renderDeniedRequestWithoutChannel(
        effect: Effect,
        target: CodingTarget,
        policy: AgentAccessPolicy,
        workspaceRoot: Path,
    ): String {
        val probe = AccessApprovals("no-task", { policy }, { workspaceRoot })
        if (probe.guardrailViolation(effect, target) != null) {
            // `request` applies the rails and audits both the request and the refusal.
            return renderAccessRequest(probe.request(effect, target))
        }
        return "No approval channel is attached to this task: an operator cannot approve a request " +
            "here. Continue with the tools this preset grants, or re-run with a wider --access preset."
    }

    /** Renders one `coding.requestAccess` answer: id, state, what is needed and what still works. */
    private fun renderAccessRequest(request: AccessRequest): String = buildString {
        append("{")
        append("\"requestId\":").append(jsonLiteral(request.id)).append(",")
        append("\"state\":").append(jsonLiteral(request.state.name.lowercase())).append(",")
        // The machine-readable half of the decision: a rail refuses at request time, so a `denied`
        // state must name its code and reason instead of looking like a pending item whose operator
        // channel is missing.
        append("\"code\":").append(jsonLiteral(accessDecisionCode(request))).append(",")
        append("\"decisionReason\":").append(request.decisionReason?.let { jsonLiteral(it) } ?: "null").append(",")
        append("\"effect\":").append(jsonLiteral(request.effect.id)).append(",")
        append("\"target\":").append(jsonLiteral(request.target.describe())).append(",")
        append("\"needed\":").append(jsonLiteral(request.effect.id)).append(",")
        append("\"expiresAt\":").append(request.expiresAt?.let { jsonLiteral(it.toString()) } ?: "null").append(",")
        append("\"alternatives\":").append(jsonLiteral(alternativesFor(request.effect)))
        append("}")
    }

    /**
     * The decision code of [request] in the same `PermissionAudit` vocabulary the rest of the report
     * uses: `ACCESS_DENIED` once a rail (or an operator) refused it, `ACCESS_APPROVED` once granted,
     * `null` while it is still pending.
     */
    private fun accessDecisionCode(request: AccessRequest): String = when (request.state) {
        AccessState.DENIED -> PermissionAudit.CODE_ACCESS_DENIED
        AccessState.APPROVED -> PermissionAudit.CODE_ACCESS_APPROVED
        else -> ""
    }

    private fun alternativesFor(effect: Effect): String = when (effect) {
        Effect.FS_READ -> "use coding.explain to see which boundary refused it, then retry after approval"
        Effect.FS_WRITE -> "continue with read/list/plan steps and retry the write after approval"
        Effect.FS_EXEC -> "use coding.mvnBuild/validate when the preset allows a build, then retry after approval"
        Effect.PROC_SPAWN -> "use coding.runCodeLanguages or coding.mvnBuild when allowed, then retry after approval"
        Effect.NET_CONNECT -> "an approval turns on the network flag for coding.shell and coding.runCode; " +
            "the host scope is advisory only, so keep the command or script to the approved host"
        Effect.SECRET_READ -> "credentials are never granted; use a workspace copy instead"
    }

    private fun jsonLiteral(value: String): String = buildString {
        append('"')
        value.forEach { c ->
            when (c) {
                '"' -> append("\\\"")
                '\\' -> append("\\\\")
                '\n' -> append("\\n")
                '\r' -> append("\\r")
                '\t' -> append("\\t")
                else -> if (c < ' ') append(String.format("\\u%04x", c.code)) else append(c)
            }
        }
        append('"')
    }

    /** Coding methods that mutate files; used to pick the FS_WRITE effect for `coding.explain`. */
    private val WRITE_METHODS = setOf(
        "write", "replace", "replaceRegex", "editLines", "insertAfter",
        "delete", "mkdir", "copy", "move", "revert",
    )

    /**
     * Dry-runs the workspace-boundary decision for [path] and reports what the file-system and the
     * shell boundary would decide, without reading or writing anything.
     *
     * Both decisions come from the same shared [Authorizer] instance the real tools use, so the
     * report is authoritative: a path the file system refuses (canonical, link-following) but the
     * shell allows (lexical) is a junction inside the workspace that points elsewhere — a classic
     * "why does `coding.read` fail here?" case.
     */
    private fun explainBoundary(fs: CodingAgentFileSystem, path: String, method: String?): String {
        val raw = Path.of(path)
        val resolved = if (raw.isAbsolute) raw.normalize() else fs.workspaceRoot.resolve(path).normalize()
        val effect = if (method in WRITE_METHODS) Effect.FS_WRITE else Effect.FS_READ
        val authorizer = fs.activeBoundaryAuthorizer

        val fsDecision = authorizer.decide(
            Request(
                tool = "coding.${method ?: "read"}",
                effects = setOf(effect),
                targets = listOf(CodingTarget.PathTarget(resolved)),
                capabilityId = CodingComponents.CAP_FS_BOUNDARY,
            )
        )
        val shellDecision = authorizer.decide(
            Request(
                tool = "coding.${method ?: "shell"}",
                effects = setOf(effect),
                targets = listOf(CodingTarget.PathTarget(resolved)),
                capabilityId = CodingComponents.CAP_SHELL_BOUNDARY,
            )
        )

        return buildString {
            appendLine("Path: $resolved")
            appendLine("Effect: ${effect.id}")
            appendLine("File-system boundary (canonical, link-following): ${renderDecision(fsDecision)}")
            appendLine("Shell boundary (lexical, spelling-based): ${renderDecision(shellDecision)}")
            appendLine(
                "Rails (checked separately by the real tool call): credential locations " +
                    "(sensitive paths) and protected directories are orthogonal guardrails, not part " +
                    "of the capability scope - 'coding.permissions' lists them."
            )
        }.trimEnd()
    }

    private fun renderDecision(decision: Decision): String = when (decision) {
        Decision.Allow -> "ALLOW"
        is Decision.AllowWithBudget -> "ALLOW (within budget of ${decision.capability.value})"
        is Decision.Deny -> "DENY code=${decision.code} effect=${decision.effect.id} target=${decision.target}"
    }

    /** Start an isolated workspace when the switch is on and the tree supports it. */
    private suspend fun beginIsolation(receiver: Target): WorkspaceIsolation? {
        if (!CodingWorkspace.isIsolationEnabled()) return null
        val root = receiver.fs.workspaceRoot
        if (!WorkspaceIsolation.isAvailable(root)) {
            logger.warn(
                "workspace isolation requested but {} is not a git work tree — executing in place",
                root,
            )
            return null
        }
        return runCatching {
            WorkspaceIsolation.begin(root, "devtask-${System.currentTimeMillis()}")
        }.getOrElse { e ->
            logger.warn("workspace isolation could not start ({}); executing in place", e.message)
            null
        }
    }

    /**
     * Keep the static [ModuleMap] snapshot consistent when a new plugin module is
     * scaffolded: insert the module into MODULES (unique anchor line) AND complete
     * the DEPENDENTS reverse edges automatically (the scaffolded plugin's pom
     * depends on skeleton/protocol/agentic and parent pdk). Completing them here —
     * instead of instructing the agent to hand-edit — closes the drift window that
     * made ModuleMapDriftE2ETest fail any `-am` build between aggregator
     * registration and the agent's manual DEPENDENTS edit (P2.4).
     */
    private suspend fun syncModuleMapForNewPlugin(fs: CodingAgentFileSystem, module: String, sb: StringBuilder) {
        val mapPath = "browser4-coding/src/main/kotlin/ai/platon/pulsar/coding/ModuleMap.kt"
        val content = fs.readFile(mapPath)
        if (content.startsWith("Error:") || content.isBlank()) {
            sb.append("\n⚠ Could not auto-sync ModuleMap.kt (unreadable) — run `validate repo-consistency` after adding the module manually.")
            return
        }
        val entry = "browser4-plugins/$module"
        if (content.contains("\"$entry\"")) {
            sb.append("\n✓ ModuleMap.MODULES already contains $entry")
            return
        }
        val anchor = "\"browser4-plugins\",\n"
        if (!content.contains(anchor)) {
            sb.append("\n⚠ ModuleMap.kt anchor not found — add $entry to ModuleMap.MODULES manually.")
            return
        }
        // The four DEPENDENTS keys the scaffolded plugin depends on: agentic,
        // protocol, skeleton and pdk. Each entry is one line, 8-space indented,
        // so it stays ≤120 columns and carries no trailing whitespace.
        val dependentsAnchors = listOf(
            "\"browser4-agentic\" to listOf(",
            "\"browser4-core/browser4-protocol\" to listOf(",
            "\"browser4-core/browser4-skeleton\" to listOf(",
            "\"browser4-pdk\" to listOf(",
        )
        val dependentsEntry = "        \"$entry\","
        var updated = content.replace(anchor, anchor + "        \"$entry\",\n")
        var insertedEdges = 0
        dependentsAnchors.forEach { dependentsAnchor ->
            if (updated.contains(dependentsAnchor)) {
                updated = updated.replace(dependentsAnchor, dependentsAnchor + "\n" + dependentsEntry)
                insertedEdges++
            }
        }
        val writeResult = fs.writeFile(mapPath, updated)
        if (writeResult.startsWith("✓")) {
            sb.append("\n✓ Synced ModuleMap.MODULES with $entry")
            if (insertedEdges > 0) {
                sb.append("\n✓ Added $entry to $insertedEdges DEPENDENTS reverse edges (agentic/protocol/skeleton/pdk)")
            } else {
                sb.append("\n⚠ DEPENDENTS anchors not found — add \"$entry\" to the DEPENDENTS lists of browser4-agentic, " +
                    "browser4-core/browser4-protocol, browser4-core/browser4-skeleton, browser4-pdk manually " +
                    "(`validate repo-consistency` flags any drift).")
            }
        } else {
            sb.append("\n⚠ ModuleMap sync failed: $writeResult")
        }
    }

    /**
     * Announce a **lenient decode** in the tool output, not in the file content.
     *
     * A GBK build log (or `cmd.exe` output) used to fail the whole read with `Input length = 1`;
     * it is now decoded leniently, and the model has to know the non-ASCII part may be re-coded.
     * The note cannot be prepended inside [CodingAgentFileSystem.readFile]: that entry point also
     * feeds parsers (`RepoConsistencyReporter` reads `VERSION` / `pom.xml`, `coding.verify`'s trap
     * check reads source files), where a leading note would corrupt the value. So the file system
     * reports the fact ([CodingAgentFileSystem.TextRead.recoded]) and this layer phrases it.
     */
    private fun withEncodingNote(read: CodingAgentFileSystem.TextRead): String =
        if (read.recoded) {
            "[note] the file is not valid UTF-8; decoded leniently (GB18030 when it decodes cleanly)\n" +
                read.text
        } else {
            read.text
        }

    /**
     * Read several files in one tool call (plan N1).
     *
     * Why this exists: a measured coding round costs ~0.6-0.9 s of fixed latency before any
     * tool runs, and the efficiency plan's A/B showed a "batch your calls" prompt rule does
     * **not** reduce rounds — the model still issues one call per file. A single call that
     * reads N files is the structural way to cut rounds, so it has to behave well under the
     * tool envelope's 5000-char cap in the native loop:
     *
     * - the total is clamped below that cap, so the reply is never silently truncated;
     * - each file gets a fair share, with its own truncation marker from
     *   [CodingAgentFileSystem.readFileLines];
     * - files dropped for budget are **named**, so the model asks for them next instead of
     *   concluding they were empty.
     */
    private suspend fun readFilesBatch(
        fs: CodingAgentFileSystem,
        paths: List<String>,
        startLine: Int,
        maxLinesPerFile: Int,
        maxTotalChars: Int,
    ): String {        val requested = paths.map { it.trim() }.filter { it.isNotEmpty() }.distinct()
        if (requested.isEmpty()) {
            return "No files requested: pass paths=[\"a.kt\", \"b.kt\"] (a comma-separated string is accepted too)."
        }
        val totalBudget = maxTotalChars.coerceIn(MinBatchReadChars, MaxBatchReadChars)
        val endLine = if (maxLinesPerFile <= 0) -1 else startLine + maxLinesPerFile - 1
        val perFileBudget = (totalBudget / requested.size).coerceAtLeast(MinPerFileChars)

        val sb = StringBuilder()
        val skipped = mutableListOf<String>()
        for (path in requested) {
            val remaining = totalBudget - sb.length
            // A sliver smaller than one useful excerpt is not worth a call: name the file instead.
            if (remaining < MinPerFileChars) {
                skipped += path
                continue
            }
            val body = fs.readFileLines(
                path = path,
                startLine = startLine,
                endLine = endLine,
                maxChars = minOf(perFileBudget, remaining),
            )
            sb.append("### ").append(path)
            if (startLine > 1) sb.append(" (from line ").append(startLine).append(')')
            sb.append('\n').append(body).append("\n\n")
        }
        if (skipped.isNotEmpty()) {
            sb.append("… ").append(skipped.size).append(" file(s) not shown (char budget ")
                .append(totalBudget).append("): ").append(skipped.joinToString(", "))
            sb.append("\nCall coding.readFiles again for those (fewer paths or a larger maxTotalChars).")
        }
        return sb.toString().trimEnd()
    }

    /**
     * Structured sidecar for `mvnBuild` (plan P0.2). The default tool reply
     * stays human prose; `json=true` returns this object instead so the CLI and
     * CI can consume the build verdict without parsing `✓ Build succeeded`.
     */
    private fun buildResultJson(result: ai.platon.pulsar.coding.BuildResult): String =
        jsonMapper.writeValueAsString(
            linkedMapOf(
                "module" to result.module,
                "goals" to result.goals,
                "exitCode" to result.exitCode,
                "success" to result.success,
                "timedOut" to result.timedOut,
                // P0-1: a machine consumer must be able to tell "compiled now" from
                // "replayed a compile of the same inputs" without parsing prose.
                "cached" to result.cached,
                "fingerprint" to result.fingerprint,
                "builtAt" to result.builtAt,
                "diagnostics" to result.diagnostics.map { d ->
                    linkedMapOf(
                        "file" to d.file,
                        "line" to d.line,
                        "column" to d.column,
                        "severity" to d.severity,
                        "message" to d.message,
                    )
                },
            )
        )

    /** Structured sidecar for `validate` (plan P0.2). */
    private fun validationJson(result: ValidationResult): String =
        jsonMapper.writeValueAsString(
            linkedMapOf(
                "valid" to result.valid,
                "errorCount" to result.issues.count { it.severity == ai.platon.pulsar.coding.Severity.ERROR },
                "issues" to result.issues.map { issue ->
                    linkedMapOf(
                        "severity" to issue.severity.name.lowercase(),
                        "message" to issue.message,
                        "file" to issue.file,
                    )
                },
            )
        )

    /**
     * Scan the live module graph from the workspace's real pom.xml files.
     * Powers `coding.moduleGraph` and `coding.impact` — anti-staleness: the
     * graph is rebuilt from the poms instead of a hand-maintained snapshot.
     */
    private suspend fun scanModuleGraph(fs: CodingAgentFileSystem): ModuleGraph.Graph {
        // Cached by the poms' mtime/size signature: planning runs on every
        // `code devtask`, and a full re-scan per call dominated warm latency
        // (eval K8). Any pom edit invalidates the cache.
        return ModuleGraph.cachedGraph(fs.workspaceRoot)
    }

    /**
     * Bare filename → workspace-relative path for the names [task] mentions.
     *
     * The planner is pure and cannot walk the tree; this is the I/O half of the
     * K1 fix. Only the mentioned basenames are searched, and the walk prunes
     * `target/`, `.git/` and `node_modules/`, so the cost stays small.
     */
    private suspend fun buildBareFileIndex(fs: CodingAgentFileSystem, task: String): Map<String, String> {
        val names = DevTaskPlanner.bareFileNames(task)
        if (names.isEmpty()) return emptyMap()
        val index = linkedMapOf<String, String>()
        for (name in names) {
            val hit = fs.findFiles("**/$name", maxResults = 5).firstOrNull()
            if (hit != null) index[name] = hit
        }
        return index
    }

    /**
     * Assemble the map of tools the LLM agent can actually see/call, used for
     * cross-referencing tool names inside skills and other artifacts.
     *
     * Sources:
     * - [ToolCallSpecificationRenderer.collectAllToolSpecs] — hardcoded builtin
     *   domains (tab/browser/fs/agent/system) + dynamically registered builtin
     *   domains (coding/cli).
     * - [CustomToolRegistry] — executors registered by plugins/mounts (seo,
     *   captcha, image, markdown, media, pptx, command, crawl, html_snapshot,
     *   skill, swarm, webdb, ...).
     */
    private fun knownTools(): Map<String, Set<String>> {
        val tools = mutableMapOf<String, MutableSet<String>>()

        ToolCallSpecificationRenderer.collectAllToolSpecs().forEach { spec ->
            tools.getOrPut(spec.domain) { mutableSetOf() }.add(spec.method)
        }

        CustomToolRegistry.instance.getAllExecutors().forEach { executor ->
            val methods = executor.getToolSpecs().keys
            tools.getOrPut(executor.domain) { mutableSetOf() }.addAll(methods)
        }

        return tools.mapValues { it.value.toSet() }
    }

    /**
     * Reflectively inspect a class on the backend classpath: superclass chain
     * plus public method signatures. Lets agents learn the REAL API of types
     * that live outside the workspace (e.g. external-library config classes)
     * instead of guessing accessor names.
     */
    private fun classInfoReport(className: String): String {
        val clazz = runCatching { Class.forName(className) }.getOrNull()
            ?: return "Class not found on the backend classpath: $className " +
                "(plugin classes in isolated loaders are not visible — use this for host/external API types)"

        return buildString {
            var current: Class<*>? = clazz
            var depth = 0
            while (current != null && depth < 4) {
                if (depth == 0) {
                    appendLine("class ${current.name}" + (current.superclass?.let { " : ${it.name}" } ?: ""))
                } else {
                    appendLine("  ^ superclass ${current.name}")
                }
                val interfaces = current.interfaces.map { it.name }
                if (interfaces.isNotEmpty()) {
                    appendLine("    implements ${interfaces.joinToString(", ")}")
                }
                current.methods
                    .filter { java.lang.reflect.Modifier.isPublic(it.modifiers) }
                    .sortedWith(compareBy({ it.name }, { it.parameterCount }))
                    .forEach { m ->
                        appendLine(
                            "    ${m.name}(${m.parameterTypes.joinToString(", ") { it.simpleName }}): " +
                                m.returnType.simpleName
                        )
                    }
                current = current.superclass
                depth++
            }
        }.trimEnd()
    }

    /**
     * Infer the Maven module that owns a file path, for `coding.mvnBuild`.
     *
     * Browser4 layout: `<module>/src/...` for top-level modules (browser4-rest,
     * browser4-coding, browser4-boot, ...) and `<parent>/<module>/src/...` for
     * nested ones (browser4-core/browser4-common, browser4-plugins/browser4-seo,
     * browser4-apps/browser4-standalone). Best-effort: returns a module path the
     * agent can pass to `-pl`.
     */
    /**
     * Infer the Maven module that owns a file path, for `coding.mvnBuild`.
     *
     * Delegates to [ModuleResolver] so the build tool and the isolation gate
     * (`IsolationGate`, which decides whether a verify verdict covers the changed
     * modules) cannot drift apart. The resolver preserves this method's historical
     * best-effort behaviour for absolute paths outside a known module.
     */
    private fun inferModule(absolutePath: String): String =
        ModuleResolver.moduleOf(absolutePath) ?: absolutePath.replace('\\', '/').substringAfterLast('/')

    /** kebab/snake → PascalCase (my-tool → MyTool), for test-class names. */
    private fun toTestClassName(name: String): String =
        name.split('-', '_').filter { it.isNotEmpty() }
            .joinToString("") { it.replaceFirstChar { c -> c.uppercase() } }

    /**
     * Turn a shell-session answer that is really a refusal (`Error: No session found …`) into a
     * failed tool call.
     *
     * `CodingAgentShell` answers unknown session ids with text so a caller keeps the exact
     * wording; for `shellKill`/`shellWait` — which act on a session that must already exist —
     * that text would otherwise reach the model as a success.
     */
    private fun requireSessionAnswer(answer: String, functionName: String): String {
        if (!answer.startsWith("Error:")) return answer
        throw IllegalArgumentException(
            answer.removePrefix("Error:").trim().ifBlank { "$functionName failed" }
        )
    }

}

/**
 * Static effect declaration for every `coding.*` method (plan B1).
 *
 * Kept outside [CodingToolExecutor] because the class already has a companion object; a second
 * companion is not allowed. The map is what a tool **may** touch, not what one call touches:
 * `write` can only write, but `shell` can read, write, execute and connect. A method absent from
 * this map fails registration in [CodingToolEffectsCoverageTest] rather than defaulting to a pure
 * tool — an undeclared capability is the drift this phase exists to prevent.
 */
internal object CodingToolEffects {

    private val FS_READ = setOf(Effect.FS_READ)
    private val FS_WRITE = setOf(Effect.FS_WRITE)
    private val FS_READ_WRITE = setOf(Effect.FS_READ, Effect.FS_WRITE)
    private val NONE: Set<Effect> = emptySet()

    internal val TOOL_EFFECTS: Map<String, Set<Effect>> = mapOf(
            // Shell: whatever the switches allow. Declared maximally so a reviewer sees that this
            // single entry point reaches all four effect classes.
            "shell" to setOf(
                Effect.FS_READ, Effect.FS_WRITE, Effect.FS_EXEC, Effect.NET_CONNECT,
            ),
            // Session state only: these read or change the shell's own bookkeeping, never the disk.
            // `shellKill` terminates a process this instance started and `shellWait` only blocks on
            // it: neither touches disk nor spawns anything new, so both stay NONE.
            "shellOutput" to NONE,
            "shellStatus" to NONE,
            "shellKill" to NONE,
            "shellWait" to NONE,
            "shellList" to NONE,
            "shellSetEnv" to NONE,

            "toolsDetect" to FS_READ,
            "projectType" to FS_READ,
            // Reporting tools: no I/O at all. `explain` is a pure boundary dry run.
            "permissions" to NONE,
            "explain" to NONE,
            // Asks an operator for a capability: creates a pending request, performs no effect.
            "requestAccess" to NONE,

            // Read side of the file tools.
            "read" to FS_READ,
            "readLines" to FS_READ,
            "readFiles" to FS_READ,
            "checksum" to FS_READ,
            "listDir" to FS_READ,
            "glob" to FS_READ,
            "grep" to FS_READ,
            "stat" to FS_READ,
            "diff" to FS_READ,
            "changeSummary" to FS_READ,
            "languages" to FS_READ,
            "workspaceRoot" to NONE,

            // Write side of the file tools.
            "write" to FS_WRITE,
            "replace" to FS_WRITE,
            "replaceRegex" to FS_WRITE,
            "editLines" to FS_WRITE,
            "insertAfter" to FS_WRITE,
            "revert" to FS_WRITE,
            "delete" to FS_WRITE,
            "mkdir" to FS_WRITE,
            "scaffold" to FS_WRITE,
            "scaffoldToDir" to FS_WRITE,
            "scaffoldFromExample" to FS_WRITE,
            "scaffoldFlow" to FS_WRITE,
            "copy" to FS_READ_WRITE,
            "move" to FS_READ_WRITE,

            // Validation and analysis read the workspace sources.
            "validate" to FS_READ,
            "diagnostics" to FS_READ,
            "symbols" to FS_READ,
            "references" to FS_READ,
            "ktSymbols" to FS_READ,
            "ktReferences" to FS_READ,
            "ktInheritance" to FS_READ,
            "moduleGraph" to FS_READ,
            "impact" to FS_READ,
            "trapCheck" to FS_READ,
            "classInfo" to NONE,
            "lspServers" to NONE,
            "protect" to NONE,

            // Execution: spawn an interpreter or run the build, which itself reads sources and
            // writes build output.
            "runCode" to setOf(Effect.FS_WRITE, Effect.PROC_SPAWN),
            "runCodeLanguages" to NONE,
            "mvnBuild" to setOf(Effect.FS_EXEC, Effect.FS_READ, Effect.FS_WRITE),
            "verify" to setOf(Effect.FS_EXEC, Effect.FS_READ, Effect.FS_WRITE),

            // Dev-task flow: reads and writes its journal inside the workspace.
            "devTask" to FS_READ_WRITE,
            "resumeDevTask" to FS_READ,

            // Pure computation.
            "tokenStats" to NONE,
            "estimateTokens" to NONE,
        )
}

/**
 * Read-batch budget constants (plan N1).
 *
 * The native tool loop truncates a rendered result at 5000 chars
 * (`ToolExecutionCoordinator`), so the batch tool must stay below it: a silently cut reply
 * loses whole files, which reads to the model as "the file was empty".
 */
private const val MaxBatchReadChars = 4_600

/** Smaller than this and a batch reply is not worth a call at all. */
private const val MinBatchReadChars = 600

/** The smallest share one file may take while the budget lasts. */
private const val MinPerFileChars = 160

/**
 * Lock the checkout a dev-task is about to write or merge into, or null when no lock applies.
 *
 * A dev-task may create a worktree and merge its change into the checkout. That is the same
 * resource `RepoLock` protects for `agent run --coding`: a patch applied to the main work tree
 * while another task merges into it (or while both run Maven against the same `~/.m2`) is the
 * collision the lock exists to prevent.
 *
 * Null means "nothing to lock": the workspace root is not a git work tree, or it is already a
 * managed worktree — a dev-task nested inside an isolated run is covered by its own task's lock,
 * and asking for a second one would deadlock against it.
 *
 * @throws IllegalStateException when another coding task holds the checkout; the message names
 *   the holder and the lock file
 */
internal fun acquireDevTaskLock(workspaceRoot: java.nio.file.Path, taskId: String): RepoLock? =
    WorkspaceIsolation.checkoutToLock(workspaceRoot)?.let { RepoLock.acquire(it, taskId) }
