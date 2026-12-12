package ai.platon.pulsar.agentic.tools.builtin

import ai.platon.pulsar.coding.AccessPreset
import ai.platon.pulsar.coding.AgentAccessPolicy
import ai.platon.pulsar.coding.CodingAgentShell
import ai.platon.pulsar.coding.PermissionAudit
import ai.platon.pulsar.agentic.model.TcEvaluate
import ai.platon.pulsar.agentic.model.TcException
import ai.platon.pulsar.agentic.model.ToolCall
import ai.platon.pulsar.agentic.model.ToolSpec
import ai.platon.pulsar.agentic.cli.CliBinaryResolver
import ai.platon.pulsar.agentic.cli.CliJobRegistry
import ai.platon.pulsar.agentic.cli.CliProcessManager
import ai.platon.pulsar.agentic.cli.CliResult
import ai.platon.pulsar.agentic.cli.CliRunRequest
import ai.platon.pulsar.agentic.common.SecretRedactor
import ai.platon.pulsar.agentic.context.ChannelRunToken
import ai.platon.pulsar.agentic.observability.CliMetrics
import ai.platon.pulsar.common.getLogger
import ai.platon.pulsar.common.serialize.json.pulsarObjectMapper
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import java.net.URI
import java.net.URLDecoder
import java.nio.charset.StandardCharsets
import java.nio.file.Path
import java.time.Instant
import kotlin.coroutines.coroutineContext
import kotlin.reflect.KClass

/**
 * Tool executor for invoking the browser4-cli from within an agent session.
 *
 * Domain: `b4`
 *
 * Allows an agent to invoke `browser4-cli` as a subprocess, enabling
 * composition of CLI commands within agent workflows. Results are captured
 * and returned as structured text.
 *
 * ## Supported Methods
 * - `run(args...)` — Execute browser4-cli with given arguments
 * - `selectChannel(command, reason)` — Choose the browser channel a browsing task drives
 * - `version()` — Get the CLI version
 * - `help(command?)` — Get CLI help
 *
 * ## Usage
 *
 * ```kotlin
 * // Executed via AgentToolManager when domain is "b4"
 * b4.run(args = "tab navigate --url https://example.com")
 * b4.run(args = "tab screenshot --selector '#main'")
 * ```
 */
