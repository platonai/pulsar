package ai.platon.pulsar.coding

import org.slf4j.LoggerFactory
import ai.platon.pulsar.coding.sandbox.ExecutionSandbox
import ai.platon.pulsar.coding.sandbox.ExecutionSandboxes
import ai.platon.pulsar.coding.sandbox.ProcessLauncher
import ai.platon.pulsar.coding.sandbox.ProcessSpec
import ai.platon.pulsar.coding.sandbox.SandboxDenials
import ai.platon.pulsar.coding.sandbox.SandboxEnvironment
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runInterruptible
import kotlinx.coroutines.withContext
import java.io.File
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.charset.Charset
import java.nio.charset.CodingErrorAction
import java.nio.charset.StandardCharsets
import java.nio.file.Files
import java.nio.file.Path
import java.util.concurrent.CompletableFuture
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException
import java.util.concurrent.atomic.AtomicLong
import kotlin.io.path.isDirectory

/**
 * Enhanced shell command execution subsystem for AI coding agents.
 *
 * Extends [AgentShell]'s basic read-only command support to include full
 * development tooling: compilers, build systems, package managers, version control,
 * scripting runtimes, and more. Designed for use in autonomous coding agents that need
 * to write, build, test, and deploy code.
 *
 * ## Execution model
 *
 * Commands run through `cmd.exe /c` on Windows and `sh -c` elsewhere, so the
 * command syntax is the platform shell's, not a POSIX one. stdout/stderr are
 * decoded as strict UTF-8 first and as the OS native encoding second (see
 * [decodeProcessOutput]), which keeps localized Windows output readable.
 *
 * ## Security Model
 *
 * Commands are validated against a tiered allow-list:
 * - **safe** — read-only commands always permitted (subset of [AgentShell] whitelist)
 * - **dev** — development tools permitted when [allowDevTools] is true (default)
 * - **network** — network-accessing tools require explicit opt-in ([allowNetwork])
 * - **destructive** — write/delete operations require explicit opt-in ([allowDestructive])
 *
 * There is **no syntax gate**. A command line is decomposed into the simple commands it executes
 * (`&&`, `|`, substitutions, inline scripts) and every one of them is checked; a shape the
 * decomposer cannot parse (`for` loops, `else if`, nested blocks, `goto`/`call` payloads) is handed
 * to the platform shell verbatim, and the shell's own parse error is the feedback. The vetoes that
 * do not need the decomposition — [BLOCKED_PATTERNS], credentials and protected paths, a disabled
 * network/destructive tier, and the runtime vetoes (do not kill or rebuild the backend that runs
 * this task, do not re-link the workspace) — still apply to a handed-off line.
 *
 * Environment variables can be injected per-session or per-command.
 */