class B4CliToolExecutor(
    private val backendBaseUrl: String? = null,
    private val cliProcessManager: CliProcessManager = CliProcessManager(CliBinaryResolver()),
    /** Yield window before a long command escalates to a background job. */
    private val jobYieldMs: Long = 30_000,
    /**
     * The access policy in force for the current task, used to decide whether `b4.run`
     * may reach outside the agent workspace (D4). A supplier because the policy is
     * per-task while this executor outlives tasks.
     */
    private val accessPolicy: () -> AgentAccessPolicy = { AgentAccessPolicy.serverDefault },
    /**
     * Per-task state of the browser channel-selection gate, or `null` while no task has it
     * armed (coding tasks, a task run with the switch off). A supplier for the same reason as
     * [accessPolicy].
     */
    private val channelState: () -> ChannelSelectionState? = { null },
    /**
     * Run-scoped gate lookup. When the tool call carries a `ChannelRunToken`, this returns
     * that run's state; otherwise [channelState] is the fallback (tests/direct calls).
     */
    private val channelStateForRun: ((String?) -> ChannelSelectionState?)? = null,
    /**
     * How long a collected `discover` listing may serve a later task, in ms.
     *
     * A parameter rather than the constant so a test can prove both reuse and expiry without
     * waiting half a minute. 0 disables reuse.
     */
    private val channelEnvironmentTtlMs: Long = CHANNEL_ENVIRONMENT_CACHE_TTL_MS,
) : AbstractToolExecutor() {

    private val logger = getLogger(this)
    private val jobScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val jobRegistry = CliJobRegistry(cliProcessManager, jobScope)

    /** A `discover` listing kept for a later task, and when it was collected. */
    private data class CachedChannelEnvironment(val text: String, val collectedAtMs: Long)

    /**
     * Cross-task cache of the `discover` listing, keyed by backend.
     *
     * The preflight runs before the first model request of every browsing task and costs
     * ~1.7 s; consecutive tasks on the same session would otherwise pay it each time. The
     * working directory is deliberately NOT part of the key: each task gets its own
     * workspace, so keying by it would make every task miss, while the listing itself does not
     * depend on it — the client-side sections are machine-global and the managed sessions come
     * from the backend. Only successful listings are cached (an `environment unavailable: …`
     * line is not), and a task that binds or releases a browser clears the cache.
     */
    private val channelEnvironmentCache = java.util.concurrent.ConcurrentHashMap<String, CachedChannelEnvironment>()

    companion object {
        /**
         * Subcommands that would spawn a nested agent, leading to unbounded
         * recursion (agent → cli → subprocess → backend → new agent → …).
         * Rejected before any subprocess is launched.
         */
        private val AGENT_SPAWN_PATTERN = Regex(
            """^\s*(agent\s+run|agent-run|act)\s""",
            RegexOption.IGNORE_CASE,
        )

        /**
         * What `b4.help(command)` accepts: one to three bare words of a command path
         * (`attach`, `htmlsnapshot get`) — nothing a shell could read as syntax.
         */
        private val B4_HELP_COMMAND = Regex("""^[\w-]+( [\w-]+){0,2}$""")

        /**
         * Extra wait past a command's whole timeout before `launch(awaitFully = true)` gives up.
         *
         * Covers the CLI's own HTTP grace (`CliProcessConfig.cliTimeoutGraceSeconds`, 60s on top
         * of the timeout when the CLI owns its deadline) and the process teardown, so a command
         * the process manager still has time for is never cut short here.
         */
        private const val AWAIT_FULLY_GRACE_MS = 120_000L
    }

    override val domain = "b4"

    override val receiverClass: KClass<*> = CodingAgentShell::class

    init {
        toolSpec["run"] = ToolSpec(
            domain = domain, method = "run",
            arguments = listOf(
                ToolSpec.Arg("args", "String"),
                ToolSpec.Arg(
                    "stdin", "String", "null",
                    "Payload for a command that reads stdin (`eval --stdin`, " +
                        "`htmlsnapshot inspect --stdin`, `fs write --stdin`).",
                ),
                ToolSpec.Arg("timeoutSeconds", "Long", "300"),
                ToolSpec.Arg("workingDir", "String", "null"),
            ),
            returnType = "String",
            description = "Execute browser4-cli with the given arguments. " +
                "Example: b4.run(args=\"tab navigate --url https://example.com\"). " +
                "The command runs in the task's workspace (the same directory coding.* " +
                "tools use), so relative paths like `eval --file .b4scratch/x.js` resolve " +
                "there — not in the repository checkout or another task's workspace. " +
                "A failed command is reported as `b4.run [fail] …`: a non-zero CLI exit " +
                "code, a JSON `\"status\":\"error\"` answer, a timeout or a cancelled job " +
                "all count as failures, and the output plus the reason stay in the result. " +
                "PAYLOADS GO IN `stdin`, NOT IN `args`: `b4.run(args=\"eval --stdin --json\", " +
                "stdin=\"document.title\")`. A payload carried that way never touches the " +
                "command line — no quoting or escaping, no PowerShell/cmd quoting bugs, and " +
                "the command stays in the direct-execution path (an inline quoted payload " +
                "costs a shell start, ~200 ms on Windows, and a browser task makes dozens of " +
                "calls). Without `stdin`, a command that reads stdin sees EOF immediately, " +
                "so `eval --stdin`/`--js` would run an empty script — pass the expression " +
                "through `stdin`, `eval --file <path>`, or as a quoted positional argument. " +
                "On Windows the arguments are interpreted by PowerShell " +
                "(pwsh -EncodedCommand \"& browser4-cli ...\"), not as plain argv: they reach " +
                "the CLI with their quoting intact, so `eval --json \"1+1\"` works, but the " +
                "text is still PowerShell syntax — quote @file references ('@query.sql' — an " +
                "unquoted @file is PowerShell splatting) and do not use cmd.exe syntax " +
                "(dir /b, %VAR%). " +
                "Several commands in one call: write a script (see MULTI-STEP). " +
                "Keep one round to roughly 8 tool calls: a round that runs past the per-round cap " +
                "is cut mid-flight, everything that lived only in the conversation is lost, and " +
                "the continuation only sees a summary — write collected rows to .b4scratch/ as " +
                "you go. " +
                "The binary is resolved automatically (bundled / PATH / auto-install). " +
                "Default timeout 300s (max 600s); above 30s the CLI is also given a matching " +
                "global --timeout, so the CLI's own HTTP deadline is longer than the MCP call. " +
                "ONE `eval` CANNOT EXCEED 30s: the driver's page-evaluate deadline is fixed " +
                "(reported as `No response | Runtime.evaluate | (PT30S)`) and neither --timeout " +
                "nor timeoutSeconds widens it — for a longer wait use `wait <ms>`, " +
                "`wait --selector <css> --timeout <ms>`, `wait --fn '<expr>' --timeout <ms>`, or " +
                "poll with short evals. Pass timeoutSeconds for longer non-eval commands, or " +
                "split a long batch (20 pages in 4 batches of 5). " +
                "MULTI-STEP: a repeatable sequence belongs in a script — write one into the " +
                "workspace (`.b4scratch/run.ps1` / `.sh`) with coding.write, run it once with " +
                "coding.shell, and it can branch on an earlier step's output and retry; a fixed " +
                "command list cannot. The CLI's `batch` subcommand is deprecated (it still runs, " +
                "but is no longer advertised and says so on stderr). " +
                "BULK COLLECTION: for more than a page or two of the same shape, use ONE `crawl` " +
                "(`crawl --seed-file urls.txt -d 0 --sql @q.sql --format csv -o rows.csv --refresh`) " +
                "or `swarm` call — the engine loads the pages in parallel and returns the rows " +
                "directly. Do NOT collect page by page: one `eval` per page, and a Python driver " +
                "that shells out to browser4-cli per page, are both far slower and lose everything " +
                "at the next round cap. " +
                "PUBLISHING: `snapshot -v 0` → `fill <ref> <text>` → `click <submit-ref>`, then read " +
                "the resulting page URL immediately — the permalink is the success signal, not a " +
                "toast scan and not a re-opened profile page. Do not hand-write framework state with " +
                "`eval`: `fill` already writes through a React value tracker and rich-text editors. " +
                "Commands that finish quickly return their result directly; commands still " +
                "running after ~30s return a '[job: <id>]' handle — poll with b4.status(id=...), " +
                "wait with b4.wait(id=..., timeoutSeconds=...), or cancel with b4.kill(id=...). " +
                "NOTE: 'agent run', 'agent-run', and 'act' subcommands are blocked " +
                "to prevent nested agent spawning. " +
                "CHANNEL SELECTION: in a browsing task b4.run is refused (CHANNEL_NOT_SELECTED) " +
                "until b4.selectChannel(command=..., reason=...) has chosen the browser channel; " +
                "`attach` and `open` are reachable only through b4.selectChannel, never from here."
        )
        toolSpec["status"] = ToolSpec(
            domain = domain, method = "status",
            arguments = listOf(ToolSpec.Arg("id", "String")),
            returnType = "String",
            description = "Check the status of a long-running cli job returned by b4.run " +
                "(e.g. '[job: <id>]'). Returns RUNNING/COMPLETED/CANCELLED/FAILED plus the result when done. " +
                "A FAILED or CANCELLED job is reported as `b4.status [fail] …`, not as a normal result."
        )
        toolSpec["wait"] = ToolSpec(
            domain = domain, method = "wait",
            arguments = listOf(
                ToolSpec.Arg("id", "String"),
                ToolSpec.Arg("timeoutSeconds", "Long", "120"),
            ),
            returnType = "String",
            description = "Block (up to timeoutSeconds) for a cli job to finish; returns the job's " +
                "terminal state (COMPLETED/FAILED/CANCELLED) followed by its result, or a " +
                "still-running notice when the timeout expires. " +
                "FAILED/CANCELLED is reported as `b4.wait [fail] …` — re-running the command " +
                "will fail the same way, so read the error instead of repeating it."
        )
        toolSpec["kill"] = ToolSpec(
            domain = domain, method = "kill",
            arguments = listOf(ToolSpec.Arg("id", "String")),
            returnType = "String",
            description = "Cancel a running cli job by id (kills the process tree)."
        )
        toolSpec["version"] = ToolSpec(
            domain = domain, method = "version",
            arguments = emptyList(),
            returnType = "String",
            description = "Get the installed browser4-cli version"
        )
        toolSpec["help"] = ToolSpec(
            domain = domain, method = "help",
            arguments = listOf(ToolSpec.Arg("command", "String", "null")),
            returnType = "String",
            description = "Get help for browser4-cli or a specific command"
        )
        toolSpec["selectChannel"] = ToolSpec(
            domain = domain, method = "selectChannel",
            arguments = listOf(
                ToolSpec.Arg(
                    name = "command", type = "String",
                    description = "`reuse`, `attach …` or `open …`, optionally preceded by a " +
                        "global `-s <name>`.",
                ),
                ToolSpec.Arg(
                    name = "reason", type = "String",
                    description = "What in the task or the discovered environment makes this the channel.",
                ),
                ToolSpec.Arg(
                    "requireLogin", "String", "null",
                    "Optional task URL whose login the task depends on. After a successful bind, the " +
                        "tool runs one read-only `auth check` and appends AUTH_UNVERIFIED (not measured) " +
                        "or AUTH_INSUFFICIENT (confirmed absent) when the login is not verified.",
                ),
                ToolSpec.Arg("timeoutSeconds", "Long", "300"),
                ToolSpec.Arg("workingDir", "String", "null"),
            ),
            returnType = "String",
            description = "Choose the browser channel this task drives, before any other browser " +
                "command. The system prompt carries the `browser4-cli discover` listing: read it " +
                "with the task and pick the channel that meets the task's login needs at the lowest " +
                "effective interference level. `command` is `reuse` (stay on the session the task " +
                "was given — no browser is attached or opened), `attach …` or `open …`; `reason` is " +
                "the audit record of the choice. When the task depends on an existing login, pass its " +
                "URL as `requireLogin`: after a successful bind the tool verifies the login with one " +
                "read-only `auth check` and appends `AUTH_UNVERIFIED` (unmeasured; a warning, not a " +
                "denial) or `AUTH_INSUFFICIENT` (confirmed absent). Until a call succeeds, b4.run is " +
                "refused (CHANNEL_NOT_SELECTED) except read-only probes and `close`. A failed " +
                "command does not unlock them and its error is returned as is: fix the command and " +
                "call again. `attach` and `open` run ONLY through this tool — for the first choice " +
                "and for every later switch. The command is awaited to the end of its timeout, " +
                "never handed back as a job. The session slot and endpoint a selection binds are " +
                "leased to this run: another live run holding them makes the call fail with " +
                "RESOURCE_BUSY before anything runs. When an attach reports " +
                "ENDPOINT_NO_PAGE_TARGETS (the browser is alive but has no tab), retry the same " +
                "channel once with `--create-tab` to have Browser4 open one blank tab there."
        )
    }

    @Suppress("UNUSED_PARAMETER")
    @Throws(IllegalArgumentException::class)
    override suspend fun callFunctionOn(
        domain: String, functionName: String, args: Map<String, Any?>, receiver: Any
    ): Any? {
        require(domain == this.domain) { "Unsupported domain: $domain" }
        require(receiver is CodingAgentShell) { "Target must be a CodingAgentShell" }
        // Every tool call of a live run is a browser-resource lease heartbeat, including the ones
        // that never read the gate (`b4.wait` on a long crawl): a task that is still working must
        // not lose the browser it selected to stale reclamation.
        coroutineContext[ChannelRunToken]?.runId?.let { BrowserResourceLeases.touch(it) }

        return when (functionName) {
            "run" -> {
                validateArgs(
                    args,
                    allowed = setOf("args", "stdin", "timeoutSeconds", "workingDir"),
                    required = setOf("args"),
                    functionName,
                )
                val cliArgs = paramString(args, "args", functionName)!!
                val payload = paramString(args, "stdin", functionName, required = false, default = null)
                requireAgentNotSpawned(cliArgs)
                val shell = receiver as CodingAgentShell
                // D4: the browser (file://) and upload are filesystem readers the coding
                // tools' boundary never covered. Refuse them while the task may not read
                // outside its workspace. The boundary is the shell's CURRENT root, not a
                // directory captured when the executor was built (see the cwd note below).
                externalPathRefusal(cliArgs, shell.workspaceRoot)?.let { return it }
                // D5: `stop` and friends end the backend this task runs in. A live run used
                // `stop` to "fix" a browser failure and killed itself (2026-10-28).
                b4CliLifecycleRefusal(cliArgs)?.let { return it }
                // P3: `code` / `tool call` / `plugin` drive the backend over HTTP from the CLI
                // subprocess, which carries no preset — the backend answers with its own
                // server-wide policy. Under a narrowed preset those routes escape the task.
                policyRefusal(cliArgs)?.let { return it }
                // Channel selection: a browsing task drives a browser only after the model chose
                // the channel with b4.selectChannel. Until then only read-only probes pass, and
                // `attach`/`open` never pass here — they are what b4.selectChannel is for.
                channelRefusal(cliArgs)?.let { return it }
                noBrowserReuseRefusal(cliArgs)?.let { return it }
                // The payload is invisible to the guards above: when the command is a
                // batch, its steps are commands too and must pass the same checks.
                stdinBatchRefusal(cliArgs, payload, shell)?.let { return it }
                val timeout = paramLong(args, "timeoutSeconds", functionName, required = false, default = 300L) ?: 300L
                val explicitWorkingDir = paramString(args, "workingDir", functionName, required = false, default = null)
                val result = launch(shell, cliArgs, payload, timeout, explicitWorkingDir, "run")
                // `close` releases a session/browser, so a listing a later task would reuse must
                // not claim it still exists; a failed close changed nothing and keeps the cache.
                if (parseB4Invocation(cliArgs)?.command == "close" && b4FailureReason(result) == null) {
                    invalidateChannelEnvironmentCache()
                    // The resource is free now: holding its lease until task end would block
                    // another task from binding the slot this task just released.
                    channelLeaseOwner(runCatching { resolveChannelState() }.getOrNull())
                        ?.let { BrowserResourceLeases.release(it) }
                }
                result
            }
            "selectChannel" -> {
                validateArgs(
                    args,
                    allowed = setOf("command", "reason", "requireLogin", "timeoutSeconds", "workingDir"),
                    required = setOf("command", "reason"),
                    functionName,
                )
                val command = paramString(args, "command", functionName)!!
                val reason = paramString(args, "reason", functionName)!!
                val state = runCatching { resolveChannelState() }.getOrNull()
                val toolRequireLogin = paramString(args, "requireLogin", functionName, required = false, default = null)
                    ?.trim()
                    ?.takeIf { it.isNotEmpty() }
                // The task-level requirement (agent run --require-login) is the user's
                // declaration, so it wins over a per-call value the model may have picked.
                val requireLogin = (state?.requiredLoginUrl ?: toolRequireLogin)
                    ?.trim()
                    ?.takeIf { it.isNotEmpty() }
                    ?.let(::validateRequireLoginUrl)
                val strictLogin = state?.strictLogin == true && requireLogin != null
                channelSelectionCommandRefusal(command, reason)?.let { return it }
                val shell = receiver as CodingAgentShell
                // Same guards as b4.run: selecting a channel must not become a way to run a
                // command the single-command path refuses.
                requireAgentNotSpawned(command)
                externalPathRefusal(command, shell.workspaceRoot)?.let { return it }
                b4CliLifecycleRefusal(command)?.let { return it }
                policyRefusal(command)?.let { return it }
                val timeout = paramLong(args, "timeoutSeconds", functionName, required = false, default = 300L) ?: 300L
                val explicitWorkingDir = paramString(args, "workingDir", functionName, required = false, default = null)
                // Run-level lease over the browser resource this selection binds (the session
                // slot, plus the endpoint for `attach`). Acquired BEFORE the command runs: a
                // second task selecting the same slot must be refused before it can bind the
                // same tab, not after both navigated it. A caller without a run identity is not
                // leased, exactly like the channel gate.
                val leaseOwner = channelLeaseOwner(state)
                val leaseKeys = channelResourceKeys(command)
                if (leaseOwner != null) {
                    when (val acquired = BrowserResourceLeases.acquire(leaseOwner, leaseKeys)) {
                        is BrowserResourceLeaseRegistry.AcquireResult.Busy -> return resourceBusyRefusal(acquired)
                        is BrowserResourceLeaseRegistry.AcquireResult.Acquired -> Unit
                    }
                }
                // A selection that did not succeed must not keep the new resources: the gate
                // stays closed, and the run keeps the leases of the selection that is still
                // recorded (if any).
                fun releaseNewLeases() {
                    leaseOwner?.let { BrowserResourceLeases.release(it, leaseKeys) }
                }
                val startedAtNanos = System.nanoTime()
                if (parseB4Invocation(command)?.command == "reuse") {
                    // No browser is bound by the selection, but a task that declared a login still
                    // gets an honest measurement on the session it keeps. First ask the read-only
                    // session probe whether a browser is already bound: if not, this task is in
                    // no-browser reuse mode, and a later `goto` must not lazily launch Chrome.
                    val hasBoundBrowser = state?.let {
                        runCatching { sessionHasBoundBrowser(shell, timeout, explicitWorkingDir) }
                            .getOrNull()
                    }
                    state?.reuseWithoutBrowser = hasBoundBrowser == false
                    val login = requireLogin?.let { verifyLogin(shell, it, timeout, explicitWorkingDir) }
                    if (strictLogin && login != null && login.verdict != "verified") {
                        releaseNewLeases()
                        return strictLoginRefusal(login)
                    }
                    recordChannelSelection(state, command, reason, elapsedMs = 0, login = login)
                    leaseOwner?.let { BrowserResourceLeases.releaseExcept(it, leaseKeys) }
                    val noBrowserNote = if (hasBoundBrowser == false) {
                        "\n[no-browser reuse] no browser is bound; browser commands are refused " +
                            "until you select `open …` or `attach …` with b4.selectChannel. " +
                            "Browser-free tools (coding, file, webdb, swarm) keep working."
                    } else {
                        ""
                    }
                    "Browser channel selected: `reuse` — the task keeps the session it was given; " +
                        "no browser is attached or opened." + loginCheckAnnotation(login) + noBrowserNote
                } else {
                    // Awaited to the end of its timeout: a `[job: …]` handle could never unlock
                    // the gate, because only the command's own outcome decides the selection.
                    val result = launch(shell, command, null, timeout, explicitWorkingDir, "selectChannel", awaitFully = true)
                    val elapsedMs = (System.nanoTime() - startedAtNanos) / 1_000_000
                    // Only a command that succeeded unlocks the gate. A failed attach (slot taken,
                    // port closed) leaves the task unselected and returns the CLI's error as is —
                    // plus one typed line, so the model retries the cause instead of swapping
                    // browsers to "get past" an authorization failure.
                    if (b4FailureReason(result) == null) {
                        val login = requireLogin?.let { verifyLogin(shell, it, timeout, explicitWorkingDir) }
                        if (strictLogin && login != null && login.verdict != "verified") {
                            releaseNewLeases()
                            return strictLoginRefusal(login)
                        }
                        // A successful open/attach binds a browser; leave no-browser reuse mode.
                        state?.reuseWithoutBrowser = false
                        recordChannelSelection(state, command, reason, elapsedMs, login)
                        // The new binding replaces whatever the previous selection held.
                        leaseOwner?.let { BrowserResourceLeases.releaseExcept(it, leaseKeys) }
                        result + loginCheckAnnotation(login)
                    } else {
                        releaseNewLeases()
                        result + channelSelectionFailureAnnotation(result)
                    }
                }
            }
            "status" -> {
                validateArgs(args, allowed = setOf("id"), required = setOf("id"), functionName)
                val id = paramString(args, "id", functionName)!!
                val job = jobRegistry.status(id)
                    ?: return "Job not found: $id"
                val text = buildString {
                    append("Job ").append(id).append(" state=").append(job.state)
                    append(" started=").append(job.startedAt)
                    job.finishedAt?.let { append(" finished=").append(it) }
                    job.result?.let { append("\n").append(it.toModelText()) }
                }
                jobStateFailure("status", id, job.state.name, text)
            }
            "wait" -> {
                validateArgs(args, allowed = setOf("id", "timeoutSeconds"), required = setOf("id"), functionName)
                val id = paramString(args, "id", functionName)!!
                val timeout = paramLong(args, "timeoutSeconds", functionName, required = false, default = 120L) ?: 120L
                val result = jobRegistry.await(id, timeout * 1000)
                if (result != null) {
                    // The terminal state decides how to read the text: a COMPLETED job's
                    // output is the result, a FAILED/CANCELLED one's is a fragment. A live
                    // run re-ran a whole 20-page crawl because `wait` returned partial
                    // progress with no state (only `status` said FAILED).
                    val state = jobRegistry.status(id)?.state?.name
                        ?: if (result.isSuccess) "COMPLETED" else "FAILED"
                    val text = "Job $id state=$state\n" + result.toModelText()
                    jobStateFailure("wait", id, state, text)
                } else {
                    "[job: $id] still running after ${timeout}s; poll with b4.status(id=\"$id\") " +
                        "or wait again with b4.wait(id=\"$id\", timeoutSeconds=...)."
                }
            }
            "kill" -> {
                validateArgs(args, allowed = setOf("id"), required = setOf("id"), functionName)
                val id = paramString(args, "id", functionName)!!
                if (jobRegistry.kill(id)) {
                    "Job $id cancelled."
                } else {
                    "Job $id not found or already finished."
                }
            }
            "version" -> {
                validateArgs(args, allowed = emptySet(), required = emptySet(), functionName)
                cliProcessManager.run(
                    CliRunRequest(args = "--version", timeoutSeconds = 10),
                    backendBaseUrl = backendBaseUrl,
                ).toModelText()
            }
            "help" -> {
                validateArgs(args, allowed = setOf("command"), required = emptySet(), functionName)
                val command = paramString(args, "command", functionName, required = false)?.trim()?.takeIf { it.isNotEmpty() }
                // A bare command path only (`attach`, `htmlsnapshot get`). The text is appended to
                // a command line, so a metacharacter would turn the call into something else:
                // `attach --cdp 9222 #` comments the `--help` out and attaches a browser.
                require(command == null || B4_HELP_COMMAND.matches(command)) {
                    "b4.help takes a bare command name such as \"attach\" or \"htmlsnapshot get\", " +
                        "got: \"$command\""
                }
                val helpArgs = if (command != null) "$command --help" else "--help"
                cliProcessManager.run(
                    CliRunRequest(args = helpArgs, timeoutSeconds = 10),
                    backendBaseUrl = backendBaseUrl,
                ).toModelText()
            }
            else -> throw IllegalArgumentException("Unsupported b4 method: $functionName(${args.keys})")
        }
    }

    /** Cancel all tracked background jobs (called on agent close). */
    fun closeJobs() {
        jobRegistry.close()
        jobScope.cancel()
    }

    /**
     * Resolve the working directory and run one CLI invocation with job escalation.
     *
     * Every `b4.run` goes through here — including a `batch --json` whose command list
     * arrived on stdin — so all of them get the same cwd binding, the same long-command
     * behaviour and the same failure classification; a second copy of this logic is how
     * the cwd note below stops being true for one of them.
     *
     * @param stdin payload for the child's stdin, or null to close it (EOF)
     * @param method the b4 method name, used for the `b4.<method> [fail]` first line
     * @param awaitFully wait for the command's whole timeout instead of escalating to a job
     *   after the yield window (the channel-selection call: its outcome must be known before
     *   the gate can open, so a `[job: …]` handle is of no use there)
     */
    private suspend fun launch(
        shell: CodingAgentShell,
        cliArgs: String,
        stdin: String?,
        timeout: Long,
        explicitWorkingDir: String?,
        method: String,
        awaitFully: Boolean = false,
    ): String {
        // The cwd must be the workspace the coding tools are writing into, not a
        // directory captured when this executor was built: the task runner rebinds
        // the workspace per task, and a stale default made a relative
        // `eval --file .b4scratch/x.js` resolve into the PREVIOUS task's workspace
        // (2026-10-28: the model saw "not found" four times and rewrote the path
        // instead of the binding being wrong). The receiver is the live shell.
        val workingDir = explicitWorkingDir?.let { Path.of(it) } ?: shell.workspaceRoot
        if (explicitWorkingDir != null && workingDir != shell.workspaceRoot) {
            logger.warn(
                "b4.{} explicit workingDir {} differs from the task workspace {}",
                method, workingDir, shell.workspaceRoot
            )
        }
        logger.debug(
            "b4.{} cwd={} workspaceRoot={} args={} stdin={}",
            method, workingDir, shell.workspaceRoot, cliArgs,
            if (stdin == null) "none" else "${stdin.length} chars",
        )
        // Long-command job escalation (design §4.1.1): start the command
        // as a background job; if it finishes within the yield window
        // return the result directly, otherwise hand the model a job
        // handle to poll/wait/kill.
        val request = CliRunRequest(
            args = cliArgs,
            timeoutSeconds = timeout,
            workingDir = workingDir,
            stdin = stdin,
        )
        val jobId = jobRegistry.start(request, backendBaseUrl)
        // A channel command that loses its caller (the tool call is cancelled mid-await) must
        // not keep attaching in the background, unrecorded: the next attempt would find the slot
        // taken. `b4.run` is different on purpose — its job handle outlives the call.
        val result = try {
            jobRegistry.await(jobId, if (awaitFully) timeout * 1000 + AWAIT_FULLY_GRACE_MS else jobYieldMs)
        } catch (e: kotlinx.coroutines.CancellationException) {
            if (awaitFully) jobRegistry.kill(jobId)
            throw e
        }
        return when {
            result != null -> classifyCliResult(result, method, workingDir, timingVisible())
            // Only a teardown that outlives the command's whole deadline gets here.
            awaitFully -> {
                jobRegistry.kill(jobId)
                // Not "had no effect": an attach can finish server-side before its process
                // exits, so the outcome is unknown, and saying otherwise would send the model
                // straight into an open/attach that collides with a slot left bound.
                b4FailureText(
                    method,
                    "still running ${timeout}s after its deadline",
                    "the command was cancelled; whether it took effect is unknown — re-probe " +
                        "with `discover` / `attach --list` before retrying, and `close` the slot " +
                        "if the selection left one bound",
                )
            }
            else -> {
                CliMetrics.recordJobEscalation()
                "[job: $jobId] Command still running after ${jobYieldMs / 1000}s. " +
                    "Poll with b4.status(id=\"$jobId\"), wait with b4.wait(id=\"$jobId\", " +
                    "timeoutSeconds=...), or cancel with b4.kill(id=\"$jobId\")."
            }
        }
    }

    /**
     * Show the CLI's `[timing]` line in `b4.run` output.
     *
     * Off by default: it is three numbers about the harness, not about the page,
     * and it would ride along in every result. `-Dbrowser4.agent.b4.timing=true`
     * turns it on for the run that is trying to explain a slow `eval`.
     */
    private fun timingVisible(): Boolean =
        System.getProperty(B4_TIMING_PROPERTY)?.trim().equals("true", ignoreCase = true)

    /**
     * Refusal for a step of a `batch --json` payload — same guards as `b4.run`, naming the step.
     *
     * The CLI's `batch` command is deprecated (it still runs, but it is not advertised in
     * `--help`, the quick reference, the skill docs or the agent prompt), so this guard is
     * what keeps the still-supported shape from becoming a way around the single-command
     * refusals. It stays until the command itself is removed.
     *
     * The result carries [PermissionAudit]'s own envelope, because that is what makes
     * a refusal render as `[fail]` (`ToolOutcome.isRefusal` matches the *leading*
     * `PERMISSION_DENIED | code=`): a batch that was refused must not look like a
     * batch that ran. The step's own refusal text goes into `detail`, so nothing the
     * single-command path says is lost.
     */
    private suspend fun batchStepRefusal(index: Int, commandLine: String, shell: CodingAgentShell): String? {
        val stepRefusal = runCatching { requireAgentNotSpawned(commandLine) }.exceptionOrNull()?.message
            ?: externalPathRefusal(commandLine, shell.workspaceRoot)
            ?: b4CliLifecycleRefusal(commandLine)
            ?: policyRefusal(commandLine)
            ?: channelRefusal(commandLine)
            ?: return null
        val reason = stepRefusal.lineSequence().firstOrNull { it.isNotBlank() } ?: stepRefusal
        return PermissionAudit.format(
            tool = "b4.run",
            code = PermissionAudit.CODE_COMMAND_NOT_ALLOWED,
            detail = "command ${index + 1} ($commandLine) was refused: $reason",
            hint = "nothing ran: fix or drop that command and re-send the batch",
        )
    }

    /**
     * Guard the steps of a `batch --json` payload carried on `b4.run`'s stdin.
     *
     * The command line is always the constant `batch --json`, so nothing else can see
     * the steps: without this, a command list on `stdin` would hide `stop` or `install`
     * from [b4CliLifecycleRefusal]. A payload that is not a command list cannot run
     * anything (the CLI rejects it), so it is left to the CLI's own error.
     */
    private suspend fun stdinBatchRefusal(cliArgs: String, payload: String?, shell: CodingAgentShell): String? {
        if (payload == null) return null
        if (parseB4Invocation(cliArgs)?.command != "batch") return null
        val commands = batchPayloadCommands(payload) ?: return null
        commands.forEachIndexed { index, commandLine ->
            batchStepRefusal(index, commandLine, shell)?.let { return it }
        }
        return null
    }

    /**
     * Turn a result whose bounded text reports a failure into a failed evaluation.
     *
     * The text stays the value — the model must still read the CLI's own output — while
     * the attached [TcException] makes `evaluate.success` false, so `ToolOutcome`
     * renders `b4.run [fail] …` instead of `[ok]`. Before this, a `{"status":"error"}`
     * answer or a non-zero exit was a plain string: the model repeated the same broken
     * command four times in the 2026-10-28 run because every attempt looked successful.
     */
    override suspend fun callFunctionOn(tc: ToolCall, receiver: Any): TcEvaluate {
        val evaluated = super.callFunctionOn(tc, receiver)
        if (evaluated.exception != null) return evaluated
        val reason = b4FailureReason(evaluated.value as? String ?: return evaluated) ?: return evaluated
        evaluated.exception = TcException(
            tc.pseudoExpression,
            B4CliFailureException(reason),
            help(tc.method).takeIf { it.isNotBlank() },
        )
        return evaluated
    }

    /**
     * Reject CLI invocations that would spawn a nested agent.
     *
     * Without this guard the chain
     *   agent → b4.run("agent run …") → subprocess → backend → new agent → …
     * has no depth limit and leads to unbounded recursion, OS-subprocess
     * exhaustion, and multiplied LLM spend.
     */
    private fun requireAgentNotSpawned(cliArgs: String) {
        require(!AGENT_SPAWN_PATTERN.containsMatchIn(cliArgs)) {
            "Nested agent spawning via '${cliArgs.trim().split(" ").first()}' is blocked. " +
                "Use coding.*, tab.*, or fs.* tools directly instead of spawning " +
                "a subprocess agent, which would lead to unbounded recursion."
        }
    }

    /** Refuse `file://` reads and absolute uploads outside the workspace (D4). */
    private fun externalPathRefusal(cliArgs: String, workspace: Path): String? {
        val policy = runCatching { accessPolicy() }.getOrNull() ?: AgentAccessPolicy.serverDefault
        // `--add-dir` folders are part of the boundary for this task, so a b4 command may read and
        // write there too — refusing them here would make the grant unusable from the CLI surface.
        return externalPathRefusal(
            cliArgs, workspace, policy.allowExternalAccess, policy.additionalDirs,
        )
    }

    /** Refuse direct-MCP commands while the task preset is narrowed (P3). */
    private fun policyRefusal(cliArgs: String): String? {
        val policy = runCatching { accessPolicy() }.getOrNull() ?: AgentAccessPolicy.serverDefault
        return b4CliPolicyRefusal(cliArgs, policy)
    }

    /**
     * The channel-selection gate for one `b4.run` command (including a `batch --json` payload
     * on its stdin) of the current task.
     *
     * Decides only when a task has the gate armed: without one (a coding task, the switch
     * turned off, a chat session) nothing is refused, which is why the armed state — not the
     * selection — is what is read first.
     */
    private suspend fun resolveChannelState(): ChannelSelectionState? {
        val token = coroutineContext[ChannelRunToken]?.runId
        val state = if (token != null && channelStateForRun != null) {
            channelStateForRun.invoke(token)
        } else {
            channelState()
        }
        // Every tool call of a live run refreshes its resource leases. Stale reclamation only
        // exists to unblock a run that stopped calling tools (crashed, killed); a task that keeps
        // working must never lose the browser it is driving to a timeout.
        channelLeaseOwner(state)?.let { BrowserResourceLeases.touch(it) }
        return state
    }

    /**
     * The run id that owns this run's browser-resource leases, or null when the caller has no
     * run identity (a direct/chat call): those are not leased, exactly like the channel gate.
     */
    private suspend fun channelLeaseOwner(state: ChannelSelectionState?): String? =
        coroutineContext[ChannelRunToken]?.runId ?: state?.taskId

    private suspend fun channelRefusal(cliArgs: String): String? {
        val state = runCatching { resolveChannelState() }.getOrNull() ?: return null
        return b4CliChannelRefusal(cliArgs, state.selection)
    }

    /**
     * Ask the backend whether the active session already has a browser.
     *
     * `session info` reads `agenticSession.boundDriver` and never calls
     * `getOrCreateBoundDriver()`, so it cannot start Chrome. Returns null when the probe is
     * unavailable (an older CLI, an unreachable backend): "unknown" must not be treated as
     * "no browser", or an upgrade would turn every `reuse` into a refusal.
     */
    private suspend fun sessionHasBoundBrowser(
        shell: CodingAgentShell,
        timeout: Long,
        workingDir: String?,
    ): Boolean? {
        val result = runCatching {
            launch(
                shell, "session info", null, timeout.coerceIn(5L, 15L), workingDir,
                "sessionInfo", awaitFully = true,
            )
        }.getOrNull() ?: return null
        val text = result
        return when {
            Regex("\"hasBoundDriver\"\\s*:\\s*false").containsMatchIn(text) -> false
            Regex("\"hasBoundDriver\"\\s*:\\s*true").containsMatchIn(text) -> true
            else -> null
        }
    }

    /**
     * Refuse a browser command after `reuse` selected a session with no bound browser.
     *
     * The alternative is a lazy headless-Chrome launch on the first `goto`, which is the exact
     * side effect `reuse` promises to avoid. Browser-free work (coding/file tools), probes and
     * self-managed `swarm` / `webdb` stay available; the repair is a new `selectChannel` with
     * `open …` or `attach …`.
     */
    private suspend fun noBrowserReuseRefusal(cliArgs: String): String? {
        val state = runCatching { resolveChannelState() }.getOrNull() ?: return null
        if (!state.reuseWithoutBrowser) return null
        val command = parseB4Invocation(cliArgs)?.command ?: return null
        val browserFree = command in B4_CHANNEL_PROBE_COMMANDS ||
            command in setOf("close", "session", "swarm", "webdb", "auth", "auth-check")
        if (browserFree) return null
        return PermissionAudit.format(
            tool = "b4.run",
            code = PermissionAudit.CODE_NO_BROWSER_REUSE,
            detail = "reuse was selected for a session with no bound browser; '$command' would " +
                "lazily launch a browser, so it was refused before any process started.",
            hint = "choose a real channel with b4.selectChannel(command=\"open …\" or " +
                "\"attach …\", reason=…) before running browser commands. Browser-free tools " +
                "(coding, file, webdb, swarm) remain available.",
        )
    }

    /**
     * Record the channel the model just selected for the current task.
     *
     * Called only after the selecting command succeeded, so a failed `attach` never unlocks
     * the gate. A task without the gate armed (a chat session, a coding task) still gets the
     * log line — the choice was made — but nothing to unlock.
     *
     * `reason` is model prose and may quote the user, a URL parameter or a credential line, so
     * it is redacted before either sink sees it (the JSON line and the task's step log).
     */
    private fun recordChannelSelection(
        state: ChannelSelectionState?,
        command: String,
        reason: String,
        elapsedMs: Long,
        login: LoginSelection? = null,
    ) {
        val selection = ChannelSelection(
            command = command,
            reason = SecretRedactor.redactProse(reason),
            durationMs = elapsedMs,
            discoverMs = state?.environmentDurationMs,
            login = login,
        )
        state?.selection = selection
        // Binding a browser changes what a later task's listing would say; a `reuse` selection
        // binds nothing, so the cached listing stays valid for the next task.
        if (selection.action == "attach" || selection.action == "open") {
            invalidateChannelEnvironmentCache()
        }
        // One stable JSON line per decision: the audit trail a policy regression or a
        // per-channel success-rate count can be built from, without parsing prose.
        val record = runCatching {
            pulsarObjectMapper().writeValueAsString(channelSelectionRecord(state?.taskId, selection))
        }.getOrElse { """{"policyVersion":"$CHANNEL_POLICY_VERSION","error":"record serialization failed"}""" }
        logger.info("browser.channel.selection {}", record)
        // The task-scoped sink: the same decision on the run's own step log, where a supervisor
        // or `agent trace` can read it next to the tool calls it explains. A sink that fails
        // must never fail the selection — the gate has already opened.
        state?.onRecorded?.let { sink ->
            runCatching { sink(selection) }
                .onFailure { logger.warn("recording the channel selection failed: {}", it.message) }
        }
    }

    /**
     * Validate the optional `requireLogin` URL before it becomes part of a CLI command line.
     *
     * Spaces/quotes would let the URL change the command (the arguments are forwarded to the
     * CLI), so they are rejected rather than escaped; a query string is fine.
     */
    private fun validateRequireLoginUrl(raw: String): String {
        require(raw.matches(Regex("""^https?://[^\s"'`$]+$"""))) {
            "requireLogin must be an absolute http(s) URL without spaces or quotes"
        }
        require(!runCatching { URI(raw).host }.getOrNull().isNullOrBlank()) {
            "requireLogin has no host"
        }
        return raw
    }

    /**
     * Run one read-only `auth check` on the browser the selection just bound.
     *
     * Runs through the same process manager as the selecting command, on the same session. A
     * failed/timed-out check is not a selection failure: it becomes `unknown` + a cause, so the
     * caller gets `AUTH_UNVERIFIED` instead of a silent claim that the login is fine.
     */
    private suspend fun verifyLogin(
        shell: CodingAgentShell,
        url: String,
        timeout: Long,
        explicitWorkingDir: String?,
    ): LoginSelection {
        val host = runCatching { URI(url).host }.getOrNull().orEmpty()
        val loginTimeout = timeout.coerceIn(5L, 30L)
        val result = launch(
            shell,
            "auth check --url \"$url\"",
            null,
            loginTimeout,
            explicitWorkingDir,
            "authCheck",
            awaitFully = true,
        )
        val verdict = LOGIN_VERDICT_RE.find(result)?.groupValues?.get(1)
        val confidence = LOGIN_CONFIDENCE_RE.find(result)?.groupValues?.get(1) ?: "low"
        val level = LOGIN_LEVEL_RE.find(result)?.groupValues?.get(1)
        val error = if (verdict == null) {
            "auth check did not return a verdict: " +
                result.lineSequence().firstOrNull { it.isNotBlank() }?.take(160)
        } else {
            null
        }
        return LoginSelection(host, verdict ?: "unknown", confidence, level, error)
    }

    /**
     * The browser environment of the current task: the `browser4-cli discover` listing.
     *     * Cached twice, for two different reasons:
     *  - per task ([ChannelSelectionState.environment]): the retries inside one run reuse it,
     *    including an `environment unavailable: …` line, so a hung `discover` is not repeated;
     *  - across tasks ([channelEnvironmentCache]): the listing costs ~1.7 s and is collected
     *    before the first model request of every browsing task, so consecutive tasks on the
     *    same session reuse it for [channelEnvironmentTtlMs]. A task that binds (`attach`,
     *    `open`) or releases (`close`) a browser clears it; a failed listing is not cached.
     *
     * It goes through the same [CliProcessManager] and backend as `b4.run`, and runs in the
     * same working directory, so the session slots it lists are the ones this task will see.
     *
     * @return the text for the system prompt, or null when no task has the gate armed
     */
    suspend fun channelEnvironment(workingDir: Path?): String? {
        val state = runCatching { resolveChannelState() }.getOrNull() ?: return null
        state.environment?.let { return it }

        val key = channelEnvironmentCacheKey()
        cachedChannelEnvironment(key)?.let { cached ->
            state.environment = cached
            // A cache hit costs nothing measurable; recording it as 0 is what a task actually
            // paid, which is the number the preflight budget is about.
            state.environmentDurationMs = 0
            return cached
        }

        val startedAtMs = System.currentTimeMillis()
        val text = collectChannelEnvironment(workingDir)
        val elapsedMs = System.currentTimeMillis() - startedAtMs
        state.environment = text
        state.environmentDurationMs = elapsedMs
        // A failure is retried by the next task (cheap when the backend is down, and a recovered
        // backend must not stay hidden for the whole TTL); a successful listing is shared.
        if (!text.startsWith(ENVIRONMENT_UNAVAILABLE_PREFIX)) {
            channelEnvironmentCache[key] = CachedChannelEnvironment(text, System.currentTimeMillis())
        }
        return text
    }

    /** Cache key: the listing is this backend's view of the machine. */
    private fun channelEnvironmentCacheKey(): String = backendBaseUrl.orEmpty()

    private fun cachedChannelEnvironment(key: String): String? {
        val entry = channelEnvironmentCache[key] ?: return null
        // `<= 0` is the documented "no reuse" setting, and it must not depend on two calls
        // landing in different milliseconds.
        if (channelEnvironmentTtlMs <= 0 ||
            System.currentTimeMillis() - entry.collectedAtMs > channelEnvironmentTtlMs
        ) {
            channelEnvironmentCache.remove(key)
            return null
        }
        return entry.text
    }

    private fun invalidateChannelEnvironmentCache() {
        if (channelEnvironmentCache.isNotEmpty()) channelEnvironmentCache.clear()
    }

    /**
     * Run `browser4-cli discover` and turn its outcome into the environment text.
     *
     * The request carries its own deadline, so a slow listing is killed by the process manager
     * and whatever it printed so far is kept (see [channelEnvironmentText]). No `--json`: the
     * CLI prints nothing in JSON mode here. `--no-recommend` drops the static recommendation
     * block: the prompt already carries the decision order it restates, and the block was
     * ~1.4 KB (~350 tokens) in every request.
     */
    private suspend fun collectChannelEnvironment(workingDir: Path?): String {
        val result = cliProcessManager.run(
            CliRunRequest(
                args = "discover --no-recommend",
                timeoutSeconds = CHANNEL_ENVIRONMENT_TIMEOUT_SECONDS,
                workingDir = workingDir,
            ),
            backendBaseUrl = backendBaseUrl,
        )
        return channelEnvironmentText(result)
    }
}

/** Prefix [channelEnvironmentText] uses when the listing could not be obtained at all. */
private const val ENVIRONMENT_UNAVAILABLE_PREFIX = "environment unavailable"

/**
 * A CLI invocation that failed by its own report (exit code, JSON `status:error`,
 * timeout, cancelled job).
 *
 * Extends [IllegalStateException] so the retry machinery classifies it as permanent:
 * re-running the same failing command cannot help, and a live run burned four
 * attempts on one missing relative path before this existed.
 */
class B4CliFailureException(message: String) : IllegalStateException(message)

/** First line of a failed `b4.*` result: the form `--follow` renders as `[fail]`. */
private val B4_FAILURE_HEADER = Regex("""^b4\.\w+ \[fail] (.*)$""")

/** The failure reason carried by [text], or null when the result is a normal one. */
internal fun b4FailureReason(text: String): String? {
    val firstLine = text.lineSequence().firstOrNull { it.isNotBlank() } ?: return null
    val match = B4_FAILURE_HEADER.find(firstLine) ?: return null
    return match.groupValues[1].trim().ifEmpty { "b4 CLI command failed" }
}

/** Render a failed CLI invocation: the marked first line, then the command's own output. */
internal fun b4FailureText(method: String, reason: String, detail: String = ""): String = buildString {
    append("b4.").append(method).append(" [fail] ").append(reason)
    if (detail.isNotBlank()) append('\n').append(detail.trim())
}