class CodingAgentShell(
    private val baseDir: Path,
    private val defaultTimeoutSeconds: Long = 120L,
    private val allowDevTools: Boolean = true,
    private val allowNetwork: Boolean = false,
    /**
     * Live network projection (plan P4-1): when set it overrides [allowNetwork] on every call, so
     * an operator approval of `net.connect` issued while the task runs takes effect without a new
     * shell. The host scope is advisory: the sandbox seam is a boolean, so only the effect is
     * enforced here.
     */
    private val allowNetworkProvider: (() -> Boolean)? = null,
    /**
     * OS sandbox seam for this shell instance (`agent run --unrestricted`).
     *
     * `null` — the default — keeps the process-wide [ExecutionSandboxes] choice from
     * `browser4.agent.sandbox`, so every other task behaves exactly as before. An unrestricted
     * task passes the pass-through sandbox explicitly: that is what makes its commands run with
     * the current OS user's own permissions instead of the confined profile.
     */
    private val sandbox: ExecutionSandbox? = null,

    /**
     * Whether this task runs with the caller's own OS permissions (`agent run --unrestricted`).
     *
     * The only shell rule this flag lifts is the **tier** allow-list: a program that is neither
     * [SAFE_COMMANDS] nor [DEV_COMMANDS] nor on `PATH` (a PowerShell cmdlet such as `Get-Content`, or
     * `wmic`) is handed over like any other. Keeping it refused made the flag's documented promise
     * false — `powershell -Command "Get-Content x"` failed with `COMMAND_NOT_ALLOWED` while the model
     * had been told that inline scripts run as written (2026-11-14 supervision run). The list is a
     * *spelling* rule, not a boundary: the same body already runs unexamined through `powershell -File`.
     *
     * Everything else keeps applying, and the order in [validateSimpleCommandTier] is what guarantees
     * it: hardcoded blocked patterns, explicit deny, deny patterns, credential and protected paths,
     * [FORBIDDEN_COMMANDS], [processKillViolation] and [bootstrapViolation] are all checked before
     * the tier verdict, so a lifted line can reach nothing they would not have reached anyway. The
     * same vetoes are re-checked at program positions for a line the decomposer cannot parse
     * ([handOffVetoViolation]) — that hand-off happens in every mode, because there is no syntax
     * gate to lift.
     *
     * Defaults to `false`, so every other task keeps exactly the historical tier behaviour.
     */
    private val unrestricted: Boolean = false,
    /**
     * When false, the destructive command tier (`rm`, `del`, `move`, `taskkill`, …) is refused.
     *
     * This is **not** a read-only switch — reads and builds work either way — and it is not the
     * workspace boundary either: [allowExternalAccess] decides where a command may point, this flag
     * decides what it may do. `agent run --access write` clears it; `read-build` and `read` refuse
     * the shell outright rather than reaching this flag.
     */
    private val allowDestructive: Boolean = true,
    /** v0.3: when false the shell's working directory is constrained to [baseDir]
     *  by lexical prefix matching (junction-aware, so module subdirectories
     *  work). When true any path is accepted — same switch as
     *  [CodingAgentFileSystem.allowExternalAccess] so the two tools stay in
     *  lockstep. */
    private val allowExternalAccess: Boolean = false,
    /**
     * Credential locations (home-relative, `~` expanded) that may never appear as a **path
     * argument**, whatever [allowExternalAccess] says. Same set as
     * [CodingAgentFileSystem.sensitivePaths] so the file tools and the shell agree.
     */
    private val sensitivePaths: Set<String> = CodingAgentFileSystem.DEFAULT_SENSITIVE_PATHS,
    /**
     * Workspace-relative directories the shell may not name at all (as an argument, a redirection
     * target or a working directory).
     *
     * The file tools already refuse to write under them ([CodingAgentFileSystem.protectedDirs]);
     * without this the shell was a one-line bypass — `echo forged >
     * .browser4/data/agent/agent-tasks.jsonl` passed validation because the argument guard only
     * knew about credential locations.
     */
    private val protectedDirs: Set<String> = CodingAgentFileSystem.DEFAULT_PROTECTED_DIRS,
    /**
     * `-Dbrowser4.agent.shell.pathGuard=off` disables the credential argument check.
     *
     * **Deprecated** (plan P3-5/D2) and advisory: the string layer is a fast-fail UX that saves a
     * sandbox launch and gives the model an actionable hint — it is *not* a security boundary.
     * Prompt-injected scripts can spell a path the tokenizer never sees, so enforcement lives in
     * the OS sandbox ([ai.platon.pulsar.coding.sandbox.ExecutionSandboxes]), not in this switch.
     *
     * [protectedDirs] is unaffected: those are rails (the agent's own bookkeeping), not a
     * capability heuristic somebody may need to switch off locally.
     */
    private val pathGuardEnabled: Boolean =
        System.getProperty("browser4.agent.shell.pathGuard", "on").lowercase() != "off",

    /**
     * Whether a literal absolute path argument outside the workspace is refused when
     * [allowExternalAccess] is off (default `on`).
     *
     * Separate from [pathGuardEnabled] because the two answer different questions: the
     * credential check is about secrets, this one is about the workspace boundary. Like the
     * credential check it is advisory (fast-fail), not an enforcement layer; the sandbox decides
     * what a process may actually reach.
     */
    private val workspaceBoundaryEnabled: Boolean =
        System.getProperty("browser4.agent.shell.workspaceBoundary", "on").lowercase() != "off",

    /**
     * Refuse commands that rebuild or restart the backend the task is running inside
     * (`b4w build|stop|install|upgrade|uninstall|recover`, `bin/build.ps1`,
     * `build-runtime-bundle.ps1`).
     *
     * The self-development isolation plan (§D8) treats the launch path as operator
     * work: a task that rebuilds its own runtime can leave the checkout with no
     * runnable backend. Compiling and testing (`coding.mvnBuild`/`coding.verify`)
     * is unaffected — it writes `target/`, not the runtime bundle.
     * `-Dbrowser4.agent.shell.forbidBootstrap=off` restores the old behaviour.
     */
    private val forbidBootstrap: Boolean =
        System.getProperty("browser4.agent.shell.forbidBootstrap", "on").lowercase() != "off",
    /**
     * `build-only` profile: development tools are narrowed to [BUILD_COMMANDS].
     *
     * Interpreters (`python`/`node`/`pwsh`/`sh`/`cmd`), cloud CLIs, containers, remote shells and
     * VCS are dev tools in the full profile but each is arbitrary code execution, which the
     * `write` and `read-build` presets do not grant. [AgentAccessPolicy.allowsExec] is not
     * consulted here on purpose: this shell backs the internal build runner.
     */
    private val buildOnly: Boolean = false,
    /**
     * When false the shell refuses every command up front.
     *
     * Used by [CodingComponents.shell] for the model-facing shell when the policy does not allow
     * execution; the internal build shell keeps it true (see [buildOnly]).
     */
    private val allowExecution: Boolean = true,
    /**
     * Live execution projection (plan P4-1): when set it overrides [allowExecution] on every call,
     * so an operator approval issued while the task runs takes effect without a new shell.
     */
    private val allowExecutionProvider: (() -> Boolean)? = null,
    /**
     * Live command-scope projection (plan P4-1): when set, a command that the preset does not
     * grant must be covered by an active operator grant for its program. Compared by program name,
     * the same granularity [AccessApprovals.commandRail] approves. `null` means "no target-level
     * check" (the internal build shell and direct construction).
     */
    private val commandAllowedProvider: ((String) -> Boolean)? = null,
    /**
     * Refusal for a direct `browser4-cli <args>` invocation, or null when the arguments may run.
     *
     * The agent gates its `b4` tools on an explicit browser-channel choice; a literal call of
     * the product's own CLI was the way around that gate. The veto is a callback because this
     * module cannot depend on the agent that defines the gate: it receives the arguments that
     * follow the program name and returns the refusal text. `null` (direct construction, the
     * internal build shell) disables the check.
     *
     * Best effort by design: only the literal program name is recognised — also inside an
     * inline script body, which is validated segment by segment — so a script *file* that calls
     * the CLI is not seen.
     */
    private val productCliChannelVeto: ((args: String) -> String?)? = null,
    /**
     * The boundary [Authorizer] shared with the file system. When provided, [workspaceBoundaryViolation]
     * pins its request to [CodingComponents.CAP_SHELL_BOUNDARY] (lexical scope + toolchain/launcher
     * exemptions). When null, the instance builds its own boundary authorizer — kept so tests and
     * direct construction still work.
     */
    private val boundaryAuthorizer: Authorizer? = null,
    /**
     * Environment variables seeded into every command of this shell.
     *
     * Used to keep a nested `browser4-cli` on the same backend and state namespace as
     * the agent (see [CodingComponents.shell]); a per-task variable set later through
     * [setEnv] overrides a seed of the same name.
     */
    initialSessionEnv: Map<String, String> = emptyMap(),
    /**
     * Roots outside the workspace that may be named by a command argument for **reading**
     * ([ReadablePaths]).
     *
     * Empty for direct construction (historical workspace-only scope); the production wiring
     * ([CodingComponents.shell]) passes `ReadablePaths.roots()`, so `type <app data>/logs/...`
     * works while a credential location in the same tree stays refused. The boundary decision
     * asks for `fs.read` only: a path argument is where a command *reaches*, and the write side is
     * governed by the command tier and `allowDestructive`.
     */
    private val readableRoots: Set<Path> = emptySet(),
    /**
     * Folders granted to this task besides the workspace (`agent run --add-dir`).
     *
     * They are in the shell scope (the injected [boundaryAuthorizer] already has them) and, more
     * importantly here, they are handed to the execution sandbox as extra writable roots: with
     * `-Dbrowser4.agent.sandbox=windows-acl` the low-privilege account must be granted the same
     * folder, otherwise the string layer would allow a command the OS then denies.
     */
    private val additionalDirs: Set<Path> = emptySet(),
    /**
     * Other tasks' workspaces in scope ([TaskWorkspaces], [AgentAccessPolicy.allowTaskWorkspaceWrites]).
     *
     * Used by the fallback boundary (direct construction) and handed to the execution sandbox
     * **coalesced to their day directories** ([TaskWorkspaces.sandboxRoots]): one low-integrity
     * label or container ACE per day instead of one per task. The precise list lives in the
     * injected [boundaryAuthorizer], so the string layer stays exact.
     */
    private val taskWorkspaceRoots: Set<Path> = emptySet(),
    /**
     * Bounds of the optional background mode (`coding.shell(background=true)`), read once here.
     *
     * The defaults leave the synchronous path untouched; the overrides live in JVM properties so an
     * operator can bound a long-lived backend without a code change
     * (`browser4.agent.shell.background.*`, see [ShellBackgroundSettings]).
     */
    private val backgroundSettings: ShellBackgroundSettings = ShellBackgroundSettings.fromSystemProperties(),
) : AutoCloseable {
    /**
     * Id of the OS boundary this shell launches commands under (`off` when there is none).
     *
     * Callers that spawn a *toolchain* need it: a confined child cannot write the per-user
     * scratch directories a shared build daemon keeps. A `windows-low-il` Maven build died on
     * `%LOCALAPPDATA%\kotlin\daemon\kotlin-daemon-client-tsmarker*.tmp`
     * (AccessDeniedException, 2026-11-20 agent run), so the build path now compiles Kotlin
     * in-process when this is not `off`.
     */
    internal fun sandboxId(): String =
        runCatching { (sandbox ?: ExecutionSandboxes.current()).id }.getOrDefault("off")

    /**
     * The workspace this shell is bound to.
     *
     * Public because other tools that spawn processes must resolve relative paths the
     * same way the shell does: `b4.run` shipped a cwd of its own, and after a
     * workspace rebind it ran in the PREVIOUS task's workspace while `coding.*`
     * wrote into the new one (2026-10-28: a relative `--file .b4scratch/ev.js`
     * "not found" four times, pointing at another agent's directory). Reading the
     * root from the receiver makes the two agree by construction.
     */
    val workspaceRoot: Path get() = baseDir

    /** True once [close] ran; the teardown is one-shot and safe to call again. */
    val isClosed: Boolean get() = closed

    /**
     * The backend this shell's children actually run under.
     *
     * [sandbox] is the seam [CodingComponents.shell] hands over (`sandbox(policy)`), i.e. the backend
     * the task's mode chain selected. Only a shell built without it falls back to the process-wide
     * property — reading that property alone reported "no OS sandbox is active" for a task that was
     * demonstrably running low-integrity children (run `4125acaa`, 2026-11-19).
     */
    private fun effectiveSandboxId(): String = SandboxStatus.effectiveIdOf(sandbox)

    /**
     * Spelled into every string-guard refusal (plan P3-5/D2).
     *
     * The text used to advertise `-Dbrowser4.agent.shell.pathGuard=off`, which read as an official
     * bypass and implied the switch was a boundary. The guard is advisory, so the refusal now says so
     * and points at the workspace instead.
     *
     * 2026-11-16 (review of agent run `966a5f2e`): the old wording promised "the OS sandbox enforces
     * the boundary when enabled" — and on an installation whose `browser4.agent.sandbox` is `off`
     * nothing enforces it. That run left the workspace through `python -c`, a `powershell -File`
     * script and `%VAR%` expansions while every refusal still read as if an OS boundary were behind
     * it. The note follows the **effective** enforcement (the task's backend, not the bare
     * property — run `4125acaa`, 2026-11-19), so a model reading it cannot over-trust the check.
     */
    private fun advisoryNote(): String =
        if (SandboxStatus.osBoundaryActive(sandbox)) {
            "the path check is advisory — the OS sandbox (${effectiveSandboxId()}) enforces the boundary; "
        } else {
            "the path check is advisory and no OS sandbox is active " +
                "(${ExecutionSandboxes.PROP_SANDBOX}=off), so a command that runs its own code can " +
                "leave the workspace; "
        }

    /**
     * The remediation appended to an "outside the workspace" refusal.
     *
     * Chrome's default download folder is the OS `~/Downloads`, which is outside the task
     * workspace, so "use a workspace-relative path" is not actionable for an agent asked to check
     * what a page downloaded: it cannot make the files appear inside the workspace that way. The
     * 2026-11-21 run spent three rounds on exactly this (and then went looking for the files
     * through `chrome://downloads`), so a path under the download folder answers with the command
     * that moves the download target instead.
     */
    private fun outsideWorkspaceHint(resolved: Path): String {
        val downloads = userDownloadsDir()
        if (downloads != null && resolved.startsWith(downloads)) {
            return "the browser's downloads land in that folder by default — point it at the " +
                "workspace first with `download --dir <workspace>/downloads` (the default is " +
                "./downloads inside the task workspace), then verify with a workspace-relative read"
        }
        return "use a workspace-relative path or copy the input into the workspace"
    }

    /** The OS download folder the browser writes to by default, when it can be named. */
    private fun userDownloadsDir(): Path? {
        val home = System.getProperty("user.home")?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        return runCatching { Path.of(home, "Downloads").toAbsolutePath().normalize() }.getOrNull()
    }

    companion object {
        const val MAX_TIMEOUT_SECONDS = 600L
        const val MAX_OUTPUT_CHARS = 200_000

        /**
         * Soft limits for an inline `command` string.
         *
         * The whole command is handed to `cmd.exe /c` (Windows) or `sh -c` (POSIX) as one argv:
         * Windows dies at 8,191 characters with a localized "命令行太长。" and no actionable hint,
         * POSIX at ~128 KiB per argument. The margin absorbs the launcher prefix and keeps the
         * refusal away from the exact OS edge; a script that large belongs in a file (`script=`).
         */
        const val WINDOWS_COMMAND_LINE_SOFT_LIMIT = 7_500
        const val POSIX_COMMAND_LINE_SOFT_LIMIT = 100_000

        /** Interpreter prefix selected by script extension; an unknown extension falls through. */
        private val SCRIPT_INTERPRETERS = mapOf(
            "sh" to "sh",
            "bash" to "bash",
            "py" to "python",
            "js" to "node",
            "mjs" to "node",
            "cjs" to "node",
            "ps1" to "pwsh -NoProfile -File",
        )

        /** Interpreter programs whose batch decoding follows the Windows OEM code page. */
        private val CMD_PROGRAMS = setOf("cmd", "cmd.exe")

        /** Interpreter programs that need LF line endings. */
        private val POSIX_SHELL_PROGRAMS = setOf("sh", "bash")

        /**
         * How long to wait for a captured pipe to reach EOF after the process exited.
         * A detached grandchild can keep the write end open (see [awaitCapturedOutput]).
         */
        private const val OUTPUT_CLOSE_GRACE_SECONDS = 5L

        /** Tool name the audit records shell refusals under. */
        private const val SHELL_TOOL = "coding.shell"

        /** Prefix of every [argumentPathViolation] message; used to pick the audit code. */
        private const val PATH_GUARD_PREFIX = "path guard: "

        /** Prefix of every [protectedPathViolation] message; used to pick the audit code. */
        private const val PROTECTED_PATH_PREFIX = "protected path: "

        /**
         * Prefix of the marker that says "the decomposer could not parse this shape".
         *
         * The marker never reaches the model: [validateCommand] turns it into a hand-off to the
         * platform shell ([handOffVetoViolation]), because there is no syntax gate. It is a private
         * signal between [validateSegments], [conditionalViolation] and that hand-off.
         */
        private const val UNPARSED_PREFIX = "cannot parse: "

        /**
         * Prefixes of the remaining decomposer markers.
         *
         * They mean "this shape cannot be decomposed", not "the policy said no": [isUnparsed]
         * collects the whole family so [validateCommand] knows the line has to be handed over.
         */
        private const val SUBSTITUTION_PREFIX = "command substitution rejected"

        private const val INLINE_SCRIPT_PREFIX = "inline script via "

        private const val EMPTY_COMMAND_VIOLATION = "empty or invalid command"

        /**
         * Prefix of the recursion-limit markers (`nested inline shell script …`, `nested command
         * substitution …`): the decomposer stopped rather than guessing. It belongs to the unparsed
         * family; the hand-off then refuses if its own scan stops at the same depth.
         */
        private const val NESTED_SCRIPT_PREFIX = "nested "

        /** Separates a wrapper reason from the inner one (`inline script via 'sh' rejected — …`). */
        private const val INNER_REASON_SEPARATOR = " — "

        /**
         * Fragments of the refusals **no** flag, preset or operator approval can lift.
         *
         * [permanentVetoHint] keys the hint on them. Each refusal message is composed from the same
         * constant the classifier matches, so the text and the classification cannot drift apart —
         * which is how the model ended up being told to `coding.requestAccess` a veto that never
         * lifts (2026-11-14 supervision run).
         */
        private const val VETO_WORKSPACE_LINK =
            "workspace links are provisioned by the framework, not by the agent"

        private const val VETO_BACKEND_KILL = "would terminate the Browser4 backend"

        private const val VETO_BOOTSTRAP = "rebuilds or restarts the backend this task runs inside"

        private const val VETO_BOOTSTRAP_SCRIPT = "refusing to run a bootstrap/recovery script"

        private const val VETO_EXPLICIT_DENY = "is explicitly denied"

        private const val VETO_DENY_PATTERN = "matches deny pattern: "

        /**
         * The two tier *category* vetoes, which [commandRefusal] hints at separately: they are
         * liftable (a wider preset, or `net.connect` approval), unlike the permanent ones above.
         */
        private const val VETO_NETWORK_DISABLED =
            "requires network access but it is disabled by the access policy"

        private const val VETO_DESTRUCTIVE_DISABLED =
            "is a destructive command but allowDestructive=false"

        /** Redirection introduced by an argument (`>file`, `>>file`, `2>file`, `&>file`). */
        private val REDIRECTION_PREFIX = Regex("""^(?:\d+|&)?>>?""")

        /**
         * POSIX device sinks: a redirection such as `2>/dev/null` is shell hygiene, not filesystem
         * access, so it must not trip the workspace boundary. Compared exactly — device names are
         * case-sensitive on POSIX.
         */
        private val POSIX_DEVICE_SINKS = setOf(
            "/dev/null", "/dev/zero", "/dev/stdout", "/dev/stderr", "/dev/tty",
        )

        /** Windows reserved device names (case-insensitive), also reachable as `\\.\NUL`. */
        private val WINDOWS_DEVICE_NAMES: Set<String> =
            setOf("nul", "con", "prn", "aux") + (1..9).flatMap { listOf("com$it", "lpt$it") }

        private val logger = LoggerFactory.getLogger(CodingAgentShell::class.java)

        private val PS_ENV_VAR = Regex("""\${'$'}env:([A-Za-z_][A-Za-z0-9_]*)""", RegexOption.IGNORE_CASE)
        private val WIN_ENV_VAR = Regex("""%([A-Za-z_][A-Za-z0-9_]*)%""")
        private val POSIX_ENV_VAR = Regex("""\$\{([A-Za-z_][A-Za-z0-9_]*)\}|\$([A-Za-z_][A-Za-z0-9_]*)""")

        /** Words that identify a credential artefact when a variable cannot be expanded. */
        private val SENSITIVE_PATH_KEYWORDS = listOf(
            ".ssh", "id_rsa", "id_ed25519", ".aws", ".gnupg", "gcloud", ".browser4",
        )

        private val IS_WINDOWS: Boolean =
            System.getProperty("os.name").startsWith("Windows", ignoreCase = true)

        /** `/s`, `/b`, `/c:…` — Windows command switches, not POSIX paths. */
        private val WINDOWS_SWITCH = Regex("""^/[A-Za-z?][A-Za-z0-9:._-]*$""")

        /**
         * Build launchers that may be spelled with an absolute path outside the
         * workspace (`C:\tools\mvnw.cmd`, `/usr/bin/python3`). Data files stay contained.
         *
         * Visible to [CodingComponents] so the shared boundary [Authorizer] can encode the
         * launcher exemption as a scope entry instead of a separate shell-side check.
         */
        internal val LAUNCHER_BASENAMES = setOf(
            "mvnw", "mvnw.cmd", "mvnw.bat", "mvn", "mvn.cmd", "mvn.bat",
            "gradlew", "gradlew.bat", "gradle",
            "java", "javac", "javaw", "node", "npm", "npx", "pnpm", "yarn",
            "python", "python3", "python.exe", "py", "pip", "pip3",
            "pwsh", "powershell", "cmd", "bash", "sh", "zsh",
            "git", "cargo", "rustc", "go", "dotnet", "kotlin", "kotlinc",
        )

        /** Executable script/binary extensions — a launcher, never a data file. */
        internal val EXECUTABLE_EXTENSIONS = setOf("cmd", "bat", "exe", "ps1", "sh", "py", "com", "msc")

        /**
         * Charset of the bytes a child process writes to stdout/stderr.
         *
         * On Windows `cmd.exe` and its built-ins emit the console code page
         * (cp936/GBK on a Chinese system) while modern tools they spawn (Maven,
         * git, python) emit UTF-8. The JVM default charset is UTF-8 since JEP 400
         * (Java 18+), so decoding a localized `dir` listing with it produced
         * U+FFFD garbage the agent could not read — it then re-ran the command
         * with different syntax instead of using the output.
         *
         * `native.encoding` is the JVM's record of the OS native encoding; it is
         * UTF-8 on Linux/macOS, so this only changes Windows behaviour.
         */
        private val NATIVE_OUTPUT_CHARSET: Charset = runCatching {
            val name = System.getProperty("native.encoding")
                ?: System.getProperty("sun.jnu.encoding")
            if (name.isNullOrBlank()) StandardCharsets.UTF_8 else Charset.forName(name)
        }.getOrElse { StandardCharsets.UTF_8 }

        /**
         * Decode one line of child-process output.
         *
         * Strict UTF-8 is attempted first, but a line that decodes is not automatically UTF-8:
         * GBK text can be *valid* UTF-8 (`目录` is `C4 BF C2 BC`, i.e. `U+013F U+00BC`). Real
         * non-ASCII UTF-8 is 3 or 4 bytes (CJK, emoji), so a line whose non-ASCII characters are
         * all 2-byte sequences is far more likely native text that happens to decode — it is
         * decoded with [fallback] instead. Everything else falls back only when UTF-8 cannot
         * decode the bits at all. A trailing CR is dropped.
         *
         * Shared with `b4.run`'s reader (`CliProcessManager.decodeLine`), which needs exactly
         * these semantics; keeping one implementation is what stops the two channels from
         * drifting apart again.
         */
        fun decodeLine(bytes: ByteArray, fallback: Charset = NATIVE_OUTPUT_CHARSET): String {
            if (bytes.isEmpty()) return ""
            val utf8 = strictUtf8(bytes)
            val text = when {
                utf8 == null -> String(bytes, fallback)
                isProbablyNativeMisread(utf8) -> String(bytes, fallback)
                else -> utf8
            }
            return text.removeSuffix("\r")
        }

        /**
         * Decode a child process's stdout/stderr bytes, line by line.
         *
         * One line in the OEM codepage must not turn the UTF-8 output around it into mojibake: a
         * single capture can mix `mvn`/`git`/`python` output (UTF-8) with a localized `cmd.exe`
         * built-in message (GBK on a zh-CN host), and decoding the whole buffer as GBK because of
         * that one line garbled everything the model then had to read. A stream that is valid
         * UTF-8 end to end is taken as UTF-8 wholesale, so the per-line heuristic only runs on
         * output that really mixes encodings; a GBK line whose bytes happen to be valid UTF-8,
         * with no invalid byte anywhere else in the capture, is indistinguishable from UTF-8
         * text and keeps the UTF-8 reading. A leading UTF-8 BOM is stripped.
         */
        fun decodeProcessOutput(bytes: ByteArray): String {
            if (bytes.isEmpty()) return ""
            val text = strictUtf8(bytes) ?: buildString(bytes.size) {
                var start = 0
                while (start < bytes.size) {
                    val newline = indexOfNewline(bytes, start)
                    if (newline < 0) {
                        append(decodeLine(bytes.copyOfRange(start, bytes.size)))
                        break
                    }
                    append(decodeLine(bytes.copyOfRange(start, newline)))
                    append('\n')
                    start = newline + 1
                }
            }
            return if (text.startsWith('\uFEFF')) text.substring(1) else text
        }

        /** The whole buffer as strict UTF-8, or `null` when any byte sequence is not valid UTF-8. */
        private fun strictUtf8(bytes: ByteArray): String? = runCatching {
            StandardCharsets.UTF_8.newDecoder()
                .onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT)
                .decode(ByteBuffer.wrap(bytes))
                .toString()
        }.getOrNull()

        /**
         * True when a valid-UTF-8 line is more likely OEM bytes read as UTF-8.
         *
         * Only 2-byte UTF-8 sequences (U+0080…U+07FF) are ambiguous with a 2-byte GBK pair; a
         * CJK ideograph, an emoji or any other 3/4-byte sequence is unambiguous UTF-8, so a line
         * containing one keeps its UTF-8 reading. A Latin-only accented line inside an otherwise
         * native stream is the accepted casualty of this rule.
         */
        private fun isProbablyNativeMisread(text: String): Boolean {
            var sawNonAscii = false
            for (ch in text) {
                if (ch.code < 0x80) continue
                if (ch.code >= 0x0800) return false
                sawNonAscii = true
            }
            return sawNonAscii
        }

        private fun indexOfNewline(bytes: ByteArray, from: Int): Int {
            for (i in from until bytes.size) {
                if (bytes[i] == '\n'.code.toByte()) return i
            }
            return -1
        }

        // ------------------------------------------------------------------
        // Command categories
        // ------------------------------------------------------------------

        /** Read-only / safe commands — always permitted (subset of AgentShell whitelist) */
        val SAFE_COMMANDS = setOf(
            "ls", "dir", "pwd", "cd", "tree",
            "cat", "type", "less", "more", "head", "tail",
            "grep", "findstr", "awk", "sed",
            "wc", "sort", "uniq", "cut", "tr",
            "echo", "printf", "date", "time",
            "uname", "hostname", "uptime", "whoami", "id",
            "free", "df", "du", "ps", "top", "pgrep",
            "env", "printenv", "which", "where", "whereis",
            "ip", "ss",
            "man", "help", "info",
        )

        /** Development tools — permitted when [allowDevTools] is true */
        val DEV_COMMANDS = setOf(
            // Version control
            "git", "svn", "hg",
            // Java / JVM
            "java", "javac", "mvn", "mvnw", "gradle", "gradlew", "kotlin", "kotlinc",
            // Rust
            "cargo", "rustc", "rustup", "rustfmt",
            // Node.js / Frontend
            "node", "npm", "npx", "yarn", "pnpm", "tsc",
            "webpack", "vite", "esbuild",
            // Python
            "python", "python3", "pip", "pip3", "poetry", "uv", "pytest", "black", "ruff",
            // C / C++
            "gcc", "g++", "clang", "clang++", "make", "cmake", "ninja",
            // Go
            "go", "gofmt",
            // .NET
            "dotnet",
            // Shell scripting (inline scripts are recursively validated, see
            // validateSegments → inlineScript; `cmd` is Windows-only)
            "bash", "sh", "zsh", "dash", "powershell", "pwsh", "cmd",
            // Package management
            "apt", "apt-get", "brew", "choco", "winget", "yum", "dnf", "pacman",
            // Database clients
            "sqlite3", "psql", "mysql",
            // Container / orchestration
            "docker", "kubectl", "helm",
            // Infrastructure
            "terraform", "tofu",
            // Cloud CLIs
            "aws", "gcloud", "az",
            // SSH / remote
            "ssh", "scp",
        )

        /**
         * Build toolchain — the only development tools a [buildOnly] shell may run.
         *
         * Kept deliberately narrow: `mvn`/`cargo`/`npm` etc. execute the project's own build
         * scripts, so `read-build` is about preventing accidental damage and data exfiltration,
         * not about sandboxing hostile code (see the plan's threat model).
         */
        val BUILD_COMMANDS = setOf(
            "mvn", "mvnw", "gradle", "gradlew",
            "cargo", "rustc",
            "npm", "npx", "tsc",
            "go", "dotnet",
            "make", "cmake", "ninja", "javac", "kotlinc",
        )

        /** Commands that access the network — always require [allowNetwork] */
        val NETWORK_COMMANDS = setOf(
            "curl", "wget", "nc", "telnet", "nslookup", "dig",
        )

        /** Commands that can modify filesystem outside workspace */
        val DESTRUCTIVE_COMMANDS = setOf(
            "rm", "del", "rmdir", "mv", "move", "cp", "copy", "xcopy",
            "chmod", "chown", "icacls",
            "mount",
            "dd", "mkfs", "fdisk",
            "kill", "killall", "pkill", "taskkill",
            "shutdown", "reboot",
            "systemctl", "service", "sc",
        )

        /**
         * Commands that create, replace or delete files.
         *
         * Used by [protectedPathViolation]: a protected subtree (`.browser4`, `.github/workflows`)
         * is off limits to **writes**, so the guard only has to recognise write shapes. A command
         * in this set is treated conservatively — all of its path arguments count as write
         * positions. [DESTRUCTIVE_COMMANDS] is a different question (a global "may this category
         * run" veto that includes process killers and mounts), so the two lists are kept apart.
         */
        private val MUTATING_COMMANDS = setOf(
            // cmd.exe / Windows
            "del", "erase", "rmdir", "rd", "ren", "rename", "move", "copy", "xcopy", "robocopy",
            "mkdir", "md", "attrib", "icacls", "takeown",
            // POSIX
            "rm", "mv", "cp", "tee", "touch", "mkdir", "rmdir", "chmod", "chown", "chgrp",
            "truncate", "shred", "unlink", "install", "patch", "ln",
        )

        /**
         * PowerShell file cmdlets, matched by verb prefix because the tier cannot see cmdlets as
         * programs at all (`Set-Content`, `Remove-Item`, `Out-File`, `Export-Csv`, …).
         */
        private val MUTATING_CMDLET_PREFIXES = listOf(
            "set-", "set-item", "add-", "remove-", "clear-", "new-", "rename-", "copy-", "move-",
            "out-file", "export-",
        )

        /**
         * Commands that re-base the chain's working directory (`cd .browser4 && …`).
         *
         * Kept apart from [MUTATING_COMMANDS] because navigation writes nothing itself: it changes
         * what every later *relative* write means, so [writeTargets] has to judge the directory.
         * `Set-Location` is covered by [MUTATING_CMDLET_PREFIXES] too and is listed anyway, because
         * the reason it is refused here is navigation, not mutation.
         */
        private val NAVIGATION_COMMANDS = setOf(
            "cd", "chdir", "pushd", "set-location", "push-location",
        )

        /** `>`, `>>`, `2>`, `2>>`, `&>` — a bare redirection operator between two tokens. */
        private val REDIRECTION_TARGET_OPERATOR = Regex("""^[0-9&]?>>?$""")

        /**
         * Commands the coding shell NEVER runs, whatever the flags say.
         *
         * Link/mount tools rewrite the workspace *topology*: a link the agent
         * creates (or deletes) turns later path resolution into something the
         * operator never approved. Observed in a real run: an agent used
         * `mklink /J` to rebuild a dozen module junctions inside its workspace,
         * then deleted and re-created one mid-run. The workspace is now
         * provisioned by the framework itself (`WorkspaceMirror`), so the agent
         * has no legitimate need for these tools.
         */
        val FORBIDDEN_COMMANDS = setOf(
            "mklink", "ln", "mount",
        )

        /**
         * Commands that terminate processes.
         *
         * They are not forbidden — killing a stray dev server is legitimate — but a task
         * must not kill the runtime that executes it (see [processKillViolation]).
         */
        private val PROCESS_KILL_COMMANDS = setOf(
            "taskkill", "tskill", "pskill", "kill", "pkill", "killall", "stop-process", "spps",
        )

        /**
         * Program names that run the product's own CLI: the binary itself, `b4` (the short name
         * the installers create next to it) and `b4w`, the source-tree wrapper — spelt `b4w.sh`
         * on Linux/macOS, where the suffix is not stripped (see [productCliChannelViolation]).
         */
        private val PRODUCT_CLI_NAMES = setOf("browser4-cli", "b4", "b4w", "b4w.sh")

        /** The pid named by `taskkill /PID 42`, `Stop-Process -Id 42`, `kill -9 42`, … */
        private val PID_ARGUMENT = Regex(
            """(?i)(?:/pid[=\s]+|-id[=\s]+|--pid[=\s]+|\bkill\s+(?:-\w+\s+)*)(\d+)"""
        )

        private val BLOCKED_PATTERNS = listOf(
            Regex("rm\\s+-[^\\s]*r[^\\s]*\\s+/\\s*$"),
            Regex("rm\\s+-[^\\s]*r[^\\s]*\\s+/\\*"),
            Regex("mkfs\\."),
            Regex("dd\\s+.*of=/dev/"),
            Regex("shutdown"),
            Regex("reboot"),
            Regex("init\\s+[06]"),
            Regex(":\\(\\)\\{"),
            Regex(">\\s*/dev/sd"),
            Regex("format\\s+[a-z]:", RegexOption.IGNORE_CASE),
        )

        /** `VAR=value` prefix that may precede the executable in a simple command. */
        private val ENV_ASSIGNMENT = Regex("""^[A-Za-z_][A-Za-z0-9_]*=.*$""")

        /**
         * Executable suffixes stripped by [normalizeCommandName] before allow-list
         * membership. `.cmd`/`.bat`/`.exe`/`.com` cover Windows launchers
         * (`mvnw.cmd` → `mvnw`, which is what the DEV allow-list names).
         */
        private val EXECUTABLE_SUFFIXES = listOf(".exe", ".cmd", ".bat", ".com", ".ps1")

        /**
         * Interpreter families that are commonly spelled with a version pin
         * (`python3.12`, `python2.7`, `pip3.13`). Captured by
         * [canonicalInterpreterName] so the pin never decides the verdict.
         */
        private val VERSION_PINNED_INTERPRETER = Regex("""(python|pip)(\d+)(?:\.\d+)*""")

        /** Recursion guard for `sh -c "sh -c '...'"` style nesting. */
        private const val MAX_INLINE_SCRIPT_DEPTH = 3

        /**
         * Head budget kept for compilers/tests/linters when the output is
         * truncated: enough for the reactor banner, while the tail keeps the
         * "BUILD FAILURE" verdict and the last diagnostics.
         */
        private const val DIAGNOSTIC_HEAD_CHARS = 2_000

        /**
         * Commands whose output must be truncated tail-first (the verdict and
         * the actionable errors are at the end).
         */
        private val DIAGNOSTIC_COMMAND = Regex(
            """(^|[\s/\\])(mvn|mvnw|mvnw\.cmd|mvn\.cmd|gradle|gradlew|cargo|npm|pnpm|yarn|pytest|go|dotnet|tsc|eslint|ruff|black|ktlint|javac)\b""",
            RegexOption.IGNORE_CASE
        )
    }

    private val sessionCounter = AtomicLong(0)
    private val sessions = ShellSessions(backgroundSettings)

    /** Set by [close]; makes the teardown idempotent for shutdown paths that run twice. */
    @Volatile
    private var closed = false

    /** Per-session environment variables injected into all commands */
    private val sessionEnv: MutableMap<String, String> = ConcurrentHashMap(initialSessionEnv)

    /** Base working directory — resolved to canonical path for security checks */
    private val canonicalBaseDir: Path = baseDir.toRealPath()
    /** Canonical workspace directory used as the default command working directory. */
    val canonicalWorkspaceDir: Path get() = canonicalBaseDir

    // ------------------------------------------------------------------
    // Per-instance allow / deny overrides
    // ------------------------------------------------------------------

    /** Explicitly allowed base command names (e.g. "ffmpeg"). Overrides category membership. */
    private val explicitAllow: MutableSet<String> = ConcurrentHashMap.newKeySet()

    /** Explicitly denied base command names (e.g. "git"). Takes priority over everything except blocked patterns. */
    private val explicitDeny: MutableSet<String> = ConcurrentHashMap.newKeySet()

    /** Regex patterns that allow matching commands. The full command string is tested. */
    private val allowPatterns: MutableList<Regex> = mutableListOf()

    /** Regex patterns that deny matching commands. Takes priority over allow patterns. */
    private val denyPatterns: MutableList<Regex> = mutableListOf()

    // ------------------------------------------------------------------
    // Public API
    // ------------------------------------------------------------------

    /**
     * Whether [baseCommand] is permitted by the enabled development-tool profile.
     *
     * In [buildOnly] mode the profile is [BUILD_COMMANDS] instead of [DEV_COMMANDS]; everything
     * else (safe, network, destructive, explicit allow/deny) is unchanged.
     */
    private fun devToolAllowed(baseCommand: String): Boolean =
        allowDevTools && baseCommand in if (buildOnly) BUILD_COMMANDS else DEV_COMMANDS

    /**
     * Execute a command with full development tool support.
     *
     * @param command The command to execute
     * @param timeoutSeconds Timeout in seconds (default: 120, max: 600; 3600 with `background`)
     * @param workingDir Working directory override (absolute, or relative to baseDir)
     * @param env Additional environment variables for this command
     * @param background start the command and return its session handle immediately instead of
     *   blocking for the output; poll it with [readOutput]/[getStatus], stop it with [kill]
     * @return Formatted execution result string, or the `[session: …] state=RUNNING …` handle
     */
    suspend fun execute(
        command: String,
        timeoutSeconds: Long = defaultTimeoutSeconds,
        workingDir: String? = null,
        env: Map<String, String> = emptyMap(),
        background: Boolean = false,
    ): String {
        if (!isExecutionAllowed()) {
            return "Error: " + execDisabledRefusal()
        }
        if (command.isBlank()) {
            return "Error: Command must not be blank."
        }
        commandShapeViolation(command)?.let { return "Error: " + it }

        val violation = validateCommand(normalizeShellCommand(command))
        if (violation != null) {
            return "Error: " + commandRefusal(violation)
        }
        operatorScopeViolation(normalizeShellCommand(command))?.let { return "Error: " + it }
        recordScopeAdvisories(normalizeShellCommand(command))

        // A background session has its own, higher ceiling; it returns immediately, so the bound is
        // how long the process may live, not how long one HTTP call may block.
        val effectiveTimeout = if (background) {
            timeoutSeconds.coerceIn(1, backgroundSettings.maxSeconds)
        } else {
            timeoutSeconds.coerceIn(1, MAX_TIMEOUT_SECONDS)
        }

        // v0.3: resolveWorkingDir now throws on bad paths — we do NOT catch
        // WorkspaceEscapeException/WorkspaceDirMissingException here; they
        // must surface to the ToolExecutionCoordinator's [fail] wrapper.
        val dir = resolveWorkingDir(workingDir)

        // Nothing has been created or started yet: every refusal above returns before this point,
        // which is what keeps `background=true` from becoming a way around the guards (AC-3).
        if (background) {
            return startBackground(normalizeShellCommand(command), effectiveTimeout, dir, env)
        }

        val sessionId = "devshell-${sessionCounter.incrementAndGet()}"

        return try {
            val result = withContext(Dispatchers.IO) {
                runCommand(sessionId, normalizeShellCommand(command), effectiveTimeout, dir, env)
            }
            sessions.record(result, dir.toPath())
            formatResult(result)
        } catch (e: IOException) {
            "Error: I/O failure for '$command' — ${e.message ?: ""}"
        } catch (e: SecurityException) {
            "Error: Permission denied for '$command' — ${e.message ?: ""}"
        } catch (e: WorkspaceEscapeException) {
            throw e  // v0.3: propagate to caller so [fail] can be emitted
        } catch (e: WorkspaceDirMissingException) {
            throw e  // v0.3: propagate
        } catch (e: Exception) {
            logger.warn("Unexpected error executing '$command'", e)
            "Error: Unexpected error executing '$command' — ${e.message ?: ""}"
        }
    }

    /**
     * Execute a command and return the raw [ShellResult].
     */
    suspend fun executeRaw(
        command: String,
        timeoutSeconds: Long = defaultTimeoutSeconds,
        workingDir: String? = null,
        env: Map<String, String> = emptyMap(),
    ): ShellResult {
        if (!isExecutionAllowed()) {
            return ShellResult("", command, -1, "", execDisabledRefusal(), 0)
        }
        if (command.isBlank()) {
            return ShellResult("", command, -1, "", "Command must not be blank.", 0)
        }
        commandShapeViolation(command)?.let {
            return ShellResult("", command, -1, "", it, 0)
        }

        val violation = validateCommand(normalizeShellCommand(command))
        if (violation != null) {
            return ShellResult("", command, -1, "", commandRefusal(violation), 0)
        }
        operatorScopeViolation(normalizeShellCommand(command))?.let {
            return ShellResult("", command, -1, "", it, 0)
        }
        recordScopeAdvisories(normalizeShellCommand(command))

        val effectiveTimeout = timeoutSeconds.coerceIn(1, MAX_TIMEOUT_SECONDS)
        val sessionId = "devshell-${sessionCounter.incrementAndGet()}"
        // v0.3: was `resolveWorkingDir(workingDir) ?: canonicalBaseDir.toFile()` —
        // the silent fallback hid misconfiguration from the caller. Now we throw.
        val dir = resolveWorkingDir(workingDir)

        return try {
            val result = withContext(Dispatchers.IO) {
                runCommand(sessionId, normalizeShellCommand(command), effectiveTimeout, dir, env)
            }
            sessions.record(result, dir.toPath())
            result
        } catch (e: WorkspaceEscapeException) {
            throw e  // v0.3: propagate
        } catch (e: WorkspaceDirMissingException) {
            throw e  // v0.3: propagate
        } catch (e: Exception) {
            ShellResult(sessionId, command, -1, "", e.message ?: "Unknown error", 0)
        }
    }

    /**
     * Execute a script **file** instead of an inline command line.
     *
     * The script text never travels on the command line: the interpreter is started with the
     * file path as its argument. That removes two defects of the inline form — the platform
     * command-line limit (Windows ≈8 KB) and `cmd.exe /c` running only the first line of a
     * multi-line string while still reporting `exit 0`.
     *
     * `coding.shell(script=…, scriptPath=…)` writes the text to the workspace first and calls
     * this method. The file is still subject to this shell's guards: the interpreter prefix goes
     * through the same tier/operator checks as a command, and the path must exist, be a regular
     * file, stay inside the allowed scope and avoid protected/credential locations.
     *
     * @param scriptPath workspace-relative (or absolute inside the allowed scope) script file
     * @param interpreter interpreter prefix such as `python` or `pwsh -NoProfile -File`; `null`
     *   derives it from the file extension (see [interpreterPrefixFor])
     * @param timeoutSeconds timeout in seconds (default: 120, max: 600)
     * @param workingDir working directory override, exactly as [execute]
     * @return formatted execution result, or an `Error:` line when nothing was run
     */
    suspend fun executeFile(
        scriptPath: String,
        interpreter: String? = null,
        timeoutSeconds: Long = defaultTimeoutSeconds,
        workingDir: String? = null,
    ): String {
        if (!isExecutionAllowed()) {
            return "Error: " + execDisabledRefusal()
        }
        if (scriptPath.isBlank()) {
            return "Error: Script path must not be blank."
        }

        val raw = runCatching { Path.of(scriptPath) }.getOrNull()
            ?: return "Error: Invalid script path '$scriptPath'."
        val resolved = (if (raw.isAbsolute) raw else canonicalBaseDir.resolve(scriptPath)).normalize()
        if (!allowExternalAccess && !resolved.startsWith(canonicalBaseDir)) {
            return "Error: script '$scriptPath' is outside the allowed workspace — " +
                outsideWorkspaceHint(resolved)
        }
        protectedRoots.firstOrNull { resolved.startsWith(it) }?.let { root ->
            return "Error: script '$scriptPath' is inside protected directory " +
                "'${canonicalBaseDir.relativize(root).toString().replace('\\', '/')}' — " +
                "put the script in the workspace (or .b4scratch/) instead"
        }
        if (SensitivePaths.isRefused(resolved, sensitiveRoots, resolvedReadableRoots)) {
            return "Error: script '$scriptPath' resolves to a credential location ($resolved)"
        }
        if (!Files.exists(resolved)) {
            return "Error: Script not found: $scriptPath"
        }
        if (!Files.isRegularFile(resolved)) {
            return "Error: Script path is not a regular file: $scriptPath"
        }

        val prefix = interpreterPrefixFor(resolved, interpreter)
            ?: return "Error: cannot execute '$scriptPath' on this platform — a .bat/.cmd script " +
                "needs Windows; pass interpreter=… or use .sh/.py"
        val prefixViolation = validateCommand(normalizeShellCommand(prefix))
        if (prefixViolation != null) {
            return "Error: " + commandRefusal(prefixViolation)
        }
        operatorScopeViolation(normalizeShellCommand(prefix))?.let { return "Error: " + it }
        recordScopeAdvisories(normalizeShellCommand(prefix))

        // Interpreter encoding preflight. `writeFile` is byte-exact UTF-8 with no BOM, so the
        // interpreter's own decoding assumption decides whether the text survives.
        val program = programName(prefix)
        if (isWindowsHost() && program in CMD_PROGRAMS) {
            val bytes = runCatching { Files.readAllBytes(resolved) }.getOrNull()
                ?: return "Error: cannot read script '$scriptPath'"
            if (bytes.any { (it.toInt() and 0xFF) > 0x7F }) {
                return "Error: '$scriptPath' contains non-ASCII characters and would be run by " +
                    "cmd.exe, which decodes batch files with the console OEM code page — the text " +
                    "would be corrupted. Keep .cmd/.bat scripts ASCII-only, or pass interpreter=… " +
                    "for a UTF-8 capable runtime (for example scriptPath=\".b4scratch/job.py\", " +
                    "interpreter=\"python\")."
            }
        }
        if (!isWindowsHost() && program in POSIX_SHELL_PROGRAMS) {
            val bytes = runCatching { Files.readAllBytes(resolved) }.getOrNull()
                ?: return "Error: cannot read script '$scriptPath'"
            if (bytes.any { (it.toInt() and 0xFF) == 0x0D }) {
                return "Error: '$scriptPath' contains a carriage return; sh/bash needs LF line " +
                    "endings. Rewrite the script with LF, or pass the text as " +
                    "coding.shell(script=…), which normalizes CRLF for POSIX shells."
            }
        }

        val command = "$prefix ${quoteScriptPath(resolved)}"
        val effectiveTimeout = timeoutSeconds.coerceIn(1, MAX_TIMEOUT_SECONDS)
        val sessionId = "devshell-${sessionCounter.incrementAndGet()}"
        val dir = resolveWorkingDir(workingDir)

        return try {
            val result = withContext(Dispatchers.IO) {
                runCommand(sessionId, command, effectiveTimeout, dir, emptyMap())
            }
            sessions.record(result, dir.toPath())
            formatResult(result)
        } catch (e: IOException) {
            "Error: I/O failure for '$scriptPath' — ${e.message ?: ""}"
        } catch (e: SecurityException) {
            "Error: Permission denied for '$scriptPath' — ${e.message ?: ""}"
        } catch (e: WorkspaceEscapeException) {
            throw e  // propagate so the caller reports the boundary, not a generic I/O error
        } catch (e: WorkspaceDirMissingException) {
            throw e
        } catch (e: Exception) {
            logger.warn("Unexpected error executing script '$scriptPath'", e)
            "Error: Unexpected error executing '$scriptPath' — ${e.message ?: ""}"
        }
    }

    /**
     * Interpreter prefix for [script]: an explicit `interpreter` wins, otherwise the extension
     * decides, and an unknown extension falls back to the platform shell (the same shell an
     * inline command gets). Returns `null` when the file type cannot run here (`.bat`/`.cmd`
     * outside Windows).
     */
    internal fun interpreterPrefixFor(script: Path, interpreter: String?): String? {
        interpreter?.trim()?.takeIf { it.isNotEmpty() }?.let { return it }
        val ext = script.fileName.toString().substringAfterLast('.', "").lowercase()
        SCRIPT_INTERPRETERS[ext]?.let { return it }
        if (ext == "bat" || ext == "cmd") {
            return if (isWindowsHost()) "cmd.exe /c" else null
        }
        return if (isWindowsHost()) "cmd.exe /c" else "sh"
    }

    /** Quote a script path for the platform shell the composed command is handed to. */
    private fun quoteScriptPath(path: Path): String {
        val text = path.toString()
        return if (isWindowsHost()) {
            "\"$text\""
        } else {
            "'" + text.replace("'", "'\\''") + "'"
        }
    }

    /**
     * Program name of an interpreter prefix, so `cmd.exe /c`, `/usr/bin/bash` and
     * `"C:\Program Files\PowerShell\pwsh.exe" -File` all reduce to the program that decodes the
     * script. The first token is taken as written: quoted paths are read up to the closing quote,
     * everything else up to the first space.
     */
    private fun programName(prefix: String): String {
        val text = prefix.trim()
        val head = if (text.startsWith("\"")) {
            text.substringAfter('"').substringBefore('"')
        } else {
            text.substringBefore(' ')
        }
        return head.substringAfterLast('\\').substringAfterLast('/').lowercase()
    }

    /**
     * Refuse an inline command the platform cannot execute faithfully.
     *
     * Both shapes used to be reported as success or as an opaque localized OS error:
     * - Windows `cmd.exe /c` truncates a multi-line string at the first line and still exits 0;
     * - over the command-line limit the process fails with "命令行太长。" / `CreateProcess error=206`.
     *
     * Nothing has run when this returns non-null; the message says so and points at a script
     * file, which has neither limit.
     */
    private fun commandShapeViolation(command: String): String? {
        val windows = isWindowsHost()
        if (windows && (command.contains('\n') || command.contains('\r'))) {
            return "The command contains a line break, and cmd.exe /c stops at the first line — " +
                "only the first line would run, so nothing was executed. Pass the whole text as " +
                "coding.shell(script=\"…\", scriptPath=\".b4scratch/job.cmd\") (it is written to a " +
                "file and run as a whole), or join the lines with '&'."
        }
        val limit = if (windows) WINDOWS_COMMAND_LINE_SOFT_LIMIT else POSIX_COMMAND_LINE_SOFT_LIMIT
        if (command.length > limit) {
            val platform = if (windows) "Windows (cmd.exe)" else "POSIX"
            val ext = if (windows) "cmd" else "sh"
            return "The command is ${command.length} characters, over the $platform command-line " +
                "limit (~$limit) — nothing was executed. Write it once with " +
                "coding.shell(script=\"…\", scriptPath=\".b4scratch/job.$ext\") (or coding.write) " +
                "and run the file instead."
        }
        return null
    }

    /**
     * Read a session's output.
     *
     * A synchronous session returns its whole captured result, exactly as before. A background
     * session returns the spooled **stdout** from byte [offset] plus a header that reports the
     * stream totals and the offset to pass next; stderr is included on the first read ([offset]
     * `0`) under a `--- stderr ---` marker. Every read is bounded by [MAX_OUTPUT_CHARS].
     */
    fun readOutput(sessionId: String, offset: Long = 0L): String {
        val session = sessions.get(sessionId)
            ?: return "Error: No result found for session '$sessionId'."
        val spool = session.spool
        if (spool == null) {
            val result = session.result
                ?: return "Error: No result found for session '$sessionId'."
            return formatResult(result)
        }

        val chunk = spool.readText(spool.stdoutFile, offset, MAX_OUTPUT_CHARS)
        val stderrBytes = spool.writtenBytes(spool.stderrFile)
        val dropped = spool.droppedBytes(spool.stdoutFile) + spool.droppedBytes(spool.stderrFile)
        val header = buildString {
            append("[session: ").append(session.id).append("] state=").append(session.state)
            append(" bytes=").append(chunk.nextOffset).append("/").append(chunk.totalBytes)
            append(" nextOffset=").append(chunk.nextOffset)
            append(" stderr=").append(stderrBytes).append("B")
            if (dropped > 0) append(" dropped=").append(dropped).append("B")
        }

        val body = mutableListOf<String>()
        if (chunk.text.isNotBlank()) body += chunk.text
        if (offset == 0L && stderrBytes > 0) {
            val err = spool.readText(spool.stderrFile, 0L, MAX_OUTPUT_CHARS).text
            if (err.isNotBlank()) body += "--- stderr ---\n" + err
        }
        if (chunk.nextOffset >= chunk.totalBytes) {
            if (dropped > 0) {
                body += "[browser4] $dropped bytes of output were dropped after the " +
                    "${backgroundSettings.logCapBytes}-byte log cap — that output is not recoverable; " +
                    "keep the log smaller (write it to a file and read the file) to see all of it."
            }
            session.tailNote?.let { body += "[browser4] $it" }
        }

        return if (body.isEmpty()) header else header + "\n" + body.joinToString("\n").trimEnd()
    }

    fun getStatus(sessionId: String): String {
        val session = sessions.get(sessionId)
            ?: return "Error: No session found with ID '$sessionId'."
        return statusLine(session)
    }

    /**
     * One-line census of the session registry (`coding.permissions` reports it).
     *
     * RUNNING is the number that matters to a caller: those are live processes this instance
     * still owns, so a report that counted only "recorded" sessions would hide them.
     */
    fun sessionSummary(): String {
        val all = sessions.list()
        if (all.isEmpty()) return "none"
        val running = all.count { it.state == ShellSessionState.RUNNING }
        return "$running running, ${all.size} total"
    }

    fun listSessions(): String {
        val all = sessions.list()
        if (all.isEmpty()) return "No shell sessions recorded."
        val sb = StringBuilder()
        sb.appendLine("Shell sessions (${all.size} total):")
        for (session in all) {
            val duration = session.result?.durationMs ?: session.elapsedMs
            sb.appendLine(
                "- ${session.id}: state=${session.state}, command='${session.command}', " +
                    "duration=${duration}ms, pid=${session.pid ?: "-"}"
            )
        }
        return sb.toString().trimEnd()
    }

    /**
     * Terminate a session started with `background=true` (spec FR-6).
     *
     * Only sessions this instance registered are addressable, so this can never be used as a
     * kill-by-pid primitive for an unrelated process. Unknown and already-finished ids are answered
     * with text, never an exception, and never touch another session.
     */
    fun kill(sessionId: String): String {
        val session = sessions.get(sessionId)
            ?: return "Error: No session found with ID '$sessionId' — nothing was killed."
        if (session.isTerminal) {
            return "Session '$sessionId' is already ${session.state} " +
                "(exitCode=${session.exitCode ?: "-"}); nothing to kill."
        }
        val process = session.process
        session.tailNote =
            "the session was killed on request; the process tree was terminated and the output ends here"
        session.finish(ShellSessionState.KILLED, -1)
        val treeGone = if (process == null) true else ProcessTrees.kill(process, 2_000)
        updateSpoolCounters(session)
        session.spool?.writeMeta(session)
        logger.info("coding.shell background session {} killed (treeGone={})", sessionId, treeGone)
        return "Session '$sessionId': state=${session.state}, pid=${session.pid ?: "-"}, treeGone=$treeGone"
    }

    /**
     * Wait for a session to reach a terminal state (spec FR-7).
     *
     * A timeout does **not** kill the process: the answer is `RUNNING` plus the current tail, so the
     * caller can decide to wait again, read more, or kill.
     */
    suspend fun waitFor(sessionId: String, timeoutSeconds: Long = defaultTimeoutSeconds): String {
        val session = sessions.get(sessionId)
            ?: return "Error: No session found with ID '$sessionId'."
        val timeout = timeoutSeconds.coerceIn(1, backgroundSettings.maxSeconds)
        val settled = session.isTerminal || withContext(Dispatchers.IO) {
            session.awaitTerminal(TimeUnit.SECONDS.toMillis(timeout))
        }
        val status = statusLine(session)
        val tail = readTail(session)
        val text = if (settled) {
            if (tail.isBlank()) status else status + "\n" + tail
        } else {
            status + "\n(still running after ${timeout}s — it was not killed)\n" + tail
        }
        return text.trimEnd()
    }

    /** One-line status of a session, in the same vocabulary for running and finished ones. */
    private fun statusLine(session: ShellSession): String {
        val duration = session.result?.durationMs ?: session.elapsedMs
        val spool = session.spool
        val io = if (spool == null) {
            ""
        } else {
            val out = spool.writtenBytes(spool.stdoutFile)
            val err = spool.writtenBytes(spool.stderrFile)
            val dropped = spool.droppedBytes(spool.stdoutFile) + spool.droppedBytes(spool.stderrFile)
            ", stdout=${out}B, stderr=${err}B, dropped=${dropped}B"
        }
        return "Session '${session.id}': state=${session.state}, exitCode=${session.exitCode ?: "-"}, " +
            "pid=${session.pid ?: "-"}, duration=${duration}ms$io, command='${session.command}'"
    }

    /** The tail of a background session's stdout, for a wait reply that timed out. */
    private fun readTail(session: ShellSession): String {
        val spool = session.spool ?: return ""
        val total = runCatching { Files.size(spool.stdoutFile) }.getOrDefault(0L)
        val offset = (total - MAX_OUTPUT_CHARS).coerceAtLeast(0L)
        return spool.readText(spool.stdoutFile, offset, MAX_OUTPUT_CHARS).text.trimEnd()
    }

    /** Copy the spool counters onto the session, so a later status read does not touch the disk. */
    private fun updateSpoolCounters(session: ShellSession) {
        val spool = session.spool ?: return
        session.stdoutBytes = spool.writtenBytes(spool.stdoutFile)
        session.stderrBytes = spool.writtenBytes(spool.stderrFile)
        session.droppedBytes = spool.droppedBytes(spool.stdoutFile) + spool.droppedBytes(spool.stderrFile)
    }

    /**
     * Stop every background session and drop the finished ones (spec FR-10).
     *
     * Runs at task end (`AgentToolManager.closeCliJobs`), before a workspace rebind and at backend
     * shutdown. Idempotent: a shutdown path that closes twice must not throw, and a session that is
     * already finished is left exactly as it is.
     */
    override fun close() {
        if (closed) return
        closed = true
        for (session in sessions.list().filter { !it.isTerminal }) {
            val process = session.process
            session.tailNote =
                "the shell was closed while the session was running; the process tree was terminated"
            session.finish(ShellSessionState.KILLED, -1)
            process?.let { ProcessTrees.kill(it, 2_000) }
            updateSpoolCounters(session)
            session.spool?.let { spool ->
                // The pumps end once the killed process closes its pipes; joining them here is what
                // makes the spool files complete before the caller moves on.
                spool.awaitPumps(session.pumps, 2_000)
                spool.writeMeta(session)
            }
            logger.info("coding.shell session {} killed by close()", session.id)
        }
        sessions.prune()
        logger.info("coding.shell closed; {} session(s) retained", sessions.size)
    }

    /**
     * Set a persistent environment variable for all subsequent commands in this session.
     */
    fun setEnv(name: String, value: String) {
        sessionEnv[name] = value
    }

    /**
     * Remove a persistent environment variable.
     */
    fun unsetEnv(name: String) {
        sessionEnv.remove(name)
    }

    /**
     * Get all session environment variables.
     */
    fun getEnv(): Map<String, String> = sessionEnv.toMap()

    // ------------------------------------------------------------------
    // Allow / deny API
    // ------------------------------------------------------------------

    /**
     * Allow a specific command by its base name (e.g. "ffmpeg", "pandoc").
     * This adds the command to a per-instance allow-list that overrides
     * the category check — even if the command is not in any predefined set,
     * it will be permitted.
     *
     * Example:
     * ```kotlin
     * shell.allowCommand("ffmpeg")    // allow ffmpeg even though it's not in DEV_COMMANDS
     * shell.allowCommand("pandoc")    // allow pandoc
     * ```
     */
    fun allowCommand(name: String) {
        explicitAllow.add(name.lowercase())
        explicitDeny.remove(name.lowercase())
    }

    /**
     * Deny a specific command by its base name (e.g. "git", "curl").
     * This adds the command to a per-instance deny-list. The deny list
     * takes priority over everything — even SAFE_COMMANDS and explicit
     * allows — so you can lock down a command entirely.
     *
     * Example:
     * ```kotlin
     * shell.denyCommand("git")        // block git entirely
     * shell.denyCommand("curl")       // block curl even if allowNetwork=true
     * ```
     */
    fun denyCommand(name: String) {
        explicitDeny.add(name.lowercase())
        explicitAllow.remove(name.lowercase())
    }

    /**
     * Remove a command from both the allow and deny lists, reverting
     * to the default category-based policy.
     */
    fun resetCommand(name: String) {
        explicitAllow.remove(name.lowercase())
        explicitDeny.remove(name.lowercase())
    }

    /**
     * Allow commands matching a regex pattern. The full command string
     * (e.g. "pip install requests") is tested against the pattern.
     *
     * Example:
     * ```kotlin
     * shell.allowPattern(Regex("pip\\s+install.*"))   // allow pip install
     * shell.allowPattern(Regex("npm\\s+run\\s+.*"))   // allow npm run <script>
     * ```
     */
    fun allowPattern(pattern: Regex) {
        allowPatterns.add(pattern)
    }

    /**
     * Deny commands matching a regex pattern. Deny patterns take priority
     * over allow patterns — if a command matches both, it is denied.
     *
     * Example:
     * ```kotlin
     * shell.denyPattern(Regex("git\\s+push.*--force"))  // block force push
     * shell.denyPattern(Regex("rm\\s+-rf\\s+/"))         // block recursive root delete
     * ```
     */
    fun denyPattern(pattern: Regex) {
        denyPatterns.add(pattern)
    }

    /**
     * Explain the current effective policy for a command — why it is allowed or
     * denied.
     *
     * Delegates to [validateCommand] so the explanation can never disagree with
     * the decision: the two drifted apart once (the explanation still reported
     * the head token of a chained command as allowed while the validator
     * rejected the chain).
     */
    fun explain(command: String): String {
        val violation = validateCommand(command)
        if (violation != null) {
            return "'$command' is DENIED — $violation"
        }
        // The decomposer gave up on this shape, so the line is handed to the platform shell. Say so
        // instead of explaining the first token of a command line that was never decomposed.
        if (unparsedMarker(command) != null) {
            return "'$command' is ALLOWED — the shell cannot decompose this shape, so the line is " +
                "handed to the platform shell verbatim; the runtime vetoes (backend kill, bootstrap, " +
                "workspace links) and a disabled network/destructive tier still apply"
        }

        val base = extractBaseCommand(command)
        val reason = when {
            base in explicitAllow -> "'$base' is in the explicit allow list"
            base in SAFE_COMMANDS -> "'$base' is a safe command"
            devToolAllowed(base) ->
                if (buildOnly) "'$base' is a build tool (build-only profile)"
                else "'$base' is a dev tool (allowDevTools=true)"
            networkAllowed() && base in NETWORK_COMMANDS ->
                "'$base' is a network command (network access enabled)"
            allowDestructive && base in DESTRUCTIVE_COMMANDS -> "'$base' is a destructive command (allowDestructive=true)"
            unrestricted -> "'$base' is outside the tier allow-list, and this task is unrestricted"
            else -> "every command in the chain is allowed (pattern / path / PATH rule)"
        }
        return "'$command' is ALLOWED — $reason"
    }

    /**
     * Check whether a command would be allowed without actually executing it.
     */
    fun isAllowed(command: String): Boolean {
        return validateCommand(command) == null
    }

    // ------------------------------------------------------------------
    // Working directory resolution (v0.3 rewrite for lexical containment)
    // ------------------------------------------------------------------

    /** Resolve the effective working directory for one shell invocation.
     *
     * v0.3 replaces the previous `File?` return with typed exceptions so
     * callers (S1) can translate them to `[fail]` without matching on strings.
     * The checks mirror [CodingAgentFileSystem.resolvePath] so the two tools
     * stay on the same containment policy.
     *
     * Rules:
     * - No argument → canonicalBaseDir (always valid, auto-creates).
     * - Absolute path → must already exist AND must be inside the shell's boundary scope — the
     *   workspace, a folder granted with `agent run --add-dir`, or the checkout the workspace
     *   mirrors ([isWorkingDirInScope]; a toolchain location is not a project directory) — or
     *   anywhere when allowExternalAccess=true.
     * - Relative path → resolved against canonicalBaseDir; the resulting
     *   path must be lexically inside canonicalBaseDir; non-parent directories
     *   are auto-created (agent is expected to want a new subdir); absolute
     *   existence is still required for external callers' invariants.
     *
     * We do NOT use `toRealPath()`: workspace module roots are junctions whose
     * real path lands in the source checkout, so a lexical check against
     * canonicalBaseDir is the only stable one.
     */
    private fun resolveWorkingDir(workingDir: String?): File {
        val raw = workingDir?.takeIf { it.isNotBlank() }?.let { Path.of(it) }
        val candidate: Path = when {
            raw == null -> canonicalBaseDir
            raw.isAbsolute -> raw.normalize()
            else -> canonicalBaseDir.resolve(raw).normalize()
        }
        if (!allowExternalAccess && !isWorkingDirInScope(candidate)) {
            throw WorkspaceEscapeException(candidate, canonicalBaseDir)
        }
        // A working directory inside a protected subtree would make every relative path in the
        // command a protected write (`cd .browser4 && echo forged > agent-tasks.jsonl`).
        protectedRoots.firstOrNull { candidate.startsWith(it) }?.let { root ->
            throw WorkspaceProtectedPathException(
                candidate, canonicalBaseDir.relativize(root).toString().replace('\\', '/')
            )
        }
        if (!java.nio.file.Files.exists(candidate)) {
            // Only auto-create a relative subdirectory — absolute external
            // paths (and anything rejected above) must already exist.
            if (raw == null || raw.isAbsolute) {
                throw WorkspaceDirMissingException(candidate)
            }
            runCatching { java.nio.file.Files.createDirectories(candidate) }
                .onFailure { throw WorkspaceDirMissingException(candidate, it.message) }
        }
        if (!java.nio.file.Files.isDirectory(candidate)) {
            throw WorkspaceDirMissingException(candidate, "path is not a directory")
        }
        return candidate.toFile()
    }

    // ------------------------------------------------------------------
    // Command validation
    // ------------------------------------------------------------------

    /**
     * Structured refusal for a command the tiered allow-list refused.
     *
     * The reason itself is kept verbatim, because tools outside this module match on it (for example
     * `bin/eval-devtask.ps1` recognises `Command blocked` and `is not allowed (safe=`), but it is
     * wrapped in a structured envelope so the model, the CLI and `FailureCategory` can all tell a
     * structural refusal from a command that simply failed.
     *
     * Only policy verdicts arrive here: a shape the decomposer cannot parse is handed to the
     * platform shell by [validateCommand], never reported as a refusal.
     */
    private fun commandRefusal(violation: String): String {
        // A veto that no flag, preset or approval can lift gets its own hint. Sending the model to
        // `coding.requestAccess` for one of these is a dead end it will retry: the refusal is
        // permanent by design, so the hint names what is permanent and the route that stays open.
        permanentVetoHint(violation)?.let { vetoHint ->
            return PermissionAudit.denied(
                tool = SHELL_TOOL,
                code = PermissionAudit.CODE_COMMAND_NOT_ALLOWED,
                detail = "Command blocked — $violation",
                hint = vetoHint,
            )
        }
        // `contains`, not `startsWith`: a violation can be wrapped by a nested-command layer
        // (`command substitution rejected — path guard: …`) and the specific audit code is still
        // the one the inner guard produced.
        val leaf = leafViolation(violation)
        val (code, hint, needed) = when {
            violation.contains(PATH_GUARD_PREFIX) ->
                Triple(
                    PermissionAudit.CODE_COMMAND_PATH_DENIED,
                    // Without a workspace boundary (`--access full` with external access, or an
                    // `--unrestricted` task) telling the model to use a workspace-relative path
                    // sends it down a wall that is not there: the credential rail is the whole
                    // reason for this refusal, so name only that.
                    if (allowExternalAccess) {
                        "credential locations are never valid arguments — a hard rail even where the " +
                            "workspace boundary is off; the agent must not read credentials into its context"
                    } else {
                        "pass a path inside the workspace; credential locations are never valid arguments"
                    },
                    null,
                )
            violation.contains(PROTECTED_PATH_PREFIX) ->
                Triple(
                    PermissionAudit.CODE_PROTECTED_PATH,
                    "use the coding.* tools for the agent's own bookkeeping (.browser4) and CI " +
                        "definitions (.github/workflows); the shell may not touch them",
                    null,
                )
            leaf.contains(VETO_NETWORK_DISABLED) ->
                Triple(
                    PermissionAudit.CODE_COMMAND_NOT_ALLOWED,
                    "network access is off for this task — ask for it with " +
                        "coding.requestAccess(effect=\"net.connect\", target=\"<host>\"), or run the " +
                        "command from outside the task",
                    Effect.NET_CONNECT.id,
                )
            leaf.contains(VETO_DESTRUCTIVE_DISABLED) ->
                Triple(
                    PermissionAudit.CODE_COMMAND_NOT_ALLOWED,
                    "destructive commands are off under this access preset — re-run the task with " +
                        "`--access write`/`full`, or use a non-destructive command; an approval does " +
                        "not widen a preset",
                    null,
                )
            else ->
                // The tier refusal. No approval widens it (the allow-list is fixed by the
                // embedding), so the hint names the routes that exist and never offers
                // `coding.requestAccess` — the old hint did, and a refusal whose fix does not
                // exist is a round the model wastes (2026-11-14 run).
                Triple(
                    PermissionAudit.CODE_COMMAND_NOT_ALLOWED,
                    "the shell's allow-list does not cover this command and no approval widens it — " +
                        "use an allowed equivalent (type/cat/head/dir/grep) or a coding.* tool " +
                        "(coding.read, coding.stat, coding.glob), run the build through " +
                        "coding.mvnBuild/coding.verify, or put the step in a script file and run it " +
                        "by path; a task that genuinely needs arbitrary programs runs with " +
                        "`--unrestricted`",
                    null,
                )
        }
        return PermissionAudit.denied(
            tool = SHELL_TOOL,
            code = code,
            detail = "Command blocked — $violation",
            hint = hint,
            needed = needed,
        )
    }

    /**
     * The hint for a refusal **no** flag, preset or operator approval can lift.
     *
     * These are the promises the access model makes outside its presets: the workspace topology the
     * framework provisions, the runtime executing the task, and an operator's explicit deny. A hint
     * that offers `coding.requestAccess` for them is worse than none — the model files a request
     * that can never be granted and retries the step (observed in the 2026-11-14 supervision run,
     * where a `COMMAND_NOT_ALLOWED` hint suggested an approval for a permanent veto).
     *
     * @param violation the refusal text, possibly wrapped (`inline script via 'sh' rejected — …`)
     * @return the hint, or null when the refusal is an ordinary policy decision
     */
    private fun permanentVetoHint(violation: String): String? {
        val leaf = leafViolation(violation)
        return when {
            leaf.contains(VETO_WORKSPACE_LINK) ->
                "workspace links are provisioned by the framework — no approval or wider preset " +
                    "lifts this; use the workspace paths as they are"
            leaf.contains(VETO_BACKEND_KILL) ->
                "a task must not terminate the runtime it runs inside — no approval lifts this; " +
                    "stop the process from outside the task, or name a pid that is not the backend"
            leaf.contains(VETO_BOOTSTRAP) || leaf.contains(VETO_BOOTSTRAP_SCRIPT) ->
                "rebuilding or restarting this backend is operator work — no approval lifts it " +
                    "from a task; run the build outside the task (`b4w build`) or use " +
                    "coding.mvnBuild/coding.verify"
            leaf.contains(VETO_EXPLICIT_DENY) || leaf.contains(VETO_DENY_PATTERN) ->
                "this command is excluded by the task's policy — no approval lifts it; choose a " +
                    "different route, or report the step in system.taskComplete(problems=…)"
            else -> null
        }
    }

    /** Whether execution is allowed right now (live when a provider was supplied, plan P4-1). */
    private fun isExecutionAllowed(): Boolean = allowExecutionProvider?.invoke() ?: allowExecution

    /** Whether network-capable commands are allowed right now (live when a provider was supplied). */
    private fun networkAllowed(): Boolean = allowNetworkProvider?.invoke() ?: allowNetwork

    /**
     * Structured refusal when the preset does not grant execution and no active operator grant
     * covers this command.
     *
     * Every simple command in the chain is checked, so a grant for `echo` cannot smuggle a
     * different program in through `&&`. A preset that grants execution returns `true` from the
     * provider immediately, so its behaviour is unchanged.
     */
    private fun operatorScopeViolation(command: String): String? {
        val provider = commandAllowedProvider ?: return null
        val segments = splitSimpleCommands(command).ifEmpty { listOf(command) }
        val unapproved = segments.firstOrNull { !provider(it) } ?: return null
        val program = extractBaseCommand(unapproved).ifEmpty { unapproved }
        return PermissionAudit.denied(
            tool = SHELL_TOOL,
            code = PermissionAudit.CODE_COMMAND_NOT_ALLOWED,
            detail = "command '$program' is not covered by an active operator grant",
            hint = "request operator approval with " +
                "coding.requestAccess(effect=\"fs.exec\", target=\"$program\") — the grant covers " +
                "that program only; commands the preset already allows stay unaffected",
            needed = Effect.FS_EXEC.id,
        )
    }

    /** Structured refusal for the `allowExecution=false` presets. */
    private fun execDisabledRefusal(): String = PermissionAudit.denied(
        tool = SHELL_TOOL,
        code = PermissionAudit.CODE_EXEC_DISABLED,
        detail = "shell execution is disabled by the access policy",
        hint = "request operator approval with " +
            "coding.requestAccess(effect=\"fs.exec\", target=\"<command>\") — it returns " +
            "immediately with a pending requestId, and the task keeps running meanwhile",
        needed = Effect.FS_EXEC.id,
    )

    /** True when the host is Windows, where commands run through `cmd.exe /c`. */
    private fun isWindowsHost(): Boolean =
        System.getProperty("os.name", "").lowercase().contains("win")

    /**
     * Platform-specific command normalization, applied before validation AND execution.
     *
     * `cmd.exe` spells some idioms differently from the command name the allow-list
     * checks: `echo.` (print a blank line) is not `echo`, so it was rejected as an
     * unknown command and the model had no clean way to emit a separator (2026-10-28:
     * agents worked around it with `python -c` and lost time). The same normalization
     * runs on the executed text, so the validated command and the executed command
     * cannot diverge.
     */
    internal fun normalizeShellCommand(command: String): String {
        if (!isWindowsHost()) return command
        return CMD_ECHO_DOT.replace(command) { match ->
            match.groupValues[1] + "echo"
        }
    }

    /** `echo.` / `echo. text` at a command position → `echo` (cmd's blank-line idiom). */
    private val CMD_ECHO_DOT = Regex("""(^|[&|;]\s*)echo\.(?=\s|$)""", RegexOption.IGNORE_CASE)

    /** cmd.exe flow-control keywords: valid in a script, never as a standalone command. */
    private val CMD_CONTROL_KEYWORDS = setOf("if", "for")

    /**
     * Tokens after which a program starts inside a body that is handed to the platform shell
     * verbatim (`for … do <program>`, `( <program> )`, `cmd1 & <program>`, POSIX `then`/`else`).
     *
     * Used by [handOffVetoViolation] to keep its scan from reading ordinary arguments as programs.
     */
    private val HAND_OFF_PROGRAM_PREFIXES =
        setOf("do", "then", "else", "(", ")", "&", "&&", "|", "||", ";")

    /**
     * Directory-creation builtins, always allowed (the workspace boundary still applies).
     *
     * `mkdir`/`md` are cmd.exe builtins, so on Windows there is no `mkdir.exe` for the PATH
     * fallback to find and the command was refused with the generic "not allowed". It is
     * ordinary workspace work — `coding.mkdir` does exactly this, and the CLI's own docs
     * recommend `mkdir -p ./downloads` — so a live run lost a round to the refusal for no
     * security gain (2026-10-29 Amazon supervision run).
     */
    private val CREATE_DIR_COMMANDS = setOf("mkdir", "md")

    /**
     * Validate a whole command line, not just its first token.
     *
     * A shell command is a *pipeline* of simple commands: `&&`, `||`, `;`, `|`,
     * `&`, newlines, command substitution (`$(...)`, backticks) and inline
     * scripts (`sh -c '...'`, `pwsh -Command '...'`, `cmd /c ...`) each carry
     * more commands. Validating only the head token let `ls && rm -rf x` and
     * `sh -c "curl http://evil"` through — the historical sandbox hole (plan
     * P0.7). Every base command found is validated against the same tiered
     * allow-list; nested inline scripts are validated recursively.
     *
     * @return a human-readable violation reason, or null when allowed
     */
    private fun validateCommand(command: String): String? {
        val violation = validateCommandRaw(command) ?: return null
        // There is no syntax gate: a shape the decomposer cannot parse is handed to the platform
        // shell verbatim, in every mode, and the shell reports its own parse error. The vetoes that
        // protect the runtime this task runs *inside* are not grammar rules and are not dropped
        // with the gate: a `for` loop's body can still hold `taskkill /PID <backend>`, and the OS
        // cannot refuse that for us. See [handOffVetoViolation].
        if (!isUnparsed(violation)) return violation
        return handOffVetoViolation(command)
    }

    /**
     * Whether [violation] is the decomposer's own marker — "this shape cannot be parsed" — rather
     * than a policy verdict.
     *
     * Such a marker never reaches the model: [validateCommand] hands the line to the platform shell
     * ([handOffVetoViolation]) instead. `empty or invalid command` is deliberately **not** in the
     * family — there is nothing to hand over, so it stays an ordinary refusal.
     */
    private fun isUnparsed(violation: String): Boolean {
        val leaf = leafViolation(violation)
        return leaf.startsWith(UNPARSED_PREFIX) ||
            leaf.startsWith(SUBSTITUTION_PREFIX) ||
            leaf.startsWith(INLINE_SCRIPT_PREFIX) ||
            leaf.startsWith(NESTED_SCRIPT_PREFIX)
    }

    /** The decomposer's marker for [command], or null when the line parsed. */
    private fun unparsedMarker(command: String): String? =
        validateCommandRaw(command)?.takeIf { isUnparsed(it) }

    /**
     * The innermost reason of a wrapped violation (`inline script via 'sh' rejected — …`).
     *
     * The wrapper carries the inner reason after an em-dash; classifying *that* one keeps a policy
     * veto nested inside `$(...)` or `sh -c "..."` from being handed over by accident
     * (`echo $(rm -rf /)` must stay refused under `--unrestricted`, too). One helper for every
     * classifier, so the hand-off and the hint family always agree about which rule produced the
     * refusal.
     */
    private fun leafViolation(violation: String): String {
        var current = violation
        while (current.startsWith(SUBSTITUTION_PREFIX) || current.startsWith(INLINE_SCRIPT_PREFIX)) {
            val inner = current.substringAfter(INNER_REASON_SEPARATOR, "")
            // No separator: the wrapper did not compose an inner reason, so it is the leaf.
            if (inner.isEmpty()) return current
            current = inner
        }
        return current
    }

    /**
     * The vetoes that apply to a line handed to the platform shell undecomposed.
     *
     * When the decomposer cannot parse a shape (`for` loops, `else if`, nested blocks, `goto`/`call`
     * payloads), the line is handed over verbatim and the platform shell reports its own parse
     * error. The command tier cannot judge such a line — it never names the programs it runs — but
     * the vetoes that do not need the grammar still apply, and they are checked at every *program
     * position* (the first token of a segment, or the token after `do`/`then`/`else`/`(`/`&`/`|`/
     * `;`), plus every inline-script body recursively:
     *
     * - [FORBIDDEN_COMMANDS] — link/mount tools rewrite the workspace topology the framework
     *   provisions (and a normal command never gets them approved away either);
     * - [processKillViolation] — killing the backend (or a JVM that may be it) ends the very run
     *   that submitted the loop; `for %f in (1) do taskkill /PID <backend> /F` is exactly the line
     *   the per-command validator never sees;
     * - [bootstrapViolation] — `b4w build/stop/...` and `bin/build.ps1` rewrite or restart the
     *   runtime the task is executing inside;
     * - the network and destructive tier vetoes, when those tiers are disabled — `curl` or `rm`
     *   hidden behind `do` is still a network/destructive command;
     * - the credential/protected-path guards and the workspace boundary, applied to every segment's
     *   tokens — a `for` body is not a licence to name `~/.ssh` or `.browser4`.
     *
     * Block parentheses are stripped from the program token, so a veto cannot hide behind `( … )`.
     * An ordinary argument is not a program, so `echo b4w build failed` stays allowed. Past
     * [MAX_INLINE_SCRIPT_DEPTH] the scan can no longer prove the line safe and refuses it.
     *
     * @param command the line that is about to be handed to the platform shell
     * @param depth inline-script recursion depth, capped by [MAX_INLINE_SCRIPT_DEPTH]
     * @return a violation that must still refuse the line, or null when nothing protected is reachable
     */
    internal fun handOffVetoViolation(command: String, depth: Int = 0): String? {
        if (depth > MAX_INLINE_SCRIPT_DEPTH) {
            return "nested inline shell script exceeds $MAX_INLINE_SCRIPT_DEPTH levels — " +
                "refusing to hand over unverified"
        }
        // Already applied to the line by [validateCommandRaw]; re-applied here so an inline-script
        // body — which the hand-off would otherwise pass over unexamined — gets the same vetoes.
        blockedPatternViolation(command)?.let { return it }
        for (segment in splitSimpleCommands(command)) {
            val tokens = tokenize(segment)
            if (tokens.isEmpty()) continue
            // The decomposer returned at the offending segment, so anything after it was never
            // checked by the tier: run the guards that do not need the grammar over every segment.
            argumentPathViolation(tokens)?.let { return it }
            protectedPathViolation(tokens)?.let { return it }
            workspaceBoundaryViolation(tokens)?.let { return it }
            for (index in tokens.indices) {
                if (!isHandOffProgramPosition(tokens, index)) continue
                val programTokens = programTokensAt(tokens, index)
                val base = normalizeCommandName(programTokens[index])
                if (base in FORBIDDEN_COMMANDS) return forbiddenCommandViolation(base)
                inlineScript(programTokens.subList(index, programTokens.size))?.let { inner ->
                    handOffVetoViolation(inner, depth + 1)?.let { return it }
                }
                processKillViolation(command, programTokens.subList(index, programTokens.size))?.let { return it }
                bootstrapViolation(command, programTokens, index)?.let { return it }
                productCliChannelViolation(programTokens, index)?.let { return it }
                if (base in NETWORK_COMMANDS && !networkAllowed()) {
                    return "'$base' $VETO_NETWORK_DISABLED (inside a shape coding.shell cannot decompose)"
                }
                if (base in DESTRUCTIVE_COMMANDS && !allowDestructive) {
                    return "'$base' $VETO_DESTRUCTIVE_DISABLED (inside a shape coding.shell cannot decompose)"
                }
            }
        }
        return null
    }

    /**
     * [tokens] with the program token at [index] stripped of block parentheses.
     *
     * `for %f in (1) do (mklink …)` tokenizes the program as `(mklink`, and `(taskkill … /F)` as
     * `(taskkill`: without this, a veto inside a block would be invisible to the guard — the one
     * place a handed-off line can hide a program. The caller's list is returned unchanged when there
     * is nothing to strip, so the common path does not copy.
     */
    private fun programTokensAt(tokens: List<String>, index: Int): List<String> {
        val raw = tokens[index]
        val program = raw.trim('(', ')')
        if (program == raw || program.isEmpty()) return tokens
        return tokens.toMutableList().also { it[index] = program }
    }

    /**
     * Whether [index] in [tokens] is a place where a program can start.
     *
     * The guard must not read an ordinary argument as a program (`echo b4w build failed` is not a
     * bootstrap step), so only the first token of a segment and the token after a control-flow
     * keyword or a separator counts.
     */
    private fun isHandOffProgramPosition(tokens: List<String>, index: Int): Boolean {
        if (index == 0) return true
        val previous = tokens[index - 1].trim('"', '\'').lowercase()
        return previous in HAND_OFF_PROGRAM_PREFIXES
    }

    /**
     * The unfiltered command validator — see [validateCommand] for the hand-off of shapes the
     * decomposer cannot parse.
     *
     * @return a human-readable violation reason, or null when allowed
     */
    private fun validateCommandRaw(command: String): String? {
        // Normalize first so a policy query (`isAllowed` / `explain`) agrees with what
        // would actually be executed: `echo.` is cmd's blank-line idiom for `echo`.
        val normalizedCommand = normalizeShellCommand(command)
        if (normalizedCommand.isBlank()) return EMPTY_COMMAND_VIOLATION

        // 1. Hardcoded blocked patterns — whole string, cannot be overridden
        blockedPatternViolation(normalizedCommand)?.let { return it }

        // 2. Explicit deny / deny patterns — whole-string vetoes (they are
        //    authored as full-command regexes), re-checked per segment below
        extractBaseCommand(normalizedCommand).lowercase().let { base ->
            if (base.isNotEmpty() && base in explicitDeny) return "'$base' $VETO_EXPLICIT_DENY"
        }
        for (pattern in denyPatterns) {
            if (pattern.containsMatchIn(normalizedCommand)) return "$VETO_DENY_PATTERN${pattern.pattern}"
        }

        // 3. Explicit allow / allow patterns — whole-string opt-ins bypass the
        //    per-token checks (the operator authored a trust rule for this shape)
        if (extractBaseCommand(normalizedCommand).lowercase() in explicitAllow) return null
        for (pattern in allowPatterns) {
            if (pattern.containsMatchIn(normalizedCommand)) return null
        }

        // 4. Every simple command in the pipeline / substitution / inline script
        return validateSegments(normalizedCommand, depth = 0)
    }

    private fun blockedPatternViolation(command: String): String? {
        for (pattern in BLOCKED_PATTERNS) {
            if (pattern.containsMatchIn(command)) {
                return "matches blocked pattern: ${pattern.pattern}"
            }
        }
        return null
    }

    /** Recursively validate every simple command inside [command]. */
    private fun validateSegments(command: String, depth: Int, inlineBody: Boolean = false): String? {
        if (depth > MAX_INLINE_SCRIPT_DEPTH) {
            return "nested inline shell script exceeds $MAX_INLINE_SCRIPT_DEPTH levels — refusing to guess"
        }
        blockedPatternViolation(command)?.let { return it }

        val segments = splitSimpleCommands(command)
        if (segments.isEmpty()) return EMPTY_COMMAND_VIOLATION
        for (segment in segments) {
            validateSimpleCommand(segment, depth, inlineBody)?.let { return it }
        }
        return null
    }

    /** Home-expanded credential roots, shared with [CodingAgentFileSystem]. */
    private val sensitiveRoots: List<Path> by lazy { SensitivePaths.roots(sensitivePaths) }

    /** [readableRoots] as absolute normalised paths; resolved once per instance. */
    private val resolvedReadableRoots: List<Path> by lazy {
        readableRoots.map { it.toAbsolutePath().normalize() }
    }

    /** [additionalDirs] as absolute normalised paths; resolved once per instance. */
    private val resolvedAdditionalDirs: List<Path> by lazy {
        additionalDirs.map { it.toAbsolutePath().normalize() }
    }

    /**
     * Whether [candidate] lies inside a folder granted with `agent run --add-dir`.
     *
     * Such a folder is usable as a shell working directory — that is the "executable" part of the
     * grant: the command's cwd may be there, and the OS sandbox was given the same folder (see
     * [runCommand]). The workspace boundary check in [workspaceBoundaryViolation] already consults
     * the shared [boundaryAuthorizer], which has these folders in scope.
     */
    private fun isInAddedDir(candidate: Path): Boolean =
        resolvedAdditionalDirs.any { candidate.startsWith(it) }

    /**
     * The roots a command may treat as its project directory.
     *
     * The workspace, its mirrored module roots ([MirrorRoots]) and the checkout those mirrors come
     * from ([MirrorRoots.sourceRoot]) — plus every folder granted with `agent run --add-dir`. This
     * is what makes `cd <checkout> && mvn -pl :browser4-rest test` (or `git status` in the real
     * repository, where `.git` lives) possible; before, a working directory outside the workspace
     * was refused with `working directory … is outside the allowed workspace`, while the *same*
     * directory was readable through the argument guard (2026-11-14 run, two wasted rounds).
     *
     * A **toolchain** location ([CodingComponents.toolchainRoots]: the JDK, `~/.m2`, `~/.gradle`,
     * `~/.cache`, the temp directory, the OS directory) and a **readable** root
     * ([ReadablePaths]) are deliberately not in it. The boundary grant covers the toolchain roots
     * for *arguments*, because a build reads the JDK and writes its caches; a command *launched*
     * there would resolve every relative path into a shared cache (`cd %TEMP% && echo forged > …`),
     * and no build runs from `C:\Windows`. Keeping the working directory to the project roots also
     * keeps the `--add-dir` contract honest: a granted folder is "a valid working directory", an
     * ungranted temp folder stays an escape.
     *
     * Resolved once per shell: the mirror scan must not run on every command.
     */
    private val workingDirRoots: List<Path> by lazy {
        (
            listOf(canonicalBaseDir) + MirrorRoots.derive(baseDir) +
                listOfNotNull(MirrorRoots.sourceRoot(baseDir)) + resolvedAdditionalDirs +
                // Another task's workspace is a place a command legitimately runs *in*: moving a
                // deliverable there or finishing a previous run's work starts with `cd`. Leaving it
                // out would let the boundary accept a write the working-directory check then
                // refuses, which reads like the feature is broken.
                taskWorkspaceRoots.map { it.toAbsolutePath().normalize() }
            ).distinct()
    }

    /**
     * Whether [candidate] may be used as the command's working directory.
     *
     * A working directory is where a command writes its output, so only a **project** root
     * ([workingDirRoots]) qualifies; a read-only or shared-toolchain root does not. The sandbox
     * seam receives the same workspace root, so an enabled OS sandbox can still refuse the launch —
     * this only stops the *string* layer from refusing a directory the task already owns.
     */
    private fun isWorkingDirInScope(candidate: Path): Boolean =
        workingDirRoots.any { candidate.startsWith(it) }

    /** Absolute roots of [protectedDirs] under the workspace base. */
    private val protectedRoots: List<Path> by lazy {
        protectedDirs.map { canonicalBaseDir.resolve(it).normalize() }
    }

    /**
     * Rejects path arguments that resolve into a credential location.
     *
     * The shell already contains the *working directory* to [canonicalBaseDir], but arguments were
     * never inspected: `type %USERPROFILE%\.ssh\id_rsa` (Windows), `cat ~/.ssh/id_rsa` or
     * `ssh -i $env:USERPROFILE\.ssh\id_rsa` all passed. Paths inside the workspace and ordinary
     * absolute paths outside it stay allowed — this guard is only about credentials, so builds
     * that reference `~/.m2` or an external SDK are untouched.
     *
     * An undefined variable makes the token unresolvable; such a token is allowed unless it also
     * names a credential artefact, so `%JAVA_HOME%\bin\mvn` keeps working while
     * `%SOMETHING%\.ssh\id_rsa` is still refused.
     */
    private fun argumentPathViolation(tokens: List<String>): String? {
        if (!pathGuardEnabled) return null
        for (token in tokens) {
            val candidate = pathCandidate(token) ?: continue
            if (isDeviceSink(candidate)) continue
            val expanded = expandVariables(candidate)
            if (expanded == null) {
                if (SENSITIVE_PATH_KEYWORDS.any { candidate.lowercase().contains(it) }) {
                    return PATH_GUARD_PREFIX +
                        "'$token' names a credential location through an undefined variable"
                }
                continue
            }
            val ported = portableSeparators(expanded)
            val path = runCatching { Path.of(ported) }.getOrNull() ?: continue
            val resolved = if (path.isAbsolute) path.normalize()
            else canonicalBaseDir.resolve(ported).normalize()
            if (resolved.startsWith(canonicalBaseDir)) {
                // The lexical path is inside the workspace, but a link inside it may still resolve
                // into a credential location (module junctions are links too, so only the sensitive
                // roots are checked here, not "outside the workspace").
                if (!isWorkspaceOwned(resolved) &&
                    SensitivePaths.isRefused(resolved, sensitiveRoots, resolvedReadableRoots)
                ) {
                    return PATH_GUARD_PREFIX + "'$token' links to a credential location ($resolved); " +
                        advisoryNote() + "pass a workspace-relative path instead"
                }
                continue
            }
            if (SensitivePaths.isRefused(resolved, sensitiveRoots, resolvedReadableRoots)) {
                return PATH_GUARD_PREFIX + "'$token' resolves to a credential location ($resolved); " +
                    advisoryNote() + "pass a workspace-relative path instead"
            }
        }
        return null
    }

    /**
     * Rejects a literal absolute path argument that leaves the workspace while
     * [allowExternalAccess] is off.
     *
     * `coding.*` file tools cannot read outside the workspace, but the shell could: a
     * live run used `dir /s /b "D:\workspace\…"` and `git -C "D:\repo" show …` to hunt
     * for a fixture the file tools refused to read (2026-10-28). The boundary therefore
     * applies to arguments too, with deliberate exceptions so ordinary builds keep
     * working:
     * - standard toolchain locations (JDK, `~/.m2`, `~/.gradle`, `~/.cache`, temp,
     *   `%SystemRoot%`) stay readable;
     * - the readable roots ([ReadablePaths] — Browser4's data/checkout folders and any
     *   `browser4.agent.readPaths` entry) stay readable, because that is where the
     *   agent's own logs and data live;
     * - a token whose variables cannot be expanded is left alone (it is not a path we
     *   can judge);
     * - Windows `/s`, `/b` … switches are not paths.
     *
     * The decision asks for `fs.read`: an argument is where a command *reaches*, and only the
     * readable roots are in the read scope. A command that writes is still governed by its tier
     * (`allowDestructive`) and by the OS sandbox.
     *
     * Inline scripts (`python -c "…"`) are not parsed — this guard is about the shell's
     * own arguments, and a script is free to compute whatever it likes.
     */
    private fun workspaceBoundaryViolation(tokens: List<String>, advisory: Boolean = false): String? {
        if (!workspaceBoundaryEnabled) return null
        // The hard check is skipped when external access is on; the advisory pass runs *only* then,
        // because that is exactly the case where the boundary is bypassed and a fact is worth
        // recording. Neither pass ever records a write conclusion (see
        // [PermissionAudit.CODE_SCOPE_UNCERTAIN]).
        if (advisory) {
            if (!allowExternalAccess) return null
        } else if (allowExternalAccess) {
            return null
        }
        for (token in tokens) {
            if (isWindowsSwitch(token)) continue
            val candidate = pathCandidate(token) ?: continue
            if (isDeviceSink(candidate)) continue
            val expanded = expandVariables(candidate) ?: continue
            val ported = portableSeparators(expanded)
            val path = runCatching { Path.of(ported) }.getOrNull() ?: continue
            val relativeEscape = !path.isAbsolute && ported.contains("..")
            if (!path.isAbsolute && !relativeEscape) continue
            // Separators are normalised before resolution: a token written for the other platform
            // must still name the location it means (see [portableSeparators]).
            val resolved = if (path.isAbsolute) path.normalize() else canonicalBaseDir.resolve(ported).normalize()
            // Credential locations stay the credential guard's business (so its switch
            // still governs them); this guard is about ordinary paths. The readable-root
            // relaxation is therefore applied here too: a path the credential guard allows to be
            // read must not be refused by the boundary.
            if (SensitivePaths.isRefused(resolved, sensitiveRoots, resolvedReadableRoots)) continue
            // The boundary decision is made by the shared Authorizer: workspace + mirrored
            // module roots + toolchain locations (and, for reads, the readable roots) are in
            // scope, and launchers are exempt (B3/B4).
            val authorizer = boundaryAuthorizer ?: fallbackBoundaryAuthorizer
            val decision = authorizer.decide(
                Request(
                    tool = SHELL_TOOL,
                    effects = setOf(Effect.FS_READ),
                    targets = listOf(Target.PathTarget(resolved)),
                    capabilityId = CodingComponents.CAP_SHELL_BOUNDARY,
                ),
            )
            if (decision is Decision.Deny) {
                if (advisory) {
                    PermissionAudit.writeEvent(
                        tool = SHELL_TOOL,
                        code = PermissionAudit.CODE_SCOPE_UNCERTAIN,
                        detail = "command argument '$token' resolves outside the workspace ($resolved) while " +
                            "external access is enabled; the string layer cannot tell whether it writes there",
                    )
                    return null
                }
                return PATH_GUARD_PREFIX + "'$token' resolves outside the workspace ($resolved); " +
                    advisoryNote() + outsideWorkspaceHint(resolved)
            }
        }
        return null
    }

    /**
     * Resolves both separator styles, so a token written for the *other* platform still names the
     * location it means.
     *
     * The guard deliberately judges one command line for both shells — `%USERPROFILE%\.ssh\id_rsa`
     * is refused on Linux too — so a `\`-spelled path has to resolve like a path while the host is
     * POSIX as well. Without this, `"%JAVA_HOME%\bin\java"` expanded to `…/x64\bin\java`: one odd
     * path element, not under a toolchain root and not a launcher (its "extension" was
     * `x64\bin\java`), so the JDK itself was refused as "outside the workspace" on the Ubuntu CI
     * runner (2026-10-31 nightly). `/` is accepted on every platform, so the other direction needs
     * no special case.
     */
    private fun portableSeparators(path: String): String = path.replace('\\', '/')

    /**
     * Records, at execution time only, what an allowed command actually reached (B3/B5).
     *
     * Kept out of [validateCommand] on purpose: `coding.explain` and `isAllowed` are dry runs and
     * must not move a counter. Nothing here claims a write happened — the shell only knows how a
     * path was spelled.
     */
    private fun recordScopeAdvisories(command: String) {
        // Default configuration: both switches off, so there is nothing to observe and no reason to
        // tokenize every command.
        val network = networkAllowed()
        if (!allowExternalAccess && !network) return
        val tokens = tokenize(command)
        workspaceBoundaryViolation(tokens, advisory = true)
        if (!network) return
        val networkCommands = tokens.map { normalizeCommandName(it) }.filter { it in NETWORK_COMMANDS }.distinct()
        if (networkCommands.isEmpty()) return
        PermissionAudit.writeEvent(
            tool = SHELL_TOOL,
            code = PermissionAudit.CODE_NETWORK_TARGET,
            detail = "network command(s) executed: " + networkCommands.joinToString(", "),
        )
    }

    /** `/s`, `/b`, `/i` are switches on Windows, not POSIX paths. */
    private fun isWindowsSwitch(token: String): Boolean =
        IS_WINDOWS && WINDOWS_SWITCH.matches(token)

    /**
     * Fallback boundary [Authorizer] used when none was injected. Holds a single lexical-scope
     * grant over the workspace, its mirrored module roots ([MirrorRoots]), the checkout those
     * mirrors come from ([MirrorRoots.sourceRoot] — the code a self-development task edits) and the
     * toolchain locations (B4), with launchers exempt (B3) — plus the readable roots
     * ([ReadablePaths]) for reads only. The credential and protected-dir rails stay separate
     * ([argumentPathViolation], [protectedPathViolation]) — they are orthogonal guardrails,
     * not capability scope.
     *
     * Built lazily so the mirror scan runs once and only when a command is actually validated.
     */
    private val fallbackBoundaryAuthorizer: Authorizer by lazy {
        val roots = (
            listOf(canonicalBaseDir) + CodingComponents.toolchainRoots() + MirrorRoots.derive(baseDir) +
                listOfNotNull(MirrorRoots.sourceRoot(baseDir)) +
                additionalDirs.map { it.toAbsolutePath().normalize() } +
                taskWorkspaceRoots.map { it.toAbsolutePath().normalize() }
            ).toSet()
        Authorizer(
            listOf(
                Capability(
                    id = CodingComponents.CAP_SHELL_BOUNDARY,
                    effects = setOf(Effect.FS_READ, Effect.FS_WRITE),
                    scope = Scope(
                        readPaths = roots + resolvedReadableRoots,
                        writePaths = roots,
                        launcherBasenames = LAUNCHER_BASENAMES,
                        executableExtensions = EXECUTABLE_EXTENSIONS,
                        canonicalize = false,
                    ),
                    source = CapabilitySource.PRESET,
                ),
            ),
        )
    }

    /**
     * Rejects a command that **writes** inside a workspace-protected directory (`.browser4`,
     * `.github/workflows`).
     *
     * The rail is about mutation, not about knowledge. The file tools refuse writes there and read
     * freely; the shell used to refuse both, which cost a run its own state: the task could not copy
     * `<workspace>/.browser4/task-<id>/state-history.jsonl` — the ledger of the task before it —
     * while `coding.read` returned the same bytes
     * (`PERMISSION_DENIED | code=PROTECTED_PATH`, 2026-11-14 run). "What did the previous task do?"
     * is exactly a read of the bookkeeping tree, so only write shapes are refused now:
     *
     * - a redirection target (`> .browser4/x`, `2>> …`), which writes whatever the command is;
     * - any path argument of a mutating command ([isMutatingCommand]), which is conservative on
     *   purpose: `cp` reads one path and writes the other, and guessing which is which from the
     *   argument order of every tool is not worth the exposure;
     * - the target of a navigation command ([isNavigationCommand]): `cd .browser4 && echo forged >
     *   agent-tasks.jsonl` writes through a *relative* path, so the directory being entered — not
     *   the file name the shell cannot resolve — is what the rail has to judge.
     *
     * No write is widened: `echo forged > .browser4/…` and `cp pom.xml .github/workflows/ci.yml`
     * stay refused, which is what the M0 decision baseline pins.
     */
    private fun protectedPathViolation(tokens: List<String>): String? {
        if (protectedRoots.isEmpty()) return null
        val writeTargets = writeTargets(tokens)
        if (writeTargets.isEmpty()) return null
        for (token in writeTargets) {
            val candidate = pathLikeValue(token) ?: continue
            if (isDeviceSink(candidate)) continue
            val hit = protectedRootOf(candidate) ?: continue
            return PROTECTED_PATH_PREFIX +
                "'$token' is inside protected directory '${canonicalBaseDir.relativize(hit).toString().replace('\\', '/')}' — " +
                "the shell may not modify it (reads are fine); use the coding.* file tools for the change"
        }
        return null
    }

    /**
     * The tokens of [tokens] that this segment can **write**, or an empty list when it writes
     * nothing the protected rail cares about.
     *
     * Redirection targets come first: `echo forged > .browser4/x` writes regardless of what `echo`
     * is. Only when there is no redirection does the command itself decide — a mutating program
     * writes through its arguments ([MUTATING_COMMANDS]).
     */
    private fun writeTargets(tokens: List<String>): List<String> {
        val redirected = tokens.filterIndexed { index, token ->
            isRedirectionTarget(tokens, index) && pathLikeValue(token) != null
        }
        if (redirected.isNotEmpty()) return redirected
        val base = tokens.firstOrNull { !ENV_ASSIGNMENT.matches(it) }
            ?.let { normalizeCommandName(it) }
            ?: return emptyList()
        return if (isMutatingCommand(base) || isNavigationCommand(base)) tokens else emptyList()
    }

    /**
     * Whether [index] in [tokens] is a redirection **target**: `> file` (two tokens) or `>file` /
     * `2>>file` (one token). `<` is a read and stays out of it.
     */
    private fun isRedirectionTarget(tokens: List<String>, index: Int): Boolean {
        val token = tokens[index].trim('"', '\'')
        if (REDIRECTION_PREFIX.find(token)?.range?.first == 0 && token.length > 1) return true
        val previous = tokens.getOrNull(index - 1)?.trim('"', '\'') ?: return false
        return REDIRECTION_TARGET_OPERATOR.matches(previous)
    }

    /**
     * Whether [base] (a normalized base command) creates, replaces or deletes files.
     *
     * Covers the cmd.exe and POSIX file tools plus the PowerShell file cmdlets, which the tier
     * cannot see as programs at all. Not exhaustive by construction — an interpreter can always
     * write what its script says — but it covers every shape a model reaches for first
     * (`del`, `rm`, `cp`, `mv`, `Set-Content`, `Remove-Item`, `Out-File`).
     */
    private fun isMutatingCommand(base: String): Boolean =
        base in MUTATING_COMMANDS || MUTATING_CMDLET_PREFIXES.any { base.startsWith(it) }

    /**
     * Commands that change the chain's working directory.
     *
     * `cd .browser4 && echo forged > agent-tasks.jsonl` writes through a *relative* path: the file
     * name alone resolves inside the workspace, and only the directory being entered makes it a
     * protected write. The shell does not track a chain's cwd (the segments are validated
     * independently and the platform shell performs the `cd`), so navigation into a protected tree
     * is judged as a write — the absolute spelling of the file is still judged as one too.
     */
    private fun isNavigationCommand(base: String): Boolean = base in NAVIGATION_COMMANDS

    /**
     * The protected root [candidate] lands in, or null.
     *
     * Checks the lexical form first so glob forms (`rm -rf .browser4/` plus a wildcard) and other
     * values that [Path.of] rejects are still caught, then the resolved absolute path for absolute
     * forms.
     */
    private fun protectedRootOf(candidate: String): Path? {
        val lexical = candidate.replace('\\', '/').removePrefix("./").trimStart('/')
        protectedDirs.firstOrNull { dir ->
            val d = dir.trim('/')
            lexical == d || lexical.startsWith("$d/") || lexical.startsWith("$d*") || lexical.startsWith("$d?")
        }?.let { dir -> return canonicalBaseDir.resolve(dir).normalize() }

        val path = runCatching { Path.of(candidate) }.getOrNull() ?: return null
        val resolved = if (path.isAbsolute) path.normalize() else canonicalBaseDir.resolve(candidate).normalize()
        return protectedRoots.firstOrNull { resolved.startsWith(it) }
    }

    /** Whether [candidate] resolves to a location inside the workspace (a real path check). */
    private fun isWorkspaceOwned(candidate: Path): Boolean = runCatching {
        if (Files.exists(candidate)) candidate.toRealPath().startsWith(canonicalBaseDir) else true
    }.getOrDefault(true)

    /**
     * The path-like part of [token], or null when the token cannot be a path
     * (bare flags, plain words, option names without a value).
     */
    private fun pathCandidate(token: String): String? {
        val value = pathLikeValue(token) ?: return null
        val looksLikePath = value.startsWith("~") || value.startsWith("%") || value.startsWith("$") ||
            value.contains('/') || value.contains('\\')
        return if (looksLikePath) value else null
    }

    /**
     * Whether [candidate] names an OS device sink rather than a real filesystem location.
     *
     * A redirection like `2>/dev/null` reached the boundary guard as the token `2>/dev/null`, had
     * its redirection prefix stripped to `/dev/null`, and was refused as "outside the workspace"
     * (a live run lost the redirection to COMMAND_PATH_DENIED). Device sinks belong to no
     * workspace, so no boundary decision applies; ordinary absolute paths such as `/dev/sda` stay
     * guarded. `NUL` is matched for Windows command lines, where it is legal without a directory.
     */
    private fun isDeviceSink(candidate: String): Boolean {
        val ported = portableSeparators(candidate.trim()).trimEnd('/')
        if (ported in POSIX_DEVICE_SINKS) return true
        // `\\.\NUL` becomes `//./NUL` after separator normalisation.
        val windowsName = ported.removePrefix("//./")
        return windowsName.lowercase() in WINDOWS_DEVICE_NAMES
    }

    /**
     * The value part of [token]: strips a shell redirection prefix (`>file`, `2>>file`), the
     * `--key=value` wrapper and surrounding quotes.
     */
    private fun pathLikeValue(token: String): String? {
        if (token.isEmpty()) return null
        var t = token
        REDIRECTION_PREFIX.find(t)?.let { m -> t = t.substring(m.range.last + 1) }
        if (t.startsWith("-")) {
            // `-Dkey=value`, `--file=value`: only the value can be a path.
            val eq = t.indexOf('=')
            if (eq < 0) return null
            t = t.substring(eq + 1)
        }
        t = t.trim('"', '\'').trimStart('>', '<', '&').trim()
        return t.ifEmpty { null }
    }

    /**
     * Expands `~`, `$VAR`, `${VAR}`, `$env:VAR` and `%VAR%`; returns null when any variable is
     * undefined (the result would be a guess).
     */
    private fun expandVariables(raw: String): String? {
        var unresolved = false
        var s = raw
        s = PS_ENV_VAR.replace(s) { m ->
            val v = System.getenv(m.groupValues[1])
            if (v == null) { unresolved = true; m.value } else v
        }
        s = WIN_ENV_VAR.replace(s) { m ->
            val v = System.getenv(m.groupValues[1])
            if (v == null) { unresolved = true; m.value } else v
        }
        s = POSIX_ENV_VAR.replace(s) { m ->
            val name = m.groupValues[1].ifEmpty { m.groupValues[2] }
            val v = System.getenv(name)
            if (v == null) { unresolved = true; m.value } else v
        }
        if (s.startsWith("~")) s = System.getProperty("user.home") + s.substring(1)
        return if (unresolved) null else s
    }

    /**
     * Validates the command substitutions that survive segmentation.
     *
     * [splitSimpleCommands] lifts an *unquoted* `$(...)` / backtick body into its own segment, but
     * one inside double quotes stays in the segment text, so
     * `echo "$(cat ~/.ssh/id_rsa)"` was invisible to both the allow-list and the credential guard —
     * and the platform shell still runs it. Quoting follows the platform rules: a single-quoted
     * body is literal text, a double-quoted or unquoted one is a command.
     *
     * The check is applied on every platform because the same command line runs through
     * `cmd.exe` on Windows and `sh -c` elsewhere; refusing what `sh` would execute keeps the
     * decision portable.
     */
    private fun substitutionViolation(segment: String, depth: Int): String? {
        if (depth > MAX_INLINE_SCRIPT_DEPTH) {
            return "nested command substitution exceeds $MAX_INLINE_SCRIPT_DEPTH levels — refusing to guess"
        }
        var i = 0
        var inSingleQuote = false
        while (i < segment.length) {
            val c = segment[i]
            when {
                c == '\'' -> {
                    inSingleQuote = !inSingleQuote
                    i++
                }
                inSingleQuote -> i++
                c == '\\' -> i += 2
                // Arithmetic expansion is not a command: `$((x + 1))`.
                c == '$' && segment.startsWith("$((", i) -> {
                    val end = segment.indexOf("))", i)
                    i = if (end < 0) segment.length else end + 2
                }
                c == '$' && i + 1 < segment.length && segment[i + 1] == '(' -> {
                    val end = matchingParen(segment, i + 1)
                    val inner = if (end < 0) segment.substring(i + 2) else segment.substring(i + 2, end)
                    validateSegments(inner, depth + 1)?.let { return "command substitution rejected — $it" }
                    i = if (end < 0) segment.length else end + 1
                }
                c == '`' -> {
                    val end = segment.indexOf('`', i + 1)
                    val inner = if (end < 0) segment.substring(i + 1) else segment.substring(i + 1, end)
                    validateSegments(inner, depth + 1)?.let { return "command substitution rejected — $it" }
                    i = if (end < 0) segment.length else end + 1
                }
                else -> i++
            }
        }
        return null
    }

    /**
     * Refuse a process-termination command that would kill the runtime executing this task.
     *
     * The backend JVM is the process running this shell, and the CLI/agent children are
     * part of the same runtime: a task that kills them ends itself with no result. A live
     * run did exactly that — after a navigation failure it ran
     * `taskkill /PID <backend> /F /T`, the backend died, and the task had no report
     * (2026-10-29 Gate, F12). `b4.run` already refuses the CLI's lifecycle commands, so
     * this closes the `coding.shell` route.
     *
     * Only runtime targets are refused: an explicit pid that is not the backend, or a
     * non-runtime image, still passes — killing a stray dev server is legitimate.
     */
    /**
     * A task must not rebuild or restart the backend it is running inside
     * (self-development isolation plan §D8): those commands rewrite the runtime
     * bundle that is executing this very task. `coding.mvnBuild`/`coding.verify`
     * compile and test in the workspace and stay allowed.
     *
     * @return a human-readable refusal, or null when the command is fine
     */
    private fun bootstrapViolation(command: String, tokens: List<String>, index: Int): String? {
        if (!forbidBootstrap) return null
        val base = normalizeCommandName(tokens[index])
        if (base == "b4w") {
            val sub = tokens.getOrNull(index + 1)?.trim('\'', '"')?.lowercase()
            if (sub in setOf("build", "stop", "install", "uninstall", "upgrade", "recover")) {
                return "'b4w $sub' $VETO_BOOTSTRAP — " +
                    "operator work, not a task step"
            }
        }
        val flat = command.replace('\\', '/').lowercase()
        val scripts = listOf(
            "bin/build.ps1", "bin/build/build.ps1", "build-runtime-bundle.ps1", "bin/recover.ps1",
        )
        if (scripts.any { flat.contains(it) }) {
            return "$VETO_BOOTSTRAP_SCRIPT from a task — " +
                "it rewrites the runtime this task is running inside"
        }
        return null
    }

    /**
     * Refuse a literal call of the product's own CLI when [productCliChannelVeto] says so.
     *
     * Recognised by program name only: `browser4-cli` itself, its short name `b4` and `b4w`,
     * the source-tree wrapper that runs the same CLI. The arguments after the program are
     * handed to the veto as one string — quotes are already gone, which is enough for a
     * decision made on the subcommand. A wrapper subcommand the tier already refuses
     * (`b4w build`, see [bootstrapViolation]) never reaches this check.
     */
    private fun productCliChannelViolation(tokens: List<String>, index: Int): String? {
        val veto = productCliChannelVeto ?: return null
        if (normalizeCommandName(tokens[index]) !in PRODUCT_CLI_NAMES) return null
        return veto(tokens.drop(index + 1).joinToString(" "))
    }

    private fun processKillViolation(command: String, tokens: List<String>): String? {
        if (tokens.isEmpty()) return null
        val base = normalizeCommandName(tokens[0])
        if (base !in PROCESS_KILL_COMMANDS) return null

        val ownPid = ProcessHandle.current().pid().toString()
        val lower = command.lowercase()
        val pidArguments = PID_ARGUMENT.findAll(command).map { it.groupValues[1] }.toSet()
        val targetsOwnPid = pidArguments.contains(ownPid) ||
            tokens.drop(1).any { it.trim('"', '\'').trimStart('-', '/') == ownPid }
        val targetsRuntimeName = lower.contains("browser4") ||
            Regex("""(?<![\w-])java(?:w)?(?:\.exe)?(?![\w-])""").containsMatchIn(lower)
        if (!targetsOwnPid && !targetsRuntimeName) return null

        return "'$base' $VETO_BACKEND_KILL (pid $ownPid) or a JVM that may be " +
            "it — coding.shell refuses to kill the runtime executing this task. Stop stray " +
            "processes from outside the task, or name an explicit pid that is not the backend."
    }

    /**
     * The refusal for a program this shell never runs, whatever the flags say.
     *
     * Shared by [validateSimpleCommandTier] and [handOffVetoViolation], so the message a
     * handed-off line gets is byte-for-byte the one a normal command gets.
     */
    private fun forbiddenCommandViolation(baseCommand: String): String =
        "'$baseCommand' is disabled — $VETO_WORKSPACE_LINK"

    private fun validateSimpleCommand(segment: String, depth: Int, inlineBody: Boolean = false): String? {
        val tierViolation = validateSimpleCommandTier(segment, depth, inlineBody)
        if (tierViolation != null) return tierViolation
        // The command itself is permitted: the workspace boundary now applies to its
        // arguments. Checking after the tier rules keeps their specific messages
        // (`mklink` is disabled, credential/protected paths) authoritative.
        return workspaceBoundaryViolation(tokenize(segment))
    }

    private fun validateSimpleCommandTier(segment: String, depth: Int, inlineBody: Boolean = false): String? {
        val tokens = tokenize(segment)
        if (tokens.isEmpty()) return EMPTY_COMMAND_VIOLATION

        // Argument-path guard: the working directory is contained, but nothing stopped an
        // argument like `~/.ssh/id_rsa` from naming a credential location (plan P0-3).
        argumentPathViolation(tokens)?.let { return it }
        // Protected-subtree guard: the file tools refuse `.browser4` / `.github/workflows`, and the
        // shell must not be the way around them.
        protectedPathViolation(tokens)?.let { return it }
        // Command substitutions inside quotes are commands too.
        substitutionViolation(segment, depth)?.let { return it }

        // Skip leading env assignments (VAR=value cmd ...).
        var index = 0
        while (index < tokens.size && ENV_ASSIGNMENT.matches(tokens[index])) index++
        if (index >= tokens.size) return EMPTY_COMMAND_VIOLATION

        val rawToken = tokens[index]
        val baseCommand = normalizeCommandName(rawToken)
        if (baseCommand.isEmpty()) return EMPTY_COMMAND_VIOLATION

        // Inline script (`sh -c "..."`, `pwsh -Command "..."`, `cmd /c ...`):
        // the wrapper and the inner script must both be validated. Checking only the
        // body let `sh -c "mvn ..."` through the build-only profile, where `sh` is
        // precisely the arbitrary-execution surface BUILD_COMMANDS removes.
        //
        // The body runs as a program, not as a command line this tier can judge: a shell script
        // reaches `Get-Content`, `Set-Location`, a `for` loop, whatever the project's own scripts
        // use, and the same body already runs unexamined through `pwsh script.ps1`. So the body is
        // validated with the same vetoes a top-level line gets (blocked patterns, credentials,
        // protected subtrees, the boundary, FORBIDDEN commands, the runtime vetoes, the
        // network/destructive tiers) but its **tier spelling** verdict is skipped — that verdict is
        // what refused `powershell -Command "Get-Content x"` while the identical body ran through
        // `-File` (2026-11-14 run).
        inlineScript(tokens.subList(index, tokens.size))?.let { inner ->
            if (buildOnly && !devToolAllowed(baseCommand)) {
                return "'$baseCommand' is not allowed in the build-only profile " +
                    "(inline-script hosts are not build tools)"
            }
            validateSegments(inner, depth + 1, inlineBody = true)?.let { violation ->
                return "inline script via '$baseCommand' rejected — $violation"
            }
            return null
        }

        // Absolute vetoes that no flag, allow-list entry or PATH lookup can lift.
        if (baseCommand in FORBIDDEN_COMMANDS) {
            return forbiddenCommandViolation(baseCommand)
        }
        // A task must not destroy the runtime that executes it. `b4.run` already refuses the
        // CLI's own lifecycle commands; `coding.shell` was the remaining way in — a live run
        // ended itself with `taskkill /PID <backend> /F /T` (2026-10-29 Gate, F12).
        processKillViolation(segment, tokens.subList(index, tokens.size))?.let { return it }
        // …and it must not rebuild that runtime either (isolation plan §D8).
        bootstrapViolation(segment, tokens, index)?.let { return it }
        // …and it must not drive the product's own CLI around the agent's browser-channel gate.
        productCliChannelViolation(tokens, index)?.let { return it }
        // Explicit deny — absolute veto
        if (baseCommand in explicitDeny) return "'$baseCommand' $VETO_EXPLICIT_DENY"
        for (pattern in denyPatterns) {
            if (pattern.containsMatchIn(segment)) return "$VETO_DENY_PATTERN${pattern.pattern}"
        }
        if (baseCommand in explicitAllow) return null
        for (pattern in allowPatterns) {
            if (pattern.containsMatchIn(segment)) return null
        }

        // cmd.exe flow control. `if` is parsed as a CONDITION PREFIX: the payload behind it is
        // re-validated by the same tier and boundary rules a top-level command gets, so supporting
        // the shape does not create a first-token blind spot. Only the shallow forms are parsed
        // (one command, optionally in parentheses with one `else`) — anything deeper needs a cmd
        // grammar, and a half-parser that validates the wrong token is worse than handing the line
        // to the platform shell, which is what [validateCommand] does with these markers.
        // `for` is not parsed: its body is a loop over a command substitution, which the string
        // layer cannot judge.
        if (isWindowsHost()) {
            if (baseCommand == "if") {
                return conditionalViolation(tokens.subList(index, tokens.size), depth)
            }
            if (baseCommand in CMD_CONTROL_KEYWORDS) {
                return UNPARSED_PREFIX +
                    "'$baseCommand' is cmd.exe flow control coding.shell does not parse"
            }
        }
        // `set` (cmd built-in): allowed without arguments or with NAME=value
        // assignments only — `set /p`, `set /a` and other forms are not.
        if (isWindowsHost() && baseCommand == "set") {
            val setArgs = tokens.drop(index + 1)
            val assignmentsOnly = setArgs.isNotEmpty() &&
                setArgs.all { ENV_ASSIGNMENT.matches(it.trim('"')) }
            if (setArgs.isEmpty() || assignmentsOnly) return null
            return "'set' is only allowed with no arguments or with NAME=value assignments " +
                "(e.g. `set PYTHONIOENCODING=utf-8`)"
        }

        // `mkdir`/`md`: creating a directory inside the workspace is ordinary work (the file
        // tools offer `coding.mkdir` for it), and the path boundary below still applies to
        // the argument. Guarded before the category checks because the Windows builtin has no
        // PATH entry and would otherwise fall through to the generic refusal.
        if (baseCommand in CREATE_DIR_COMMANDS) return null

        // Category checks use the normalized name, so platform launcher
        // suffixes resolve to their tool: `mvnw.cmd` → `mvnw`, `python3.exe` →
        // `python3`. Without this, Windows builds were rejected while the same
        // command passed on Linux (plan P0.4 / eval K4).
        if (baseCommand in SAFE_COMMANDS) return null
        if (devToolAllowed(baseCommand)) return null
        if (networkAllowed() && baseCommand in NETWORK_COMMANDS) return null
        if (allowDestructive && baseCommand in DESTRUCTIVE_COMMANDS) return null

        // Network and destructive tools are VETOES, not fall-throughs: the PATH
        // fallback below must not resurrect a tool whose category was disabled.
        // Without this, `curl` (installed on almost every host) was allowed even
        // with network access off, which made the whole network tier cosmetic.
        if (baseCommand in NETWORK_COMMANDS) {
            return "'$baseCommand' $VETO_NETWORK_DISABLED"
        }
        if (baseCommand in DESTRUCTIVE_COMMANDS) {
            return "'$baseCommand' $VETO_DESTRUCTIVE_DISABLED"
        }

        // Explicit path form (e.g. /usr/bin/git, ./script.sh, C:\repo\mvnw.cmd):
        // historically allowed with dev tools; an absolute path the operator
        // spelled out is not the injection vector — the *unexpected* token is.
        // Under the build-only profile this fallback is closed, otherwise
        // `./anything.sh` would bypass BUILD_COMMANDS.
        if (isPathLike(rawToken) && allowDevTools && !buildOnly) return null

        // PATH fallback — command not in any set but found on PATH
        if (allowDevTools && !buildOnly && isCommandOnPath(baseCommand)) return null

        // `agent run --unrestricted`: the tier is the shell's *spelling* rule, not a rail this flag
        // keeps. A program outside SAFE/DEV that is not an executable on PATH — a PowerShell cmdlet
        // such as `Get-Content`, or `wmic` — is handed to the platform shell like any other: the
        // promise is that the task runs with the caller's own OS permissions, and the same body
        // already runs unexamined through `powershell -File`. Keeping it refused also contradicted
        // the model-facing prompt, which says inline scripts run as written (2026-11-14 run).
        //
        // Nothing is skipped by this: every veto above (blocked patterns, explicit deny, deny
        // patterns, credential/protected paths, FORBIDDEN commands, the runtime vetoes) already ran,
        // and [validateSimpleCommand] still applies the workspace boundary afterwards. The
        // build-only profile is exempt — that shell belongs to `coding.mvnBuild`/`verify`, not to
        // the model, so unrestricted must not widen it.
        if (unrestricted && !buildOnly) return null

        // An inline-script body ([inlineBody]) gets the same treatment without the flag: the tier
        // is the shell's spelling rule for the *command line*, and a script is not one. The body
        // is what the project's own `.ps1`/`.sh` files contain anyway, and the only extra thing it
        // can reach here is a program this shell would run from a script file. Every veto above
        // still applied — the network and destructive tiers included — so the capability decision
        // is unchanged; what disappears is "a PowerShell cmdlet is not a PATH executable".
        if (inlineBody && !buildOnly) return null

        return "command '$baseCommand' is not allowed (safe=${baseCommand in SAFE_COMMANDS}, " +
            "dev=${devToolAllowed(baseCommand)}, " +
            "network=${baseCommand in NETWORK_COMMANDS && networkAllowed()}, " +
            "destructive=${baseCommand in DESTRUCTIVE_COMMANDS && allowDestructive})"
    }

    // ------------------------------------------------------------------
    // cmd.exe conditionals (`if ...`)
    // ------------------------------------------------------------------

    /**
     * Validate a cmd.exe conditional as a **condition prefix** plus its payload.
     *
     * The tier model answers "is the first token an allowed program?", which has no answer for a
     * control-flow keyword: whitelisting `if` as a *program* would let its payload through
     * unchecked (`if exist x (del …)` is the classic hole). Parsing it as a prefix keeps the model
     * intact — the condition's own paths were already checked by the caller's argument and
     * protected-path guards (they run over every token), and each payload command is re-validated
     * by the same tier and boundary rules a top-level command gets.
     *
     * Supported shapes, one command per group:
     *
     * ```
     * if [not] exist <path> <cmd>
     * if [/i] [not] defined <var> <cmd>
     * if [not] errorlevel <n> <cmd>
     * if [/i] [not] <lhs>==<rhs> <cmd>
     * if <condition> (<cmd>)
     * if <condition> (<cmd>) else (<cmd>)
     * ```
     *
     * Everything else — nested blocks, `else if`, `&`/`|` inside a block, `goto`/`call` payloads —
     * is an [UNPARSED_PREFIX] marker: those are exactly the shapes that would need a cmd grammar,
     * and guessing at them would validate the wrong token while looking successful. [validateCommand]
     * hands such a line to the platform shell instead.
     *
     * @return null when the statement is supported and every payload passed, else a violation
     */
    private fun conditionalViolation(tokens: List<String>, depth: Int): String? {
        if (depth > MAX_INLINE_SCRIPT_DEPTH) {
            return UNPARSED_PREFIX + "nested conditionals exceed $MAX_INLINE_SCRIPT_DEPTH levels"
        }

        var i = 1 // skip `if`
        if (tokens.getOrNull(i)?.equals("/i", ignoreCase = true) == true) i++
        if (tokens.getOrNull(i)?.equals("not", ignoreCase = true) == true) i++

        val keyword = tokens.getOrNull(i)?.lowercase()
        when (keyword) {
            "exist", "defined", "errorlevel" -> {
                val operand = tokens.getOrNull(i + 1)
                    ?: return UNPARSED_PREFIX + "'if $keyword' is missing its operand"
                if (keyword == "errorlevel" && operand.any { !it.isDigit() }) {
                    return UNPARSED_PREFIX + "'if errorlevel' expects a number, not '$operand'"
                }
                i += 2
            }
            else -> {
                val expr = keyword ?: return UNPARSED_PREFIX + "'if' is missing its condition"
                // `<a>==<b>` is the remaining supported condition form.
                if (!expr.contains("==")) {
                    return UNPARSED_PREFIX + "unsupported 'if' condition '$expr' — supported: exist, " +
                        "defined, errorlevel and <a>==<b>"
                }
                i += 1
            }
        }

        val body = tokens.subList(i, tokens.size)
        if (body.isEmpty()) {
            return UNPARSED_PREFIX + "'if' needs a command after its condition"
        }
        val groups = splitConditionalBody(body) ?: return UNPARSED_PREFIX +
            "unsupported 'if' body — one command, optionally `<cond> (<cmd>)` with one " +
            "`else (<cmd>)`; nested blocks, 'else if' and '&'/'|' inside a block are not parsed"

        for (group in groups) {
            val command = renderCommand(group)
            val base = extractBaseCommand(command)
            // A nested conditional re-enters the first-token blind spot one level down, and a label
            // jump leaves the linear check entirely (`goto` lands on a line this validator never
            // saw), so both are refused rather than validated half-way.
            if (base in CMD_CONTROL_KEYWORDS || base == "goto" || base == "call") {
                return UNPARSED_PREFIX + "'if' body starts with '$base' — control-flow and label-jump " +
                    "payloads are not parsed; put the block in a script file run by path"
            }
            validateSimpleCommand(command, depth + 1)?.let { return it }
        }
        return null
    }

    /**
     * The commands an `if` body may run, or null when the body is not one of the supported shapes.
     *
     * Parentheses are separated from their neighbours first (`(echo x)` tokenizes as `(echo` and
     * `x)`), and a token with a parenthesis in the middle — a path such as `a(b).txt` — makes the
     * body unsupported rather than guessed at.
     */
    private fun splitConditionalBody(body: List<String>): List<List<String>>? {
        val expanded = expandParentheses(body) ?: return null
        if (expanded.none { it == "(" || it == ")" }) {
            // Bare form: exactly one command. A bare `else` has no block to attach to.
            if (expanded.any { it.equals("else", ignoreCase = true) }) return null
            return listOf(expanded)
        }
        if (expanded.first() != "(") return null
        val firstEnd = matchingParenToken(expanded, 0) ?: return null
        val first = expanded.subList(1, firstEnd)
        if (first.isEmpty()) return null
        val rest = expanded.subList(firstEnd + 1, expanded.size)
        if (rest.isEmpty()) return listOf(first)
        if (!rest[0].equals("else", ignoreCase = true)) return null
        // `else if …` has no parenthesis here; a trailing `else (<cmd>)` has one.
        if (rest.size < 4 || rest[1] != "(") return null
        val secondEnd = matchingParenToken(rest, 1) ?: return null
        if (secondEnd != rest.size - 1) return null
        val second = rest.subList(2, secondEnd)
        if (second.isEmpty()) return null
        return listOf(first, second)
    }

    /**
     * Split leading `(` and trailing `)` off each token so `(echo x)` and `( echo x )` parse the
     * same. Returns null when a parenthesis sits in the middle of a token — that is a path or an
     * expression this parser refuses to guess about.
     */
    private fun expandParentheses(tokens: List<String>): List<String>? {
        val out = mutableListOf<String>()
        for (token in tokens) {
            var value = token
            while (value.startsWith("(")) {
                out += "("
                value = value.substring(1)
            }
            val closers = value.takeLastWhile { it == ')' }.length
            if (closers > 0) value = value.dropLast(closers)
            if (value.contains('(') || value.contains(')')) return null
            if (value.isNotEmpty()) out += value
            repeat(closers) { out += ")" }
        }
        return out
    }

    /** Index of the `)` matching the `(` at [openIndex], or null when the group is unbalanced. */
    private fun matchingParenToken(tokens: List<String>, openIndex: Int): Int? {
        if (tokens.getOrNull(openIndex) != "(") return null
        var depth = 0
        for (index in openIndex until tokens.size) {
            when (tokens[index]) {
                "(" -> depth++
                ")" -> {
                    depth--
                    if (depth == 0) return index
                }
            }
        }
        return null
    }

    /**
     * Rebuild a command line from already-tokenized words so it can go through [validateSimpleCommand].
     *
     * A word that held whitespace (a quoted argument) is quoted again — otherwise
     * `echo "a b"` would replay as three words and a path guard could judge the wrong token.
     */
    private fun renderCommand(tokens: List<String>): String =
        tokens.joinToString(" ") { token ->
            if (token.any { it.isWhitespace() }) "\"$token\"" else token
        }

    /**
     * Split a command line into the simple commands it executes, in order.
     *
     * Handles `&&`, `||`, `;`, `|`, `&`, newlines and command substitution
     * (`$(...)` and backticks, whose bodies are emitted as their own segments).
     * Quoting is respected, so `grep "a|b" file` stays one segment.
     */
    internal fun splitSimpleCommands(command: String): List<String> {
        val segments = mutableListOf<String>()
        val current = StringBuilder()
        var quote: Char? = null
        var i = 0

        fun flush() {
            val text = current.toString().trim()
            if (text.isNotEmpty()) segments += text
            current.setLength(0)
        }

        while (i < command.length) {
            val c = command[i]
            if (quote != null) {
                if (c == quote) quote = null
                current.append(c)
                i++
                continue
            }
            when {
                c == '\'' || c == '"' -> {
                    quote = c
                    current.append(c)
                    i++
                }
                // Arithmetic expansion is not a command: keep it as text.
                c == '$' && command.startsWith("$((", i) -> {
                    val end = command.indexOf("))", i)
                    val stop = if (end < 0) command.length else end + 2
                    current.append(command, i, stop)
                    i = stop
                }
                // Command substitution — the body is a command of its own.
                c == '$' && i + 1 < command.length && command[i + 1] == '(' -> {
                    val end = matchingParen(command, i + 1)
                    val inner = if (end < 0) command.substring(i + 2) else command.substring(i + 2, end)
                    segments += splitSimpleCommands(inner)
                    current.append(' ')
                    i = if (end < 0) command.length else end + 1
                }
                c == '`' -> {
                    val end = command.indexOf('`', i + 1)
                    val inner = if (end < 0) command.substring(i + 1) else command.substring(i + 1, end)
                    segments += splitSimpleCommands(inner)
                    current.append(' ')
                    i = if (end < 0) command.length else end + 1
                }
                c == '\n' || c == '\r' -> {
                    flush()
                    i++
                }
                c == '&' && i + 1 < command.length && command[i + 1] == '&' -> {
                    flush(); i += 2
                }
                c == '|' && i + 1 < command.length && command[i + 1] == '|' -> {
                    flush(); i += 2
                }
                c == '|' && i + 1 < command.length && command[i + 1] == '&' -> {
                    flush(); i += 2
                }
                // `2>&1`, `1>&2`, `>&1`: the ampersand belongs to a redirection, not to
                // command chaining. Splitting on it turned the descriptor into a command —
                // `python x.py > out.txt 2>&1` was refused with "command '1' is not
                // allowed" (observed 2026-10-28 rerun, 9 times in one run).
                c == '&' && isRedirectionAmpersand(command, i, current) -> {
                    current.append(c)
                    i++
                }
                c == '|' || c == ';' || c == '&' -> {
                    flush(); i++
                }
                else -> {
                    current.append(c)
                    i++
                }
            }
        }
        flush()
        return segments.filter { it.isNotBlank() }
    }

    /**
     * True when the `&` at [index] continues a descriptor redirection (`2>&1`, `>&2`).
     *
     * The splitter treats `&` as command chaining, so `python x.py > out.txt 2>&1` used to
     * become the segments `python x.py > out.txt 2>` and `1` — and `1` is not an allowed
     * command (observed 2026-10-28 rerun: 9 such refusals). A redirection `&` follows a
     * `>`/`<` (optionally with a descriptor digit) and is followed by a descriptor digit
     * or `-`.
     */
    private fun isRedirectionAmpersand(command: String, index: Int, pending: StringBuilder): Boolean {
        val next = command.getOrNull(index + 1) ?: return false
        if (!next.isDigit() && next != '-') return false
        val text = pending.toString().trimEnd()
        if (!text.endsWith(">") && !text.endsWith("<")) return false
        val before = text.dropLast(1)
        // `2>&1` (digit descriptor) or `>&1` (no descriptor); `a > b` has no `&` here anyway.
        return before.isEmpty() || before.last().isDigit() || before.last().isWhitespace()
    }

    /** Index of the `)` matching the `(` at [openIndex], honoring nesting and quotes. */    private fun matchingParen(text: String, openIndex: Int): Int {
        var depth = 0
        var quote: Char? = null
        var i = openIndex
        while (i < text.length) {
            val c = text[i]
            if (quote != null) {
                if (c == quote) quote = null
            } else {
                when (c) {
                    '\'', '"' -> quote = c
                    '(' -> depth++
                    ')' -> {
                        depth--
                        if (depth == 0) return i
                    }
                }
            }
            i++
        }
        return -1
    }

    /**
     * Tokenize one simple command, respecting single/double quotes.
     * Quotes are stripped; the contents become a single token.
     */
    internal fun tokenize(command: String): List<String> {
        val tokens = mutableListOf<String>()
        val current = StringBuilder()
        var quote: Char? = null
        for (c in command) {
            when {
                quote != null && c == quote -> quote = null
                quote != null -> current.append(c)
                c == '\'' || c == '"' -> quote = c
                c.isWhitespace() -> {
                    if (current.isNotEmpty()) {
                        tokens += current.toString()
                        current.setLength(0)
                    }
                }
                else -> current.append(c)
            }
        }
        if (current.isNotEmpty()) tokens += current.toString()
        return tokens
    }

    /**
     * Inner script of an inline shell invocation, or null when [tokens] is not
     * one. `sh|bash|zsh|dash -c <script>`, `pwsh|powershell -c|-Command <script>`,
     * `cmd /c|/k <script>`.
     */
    internal fun inlineScript(tokens: List<String>): String? {
        if (tokens.isEmpty()) return null
        val base = normalizeCommandName(tokens[0])
        val flags = when (base) {
            "sh", "bash", "zsh", "dash" -> setOf("-c")
            "pwsh", "powershell" -> setOf("-c", "-command", "/c", "/command")
            "cmd" -> setOf("/c", "/k")
            else -> return null
        }
        val flagIndex = tokens.indexOfFirst { it.lowercase() in flags }
        if (flagIndex < 0 || flagIndex + 1 >= tokens.size) return null
        return tokens.subList(flagIndex + 1, tokens.size).joinToString(" ")
    }

    /**
     * Normalized base-command name used for allow-list membership:
     * basename, lowercase, without a Windows launcher / script suffix
     * (`mvnw.cmd` → `mvnw`, `python3.exe` → `python3`, `/usr/bin/git` → `git`),
     * with a version-pinned interpreter folded onto its family
     * (`python3.12` → `python3`, `python2.7` → `python`, `pip3.13` → `pip3`).
     */
    internal fun normalizeCommandName(token: String): String {
        var name = token.trim().trim('\'', '"', '\\')
        if (name.isEmpty()) return ""
        name = name.substringAfterLast('/').substringAfterLast('\\').lowercase()
        for (suffix in EXECUTABLE_SUFFIXES) {
            if (name.endsWith(suffix) && name.length > suffix.length) {
                name = name.removeSuffix(suffix)
                break
            }
        }
        return canonicalInterpreterName(name)
    }

    /**
     * Fold a version-pinned interpreter onto the spelling the tiers know:
     * `python3.12` → `python3`, `python2.7` → `python`, `pip3.13` → `pip3`.
     *
     * The same dev tool must not be judged differently because of how it is
     * spelled: keeping the pin distinct made the verdict depend on whether the
     * *host* happens to expose that exact version on PATH. On the Ubuntu 26.04
     * nightly runner (which installs Python 3.14 and no `python3.12`),
     * `python3.12.exe --version` was refused while `python3 --version` ran —
     * a verdict about the runner image, not about the command (2026-11-17
     * nightly, `CodingAgentShellTest.normalizationStripsOnlyLauncherSuffixes`).
     *
     * The pin is dropped only when the unpinned spelling is a known tier
     * command, so an unknown `python3.12`-lookalike keeps its own name in the
     * refusal message instead of borrowing `python`'s.
     *
     * This decides **permission, not availability**: a folded name is allowed
     * even when that exact binary is not installed (the old PATH lookup was what
     * made the verdict host-dependent), so a missing interpreter surfaces as the
     * process's own "command not found" instead of a permission refusal.
     */
    private fun canonicalInterpreterName(name: String): String {
        val match = VERSION_PINNED_INTERPRETER.matchEntire(name) ?: return name
        val family = match.groupValues[1]
        val major = family + match.groupValues[2]
        return when {
            major in SAFE_COMMANDS || major in DEV_COMMANDS || major in BUILD_COMMANDS -> major
            family in SAFE_COMMANDS || family in DEV_COMMANDS || family in BUILD_COMMANDS -> family
            else -> name
        }
    }

    /** True when the raw token is spelled as a path rather than a bare name. */
    private fun isPathLike(token: String): Boolean {
        val t = token.trim().trim('\'', '"')
        return t.startsWith("/") || t.startsWith("./") || t.startsWith("../") ||
            t.startsWith(".\\") || t.startsWith("..\\") || t.isAbsolutePath() ||
            t.contains('/') || t.contains('\\')
    }

    private fun String.isAbsolutePath(): Boolean =
        length >= 3 && this[1] == ':' && (this[2] == '\\' || this[2] == '/')

    private fun extractBaseCommand(command: String): String {
        val segments = splitSimpleCommands(command)
        val first = segments.firstOrNull() ?: return ""
        val tokens = tokenize(first)
        var index = 0
        while (index < tokens.size && ENV_ASSIGNMENT.matches(tokens[index])) index++
        if (index >= tokens.size) return ""
        return normalizeCommandName(tokens[index])
    }

    private fun isCommandOnPath(command: String): Boolean {
        return try {
            val isWindows = System.getProperty("os.name").lowercase().contains("win")
            val checkCmd = if (isWindows) "where $command" else "which $command"
            val pb = if (isWindows) ProcessBuilder("cmd.exe", "/c", checkCmd)
            else ProcessBuilder("sh", "-c", checkCmd)
            pb.redirectErrorStream(true)
            val process = pb.start()
            process.waitFor(5, TimeUnit.SECONDS) && process.exitValue() == 0
        } catch (_: Exception) {
            false
        }
    }

    // ------------------------------------------------------------------
    // Command execution
    // ------------------------------------------------------------------

    /** The workspace as a real path when it exists, so sandbox grants and spool paths agree. */
    private fun resolvedWorkspace(): Path =
        runCatching { baseDir.toRealPath() }.getOrElse { baseDir.toAbsolutePath() }

    /**
     * Build the launch spec of one command: platform shell, whitelisted environment, sandbox seam.
     *
     * Both the blocking and the background path come through here, so a background session runs
     * under exactly the sandbox, environment and boundary the synchronous one does.
     */
    private fun buildProcessSpec(
        command: String,
        workDir: File,
        extraEnv: Map<String, String>,
    ): ProcessSpec {
        val commandLine = if (isWindowsHost()) {
            listOf("cmd.exe", "/c", command)
        } else {
            listOf("sh", "-c", command)
        }

        // C1/C2: both execution paths share one environment construction and one sandbox seam.
        // Explicitly declared variables (per-command env + session env) survive the whitelist;
        // nothing else from the backend process does, so long-lived credentials are not inherited.
        val environment = SandboxEnvironment.build(System.getenv(), sessionEnv + extraEnv)
        return (sandbox ?: ExecutionSandboxes.current()).prepare(
            ProcessSpec(commandLine, workDir.toPath(), environment),
            resolvedWorkspace(),
            networkAllowed(),
            additionalDirs.map { it.toAbsolutePath().normalize() } +
                // Coalesced to the day directories: one label/ACE per day, not one per task, and
                // the grant covers a task that starts after this one (string layer stays exact).
                TaskWorkspaces.sandboxRoots(taskWorkspaceRoots),
        )
    }

    private suspend fun runCommand(
        sessionId: String,
        command: String,
        timeoutSeconds: Long,
        workDir: File,
        extraEnv: Map<String, String>,
    ): ShellResult {
        val startTime = System.currentTimeMillis()

        val spec = buildProcessSpec(command, workDir, extraEnv)
        val process = ProcessLauncher.start(spec, redirectErrorStream = false)

        // Decode the raw bytes ourselves: the stream's default charset is the JVM
        // default (UTF-8), which turns cmd.exe's code-page output into U+FFFD.
        val stdoutFuture = CompletableFuture.supplyAsync {
            process.inputStream.use { decodeProcessOutput(it.readBytes()) }
        }
        val stderrFuture = CompletableFuture.supplyAsync {
            process.errorStream.use { decodeProcessOutput(it.readBytes()) }
        }

        // `waitFor` is a plain blocking call: a cancelled coroutine (resolve timeout, CLI interrupt,
        // operator cancel) would leave the child — and its children — running. runInterruptible
        // turns the cancellation into a thread interrupt, and the tree is killed on the way out
        // (FR-9/D3). "Cancelled" stays distinguishable from "failed": the CancellationException is
        // rethrown, never wrapped into a ShellResult.
        val completed = try {
            runInterruptible(Dispatchers.IO) { process.waitFor(timeoutSeconds, TimeUnit.SECONDS) }
        } catch (e: CancellationException) {
            ProcessTrees.kill(process, 2_000)
            throw e
        }
        val durationMs = System.currentTimeMillis() - startTime

        if (!completed) {
            // The command itself timed out; its children are part of the command.
            ProcessTrees.kill(process, 2_000)
            val stdout = stdoutFuture.getNow("")
            val stderr = stderrFuture.getNow("")
            return ShellResult(
                sessionId = sessionId,
                command = command,
                exitCode = -1,
                stdout = truncateOutput(stdout, command),
                stderr = truncateOutput(stderr, command),
                durationMs = durationMs,
                timedOut = true,
            )
        }

        val stdout = awaitCapturedOutput(stdoutFuture, "stdout", command)
        val stderr = awaitCapturedOutput(stderrFuture, "stderr", command)
        val exitCode = process.exitValue()
        val out = truncateOutput(stdout.text, command)
        var err = truncateOutput(stderr.text, command)
        val openStreams = buildList {
            if (stdout.incomplete) add("stdout")
            if (stderr.incomplete) add("stderr")
        }
        if (openStreams.isNotEmpty()) {
            // The command itself exited, so the verdict stands; only the capture is partial.
            // Name the cause instead of reporting an empty stream as an empty answer. The note
            // leads because truncateOutput keeps the head of non-diagnostic output.
            err = truncateOutput(
                "[browser4] ${openStreams.joinToString("/")} stayed open after the command " +
                    "exited — a detached child process still holds the pipe; captured output " +
                    "may be incomplete.\n" + err,
                command,
            )
        }

        // Plan P3-3: an OS-level denial becomes a structured refusal for the model; the raw bytes
        // were logged by the translator, so they stay available for the audit trail.
        val denial = if (exitCode != 0) {
            SandboxDenials.envelope("coding.shell", command, err + "\n" + out, effectiveSandboxId())
        } else {
            null
        }

        return ShellResult(
            sessionId = sessionId,
            command = command,
            exitCode = exitCode,
            stdout = out,
            stderr = denial ?: err,
            durationMs = durationMs,
        )
    }

    // ------------------------------------------------------------------
    // Background execution
    // ------------------------------------------------------------------

    /**
     * Start [command] and return its session handle without waiting for output (spec FR-2).
     *
     * Every guard of the synchronous path has already run in [execute]; this method only launches,
     * so `background=true` cannot become a way around the tier list, the path guards or the sandbox.
     * The handle carries the session id, the pid and the workspace-relative log path, which is what
     * the model polls with `coding.shellOutput` / `coding.shellStatus`.
     *
     * Nothing is left behind when the start does not happen: the admission check runs before the
     * sandbox is prepared, and a failed launch or a lost admission race deletes the spool again.
     */
    private fun startBackground(
        command: String,
        timeoutSeconds: Long,
        workDir: File,
        extraEnv: Map<String, String>,
    ): String {
        sessions.admissionError()?.let { return it }

        // The sandbox seam may refuse (or throw) here — before any spool or process exists.
        val spec = buildProcessSpec(command, workDir, extraEnv)

        val sessionId = "devshell-${sessionCounter.incrementAndGet()}"
        val session = ShellSession(sessionId, command, workDir.toPath(), background = true)
        val spool = try {
            ShellSpool(resolvedWorkspace(), sessionId, backgroundSettings.logCapBytes).open()
        } catch (e: IOException) {
            return "Error: cannot create the output spool for '$command' — ${e.message ?: ""}"
        }
        session.attachSpool(spool)
        session.deadlineAt = System.currentTimeMillis() + TimeUnit.SECONDS.toMillis(timeoutSeconds)

        val process = try {
            ProcessLauncher.start(spec, redirectErrorStream = false)
        } catch (e: Exception) {
            spool.delete()
            logger.warn("cannot start background command '{}': {}", command, e.message)
            return "Error: cannot start '$command' in the background — " +
                "${e.message ?: e.javaClass.simpleName}. Nothing was started."
        }
        session.process = process
        session.pid = runCatching { process.pid() }.getOrNull()

        sessions.register(session)?.let { refusal ->
            // Another start took the last slot between the admission check and now.
            ProcessTrees.kill(process)
            spool.delete()
            return refusal
        }

        val pumps = listOf(
            spool.startPump("stdout", process.inputStream, spool.stdoutFile),
            spool.startPump("stderr", process.errorStream, spool.stderrFile),
        )
        session.pumps = pumps
        spool.writeMeta(session)
        watchBackgroundSession(session, process, spool, pumps, timeoutSeconds)
        logger.info(
            "coding.shell background session {} started (pid={}, timeout={}s): {}",
            sessionId, session.pid, timeoutSeconds, SafeText.take(command, 200),
        )
        return "[session: $sessionId] state=RUNNING pid=${session.pid ?: "-"} " +
            "timeout=${timeoutSeconds}s log=${relativeLogPath(spool)}"
    }

    /**
     * Watch one background process: wait for exit or for the hard timeout, then finalise the session.
     *
     * The timeout is enforced here (a daemon thread per session) rather than by a scheduler, so a
     * session can never outlive the backend process that owns it, and no timer leaks on shutdown.
     */
    private fun watchBackgroundSession(
        session: ShellSession,
        process: Process,
        spool: ShellSpool,
        pumps: List<Thread>,
        timeoutSeconds: Long,
    ) {
        val watcher = Thread({
            val exited = runCatching { process.waitFor(timeoutSeconds, TimeUnit.SECONDS) }.getOrDefault(false)
            if (!exited) {
                ProcessTrees.kill(process, 2_000)
                spool.awaitPumps(pumps, 2_000)
                finishBackground(
                    session, spool, ShellSessionState.TIMED_OUT, -1,
                    "the background session hit its ${timeoutSeconds}s timeout; the process tree was " +
                        "killed and the output ends here",
                )
                return@Thread
            }
            spool.awaitPumps(pumps, TimeUnit.SECONDS.toMillis(OUTPUT_CLOSE_GRACE_SECONDS))
            val exitCode = runCatching { process.exitValue() }.getOrDefault(-1)
            val state = if (exitCode == 0) ShellSessionState.COMPLETED else ShellSessionState.FAILED
            finishBackground(session, spool, state, exitCode, null)
        }, "shell-watch-${session.id}")
        watcher.isDaemon = true
        watcher.start()
    }

    /** Record the terminal state of a background session and persist the metadata sidecar. */
    private fun finishBackground(
        session: ShellSession,
        spool: ShellSpool,
        state: ShellSessionState,
        exitCode: Int,
        note: String?,
    ) {
        // A kill may have won the race; its verdict and note must stand.
        if (session.isTerminal) return
        updateSpoolCounters(session)
        if (note != null) session.tailNote = note
        if (!session.finish(state, exitCode)) return
        spool.writeMeta(session)
        logger.info(
            "coding.shell background session {} finished: state={}, exitCode={}, stdout={}B, dropped={}B",
            session.id, state, exitCode, session.stdoutBytes, session.droppedBytes,
        )
    }

    /** The spool's stdout file relative to the workspace, for the start line. */
    private fun relativeLogPath(spool: ShellSpool): String {
        val workspace = resolvedWorkspace()
        return runCatching { workspace.relativize(spool.stdoutFile).toString().replace('\\', '/') }
            .getOrDefault(spool.stdoutFile.toString())
    }

    /** One captured stream: its text plus whether the pipe reached EOF. */
    private data class CapturedStream(val text: String, val incomplete: Boolean)

    /**
     * Collect one captured stream after the process has exited.
     *
     * An unbounded [CompletableFuture.get] blocks until the pipe reports EOF, and EOF only
     * arrives when *every* writer closes it. A detached grandchild that inherited the pipe keeps
     * the write end open after the command itself exits — a `browser4-cli` that auto-started a
     * backend server, an AOT-training JVM, or any `start`ed helper. A live run hung on exactly
     * that: `browser4-cli eval ... > out.json 2>&1` finished (the redirect file was complete),
     * yet the shell never returned because the spawned server still held its inherited pipe.
     *
     * The process has already exited here, so a short grace period covers normal flushing; past
     * it the capture is marked [CapturedStream.incomplete] instead of blocking the agent forever.
     */
    private fun awaitCapturedOutput(
        future: CompletableFuture<String>,
        stream: String,
        command: String,
    ): CapturedStream {
        return try {
            CapturedStream(future.get(OUTPUT_CLOSE_GRACE_SECONDS, TimeUnit.SECONDS), false)
        } catch (e: TimeoutException) {
            // cancel() cannot interrupt a reader blocked on a native pipe read; the capture
            // thread is a common-pool daemon and will finish when the holder finally exits.
            future.cancel(true)
            logger.warn(
                "coding.shell {} stayed open after '{}' exited — a detached child process " +
                    "still holds the pipe; captured output may be incomplete",
                stream,
                command,
            )
            CapturedStream(future.getNow(""), true)
        }
    }

    private fun isDiagnosticOutputCommand(command: String): Boolean {
        for (segment in splitSimpleCommands(command)) {
            val tokens = tokenize(segment)
            var index = 0
            while (index < tokens.size && ENV_ASSIGNMENT.matches(tokens[index])) index++
            if (index >= tokens.size) continue
            if (DIAGNOSTIC_COMMAND.containsMatchIn(tokens[index])) return true
        }
        return false
    }

    /**
     * Bound the captured output.
     *
     * Cut on code-point boundaries ([SafeText]): a plain `take`/`takeLast` can
     * split a surrogate pair, and the resulting lone surrogate is not encodable
     * as UTF-8 — it used to poison every later prompt/trace write of the run.
     */
    internal fun truncateOutput(output: String, command: String): String {
        if (output.length <= MAX_OUTPUT_CHARS) return output
        // Compilers, tests and linters put the verdict — and the errors that
        // matter — at the END of the output. Head-only truncation kept the
        // banner and dropped the diagnostics (plan P1.5).
        if (isDiagnosticOutputCommand(command)) {
            val headLen = DIAGNOSTIC_HEAD_CHARS.coerceAtMost(MAX_OUTPUT_CHARS / 4)
            val tailLen = MAX_OUTPUT_CHARS - headLen
            return SafeText.take(output, headLen) +
                "\n... (output truncated: kept the first $headLen and the last $tailLen of ${output.length} chars) ...\n" +
                SafeText.takeLast(output, tailLen)
        }
        return SafeText.take(output, MAX_OUTPUT_CHARS) + "\n... (output truncated at $MAX_OUTPUT_CHARS chars) ..."
    }

    /**
     * One-line status header, then the captured output.
     *
     * This used to be a fixed five/six-line envelope — `Session:`, `Status:`,
     * `Exit Code:`, `Duration:` plus a `--- stdout ---` banner. A baseline of
     * five interactive coding sessions measured those lines at 12.7% of all
     * tool output, and the model re-read them on every call: the session id,
     * the outcome, the exit code and the duration fit on the header line, and
     * the body starts on the very next one.
     *
     * Stream markers survive only where they carry information: a single
     * stream prints straight after the header (the header says `stderr` when it
     * is the only stream), and two streams keep one `--- stderr ---` divider so
     * the model can still tell them apart.
     */
    private fun formatResult(result: ShellResult): String {
        val status = if (result.success) "SUCCESS" else "FAILED"
        val sep = " · "
        val stdout = result.stdout.trimEnd()
        val stderr = result.stderr.trimEnd()
        return buildString {
            append(if (result.success) "✓ " else "✗ ")
            append(result.sessionId).append(sep).append(status)
            append(sep).append("exit ").append(result.exitCode)
            append(sep).append(result.durationMs).append("ms")
            if (result.timedOut) append(sep).append("TIMED OUT")
            if (stdout.isBlank() && stderr.isNotBlank()) append(sep).append("stderr")
            when {
                stdout.isBlank() && stderr.isBlank() -> Unit
                stdout.isBlank() -> appendLine().append(stderr)
                stderr.isBlank() -> appendLine().append(stdout)
                else -> appendLine().append(stdout)
                    .appendLine().append("--- stderr ---")
                    .appendLine().append(stderr)
            }
        }.trimEnd()
    }

    // ------------------------------------------------------------------
    // Convenience methods
    // ------------------------------------------------------------------

    /**
     * Execute a git command in the workspace.
     */
    suspend fun git(args: String, timeoutSeconds: Long = 60): String =
        execute("git $args", timeoutSeconds)

    /**
     * Check if a command/program is available.
     */
    fun isAvailable(command: String): Boolean = isCommandOnPath(command)

    /**
     * List available development tools detected on PATH.
     *
     * Reports the tier this instance actually runs at, so `coding.toolsDetect` cannot advertise
     * interpreters to a build-only shell.
     */
    fun detectAvailableTools(): Set<String> {
        val tier = if (buildOnly) BUILD_COMMANDS else DEV_COMMANDS
        return tier.filter { isCommandOnPath(it) }.toSet()
    }

    /**
     * Detect the project type in the workspace by looking for build files.
     */
    fun detectProjectType(): String {
        val files = mutableListOf<String>()
        try {
            java.nio.file.Files.walk(canonicalBaseDir, 2).use { stream ->
                stream.filter { !java.nio.file.Files.isDirectory(it) }
                    .map { it.fileName.toString() }
                    .forEach { files.add(it) }
            }
        } catch (_: Exception) {}

        return buildString {
            if (files.any { it == "Cargo.toml" }) append("rust, ")
            if (files.any { it == "pom.xml" }) append("maven, ")
            if (files.any { it.endsWith(".gradle") || it.endsWith(".gradle.kts") }) append("gradle, ")
            if (files.any { it == "package.json" }) append("node, ")
            if (files.any { it == "pyproject.toml" || it == "setup.py" }) append("python, ")
            if (files.any { it == "go.mod" }) append("go, ")
            if (files.any { it.endsWith(".sln") || it.endsWith(".csproj") }) append("dotnet, ")
            if (files.any { it == "CMakeLists.txt" }) append("cmake, ")
            if (files.any { it == "Makefile" }) append("make, ")
            if (files.any { it == "Dockerfile" }) append("docker, ")
        }.removeSuffix(", ").ifEmpty { "unknown" }
    }
}