/** System property that puts the CLI's `[timing]` line into `b4.run` output. */
internal const val B4_TIMING_PROPERTY = "browser4.agent.b4.timing"

/**
 * The command lines of a `batch --json` payload, or null when [payload] is not one.
 *
 * Mirrors the CLI's parser (`parse_batch_json_commands`): an array whose entries are
 * either a command string or an array of its tokens. Used to run the per-step guards
 * on a `b4.run(args="batch --json", stdin=…)` invocation; a payload that does not
 * parse here executes nothing in the CLI either, so it is not a guard bypass.
 */
internal fun batchPayloadCommands(payload: String): List<String>? {
    val root = runCatching { pulsarObjectMapper().readTree(payload) }.getOrNull() ?: return null
    if (!root.isArray) return null
    val commands = mutableListOf<String>()
    for (entry in root) {
        when {
            entry.isTextual -> commands += entry.asText()
            entry.isArray -> {
                val tokens = entry.map { it.asText() }.filter { it.isNotEmpty() }
                if (tokens.isEmpty()) return null
                commands += tokens.joinToString(" ")
            }
            else -> return null
        }
    }
    return commands.ifEmpty { null }
}


/**
 * The failure reason of one finished CLI invocation, or null when it succeeded.
 *
 * Covers every way the CLI can say "this did not work": a non-zero exit code, a JSON
 * envelope with `status:error` (the `--json` mode still exits 0 for some commands), a
 * timeout, a cancelled job and an infrastructure failure. Only the reason is
 * classified here; formatting and hints belong to the caller.
 */
internal fun cliFailureReason(result: CliResult): String? {
    result.infraFailure?.let { return "infrastructure failure: $it" }
    if (result.rejected) return "rejected: too many concurrent b4.run calls"
    if (result.timedOut) return "timed out after ${result.durationMs}ms"
    if (result.aborted) return "aborted (job cancelled)"
    cliStatusErrorMessage(result.stdout)?.let { return "CLI reported status=error: $it" }
    val code = result.exitCode
    if (code != null && code != 0) return "CLI exited with code $code"
    return null
}

/**
 * The message of a top-level `{"status":"error"|"failed", "error": …}` CLI envelope.
 *
 * Only a top-level `status` counts: command output routinely contains per-item
 * `"status":"error"` entries (a crawl page that failed), and treating those as the
 * command's own verdict would fail a successful crawl.
 */
internal fun cliStatusErrorMessage(stdout: String): String? {
    val trimmed = stdout.trim()
    if (!trimmed.startsWith("{") || !trimmed.contains("\"status\"")) return null
    val root = runCatching { pulsarObjectMapper().readTree(trimmed) }.getOrNull() ?: return null
    if (!root.isObject) return null
    val status = root.get("status")?.asText()?.trim()?.lowercase() ?: return null
    if (status != "error" && status != "failed") return null
    val error = root.get("error")
    val message = when {
        error == null -> null
        error.isTextual -> error.asText()
        else -> error.get("message")?.asText() ?: error.get("detail")?.asText()
    }
    return message?.takeIf { it.isNotBlank() } ?: "status=$status"
}

/**
 * Format one finished `b4.run` for the model: its output, prefixed with a `[fail]`
 * line and an actionable hint when the invocation failed.
 *
 * @param workingDir the directory relative paths resolved against — included in the
 *   path hint, because "not found" without the lookup root is what made a live run
 *   rewrite a correct relative path four times.
 * @param timingVisible append the CLI's `[timing]` segment line (E-4); off by default
 *   so the harness's own numbers do not ride along in every result.
 */
internal fun classifyCliResult(
    result: CliResult,
    method: String,
    workingDir: Path? = null,
    timingVisible: Boolean = false,
): String {
    val timing = result.timing?.takeIf { timingVisible }?.format()
    val text = result.toModelText()
    val reason = cliFailureReason(result) ?: return if (timing == null) text else "$text\n$timing"
    val hints = buildList {
        if (result.timedOut) {
            add(
                "the command did not finish in ${result.durationMs}ms: raise timeoutSeconds " +
                    "(max 600), or split the work into shorter commands (or one script) that " +
                    "each finish sooner"
            )
        }
        if (result.exitCode != null && result.exitCode != 0 && looksLikeMissingPath(text)) {
            val where = workingDir?.toAbsolutePath()?.normalize()?.toString() ?: "(unknown)"
            add("relative paths resolve against the b4.run working directory: $where")
        }
        if (looksLikeEvaluateDeadline(text)) {
            add(
                "a single page-side evaluate has a fixed 30s driver deadline " +
                    "(No response | Runtime.evaluate | PT30S) that timeoutSeconds cannot widen: " +
                    "wait server-side with `wait <ms>`, `wait --selector <css> --timeout <ms>` or " +
                    "`wait --fn '<expr>' --timeout <ms>`, or poll with short eval calls"
            )
        }
        if (result.aborted) add("the job was cancelled; re-running it will do the same unless the cause is fixed")
    }
    val hintLine = hints.joinToString("\n").takeIf { it.isNotBlank() }?.let { "\n[hint] $it" } ?: ""
    val timingLine = timing?.let { "\n$it" } ?: ""
    return b4FailureText(method, reason, text + hintLine + timingLine)
}

/** True when the output reads like a path-resolution failure. */
private fun looksLikeMissingPath(text: String): Boolean {
    val lower = text.lowercase()
    return lower.contains("not found") || lower.contains("no such file") || lower.contains("cannot find")
}

/**
 * True when the output reports the driver's fixed 30s page-evaluate deadline.
 *
 * `Runtime.evaluate` gets a 30s CDP deadline that neither `timeoutSeconds` nor the CLI's
 * `--timeout` can widen: a 35s page-side sleep inside `eval --await` always ends as
 * `No response | Runtime.evaluate | (PT30S)` (2026-10-29 Gate, F14). The hint must point
 * at server-side waits, not at a bigger timeout.
 */
internal fun looksLikeEvaluateDeadline(text: String): Boolean {
    val lower = text.lowercase()
    return (lower.contains("runtime.evaluate") && lower.contains("no response")) || lower.contains("pt30s")
}

/**
 * A job that ended FAILED/CANCELLED must not read as a successful result: `wait`
 * returning partial output with no verdict was why a live run re-crawled 20 pages.
 */
internal fun jobStateFailure(method: String, id: String, state: String, text: String): String {
    val failed = state.equals("FAILED", true) || state.equals("CANCELLED", true)
    if (!failed) return text
    return b4FailureText(method, "job $id ended $state", text)
}

/**
 * Refusal text when [args] would read a file outside [workspace], or null when allowed.
 *
 * `coding.*` file tools and `coding.shell` obey the workspace boundary, but the browser
 * could still open `file:///D:/…` and the agent could `upload` any absolute path — a live
 * run used exactly that to reach a fixture the file tools refused (D4, 2026-10-28). With
 * `browser4.agent.allowExternalAccess=true` the operator opted in and nothing is refused.
 *
 * Relative paths (resolved in the workspace) and paths inside it are always allowed, and so is a
 * path inside a folder granted with `agent run --add-dir` ([additionalDirs]): that folder is part of
 * this task's boundary, so the CLI surface must agree with the coding tools.
 *
 * Write destinations count as well: `htmlsnapshot query --output-file`, crawl
 * `--output-file`, `har stop --path` and the `-o` short alias are written straight to
 * disk by the CLI, so a browsing-only task must not be able to drop a file outside the
 * workspace just because the `b4` domain is ungated.
 */
internal fun externalPathRefusal(
    args: String,
    workspace: Path?,
    allowExternalAccess: Boolean,
    additionalDirs: Collection<Path> = emptyList(),
): String? {
    if (allowExternalAccess) return null
    val root = workspace?.toAbsolutePath()?.normalize()
    val addedRoots = additionalDirs.map { it.toAbsolutePath().normalize() }

    val candidates = buildList {
        FILE_URL.findAll(args).forEach { match ->
            val separators = match.groupValues[1]
            val rest = match.groupValues[2]
            // Keep the shape the URL names: `file:///abs` is one absolute root (`/abs`),
            // `file://host/share` is the UNC form, `file:rel` stays relative. Dropping the
            // separators made `file:///tmp/x` look relative on a POSIX host, so the guard let a
            // real absolute path through there while refusing the same URL on Windows.
            add(
                when {
                    separators.length == 2 -> "//$rest"
                    separators.isNotEmpty() -> "/$rest"
                    else -> rest
                }
            )
        }
        UPLOAD_ARG.findAll(args).forEach { match ->
            val value = match.groupValues.drop(1).firstOrNull { it.isNotBlank() } ?: return@forEach
            add(value)
        }
        WRITE_PATH_ARG.findAll(args).forEach { match ->
            val value = match.groupValues.drop(1).firstOrNull { it.isNotBlank() } ?: return@forEach
            add(value)
        }
    }

    for (raw in candidates) {
        val path = pathOfFileReference(raw) ?: continue
        if (!path.isAbsolute) continue
        val normalized = path.toAbsolutePath().normalize()
        if (root != null && normalized.startsWith(root)) continue
        if (addedRoots.any { normalized.startsWith(it) }) continue
        return PermissionAudit.format(
            tool = "b4.run",
            code = PermissionAudit.CODE_PATH_OUTSIDE_WORKSPACE,
            detail = "'$raw' is outside the workspace",
            hint = "use a path inside the workspace (relative paths resolve there, and task inputs " +
                "are copied to .b4inputs/), or inside a folder granted with `agent run --add-dir` " +
                "(coding.permissions lists them); external access is disabled for this task",
        )
    }
    return null
}

/**
 * CLI subcommands that end the backend this task runs in, or mutate the installation
 * underneath it.
 *
 * `close` is deliberately **absent**: closing one session is the documented anti-bot step
 * (`close`, then `open --headed` with the same `-s`). Only the whole-backend variants are
 * blocked, plus installation/state rewrites an agent run must not perform on itself.
 */
private val B4_LIFECYCLE_COMMANDS = setOf(
    "stop", "close-all", "kill-all", "install", "uninstall", "upgrade", "delete-data",
    // Skill management deploys files outside the workspace and registers executable skills, so a
    // run may not rewrite its own skill surface mid-task (`b4.run("skill install --path …")`).
    "skill-install", "skill-uninstall", "skill-reload",
)

/** `skill <verb>` is the spaced form of the `skill-<verb>` commands blocked above. */
private val B4_SKILL_MUTATING_VERBS = setOf("install", "uninstall", "reload")

/**
 * MCP tools that deploy, remove or reload a skill. They are reachable through the CLI's
 * generic `tool call` passthrough, which the `skill <verb>` guard above does not cover
 * (`b4.run("tool call skill_install --json '{...}'")` starts with `tool`).
 */
private val B4_OPERATOR_MCP_TOOLS = setOf("skill_install", "skill_uninstall", "skill_reload")