// ---------------------------------------------------------------------------
// v0.3 structured exceptions — the shell's typed answer to "where am I allowed
// to write?" Replaces the previous `null` / silent-fallback ambiguity so
// S1/S2 callers (CodingToolExecutor, ToolExecutionCoordinator) can emit a
// stable "[fail]" without string-matching.
// ---------------------------------------------------------------------------

/** The requested working directory is lexically outside the shell's allowed
 *  root (and [allowExternalAccess] is false). The message carries both paths
 *  so the caller can surface a actionable hint. */
class WorkspaceEscapeException(
    val requested: Path,
    val allowedRoot: Path,
) : IllegalArgumentException(
    "working directory ${requested.toAbsolutePath().normalize()} is outside the allowed workspace " +
    "${allowedRoot.toAbsolutePath().normalize()}; external access is disabled for this task"
)

/** The requested working directory does not exist, is not a directory, or
 *  could not be created. */
class WorkspaceDirMissingException(
    val path: Path,
    detail: String? = null,
) : IllegalArgumentException(
    buildString {
        append("working directory does not exist: ")
        append(path.toAbsolutePath().normalize())
        if (detail != null) append(" (").append(detail).append(')')
    }
)

/**
 * The requested working directory is inside a workspace-protected subtree
 * ([CodingAgentFileSystem.DEFAULT_PROTECTED_DIRS]).
 *
 * The message is a structured refusal so the caller can surface the same
 * `PERMISSION_DENIED | code=…` contract the rest of the policy uses.
 */
class WorkspaceProtectedPathException(
    val path: Path,
    val protectedDir: String,
) : IllegalArgumentException(
    PermissionAudit.format(
        tool = "coding.shell",
        code = PermissionAudit.CODE_PROTECTED_PATH,
        detail = "working directory ${path.toAbsolutePath().normalize()} is inside protected " +
            "directory '$protectedDir'",
        hint = "use the workspace root or a subdirectory outside '$protectedDir'",
    )
)