/**
 * Commands that leave the CLI and enter the backend over HTTP: `code` (coding tools on the
 * server workspace), `tool call` (any MCP tool) and `plugin` (plugin domains). The subprocess
 * carries no access preset, so the backend answers with its own server-wide policy — under a
 * narrowed task preset these routes would silently escape it.
 */
private val B4_DIRECT_MCP_COMMANDS = setOf("code", "tool", "tool-call", "plugin")

/** Global CLI flags that consume the next token, so it is not mistaken for the subcommand. */
internal val B4_GLOBAL_FLAGS_WITH_VALUE = setOf("-s", "--session", "--server", "--timeout", "--proxy")

/** `tool call` flags that consume the next token, so the tool name is not mistaken for a flag. */
private val B4_TOOL_CALL_VALUE_FLAGS = setOf("--json")

/** The subcommand of a `b4.run` argument string, plus the tokens that follow it. */
private data class B4Invocation(val command: String, val rest: List<String>)

/**
 * The shell tokens of a command string: cut at whitespace outside quotes, quotes kept.
 *
 * A quoted payload stays one token — `type e5 "see --help"` holds no `--help` token, the same
 * argv the CLI itself sees — and a value with spaces stays one too (`-s "my session"`).
 */
internal fun shellTokens(text: String): List<String> {
    val tokens = mutableListOf<String>()
    val current = StringBuilder()
    var quote: Char? = null
    fun endToken() {
        if (current.isNotEmpty()) tokens += current.toString()
        current.setLength(0)
    }
    for (c in text) {
        when {
            quote != null -> {
                if (c == quote) quote = null
                current.append(c)
            }
            c == '\'' || c == '"' -> {
                quote = c
                current.append(c)
            }
            c.isWhitespace() -> endToken()
            else -> current.append(c)
        }
    }
    endToken()
    return tokens
}

private fun parseB4Invocation(args: String): B4Invocation? {
    // Global flags (e.g. `-s work1`) precede the subcommand; skip them and their values.
    val words = shellTokens(args).map { it.trim('"', '\'') }
    var i = 0
    while (i < words.size && words[i].startsWith("-")) {
        if (words[i] in B4_GLOBAL_FLAGS_WITH_VALUE) i++
        i++
    }
    val command = words.getOrNull(i)?.lowercase() ?: return null
    return B4Invocation(command, words.drop(i + 1))
}

/** Positional tokens after the subcommand, skipping flags and the values they consume. */
private fun positionals(rest: List<String>, valueFlags: Set<String>): List<String> {
    val out = mutableListOf<String>()
    var i = 0
    while (i < rest.size) {
        val token = rest[i]
        if (token.startsWith("-")) {
            if (token in valueFlags) i++
            i++
            continue
        }
        out += token
        i++
    }
    return out
}

/** `skill.install`, `skill-install` and `skill_install` all name the same MCP tool. */
private fun normalizeMcpToolName(raw: String?): String? =
    raw?.lowercase()?.replace('.', '_')?.replace('-', '_')

/**
 * Refuse `b4.run` invocations that would stop the backend running this agent task.
 *
 * Why: `b4.run` forwards raw CLI arguments, so `b4.run("stop")` terminates the very
 * process executing the task. A live supervision run (Amazon top-20, 2026-10-28) did
 * exactly that while "fixing" an unrelated browser failure: the JVM exited, the task was
 * reported as `server restarted`, and the real cause — its own `stop` — was lost.
 * Installation/state rewrites (`install`, `uninstall`, `upgrade`, `delete-data`,
 * `close-all`, `kill-all`, `doctor --fix`) are blocked for the same reason: an agent run
 * may not rewrite the runtime it is executing from. Skill management (`skill install`,
 * `skill uninstall`, `skill reload`, in both spaced and kebab form, and the same tools
 * reached through `tool call`) is blocked as well: it deploys files outside the workspace
 * and registers executable skills.
 *
 * @param args the raw `b4.run(args=...)` string, as forwarded to the CLI
 * @return a structured `PERMISSION_DENIED` refusal, or null when the command is allowed
 */
internal fun b4CliLifecycleRefusal(args: String): String? {
    val invocation = parseB4Invocation(args) ?: return null
    val command = invocation.command
    val rest = invocation.rest
    // `--help` is read-only: a task may ask what a lifecycle command does before reporting
    // it as a blocker.
    if (rest.any { it.equals("--help", ignoreCase = true) || it == "-h" }) return null
    val mutatingDoctor = command == "doctor" && rest.any { it.equals("--fix", ignoreCase = true) }
    // `skill install|uninstall|reload` is the spaced form the CLI accepts; block it like the
    // kebab command so a spaced invocation cannot slip past the lifecycle list.
    val mutatingSkill = command == "skill" && rest.firstOrNull()?.lowercase() in B4_SKILL_MUTATING_VERBS
    // `tool call <name>` is the spaced form of `tool-call <name>`; both reach every MCP tool.
    val toolCallArgs = positionals(rest, B4_TOOL_CALL_VALUE_FLAGS)
    val mcpTool = when {
        command == "tool" && toolCallArgs.firstOrNull()?.equals("call", ignoreCase = true) == true ->
            toolCallArgs.getOrNull(1)
        command == "tool-call" -> toolCallArgs.firstOrNull()
        else -> null
    }
    val operatorTool = normalizeMcpToolName(mcpTool) in B4_OPERATOR_MCP_TOOLS
    if (command !in B4_LIFECYCLE_COMMANDS && !mutatingDoctor && !mutatingSkill && !operatorTool) return null

    val blocked = when {
        mutatingDoctor -> "doctor --fix"
        mutatingSkill -> "skill ${rest.first().lowercase()}"
        operatorTool -> "tool call ${mcpTool?.lowercase()}"
        else -> command
    }
    return PermissionAudit.format(
        tool = "b4.run",
        code = PermissionAudit.CODE_COMMAND_NOT_ALLOWED,
        detail = "'$blocked' is blocked inside an agent run — it stops or rewrites the backend " +
            "executing this task",
        hint = "run lifecycle/installation commands outside the task (before or after it), and " +
            "report the blocker in system.taskComplete(problems=[...]) instead",
    )
}

/**
 * Refuse `b4.run` commands that re-enter the backend without the task's access preset.
 *
 * Why: `code`, `tool call` and `plugin` are executed by the CLI subprocess, which is started
 * with the task workspace but **no preset**. The backend therefore applies its own
 * server-wide policy, so under e.g. `access=read` a task could still write files or run
 * plugin tools through `b4.run("code write …")` — the preset would be silently escaped.
 * Full access keeps the old behaviour: there the server policy and the task policy agree.
 *
 * @param args the raw `b4.run(args=...)` string, as forwarded to the CLI
 * @param policy the policy in force for the current task
 * @return a structured `PERMISSION_DENIED` refusal, or null when the command is allowed
 */
internal fun b4CliPolicyRefusal(args: String, policy: AgentAccessPolicy): String? {
    if (policy.preset == AccessPreset.FULL) return null
    val command = parseB4Invocation(args)?.command ?: return null
    if (command !in B4_DIRECT_MCP_COMMANDS) return null
    return PermissionAudit.format(
        tool = "b4.run",
        code = PermissionAudit.CODE_COMMAND_NOT_ALLOWED,
        detail = "'$command' bypasses the task access preset '${policy.preset.id}': the CLI " +
            "subprocess carries no preset, so the backend would apply its own server-wide policy",
        hint = "use the gated tools instead (coding.* stays available within the task workspace " +
            "under this preset)",
    )
}

/**
 * Per-task state of the browser channel-selection gate.
 *
 * A browsing task picks the browser channel it drives with `b4.selectChannel` before
 * `b4.run` may run anything but read-only probes ([b4CliChannelRefusal]). The
 * task runner arms one instance when the task starts and clears it when the task ends: the
 * companion agent is shared, so a previous task's choice must never unlock the next one.
 *
 * @property environment the `browser4-cli discover` listing placed in the system prompt before
 *   the first model round; null until it was collected. A listing that could not be obtained
 *   is stored as `environment unavailable: …`, not as null, so it is not retried.
 * @property selection the channel the model selected, recorded once its command succeeded;
 *   null until then
 * @property taskId the task this state belongs to, used to key the structured decision record;
 *   null when the caller does not name one
 * @property onRecorded called once per successful selection, so the task's own step log gets
 *   the decision next to its tool calls. A callback rather than a dependency: this module
 *   cannot see the task runner that owns the log. Exceptions are swallowed — an audit sink
 *   that fails must not fail the task's browser call.
 */
class ChannelSelectionState(
    val taskId: String? = null,
    val onRecorded: ((ChannelSelection) -> Unit)? = null,
    /** Task-level login requirement (`agent run --require-login`), applied when selectChannel omits one. */
    val requiredLoginUrl: String? = null,
    /** With [requiredLoginUrl]: refuse to unlock the gate unless the login is verified. */
    val strictLogin: Boolean = false,
) {
    @Volatile
    var environment: String? = null

    /**
     * Time this task spent collecting [environment], ms (0 on a cross-task cache hit); null
     * until the collection ran. Recorded with the selection so the preflight cost is measurable
     * per task instead of inferred from logs.
     */
    @Volatile
    var environmentDurationMs: Long? = null

    @Volatile
    var selection: ChannelSelection? = null

    /**
     * True when this task selected `reuse` on a session with no bound browser.
     *
     * In that state a browser command would lazily launch headless Chrome, exactly what
     * `reuse` promises not to do; [B4CliToolExecutor] refuses those commands until the model
     * selects `open …` / `attach …`. Set by `selectChannel(reuse)` from the read-only
     * `session info` probe; cleared by any later successful `open`/`attach` selection.
     */
    @Volatile
    var reuseWithoutBrowser: Boolean = false
}

/**
 * The login measurement attached to a channel selection made with `requireLogin`.
 *
 * `verdict`/`confidence`/`level` are copied from `auth check`; `error` explains a measurement
 * that never produced a JSON verdict, so the model is not told "unknown" without a cause.
 */
data class LoginSelection(
    val host: String,
    val verdict: String,
    val confidence: String,
    val level: String? = null,
    val error: String? = null,
)

/**
 * A browser channel the model selected for a task.
 *
 * @property command the selecting command as given to `b4.selectChannel`
 *   (`reuse`, `attach …`, `open …`)
 * @property reason the model's statement of what in the task or the discovered environment
 *   makes this the channel — the audit record of the choice. Redacted before it reaches any
 *   sink ([SecretRedactor.redactProse]): the text is model prose and may quote the user, a URL
 *   parameter or a credential line.
 * @property action the operation, parsed from [command]: `reuse`, `attach` or `open`
 * @property target what the operation binds, parsed from [command] (a port, a channel, an
 *   endpoint); null for `reuse`, which binds nothing new
 * @property at when the selecting command succeeded
 * @property policyVersion the channel policy the decision was made under, carried along so
 *   every sink (the JSON log line, the task's step log) records the same fact
 * @property durationMs wall time of the selecting command, ms (0 for `reuse`, which runs
 *   nothing). Measured around the command, not reported by the model.
 * @property discoverMs time the task spent collecting the environment before the decision, ms;
 *   0 on a cache hit, null when it was not collected (e.g. a chat session)
 * @property login the read-only login measurement when the task declared `requireLogin`; null
 *   when it did not
 */
data class ChannelSelection(
    val command: String,
    val reason: String,
    val action: String = channelSelectionAction(command),
    val target: String? = channelSelectionTarget(command),
    val at: Instant = Instant.now(),
    val policyVersion: String = CHANNEL_POLICY_VERSION,
    val durationMs: Long = 0,
    val discoverMs: Long? = null,
    val login: LoginSelection? = null,
)

/** Version of the channel-selection policy a decision was made under. */
internal const val CHANNEL_POLICY_VERSION = "1.0"

/** The operation a selecting command performs: `reuse`, `attach`, `open` or `unknown`. */
internal fun channelSelectionAction(command: String): String =
    parseB4Invocation(command)?.command ?: "unknown"

/**
 * What a selecting command binds, as `<kind>:<value>` — `cdp:34265`,
 * `extension:msedge`, `managed:chrome` — or null when it binds nothing new (`reuse`).
 *
 * Derived from the command instead of being declared by the model: the record has to describe
 * what actually ran, not what the model said it meant.
 */
internal fun channelSelectionTarget(command: String): String? {
    val invocation = parseB4Invocation(command) ?: return null
    val rest = invocation.rest

    fun valueOf(flag: String): String? {
        val index = rest.indexOf(flag)
        return if (index >= 0) rest.getOrNull(index + 1)?.takeIf { !it.startsWith("-") } else null
    }

    return when (invocation.command) {
        "attach" -> when {
            "--cdp" in rest -> "cdp:" + (valueOf("--cdp") ?: "default")
            "--endpoint" in rest -> "endpoint:" + (valueOf("--endpoint") ?: "default")
            "--extension" in rest -> "extension:" + (valueOf("--extension") ?: "default")
            else -> null
        }
        "open" -> "managed:" + (valueOf("--channel") ?: "chrome")
        else -> null
    }
}

/**
 * The structured decision record of one channel selection, as a JSON line.
 *
 * `reason` is free text and cannot be counted; the record adds the parts a policy regression or
 * an audit can group by (action, target, policy version, task). Nothing here is inferred about
 * the task — fields the runtime cannot observe are left out rather than guessed.
 */
internal fun channelSelectionRecord(
    taskId: String?,
    selection: ChannelSelection,
): Map<String, Any> = linkedMapOf(
    "policyVersion" to selection.policyVersion,
    "taskId" to (taskId ?: ""),
    "selection" to linkedMapOf<String, Any>(
        "action" to selection.action,
        "target" to (selection.target ?: ""),
        "command" to selection.command,
        "durationMs" to selection.durationMs,
    ).apply {
        selection.login?.let { login ->
            put(
                "login",
                linkedMapOf<String, Any>(
                    "host" to login.host,
                    "verdict" to login.verdict,
                    "confidence" to login.confidence,
                    "level" to (login.level ?: ""),
                ),
            )
        }
    },
    "reason" to selection.reason,
    "at" to selection.at.toString(),
    "discoverMs" to (selection.discoverMs ?: 0L),
)

/**
 * Seconds the `discover` run that collects the browser environment may take.
 *
 * The process manager enforces it as the command's own deadline: a slow listing is killed
 * and whatever it printed so far is kept.
 */
internal const val CHANNEL_ENVIRONMENT_TIMEOUT_SECONDS = 30L

/**
 * Outer bound on collecting the browser environment, past the command's own deadline.
 *
 * Covers the process teardown, so a `discover` killed at its deadline still delivers its
 * partial listing, and guarantees the first model round is never delayed indefinitely.
 */
internal const val CHANNEL_ENVIRONMENT_HARD_TIMEOUT_MS = 45_000L

/**
 * Characters of the `discover` listing kept for the system prompt.
 *
 * The agent preflight asks for `--no-recommend`, so the cut no longer has to reserve room for
 * the recommendation block; the cap is a token budget, not a guarantee, so the rules stay
 * well-formed when it still cuts. Each CDP browser contributes a `CDP`/`SITE_AUTH` line plus
 * up to three printed open-page URLs (`SITE_AUTH` still sees the five collected ones), and
 * 4,000 characters were exhausted by three browsers.
 */
internal const val CHANNEL_ENVIRONMENT_MAX_CHARS = 6_000

/**
 * How long a collected `discover` listing may serve a later task in the same session.
 *
 * The listing costs ~1.7 s on a machine with a couple of CDP browsers, and it is collected
 * before the first model request of every browsing task. A short TTL is enough to make
 * consecutive tasks pay it once, while staying fresh enough for channel selection: browsers
 * and managed sessions change on a human timescale, not a sub-minute one. The cache is also
 * invalidated whenever a task binds or releases a browser (`attach`, `open`, `close`).
 */
internal const val CHANNEL_ENVIRONMENT_CACHE_TTL_MS = 30_000L

/** Read-only CLI probes a task may run before it has selected its browser channel. */
private val B4_CHANNEL_PROBE_COMMANDS = setOf("discover", "list", "status", "version", "help", "session")

/** `auth check` prints JSON; these read only the three fields the selection record needs. */
private val LOGIN_VERDICT_RE = Regex("\"verdict\"\\s*:\\s*\"(verified|absent|unknown)\"")
private val LOGIN_CONFIDENCE_RE = Regex("\"confidence\"\\s*:\\s*\"(high|medium|low)\"")
private val LOGIN_LEVEL_RE = Regex("\"level\"\\s*:\\s*\"(L0|L1|L2)\"")

/**
 * The typed `[channel-failure code=…]` line appended to a failed `b4.selectChannel` result.
 *
 * Why: a model that reads only "attach failed" retries by trying a different browser, which is
 * exactly the substitution the policy forbids — a technical connection failure may be retried on
 * the same channel, an authorization failure may not be routed around. The classification is
 * derived from the CLI's own output; when nothing matches, the code is generic rather than
 * guessed.
 *
 * @param failureText the failed selection result, as returned to the model
 * @return the appended block, always non-empty for a failure
 */
internal fun channelSelectionFailureAnnotation(failureText: String): String {
    val text = failureText.lowercase()
    val (code, guidance) = when {
        text.contains("already exists") || text.contains("already in use") ||
            text.contains("is busy") || text.contains("session slot") ->
            "RESOURCE_BUSY" to "release the slot with `close`, or bind a named session (`-s <name>`) " +
                "and select that"
        // Only an explicit "missing there" is a confirmed-absent relay. A bare
        // word like "installed" must NOT count: an attach timeout used to say
        // "must be installed and enabled in <browser>" and was therefore
        // reported as AUTH_INSUFFICIENT even when the extension was installed
        // and merely did not answer (issue #669).
        text.contains("extension") && (text.contains("not detected") ||
            text.contains("not installed") || text.contains("not found") ||
            text.contains("no browser profile")) ->
            "AUTH_INSUFFICIENT" to "the extension relay is missing in that browser; the error " +
                "names any browser that does have it (`attach --extension <channel>`), otherwise " +
                "install the Browser4 Extension there or choose a channel that already holds the login"
        text.contains("unsupported") || text.contains("unknown channel") ||
            text.contains("not a supported") || text.contains("no such browser") ->
            "CHANNEL_NOT_FOUND" to "run `discover` again and choose from what the new listing shows"
        text.contains("refused") || text.contains("timed out") || text.contains("timeout") ||
            text.contains("could not connect") || text.contains("failed to connect") ||
            text.contains("unreachable") || text.contains("connection") ->
            "CDP_CONNECTION_FAILED" to "technical: re-probe with `discover`, then retry the same " +
                "channel — never substitute another browser for one the task or the user named"
        else -> "CHANNEL_SELECTION_FAILED" to "read the error above and fix the command; the gate " +
            "stays closed until a selection succeeds"
    }
    return "\n[channel-failure code=$code] $guidance. The gate stays closed until this call succeeds."
}

/**
 * The typed `[login-check code=…]` line appended to a successful selection made with
 * `requireLogin`.
 *
 * `AUTH_UNVERIFIED` is a warning: the browser was bound, but the login state was not measured
 * (or was ambiguous). It must not be read as "logged out", and it must not make the model swap
 * browsers to make the warning go away. `AUTH_INSUFFICIENT` is the confirmed-absent case.
 */
internal fun loginCheckAnnotation(login: LoginSelection?): String {
    if (login == null || login.verdict == "verified") return ""
    val insufficient = login.verdict == "absent" && login.confidence == "high"
    val code = if (insufficient) {
        PermissionAudit.CODE_AUTH_INSUFFICIENT
    } else {
        PermissionAudit.CODE_AUTH_UNVERIFIED
    }
    val level = login.level?.let { " level=$it" }.orEmpty()
    val cause = login.error?.takeIf { it.isNotBlank() }
        ?.let { " cause=${SecretRedactor.redactProse(it)}" }
        .orEmpty()
    val guidance = if (insufficient) {
        "the browser is confirmed not logged in; choose a channel that already holds the login " +
            "(with a new reason) or report it. Do not drive this one as authenticated."
    } else {
        "the task declared a login on ${login.host}, but the state is " +
            "${login.verdict}/${login.confidence}. This is a warning, not a denial: do not claim " +
            "the browser is logged in; verify with `b4.run(\"auth check --url ... --probe-url ...\")` " +
            "or by running the task; do not silently swap browsers."
    }
    return "\n[login-check code=$code host=${login.host} verdict=${login.verdict} " +
        "confidence=${login.confidence}$level]$cause $guidance"
}

/**
 * The strict-mode refusal for a selection whose declared login is not verified.
 *
 * The bind command itself succeeded, but the task declared that it cannot run without a
 * login; recording the selection would open the gate. The gate therefore stays closed until
 * the caller chooses a channel that holds the login (or explicitly changes the requirement).
 */
internal fun strictLoginRefusal(login: LoginSelection): String {
    val insufficient = login.verdict == "absent" && login.confidence == "high"
    val code = if (insufficient) {
        PermissionAudit.CODE_AUTH_INSUFFICIENT
    } else {
        PermissionAudit.CODE_AUTH_UNVERIFIED
    }
    val cause = login.error?.takeIf { it.isNotBlank() }
        ?.let { " cause=${SecretRedactor.redactProse(it)}" }
        .orEmpty()
    return PermissionAudit.format(
        tool = "b4.selectChannel",
        code = code,
        detail = "the task requires a verified login on ${login.host}, but the selected browser " +
            "reports ${login.verdict}/${login.confidence}$cause. The selection was not recorded, " +
            "so the channel gate stays closed.",
        hint = "close the browser just bound if you do not need it, then choose a channel that " +
            "already holds the login with a new reason; or verify this one with " +
            "`b4.run(\"auth check --url ... --probe-url ...\")` before retrying. Do not proceed " +
            "as if it were authenticated.",
    )
}

/**
 * The program `b4.run` forwards to: a second one on the line is a second command. `b4` is the
 * short name the installers create next to the binary.
 */
private val B4_PROGRAM_NAMES = setOf("browser4-cli", "b4w", "b4")

/**
 * Refuse a `b4.run` step (or a step of the `batch --json` payload on its stdin) that must not
 * run before the task selected its browser
 * channel.
 *
 * Why: the first `b4.run("goto …")` of a task used to launch a fresh headless Chrome on the
 * unnamed session slot — whether to attach first, and which session already held the login,
 * was left to the model remembering to discover the environment. Two rules now apply:
 *
 * - until `b4.selectChannel` succeeded, everything is refused except read-only probes
 *   (`discover`, `attach --list`, `list`, `status`, `version`, `help`, `auth check`, any
 *   `--help`) and `close` (the documented way to release the unnamed slot before a switch);
 * - `attach` (other than `--list`) and `open` are refused **always**, before and after a
 *   selection: binding a browser is what `b4.selectChannel` is for, so the first choice and
 *   every later switch carry a reason.
 *
 * Both rules hold for a command chain too. `b4.run` hands its arguments to a shell when they
 * contain shell metacharacters, so `discover ; browser4-cli goto …` is a probe to a guard that
 * reads only the first command and two commands to the shell. The line is therefore cut into
 * segments first ([shellSegments]) and every CLI invocation on it is judged; before a
 * selection a chain is refused outright, after one it runs as usual unless one of its commands
 * binds a browser.
 *
 * This function decides only for a task that has the gate armed; a task without one (coding
 * tasks, the switch turned off) must not call it — there, a `null` selection would read as
 * "not selected yet" and refuse everything.
 *
 * @param args the raw command string, as forwarded to the CLI
 * @param selection the channel the model selected for the current task, or null when it did not
 * @return a structured `PERMISSION_DENIED` refusal, or null when the command is allowed
 */
internal fun b4CliChannelRefusal(args: String, selection: ChannelSelection?): String? {
    val segments = shellSegments(args)
    val words = segments.flatMap(::shellTokens).map { it.trim('"', '\'') }
    val invocations = segments.flatMap(::b4InvocationsOf)
    val chained = segments.size > 1 || invocations.size > 1

    fun bindingRefusal(command: String): String = PermissionAudit.format(
        tool = "b4.run",
        code = PermissionAudit.CODE_COMMAND_NOT_ALLOWED,
        detail = "'$command' is refused inside an agent run: binding a browser is what " +
            "b4.selectChannel does, and it must carry a reason",
        hint = "call b4.selectChannel(command=\"$command …\", reason=\"<what in the task or " +
            "the environment makes this the channel>\") instead — the first choice and every " +
            "later switch go through it",
    )

    if (!chained) {
        val invocation = invocations.singleOrNull()
        val command = invocation?.command
        val rest = invocation?.rest ?: emptyList()
        // Asking what a command does is read-only, whatever the command is. Only a real
        // `--help` token counts: inside a quoted payload it is text.
        val asksForHelp = words.any { it.equals("--help", ignoreCase = true) || it == "-h" }
        val listOnly = rest.any { it.equals("--list", ignoreCase = true) }
        // `auth check` is the read-only login probe; its kebab spelling is the same command.
        // A bare `auth` is not a whitelisted prefix, so an unknown/future `auth *` subcommand
        // stays refused.
        val authCheckOnly = command == "auth-check" ||
            (command == "auth" && rest.firstOrNull()?.equals("check", ignoreCase = true) == true)
        if (!asksForHelp && (command == "open" || (command == "attach" && !listOnly))) {
            return bindingRefusal(command!!)
        }
        if (selection != null) return null
        // `attach --list` describes the machine without binding anything: a probe.
        val probe = command == null || asksForHelp || command in B4_CHANNEL_PROBE_COMMANDS ||
            command == "close" || (command == "attach" && listOnly) || authCheckOnly
        if (probe) return null
        return PermissionAudit.format(
            tool = "b4.run",
            code = PermissionAudit.CODE_CHANNEL_NOT_SELECTED,
            detail = "no browser channel has been selected for this task, so '$command' cannot run yet",
            hint = "call b4.selectChannel(command=…, reason=…) first — `reuse` to stay on the task's " +
                "session, or `attach …` / `open …` to bind another browser — then continue. Until it " +
                "succeeds only read-only probes run: discover, attach --list, list, status, version, " +
                "auth check, help, any --help, and close",
        )
    }

    // A chain: every command on the line is judged, wherever it stands.
    invocations.firstOrNull { it.command == "open" || (it.command == "attach" && it.rest.none { flag -> flag.equals("--list", true) }) }
        ?.let { return bindingRefusal(it.command) }
    if (selection != null) return null
    return PermissionAudit.format(
        tool = "b4.run",
        code = PermissionAudit.CODE_CHANNEL_NOT_SELECTED,
        detail = "no browser channel has been selected for this task, so the command chain " +
            "'${invocations.firstOrNull()?.command ?: args.trim()}' … cannot run yet",
        hint = "call b4.selectChannel(command=…, reason=…) first, then one command per b4.run call — " +
            "a chain (`;`, `&`, `|` or `( … )`) hides its later commands from the gate, so it is " +
            "refused until the channel is selected; a `batch --json` command list on b4.run's stdin runs several commands",
    )
}

/**
 * The shell command segments of a `b4.run` argument string.
 *
 * Segments are cut at an unquoted `;`, `|`, `&`, `(`, `)` or line break, and an unquoted `#`
 * that starts a token comments out the rest of its line (PowerShell syntax, which is what
 * `b4.run` hands its arguments to on Windows; a parenthesised line runs as a command there,
 * `eval (browser4-cli open …)` included). Quotes are tracked — `'` and `"` — so a separator
 * inside a quoted payload (`eval "a || b"`) stays data. A backtick is not an escape here: the
 * process manager neutralises every backtick before the shell sees the line, so one is always
 * literal, and reading it as an escape could keep a string open past its real closing quote.
 *
 * @param args the raw command string
 * @return the non-blank segments in order; a plain command yields exactly one
 */
internal fun shellSegments(args: String): List<String> {
    val segments = mutableListOf<String>()
    val current = StringBuilder()
    var quote: Char? = null
    fun endSegment() {
        val text = current.toString().trim()
        if (text.isNotEmpty()) segments += text
        current.setLength(0)
    }
    var i = 0
    while (i < args.length) {
        val c = args[i]
        when {
            quote != null -> {
                if (c == quote) quote = null
                current.append(c)
            }
            c == '\'' || c == '"' -> {
                quote = c
                current.append(c)
            }
            c == ';' || c == '|' || c == '&' || c == '(' || c == ')' || c == '\n' || c == '\r' -> endSegment()
            c == '#' && (current.isEmpty() || current.last().isWhitespace()) -> {
                endSegment()
                while (i < args.length && args[i] != '\n' && args[i] != '\r') i++
                continue
            }
            else -> current.append(c)
        }
        i++
    }
    endSegment()
    return segments
}

/**
 * Every CLI invocation a command segment holds: its first command — or, when the segment
 * starts with a literal program name (`browser4-cli goto …`), the command after it — plus every
 * command a literal program name starts further down (`… ; b4 open …` on one line,
 * `pwsh -c "browser4-cli attach …"`, the name inside a quoted payload included).
 *
 * A program name right after a global flag is that flag's value, not a second command:
 * `-s b4 discover` names a session `b4` and runs `discover`.
 */
private fun b4InvocationsOf(segment: String): List<B4Invocation> {
    val words = segment.split(Regex("""\s+""")).filter { it.isNotEmpty() }
    val invocations = mutableListOf<B4Invocation>()
    if (programNameOf(words.firstOrNull() ?: "") !in B4_PROGRAM_NAMES) {
        parseB4Invocation(segment)?.let { invocations += it }
    }
    words.forEachIndexed { index, word ->
        val flagValue = index > 0 && words[index - 1] in B4_GLOBAL_FLAGS_WITH_VALUE
        if (programNameOf(word) in B4_PROGRAM_NAMES && !flagValue) {
            parseB4Invocation(words.drop(index + 1).joinToString(" "))?.let { invocations += it }
        }
    }
    return invocations
}

/** A word as a program name: unquoted, without its directory and script/binary suffix. */
private fun programNameOf(word: String): String =
    word.trim('"', '\'').lowercase()
        .substringAfterLast('/').substringAfterLast('\\')
        .replace(Regex("""\.(exe|cmd|bat|ps1|sh)$"""), "")

/**
 * Refuse a `b4.selectChannel` call whose command is not a channel selection, or whose reason
 * is missing.
 *
 * A selection is `reuse`, `open …` or `attach …` (a global flag such as `-s <name>` may
 * precede it). `attach --list` describes the machine without binding anything: it is a probe
 * that belongs in `b4.run`, not a channel. The reason is mandatory because it is the audit
 * record of the choice.
 *
 * @param command the raw `command` argument
 * @param reason the raw `reason` argument
 * @return a structured `PERMISSION_DENIED` refusal, or null when both are acceptable
 */
internal fun channelSelectionCommandRefusal(command: String, reason: String?): String? {
    fun invalid(detail: String, hint: String): String =
        PermissionAudit.format(tool = "b4.selectChannel", code = PermissionAudit.CODE_COMMAND_NOT_ALLOWED, detail = detail, hint = hint)

    val trimmed = command.trim()
    if (trimmed.isEmpty()) {
        return invalid(
            detail = "the channel command is empty",
            hint = "pass `reuse`, `attach …` or `open …`, optionally preceded by a global `-s <name>`",
        )
    }
    if (reason.isNullOrBlank()) {
        return invalid(
            detail = "the reason is empty — every channel choice is an audited decision",
            hint = "state what in the task or the discovered environment makes this the channel",
        )
    }
    val invocation = parseB4Invocation(trimmed) ?: return invalid(
        detail = "'$trimmed' does not select a browser channel",
        hint = "b4.selectChannel takes `reuse`, `attach <target> …` or `open <url> …` only",
    )
    val rest = invocation.rest
    // One channel command, no chain: `attach … ; browser4-cli stop` is two commands.
    val chained = shellSegments(trimmed).size > 1 || b4InvocationsOf(trimmed).size > 1
    val listOnly = rest.any { it.equals("--list", ignoreCase = true) }
    // Asking what a command does selects nothing.
    val asksForHelp = rest.any { it.equals("--help", ignoreCase = true) || it == "-h" }
    val selects = when (invocation.command) {
        "reuse" -> rest.isEmpty()
        "open" -> !asksForHelp && !chained
        "attach" -> !listOnly && !asksForHelp && !chained
        else -> false
    }
    if (!selects) {
        return invalid(
            detail = "'$trimmed' does not select a browser channel",
            hint = "b4.selectChannel takes ONE command: `reuse`, `attach <target> …` or `open <url> …`, " +
                "without `;`, `&`, `|`, `( … )` or a second call of the CLI — a URL with `&` or `;` " +
                "goes in quotes; `attach --list`, `--help` and other probes belong in b4.run",
        )
    }
    return null
}

/**
 * The system-prompt text for one `discover` outcome.
 *
 * A failure never costs the task its gate: the listing is replaced by a single
 * `environment unavailable: …` line and the model still has to select. A run killed at its
 * deadline keeps what it printed, marked as possibly partial.
 */
internal fun channelEnvironmentText(result: CliResult?): String {
    if (result == null) return "environment unavailable: discover did not finish in time"
    result.infraFailure?.let { return "environment unavailable: $it" }
    if (result.rejected) return "environment unavailable: too many concurrent b4.run calls"
    val text = clipEnvironment(result.toModelText().trim())
    // A run that failed with output (a panic on stderr) is not a listing: the failure is named
    // first, and what was printed follows for diagnosis. A run killed at its deadline is the
    // exception — what it printed is a listing, merely incomplete.
    if (!result.timedOut) {
        cliFailureReason(result)?.let { reason ->
            return "environment unavailable: $reason" + if (text.isEmpty()) "" else "\n$text"
        }
    }
    if (text.isEmpty()) {
        val exit = result.exitCode?.let { " (exit code $it)" } ?: ""
        return "environment unavailable: discover printed nothing$exit"
    }
    return if (result.timedOut) {
        "$text\n[discover timed out after ${CHANNEL_ENVIRONMENT_TIMEOUT_SECONDS}s — the listing may be partial]"
    } else {
        text
    }
}

/** What `discover` printed, cut to [CHANNEL_ENVIRONMENT_MAX_CHARS] for the system prompt. */
private fun clipEnvironment(text: String): String =
    if (text.length > CHANNEL_ENVIRONMENT_MAX_CHARS) text.take(CHANNEL_ENVIRONMENT_MAX_CHARS) + "\n…[truncated]" else text

/** `file:///D:/x`, `file://server/share/x` and plain paths, URL-decoded. */
private fun pathOfFileReference(raw: String): Path? {
    var value = raw.trim()
    if (value.startsWith("//")) {
        value = "//" + value.trimStart('/')
    }
    val decoded = runCatching { URLDecoder.decode(value, StandardCharsets.UTF_8) }.getOrDefault(value)
    val cleaned = if (decoded.length >= 3 && decoded[0] == '/' && decoded[2] == ':') {
        decoded.substring(1)
    } else {
        decoded
    }
    return runCatching { Path.of(cleaned) }.getOrNull()
}

private val FILE_URL = Regex("""file:(/*)([^"'\s]+)""", RegexOption.IGNORE_CASE)

/** `upload <ref> <path>` — the path is either quoted or a bare token. */
private val UPLOAD_ARG = Regex("""\bupload\s+\S+\s+(?:"([^"]+)"|'([^']+)'|(\S+))""", RegexOption.IGNORE_CASE)

/**
 * Write destinations the CLI writes straight to disk:
 * `--output-file <path>`, `--output-file=<path>`, crawl `--out`, `har stop --path <path>`
 * and the `-o` short alias (`htmlsnapshot query -o out.json`).
 */
private val WRITE_PATH_ARG = Regex(
    """(?:^|\s)(?:--output-file|--out|--path|-o)[\s=]+(?:"([^"]+)"|'([^']+)'|(\S+))""",
    RegexOption.IGNORE_CASE,
)
