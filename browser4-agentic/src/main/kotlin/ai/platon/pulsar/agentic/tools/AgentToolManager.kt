package ai.platon.pulsar.agentic.tools

import ai.platon.pulsar.agentic.AgenticSession
import ai.platon.pulsar.agentic.agents.BasicBrowserAgent
import ai.platon.pulsar.agentic.cli.CliBinaryResolver
import ai.platon.pulsar.agentic.common.AgentFileSystem
import ai.platon.pulsar.agentic.common.AgentShell
import ai.platon.pulsar.coding.AccessApprovals
import ai.platon.pulsar.coding.AccessApprovalsSnapshot
import ai.platon.pulsar.coding.AccessPreset
import ai.platon.pulsar.coding.AgentAccessPolicy
import ai.platon.pulsar.coding.CodingAgentFileSystem
import ai.platon.pulsar.coding.CodingAgentShell
import ai.platon.pulsar.coding.CodingComponents
import ai.platon.pulsar.coding.CodingWorkspace
import ai.platon.pulsar.coding.WorkspaceIsolation
import ai.platon.pulsar.coding.sandbox.ExecutionSandboxes
import ai.platon.pulsar.agentic.cli.CliStateEnv
import ai.platon.pulsar.agentic.model.*
import ai.platon.pulsar.agentic.skills.SkillContext
import ai.platon.pulsar.agentic.skills.SkillRegistry
import ai.platon.pulsar.agentic.skills.tools.SkillToolExecutor
import ai.platon.pulsar.agentic.skills.tools.SkillToolTarget
import ai.platon.pulsar.agentic.tools.builtin.*
import ai.platon.pulsar.agentic.tools.langchain4j.ToolSpecificationConverter
import ai.platon.pulsar.agentic.tools.specs.ToolCallSpecificationRenderer
import ai.platon.pulsar.common.getLogger
import ai.platon.pulsar.api.AbstractBrowser
import ai.platon.pulsar.api.AbstractWebDriver
import ai.platon.pulsar.api.WebDriver
import ai.platon.pulsar.chrome.Browser4WebDriver
import ai.platon.pulsar.chrome.PulsarWebDriver
import kotlinx.coroutines.delay
import java.nio.file.Path
import kotlin.time.Duration.Companion.milliseconds

class AgentToolManager constructor(
    val baseDir: Path,
    val agent: BasicBrowserAgent,
    initialWorkspaceRoot: Path = CodingWorkspace.workspaceRoot,
) {
    private val logger = getLogger(AgentToolManager::class)

    /** The active workspace root. Rebindable via [rebindWorkspace] for
     *  `agent run --fresh-workspace`; [codingShell], [codingFs] and
     *  [codingTarget] are rebuilt to point at the new root. The `b4` executor reads
     *  the root from the shell at dispatch time, so it cannot go stale. */
    @Volatile
    var workspaceRoot: Path = initialWorkspaceRoot
        private set

    /**
     * Whether [workspaceRoot] was named by the caller (`agent run --workspace <dir>`) instead of
     * being chosen by the task runner.
     *
     * An explicit workspace is used **in place** and belongs to the caller, so it is never
     * provisioned as a coding mirror: linking the backend checkout's reactor modules into a
     * caller-named directory would put the repo's module entries into a data corpus the user
     * simply pointed the task at. Reset by every [rebindWorkspace] call, so a previous task's
     * choice cannot leak into the next one.
     */
    @Volatile
    var workspaceExplicit: Boolean = false
        private set

    /**
     * The access policy for the coding domain.
     *
     * Replaced per task by [applyAccessPolicy] (from `command.run(access=…)`) and restored by
     * [resetAccessPolicy] when the task ends: the companion agent is shared across tasks, so a
     * previous task's grant must never leak into the next one.
     */
    @Volatile
    var accessPolicy: AgentAccessPolicy = AgentAccessPolicy.serverDefault
        private set

    /**
     * The operator approval queue for the current task (plan P4-1), or `null` when no approval
     * channel is attached.
     *
     * Rebuilt per task by [applyAccessPolicy]: the companion agent is shared, so a previous task's
     * pending requests must never become approvable by the next one.
     */
    @Volatile
    var accessApprovals: AccessApprovals? = null
        private set

    /**
     * The question queue of the current task (`system.askUser`), or `null` while no task is
     * running.
     *
     * Built per task by [beginUserQuestions] and dropped by [resetUserQuestions]: the
     * companion agent is shared, so a previous task's question must never be answerable by
     * (or appear in) the next one.
     */
    @Volatile
    var userQuestions: UserQuestions? = null
        private set

    /**
     * The most recently finished task's approval snapshot, or `null` before any task ends.
     *
     * [resetAccessPolicy] drops [accessApprovals], and without a snapshot a terminal
     * `GET /api/agent/{taskId}/access` (used by the CLI's non-TTY end-of-session summary) would
     * 404 and lose the pending list. Exactly one snapshot is kept — replaced on every task end —
     * so this stays bounded.
     */
    @Volatile
    var lastCompletedApprovals: AccessApprovalsSnapshot? = null
        private set

    /**
     * Per-task state of the browser channel-selection gate, or `null` while no task has it armed.
     *
     * Armed by the task runner when a browsing task starts ([armChannelSelection]) and cleared
     * when it ends ([clearChannelSelection]): the companion agent is shared across tasks, so a
     * previous task's channel choice must never unlock the next one. Read lazily — the `b4`
     * executor's gate, the coding shell's veto and the system prompt all follow the live value.
     */
    @Volatile
    var channelSelection: ChannelSelectionState? = null
        private set

    /** Gate states keyed by [ai.platon.pulsar.agentic.context.ChannelRunToken.runId]. */
    private val channelSelections = java.util.concurrent.ConcurrentHashMap<String, ChannelSelectionState>()

    /** Upper bound for polling document.readyState after a navigation-triggering action. */
    private val navigationPollTimeoutMillis = 30_000L

    /** Interval between document.readyState polls while waiting for a navigation. */
    private val navigationPollIntervalMillis = 200L

    /**
     * Timeout for waiting on the body element once the document became ready.
     * The body must already exist at that point, so a short budget is enough —
     * the poll above already consumed the main navigation timeout.
     */
    private val navigationDomReadyTimeoutMillis = 10_000L

    /**
     * Custom tool targets registry, mapping domain names to their corresponding target objects.
     * Users can register custom targets here for their custom tool executors.
     */
    private val _customTargets = mutableMapOf<String, Any>()

    val session: AgenticSession get() = agent.session
    val driver: WebDriver get() = session.getOrCreateBoundDriver()
    val fs: AgentFileSystem = AgentFileSystem(baseDir)
    val shell: AgentShell = AgentShell(baseDir)

    /** Enhanced coding shell for dev tools (git, cargo, mvn, npm, etc.) */
    var codingShell: CodingAgentShell = buildCodingShell(initialWorkspaceRoot)
        private set
    /** Enhanced coding file system for full filesystem access */
    var codingFs: CodingAgentFileSystem = buildCodingFs(initialWorkspaceRoot)
        private set
    /** Composite target for the coding domain. Rebuilt alongside the shell/fs
     *  on [rebindWorkspace] so tool dispatch always targets the active root. */
    var codingTarget: CodingToolExecutor.Target = buildCodingTarget(initialWorkspaceRoot)
        private set
    /** CLI tool executor for browser4-cli integration (domain `b4`); workspace-free (see [buildB4CliExecutor]) */
    var b4CliExecutor: B4CliToolExecutor = buildB4CliExecutor()
        private set

    val system: SystemToolExecutor = SystemToolExecutor(this)

    val skillContext: SkillContext by lazy {
        SkillContext(
            sessionId = agent.uuid.toString(),
            sharedResources = mutableMapOf(
                "session" to session,
                "agent" to agent,
                "tab" to driver,
                "driver" to driver,
            ),
        )
    }
    val skillTarget: SkillToolTarget by lazy { SkillToolTarget(skillContext, SkillRegistry.instance) }
    val skills: SkillToolExecutor = SkillToolExecutor(
        accessPolicy = { accessPolicy },
        workspace = { workspaceRoot },
        // Same resolution the coding shell uses: an operator's explicit backend wins, otherwise the
        // mode's chain. `null`/off keeps the historical launch for skill scripts.
        sandbox = { runCatching { ai.platon.pulsar.coding.CodingComponents.sandbox(accessPolicy) }.getOrNull() },
        sessionEnv = { cliSessionEnv() },
    )

    /**
     * Domain alias are mainly used for backward capability
     * */
    val domainAlias = mapOf(
        "tab" to "tab",
        "Tab" to "tab",
        "driver" to "tab",
        "WebDriver" to "tab",

        "fs" to "fs",
        "AgentFileSystem" to "fs",
        "FileSystem" to "fs",

        "shell" to "shell",
        "AgentShell" to "shell",

        "captcha" to "captcha",
        "Captcha" to "captcha",

        "coding" to "coding",
        "Coding" to "coding",
        "dev" to "coding",

        "cli" to "b4",
        "Cli" to "b4",
        "browser4-cli" to "b4",
        "b4" to "b4",
    )

    private val _concreteExecutors: MutableMap<String, ToolExecutor> by lazy {
        listOf(
            BrowserTabToolExecutor(),
            BrowserToolExecutor(),
            AgentToolExecutor(),
            CodingToolExecutor(),
            b4CliExecutor,
            system,
            skills
        ).associateBy { it.domain }.toMutableMap()
    }

    val executor by lazy { BasicToolCallExecutor(_concreteExecutors) }

    val registeredExecutors: Map<String, ToolExecutor> get() = executor.toolExecutors

    val customTargets: Map<String, Any> get() = _customTargets

    /**
     * Callback invoked after every successful tool execution (including tools
     * executed inside the native tool-calling loop). The owning agent uses it
     * to count inner-loop executions for the finish-report false-completion
     * guard (design §3.2).
     */
    var toolExecutionRecorder: ((domain: String, method: String, resultText: String?) -> Unit)? = null

    /** Notify the recorder (if wired) about one executed tool call. */
    fun notifyToolExecuted(domain: String, method: String, resultText: String? = null) {
        toolExecutionRecorder?.invoke(domain, method, resultText)
    }

    /** Cancel all tracked CLI background jobs and stop the coding shell's sessions (agent close). */
    fun closeCliJobs() {
        b4CliExecutor.closeJobs()
        closeCodingShell()
    }

    /**
     * Stop the shell that is about to be replaced.
     *
     * A coding shell owns background sessions (dev servers, watchers, long tests); dropping the
     * reference without closing it left those processes and their spools running with no way to
     * address them (spec FR-10). A failure to close is logged and never blocks the replacement.
     */
    private fun closeCodingShell() {
        runCatching { codingShell.close() }
            .onFailure { logger.warn("cannot close the previous coding shell: {}", it.message) }
    }

    init {
        // Self-development runs (coding mode in the CLI tool loop) execute
        // repository-relative paths inside this agent's scratch workspace. Mirror
        // the checkout's reactor there ONCE, before the first tool call, so
        // Maven resolves modules and the agent never has to repair workspace
        // topology itself (observed: an agent ran `mklink /J` for every module
        // and deleted/re-created a junction mid-run).
        provisionCodingWorkspaceMirror()

        // Register coding and b4 (browser4-cli) tool specs so they appear in the LLM prompt.
        // The ToolCallSpecificationRenderer merges these dynamically-registered
        // specs alongside the hardcoded ToolSpecification.TOOL_CALL_SPECIFICATION.
        ToolCallSpecificationRenderer.registerBuiltinDomainSpecs(
            "coding",
            CodingToolExecutor().getToolSpecs().values.toList()
        )
        ToolCallSpecificationRenderer.registerBuiltinDomainSpecs(
            "b4",
            b4CliExecutor.getToolSpecs().values.toList()
        )
    }

    /**
     * Link the checkout's reactor modules into this agent's scratch workspace
     * when the agent runs in coding mode (self-development).
     *
     * A workspace that is already a checkout (the default coding root) and a
     * workspace with no detectable source checkout are left untouched, so
     * ordinary browser sessions pay nothing.
     *
     * Idempotent, and called both from the constructor (cheap: it skips an
     * already-mirrored workspace) and again right before the CLI loop starts —
     * see [ai.platon.pulsar.agentic.agents.RobustBrowserAgent]: the constructor
     * may run before the task runner sets `codingMode`, which used to leave a
     * coding run with an empty working tree.
     */
    internal fun provisionCodingWorkspaceMirror() {
        if (!agent.codingMode) return
        // `agent run --workspace <dir>`: the caller named the tree and it is used as-is. Mirroring
        // would write the checkout's module entries into it (and a manifest pointing at a repo the
        // user never mentioned), so the override is the whole workspace provisioning.
        if (workspaceExplicit) {
            logger.debug("workspace {} was named by the caller; skipping the coding mirror", workspaceRoot)
            return
        }
        val root = workspaceRoot.toAbsolutePath().normalize()
        if (root == ai.platon.pulsar.coding.CodingWorkspace.workspaceRoot.toAbsolutePath().normalize()) return
        // A git work tree is already repository-shaped (every module is right
        // there), and an isolated worktree is exactly that. Mirroring it would link
        // modules onto the checkout itself — the isolation plan runs coding tasks
        // in a worktree, so this is the normal path now, not an edge case.
        if (ai.platon.pulsar.coding.WorkspaceIsolation.resolveRepoRoot(root) != null) {
            logger.debug("workspace {} is already a git work tree; skipping the coding mirror", root)
            return
        }
        runCatching {
            val report = ai.platon.pulsar.coding.WorkspaceMirror.ensure(root)
            if (report.sourceRepo != null) {
                logger.info("+ Coding workspace mirror: {}", report.summary())
            }
            // Write point 1: create the manifest if absent (§6.1). We never
            // overwrite an existing manifest here — the next task's write points
            // own state/currentTask/lastTask.
            val store = ai.platon.pulsar.coding.WorkspaceManifestStore()
            if (store.read(root) == null) {
                store.write(root, ai.platon.pulsar.coding.WorkspaceManifest(
                    workspaceId = agent.uuid.toString(),
                    agentUuid = agent.uuid.toString(),
                    engine = "cli",
                    sourceRepo = report.sourceRepo?.toString(),
                ))
            }
        }.onFailure { e ->
            logger.warn("Could not provision the coding workspace mirror for {}: {}", root, e.message)
        }
    }

    /**
     * Task-start lifecycle for the agent workspace (§6.2).
     *
     * - archives the previous task's deliverables and resets the file system's
     *   change tracking so this task opens with `changeSummary=0`;
     * - writes the manifest's `state=active` and `currentTask` (write point 2),
     *   rotating any leftover `currentTask` to `lastTask` first;
     * - captures the git baseline for the end-of-task Δgit computation;
     * - returns the "inherited workspace state" prompt block (or null).
     *
     * Safe to call for non-coding tasks too: it only resets the mutation log and
     * records `coding=false` in the manifest.
     */
    fun beginTask(
        taskId: String,
        instruction: String,
        coding: Boolean,
        isolation: String? = null,
        worktree: String? = null,
        baseline: String? = null,
        sourceRepo: java.nio.file.Path? = null,
    ): String? {
        val root = workspaceRoot.toAbsolutePath().normalize()
        val store = ai.platon.pulsar.coding.WorkspaceManifestStore()
        val lifecycle = ai.platon.pulsar.coding.WorkspaceTaskLifecycle()
        val existing = runCatching { store.read(root) }.getOrNull()
        // The checkout a worktree was created from. Recorded explicitly because a
        // worktree has no manifest of its own until this write point, and the
        // task-end Δgit computation must look at the MAIN repository, not the
        // isolated tree.
        //
        // `--workspace <dir>` has neither an isolation record nor a manifest on first use, but a
        // git directory still needs its baseline: without it `filesChanged` would report only the
        // mutation log, and a change the model made through a shell command would be invisible.
        // Resolved from the workspace itself — never from the backend checkout.
        val explicitRepo = if (existing?.sourceRepo == null && sourceRepo == null && workspaceExplicit) {
            runCatching { WorkspaceIsolation.resolveRepoRoot(root) }.getOrNull()
        } else null
        val repo = existing?.sourceRepo?.let { java.nio.file.Path.of(it) } ?: sourceRepo ?: explicitRepo
        // Write point 2: rotate leftover currentTask (crash recovery) then set active.
        runCatching {
            val base = existing ?: ai.platon.pulsar.coding.WorkspaceManifest(
                workspaceId = agent.uuid.toString(),
                agentUuid = agent.uuid.toString(),
                engine = "cli",
                sourceRepo = repo?.toString(),
            )
            val rotatedLast = base.currentTask ?: base.lastTask
            val current = ai.platon.pulsar.coding.TaskSnapshot(
                taskId = taskId,
                instruction = instruction.take(ai.platon.pulsar.coding.WorkspaceManifest.MAX_INSTRUCTION_LEN),
                coding = coding,
                startedAt = java.time.Instant.now(),
                baselineCaptured = repo != null,
                isolation = isolation,
                worktree = worktree,
                baseline = baseline,
            )
            store.write(root, base.copy(
                state = ai.platon.pulsar.coding.WorkspaceState.ACTIVE,
                currentTask = current,
                lastTask = rotatedLast,
                sourceRepo = base.sourceRepo ?: repo?.toString(),
            ))
            // Capture the git baseline for Δgit at task end.
            if (repo != null) {
                gitBaseline = lifecycle.captureGitBaseline(repo)
            }
        }.onFailure { logger.warn("beginTask manifest write failed: {}", it.message) }
        return runCatching {
            lifecycle.beginTask(
                root, taskId, instruction, coding, codingFs,
                // `--workspace <dir>` belongs to the caller: its deliverables are never archived
                // next to it (the archive lives in `workspaceRoot.parent/workspace.archive`, a
                // sibling directory the user did not ask for) and no "inherited state" block is
                // invented for a tree the engine did not hand to the previous task.
                archiveDeliverables = !workspaceExplicit,
            )
        }
            .onFailure { logger.warn("beginTask archive/reset failed: {}", it.message) }
            .getOrNull()?.inheritedSummary
    }

    /**
     * Task-end lifecycle (write point 3, §6.1): fill the current task snapshot
     * with terminal status, filesChanged (Δgit ∪ mutation) and mutation count,
     * then rotate it to `lastTask` and clear `currentTask`.
     *
     * Must be called from a `finally` (non-cancellable) so cancelled tasks are
     * still recorded.
     */
    fun endTask(
        taskId: String,
        status: ai.platon.pulsar.coding.TaskStatus,
        merge: String? = null,
        patch: String? = null,
        preRef: String? = null,
    ) {
        val root = workspaceRoot.toAbsolutePath().normalize()
        val store = ai.platon.pulsar.coding.WorkspaceManifestStore()
        val lifecycle = ai.platon.pulsar.coding.WorkspaceTaskLifecycle()
        runCatching {
            val m = store.read(root) ?: return@runCatching
            val cur = m.currentTask ?: return@runCatching
            val sourceRepo = m.sourceRepo?.let { java.nio.file.Path.of(it) }
            val mutations = codingFs.mutationsSnapshot().size
            val deliverables = codingFs.mutationsSnapshot().map { it.path }.toSet()
            val filesChanged = lifecycle.computeFilesChanged(sourceRepo, gitBaseline, deliverables)
            val terminal = cur.copy(
                status = status,
                endedAt = java.time.Instant.now(),
                filesChanged = filesChanged,
                mutations = mutations,
                merge = merge ?: cur.merge,
                patch = patch ?: cur.patch,
                preRef = preRef ?: cur.preRef,
            )
            store.write(root, m.copy(
                state = when (status) {
                    ai.platon.pulsar.coding.TaskStatus.COMPLETE -> ai.platon.pulsar.coding.WorkspaceState.COMPLETE
                    ai.platon.pulsar.coding.TaskStatus.CANCELLED -> ai.platon.pulsar.coding.WorkspaceState.CANCELLED
                    ai.platon.pulsar.coding.TaskStatus.FAILED -> ai.platon.pulsar.coding.WorkspaceState.FAILED
                },
                currentTask = null,
                lastTask = terminal,
            ))
            gitBaseline = emptySet()
        }.onFailure { logger.warn("endTask manifest write failed: {}", it.message) }

        // Release the OS grants the task received (integrity labels, ACLs, container identity). The
        // Windows backends share their security identity across tasks, so a grant left behind is a
        // standing permission for the next task: releasing here, in the same finally that records the
        // task, bounds it to the task's own lifetime (2026-11-20 review, issue S2).
        runCatching { ExecutionSandboxes.releaseTask(root) }
            .onFailure { logger.warn("endTask sandbox release failed: {}", it.message) }
    }

    /** Git status baseline captured at task start; cleared on task end. */
    private var gitBaseline: Set<String> = emptySet()

    // -- workspace rebinding (fresh-workspace) -----------------------------------

    private fun buildCodingShell(
        root: Path,
        channelGate: ChannelSelectionState? = channelSelection,
    ) =
        CodingComponents.shell(
            root, accessPolicy, sessionEnv = cliSessionEnv(),
            // `coding.shell("browser4-cli goto …")` was the way around the browser-channel gate.
            // Capture the gate of the task the shell is built for, instead of reading a shared
            // live field: arming/clearing rebuilds the shell, so this callback cannot see another
            // run's selection. (`b4` itself resolves by coroutine run token; this callback has no
            // suspend caller to read it from.)
            productCliChannelVeto = { args ->
                channelGate?.let { b4CliChannelRefusal(args, it.selection) }
            },
        )

    /**
     * Environment seeded into the coding shell so a `browser4-cli` started through
     * `coding.shell` lands on THIS task's backend and session.
     *
     * `b4.run` already injects these into its child (see `CliProcessManager`), but a raw
     * shell invocation inherited none of them: it read the CLIs flat `~/.browser4` state
     * (the task workspace lives under `~/.browser4/workspaces/<slug>`, so no checkout
     * was detected), found no session, and auto-started a second backend on port 18182 —
     * then answered "Session required" against a server the agent does not use
     * (2026-10-31 live run).
     *
     * - `BROWSER4_CLI_SERVER` pins the CLI to the running backend, so it never starts one.
     * - `BROWSER4_CLI_INVOKE_DIR` points the CLI's root search at the checkout, which
     *   selects the same `workspaces/<slug>` state namespace the agent's session lives in.
     * - `BROWSER4_CLI_STATE_DIR` relocates the CLI state into the task workspace when a boundary is
     *   on (see [ai.platon.pulsar.agentic.cli.CliStateEnv]): the default `~/.browser4` stays
     *   readable but becomes unwritable, so `attach` used to persist its session to a fallback the
     *   next invocation never read.
     * - Explicit state/runtime/session overrides are passed through when the operator set
     *   them; the shell's environment whitelist would otherwise drop them.
     */
    private fun cliSessionEnv(): Map<String, String> {
        val server = session.sessionConfig.get("browser4.server.url")
        val env = mutableMapOf<String, String>()
        if (!server.isNullOrBlank()) env["BROWSER4_CLI_SERVER"] = server
        runCatching { CliBinaryResolver().devRoot() }.getOrNull()
            ?.let { env["BROWSER4_CLI_INVOKE_DIR"] = it.toString() }
        val overrides = System.getenv()
        // Same resolution as `b4.run` (CliProcessManager.sandboxedSpec): an operator's explicit
        // directory wins, otherwise a boundary moves the state into the workspace so a shell can
        // see the session it just attached. An unsandboxed run keeps the flat `~/.browser4`.
        CliStateEnv.stateDir(
            overrides["BROWSER4_CLI_STATE_DIR"],
            runCatching { CodingComponents.sandbox(accessPolicy).id }.getOrNull(),
            workspaceRoot,
        )?.let { env["BROWSER4_CLI_STATE_DIR"] = it }
        overrides["BROWSER4_RUNTIME_DIR"]?.takeIf { it.isNotBlank() }
            ?.let { env["BROWSER4_RUNTIME_DIR"] = it }
        overrides["BROWSER4_CLI_SESSION"]?.takeIf { it.isNotBlank() }
            ?.let { env["BROWSER4_CLI_SESSION"] = it }
        return env
    }

    private fun buildCodingFs(root: Path) = CodingComponents.fs(root, accessPolicy, persistSnapshots = true)

    /** Composite target carrying the active policy; the executor enforces it on every dispatch. */
    private fun buildCodingTarget(root: Path): CodingToolExecutor.Target {
        val shell = codingShell
        return CodingToolExecutor.Target(
            shell = shell,
            fs = codingFs,
            policy = accessPolicy,
            buildShell = CodingComponents.buildShell(root, accessPolicy, modelShell = shell),
            approvals = accessApprovals,
        )
    }

    /**
     * The `b4` domain executor.
     *
     * It carries NO working directory: `b4.run` resolves its cwd from the
     * [CodingAgentShell] it is dispatched with, i.e. from the workspace root that is
     * current for THIS task. A captured `root` survived [rebindWorkspace] only in the
     * executor registry, so a rebind left `b4.run` writing into the previous task's
     * workspace while `coding.*` wrote into the new one (2026-10-28).
     */
    private fun buildB4CliExecutor() = B4CliToolExecutor(
        backendBaseUrl = session.sessionConfig.get("browser4.server.url"),
        // Per-task policy: `b4.run`'s file:// and upload must obey the same
        // boundary as the coding tools (read lazily — the policy changes per task).
        accessPolicy = { accessPolicy },
        // Per-task channel-selection gate, read lazily for the same reason: the executor
        // outlives tasks, `null` keeps a coding task / a switched-off backend ungated.
        channelState = { null },
        // Run-scoped: the b4 executor reads the token from its coroutine context and asks
        // for exactly that run's state. A caller with no token stays ungated.
        channelStateForRun = { token -> token?.let { channelSelections[it] } },
        // `b4.run` runs the CLI on the same OS boundary as `coding.shell`: it was the widest
        // remaining agent channel (it spawned the CLI at the backend's integrity level). A backend
        // that cannot host the CLI at all (the browse container: profile unreachable, no loopback)
        // answers `null` here and keeps the historical launch — declared as a backend capability, not
        // a silent fallback, and reported by `coding.permissions` as outside the boundary.
        cliProcessManager = ai.platon.pulsar.agentic.cli.CliProcessManager(
            sandbox = { runCatching { ai.platon.pulsar.coding.CodingComponents.b4RunSandbox(accessPolicy) }.getOrNull() },
            workspace = { workspaceRoot },
        ),
    )

    /**
     * Point the coding tools at a fresh, isolated workspace root. Used by the
     * task runner when the caller passes `agent run --fresh-workspace` (now the
     * default) or `--workspace <dir>`. The previous
     * [codingShell]/[codingFs]/[codingTarget] are replaced; callers
     * that read these properties each dispatch see the new instances.
     *
     * @param root the workspace this task runs in
     * @param explicit true when [root] was named by the caller (`--workspace`) rather than
     *   chosen by the runner — see [workspaceExplicit]. Every rebind resets the flag, so a
     *   stale override cannot follow a task into the next one.
     */
    fun rebindWorkspace(root: Path, explicit: Boolean = false) {
        workspaceRoot = root
        workspaceExplicit = explicit
        // Sessions of the previous shell were started in the previous workspace; they cannot be
        // addressed after the swap, so they are stopped instead of orphaned.
        closeCodingShell()
        codingShell = buildCodingShell(root)
        codingFs = buildCodingFs(root)
        codingTarget = buildCodingTarget(root)
        // The b4 executor is deliberately NOT rebuilt: it holds no workspace of its own
        // and resolves the cwd from the shell it is dispatched with, which is the new
        // one. Replacing it here also orphaned its tracked background jobs.
        logger.info("rebound agent workspace to {}", root)
    }

    /**
     * Apply the access policy for the current task.
     *
     * Rebuilds the coding shell/fs/target so the new preset is not merely recorded but enforced:
     * a read-only file system and a disabled or narrowed shell are created here, while the tool
     * registry filter and the executor's method gate read [accessPolicy] directly.
     *
     * Also (re)builds the task's [accessApprovals] queue and hands the effective policy a live
     * supplier over its grants, so an operator approval takes effect on the next tool call without
     * rebuilding the components (plan P4-1). Every task gets a fresh queue: the companion agent is
     * shared, and a previous task's pending request must not become approvable by the next one.
     *
     * @param policy the policy derived for this task (`access=`, unattended default or server default)
     * @param taskId the task the approval queue belongs to
     */
    fun applyAccessPolicy(policy: AgentAccessPolicy, taskId: String) {
        val approvals = AccessApprovals(taskId, { accessPolicy }, { workspaceRoot })
        val effective = policy.copy(operatorGrants = { approvals.activeCapabilities() })
        accessApprovals = approvals
        accessPolicy = effective
        // Plan P4-4: pre-approved grants from the workspace strategy file
        // (`<workspace>/.browser4/access-policy.json`), loaded before the first tool call so an
        // unattended job never waits on an operator. The rails apply to every entry, and the
        // decisions are audited with source=file.
        approvals.loadPolicyFile()
        codingShell = buildCodingShell(workspaceRoot)
        codingFs = buildCodingFs(workspaceRoot)
        codingTarget = buildCodingTarget(workspaceRoot)
        logger.info(
            "agent access policy: task={}, preset={}, denyTools={}",
            taskId, effective.preset.id, effective.denyTools
        )
    }

    /** Restore the server-wide default policy and drop the task's approval queue after it ends. */
    fun resetAccessPolicy() {
        // Keep the last queue as a read-only snapshot before dropping it: a terminal access
        // query must still report what the finished task was waiting on. A second reset (queue
        // already gone) keeps the previous snapshot instead of wiping it.
        accessApprovals?.let { lastCompletedApprovals = it.snapshot() }
        accessApprovals = null
        accessPolicy = AgentAccessPolicy.serverDefault
        codingShell = buildCodingShell(workspaceRoot)
        codingFs = buildCodingFs(workspaceRoot)
        codingTarget = buildCodingTarget(workspaceRoot)
    }

    /**
     * Create the question queue for the task that is starting.
     *
     * The queue is task-scoped for the same reason as [accessApprovals]: the companion agent
     * outlives the task, and an answer must never reach a question from a previous run.
     *
     * @param taskId the task the queue belongs to
     */
    fun beginUserQuestions(taskId: String): UserQuestions {
        val questions = UserQuestions(taskId)
        userQuestions = questions
        return questions
    }

    /**
     * Drop the task's question queue after it ends, cancelling any question still waiting.
     *
     * The cancellation resumes `system.askUser` with `not answered: task cancelled`, so a
     * cancelled task never leaves the tool loop parked on a question nobody will answer.
     */
    fun resetUserQuestions() {
        userQuestions?.expirePending(UserQuestions.REASON_TASK_CANCELLED)
        userQuestions = null
    }

    /**
     * Arm the browser channel-selection gate for the task that is starting.
     *
     * From here until the model's `b4.selectChannel` call succeeds, `b4.run`
     * refuses everything but read-only probes and `close`; `attach` and `open` stay refused
     * for the whole task outside `b4.selectChannel`. The state starts empty — no environment
     * collected, no channel selected. The runner arms it per task execution: a resumed or
     * re-run task walks the flow again; only the retries inside one agent run keep it, so a
     * channel already selected in that run stays selected.
     *
     * @param taskId the task the gate belongs to, carried into the structured decision record
     *   so a logged selection can be traced back to its task
     * @param onRecorded called once per successful selection with the decision, so the caller
     *   that owns the task can put it on the task's own step log. `null` (a caller with no
     *   task log) keeps the JSON log line only.
     * @param requiredLoginUrl task-level login requirement (`agent run --require-login`); a
     *   `selectChannel` without its own value runs one read-only `auth check` against it after
     *   binding. The task requirement is authoritative over a per-call value.
     * @param strictLogin with [requiredLoginUrl], refuse to unlock the gate unless the login is
     *   verified (`AUTH_UNVERIFIED`/`AUTH_INSUFFICIENT`); the selection is not recorded.
     */
    fun armChannelSelection(
        taskId: String? = null,
        onRecorded: ((ChannelSelection) -> Unit)? = null,
        requiredLoginUrl: String? = null,
        strictLogin: Boolean = false,
    ) {
        val state = ChannelSelectionState(
            taskId = taskId,
            onRecorded = onRecorded,
            requiredLoginUrl = requiredLoginUrl,
            strictLogin = strictLogin,
        )
        channelSelection = state
        taskId?.let { channelSelections[it] = state }
        // The coding-shell veto is a non-suspend callback, so it cannot read a coroutine token.
        // Rebuilding the shell with this exact gate gives it the same run-scoped answer.
        rebuildCodingGate(state)
    }

    /**
     * Drop the channel-selection state of the task that ended, so the next task starts ungated.
     *
     * @param taskId the run to clear; `null` clears every state (a shutdown/test path)
     */
    fun clearChannelSelection(taskId: String? = null) {
        if (taskId == null) {
            // Every run this manager knows about ends its lease with its gate. Without this the
            // browser resources of a finished task stay "busy" for the next task in the same
            // backend until the stale timeout, which is a self-inflicted RESOURCE_BUSY.
            val ending = channelSelections.keys.toList()
            channelSelections.clear()
            channelSelection = null
            ending.forEach { ai.platon.pulsar.agentic.tools.builtin.BrowserResourceLeases.release(it) }
        } else {
            channelSelections.remove(taskId)
            if (channelSelection?.taskId == taskId) {
                channelSelection = channelSelections.values.lastOrNull()
            }
            ai.platon.pulsar.agentic.tools.builtin.BrowserResourceLeases.release(taskId)
        }
        rebuildCodingGate(channelSelection)
    }

    /** Rebuild the shell so its captured veto matches [state] (null keeps it ungated). */
    private fun rebuildCodingGate(state: ChannelSelectionState?) {
        codingShell = buildCodingShell(workspaceRoot, state)
        codingTarget = buildCodingTarget(workspaceRoot)
    }

    /**
     * The gate of the run identified by [runId], or `null` for a caller with no token.
     *
     * Test seam; production resolution goes through the coroutine token in
     * [B4CliToolExecutor.resolveChannelState].
     */
    internal fun channelSelectionForRun(runId: String?): ChannelSelectionState? =
        runId?.let { channelSelections[it] }

    /**
     * Register a custom target object for a specific domain.
     * The target will be used when executing tool calls for the given domain.
     *
     * @param domain The domain name for the custom tool.
     * @param target The target object to be used by the custom tool executor.
     */
    fun registerCustomTarget(domain: String, target: Any) {
        val oldTarget = _customTargets[domain]
        _customTargets[domain] = target
        if (oldTarget != target) {
            logger.info("+ Registered custom target for domain: {}", domain)
        }
    }

    /**
     * Unregister a custom target for a specific domain.
     *
     * @param domain The domain to unregister.
     * @return true if a target was removed, false otherwise.
     */
    fun unregisterCustomTarget(domain: String): Boolean {
        val removed = _customTargets.remove(domain)
        if (removed != null) {
            logger.info("+ Unregistered custom target for domain: {}", domain)
            return true
        }
        return false
    }

    fun hasCustomTarget(domain: String): Boolean {
        return _customTargets.containsKey(domain)
    }

    fun registerCustomToolExecutor(executor: ToolExecutor) {
        val domain = executor.domain
        val oldExecutor = _concreteExecutors[domain]
        _concreteExecutors[domain] = executor
        if (oldExecutor != executor) {
            logger.info("+ Registered custom tool executor for domain: {}", domain)
        }
    }

    fun unregisterCustomToolExecutor(domain: String): Boolean {
        val removed = _concreteExecutors.remove(domain)
        if (removed != null) {
            logger.info("+ Unregistered custom tool executor for domain: {}", domain)
            return true
        }
        return false
    }

    fun hasToolExecutor(domain: String): Boolean {
        return _concreteExecutors.containsKey(domain)
    }

    fun help(domain: String, method: String): String {
        // Check built-in executors first
        val builtInHelp = registeredExecutors.values.firstOrNull { it.domain == domain }?.help(method)
        if (builtInHelp != null) {
            return builtInHelp
        }

        // Check custom executors
        val customExecutor = CustomToolRegistry.instance.get(domain)
        return customExecutor?.help(method) ?: ""
    }

    fun normalizeToolCall(tc: ToolCall): ToolCall {
        val normalizedDomain = normalizeDomain(tc.domain)
        val spec = getToolSpec(normalizedDomain, tc.method) ?: getToolSpec(tc.domain, tc.method)
        val normalizedArguments = normalizeArguments(normalizedDomain, tc.method, tc.arguments, spec)

        if (normalizedDomain == tc.domain && normalizedArguments == tc.arguments) {
            return tc
        }

        return tc.copy(domain = normalizedDomain, arguments = normalizedArguments)
    }

    /**
     * Returns all tool specifications from all concrete executors, grouped by domain.
     *
     * @return A map from domain name to a map of method name to [ToolSpec].
     */
    fun getAllToolSpecs(): Map<String, Map<String, ToolSpec>> {
        return registeredExecutors.values.associate { executor -> executor.domain to executor.getToolSpecs() }
    }

    /**
     * Returns all exposed [ToolSpec]s as a flat list (built-in + custom registry).
     */
    fun getAllExposedToolSpecs(): List<ToolSpec> {
        return registeredExecutors.values.flatMap { it.getToolSpecs().values } +
            CustomToolRegistry.instance.getAllToolCallSpecifications()
    }

    /**
     * Returns LangChain4j [ToolSpecification]s for native tool calling.
     *
     * @see ToolCallSpecificationRenderer.collectAllToolSpecs
     */
    fun getLangChain4jToolSpecifications(): List<dev.langchain4j.agent.tool.ToolSpecification> {
        return ToolCallSpecificationRenderer.collectAllToolSpecs().let {
            ToolSpecificationConverter.toToolSpecifications(it)
        }
    }

    /**
     * Returns a reverse registry mapping LC4j tool names → [ToolSpec]
     * for decoding [ToolExecutionRequest]s.
     */
    fun getLangChain4jToolRegistry(): Map<String, ToolSpec> {
        return ToolCallSpecificationRenderer.collectAllToolSpecs().let {
            ToolSpecificationConverter.toRegistry(it)
        }
    }

    /**
     * Returns the tool specification for a specific domain and method, or null if not found.
     *
     * @param domain The tool domain (e.g. "tab", "fs").
     * @param method The method name within the domain.
     * @return The [ToolSpec] for the given domain and method, or null.
     */
    fun getToolSpec(domain: String, method: String): ToolSpec? {
        return registeredExecutors.values.find { it.domain == domain }?.getToolSpecs()?.get(method)
    }

    /**
     * Execute a tool call directly, bypassing the full [ActionDescription] lifecycle.
     *
     * This is the lightweight entry point for callers (e.g. [Browser4MCPServer]) that already
     * know the domain, method, and arguments and do not need agent-state tracking or
     * post-navigation hooks.
     *
     * @param tc The tool call to execute.
     * @return A [TcEvaluate] with the execution result or exception.
     */
    @Throws(UnsupportedOperationException::class)
    suspend fun execute(tc: ToolCall): ToolCallResult = execute(tc, null)

    /**
     * Execute [tc] with the run token that scopes the browser-channel gate.
     *
     * Kept as a separate overload (rather than a default argument) so existing
     * `execute(any())` stubs/verifications stay one-argument calls: Kotlin's default
     * argument would surface a second raw matcher and Mockito rejects the stub before
     * any test runs.
     */
    @Throws(UnsupportedOperationException::class)
    suspend fun execute(tc: ToolCall, runToken: String?): ToolCallResult {
        // Attach the run token to the coroutine context instead of a ThreadLocal: the tool
        // body may resume on another thread, and a leaked thread-local would let a later
        // unrelated call see this run's gate.
        return if (runToken == null) {
            executeInternal(tc)
        } else {
            kotlinx.coroutines.withContext(
                ai.platon.pulsar.agentic.context.ChannelRunToken(runToken),
            ) {
                executeInternal(tc)
            }
        }
    }

    private suspend fun executeInternal(tc: ToolCall): ToolCallResult {
        val normalized = normalizeToolCall(tc)
        var topDomain = normalized.domain.split(".").first()
        topDomain = domainAlias.getOrDefault(topDomain, topDomain)
        val evaluate = when (topDomain) {
            "tab" -> executor.callFunctionOn(normalized, driver)
            "browser" -> {
                // A closeTab without index/tabId means "close the current tab".
                // The user-visible current tab is browser.frontDriver (tab-list
                // marks it active); browser.frontDriver is not reliably
                // maintained (it dangles after the previously active tab is
                // destroyed and depends on the bringToFront CDP round-trip),
                // so fall back to the session-bound driver and finally to the
                // first live driver.  Each candidate is validated against the
                // driver map — closing a dangling driver is a silent no-op
                // that leaves every tab open.
                val resolved = if (normalized.method == "closeTab" && !targetsSpecificTab(normalized.arguments)) {
                    val browser = (driver as? AbstractWebDriver)?.browser
                        ?: session.boundBrowser
                    val target = (browser as? AbstractBrowser)?.let { b ->
                        (b.frontDriver as? AbstractWebDriver)
                            ?.takeIf { b.drivers.containsKey(it.guid) }
                            ?: (driver as? AbstractWebDriver)
                            ?.takeIf { b.drivers.containsKey(it.guid) }
                            ?: b.listDrivers().firstOrNull()
                    }
                    if (target != null) {
                        normalized.copy(
                            arguments = (normalized.arguments + ("tabId" to target.guid)).toMutableMap()
                        )
                    } else {
                        throw IllegalArgumentException("No browser tabs are currently open")
                    }
                } else normalized
                executor.callFunctionOn(resolved, driver.browser)
            }
            "fs" -> executor.callFunctionOn(normalized, fs)
            "shell" -> executor.callFunctionOn(normalized, shell)
            "agent" -> executor.callFunctionOn(normalized, agent)
            "coding" -> executor.callFunctionOn(normalized, codingTarget)
            "b4" -> executor.callFunctionOn(normalized, codingShell)
            "command" -> {
                // TODO: the commandTarget is ai.platon.pulsar.agentic.tools.advanced.CommandRunner, consider make it built-in
                //      and is registered in browser4-rest module
                val commandTarget = _customTargets["command"]
                    ?: throw UnsupportedOperationException(
                        "Command domain '${normalized.domain}' requires a registered CommandRunner target."
                    )
                // The command executor lives in CustomToolRegistry (browser4-rest), not
                // among the built-in executors, so it must be dispatched directly —
                // routing the target through the composite executor only produced
                // "Unsupported receiver class UserCommandExecutor". Same pattern as
                // the captcha branch below.
                val commandExecutor = CustomToolRegistry.instance.get(normalized.domain)
                if (commandExecutor != null) {
                    commandExecutor.callFunctionOn(normalized, commandTarget)
                } else {
                    executor.callFunctionOn(normalized, commandTarget)
                }
            }
            "system" -> executor.callFunctionOn(normalized, system)
            "skill" -> executor.callFunctionOn(normalized, skillTarget)
            "captcha" -> {
                val captchaExecutor = CustomToolRegistry.instance.get(normalized.domain)
                    ?: throw UnsupportedOperationException("Captcha domain is active but no CaptchaToolExecutor registered in CustomToolRegistry")
                captchaExecutor.callFunctionOn(normalized, driver)
            }
            else -> {
                val customExecutor = CustomToolRegistry.instance.get(normalized.domain)
                if (customExecutor != null) {
                    // Resolve the receiver by the executor's declared receiverClass:
                    // plugin tools operating on the current page (WebDriver receiver)
                    // get the session-bound driver — the same receiver the captcha
                    // branch passes. Domains with an explicitly registered target
                    // (e.g. "command") fall back to the custom-target registry.
                    val target = when {
                        customExecutor.receiverClass == WebDriver::class -> driver
                        else -> _customTargets[normalized.domain]
                    }
                    when {
                        target != null -> customExecutor.callFunctionOn(normalized, target)
                        // Service-backed executors resolve their own collaborators, so
                        // a missing target is not a failure for them.
                        !customExecutor.requiresReceiver -> {
                            logger.debug(
                                "Custom domain '{}' has no registered target; {} does not consume a receiver",
                                normalized.domain, customExecutor::class.simpleName
                            )
                            customExecutor.callFunctionOn(normalized, Any())
                        }
                        else -> throw UnsupportedOperationException(
                            "Custom domain '${normalized.domain}' is registered but no target object is available."
                        )
                    }
                } else {
                    throw UnsupportedOperationException("Unsupported domain: ${normalized.domain}")
                }
            }
        }

        return onDidToolCall(tc, evaluate)
    }

    private suspend fun onDidToolCall(
        tc: ToolCall, evaluate: TcEvaluate, message: String? = null
    ): ToolCallResult {
        val tcResult = ToolCallResult(
            evaluate = evaluate,
            message = message,
        )

        val method = tc.method
        when (method) {
            "switchTab" -> onDidSwitchTab(tc, evaluate)
            "closeTab" -> onDidCloseTab()
            "navigate" -> onDidNavigate(driver, tc, evaluate)
        }

        return tcResult
    }

    /**
     * Handle switching to a new tab by binding the target driver to the session.
     *
     * The driver returned by [BrowserToolExecutor.switchTab] is wrapped into a
     * description map by [AbstractToolExecutor.callFunctionOn] (WebDriver is not
     * a serializable scalar), so [evaluate.value] can never be a WebDriver.
     * Resolve the target driver from the tool-call arguments (`tabId` or
     * `index`) against [session.boundBrowser] instead; fall back to the
     * browser's front driver when neither can be resolved.
     */
    private suspend fun onDidSwitchTab(tc: ToolCall, evaluate: TcEvaluate) {
        val switchedDriver = evaluate.value as? WebDriver
        if (switchedDriver != null) {
            bindSwappedDriver(switchedDriver)
            return
        }

        val browser = session.boundBrowser
        if (browser == null) {
            logger.warn("! switchTab did not return a WebDriver and no browser is bound")
            return
        }

        // BrowserToolExecutor.switchTab returns the resolved tab's GUID so the
        // session binds the exact driver the executor brought to front.  The
        // driver itself is not serializable, and re-resolving from `index`
        // would hit listDrivers() again — whose iteration order is unstable
        // (ConcurrentHashMap) and can differ from the resolver's earlier call,
        // silently binding a different tab than the one that was switched to.
        val returnedGuid = (evaluate.value as? Map<*, *>)?.get("guid")?.toString()
        if (!returnedGuid.isNullOrBlank()) {
            val resolved = browser.drivers[returnedGuid]
            if (resolved != null) {
                bindSwappedDriver(resolved)
                return
            }
            logger.warn("! switchTab returned guid {} but no driver with that guid is registered", returnedGuid)
        }

        // Resolve from tabId (GUID) or index — the same arguments that
        // BrowserToolExecutor.resolveTabDriver uses.
        val tabId = tc.arguments["tabId"]?.toString()?.trim()?.takeIf { it.isNotEmpty() }
        val index = (tc.arguments["index"] as? Number)?.toInt()
            ?: tc.arguments["index"]?.toString()?.trim()
                ?.takeIf { it.isNotEmpty() }?.toIntOrNull()
        val resolved = when {
            tabId != null -> browser.drivers[tabId]
            // The same stable creation order BrowserToolExecutor.listTabs numbers
            // and resolveTabDriver resolves, so the index the caller read from a
            // listing addresses the tab it was switched to.
            index != null -> TabActivity.orderedTabDrivers(browser).getOrNull(index)
            else -> null
        }
        if (resolved != null) {
            bindSwappedDriver(resolved)
            return
        }

        // Last resort: bind whatever the browser reports as front.  Note that
        // bringToFront() may not have committed the switch yet, so this can
        // still bind the previous tab — log it for diagnosis.
        logger.warn("! switchTab resolved no driver (tabId={}, index={}); falling back to frontDriver", tabId, index)
        val fallback = browser.frontDriver
        if (fallback == null) {
            logger.warn("! No driver is in front after switchTab")
            return
        }
        bindSwappedDriver(fallback)
    }

    /**
     * Bind [driver] to the session, swapping it to a [Browser4WebDriver] first
     * when it is a plain [PulsarWebDriver].
     *
     * The session's bean registry keys beans by their concrete class name, and
     * [session.boundDriver] returns the *first* bean assignable to WebDriver in
     * insertion order.  Browser tabs created by PulsarBrowser are plain
     * PulsarWebDriver instances, while the session's bound driver is a
     * Browser4WebDriver.  Binding the raw tab driver would therefore add a
     * second WebDriver bean that boundDriver never sees — the old driver keeps
     * winning.  The Browser4WebDriver.from swap is a pure binding replacement
     * (same chromeTab, BrowserProtocol, and browser), so the swapped driver
     * replaces the existing bean and the session follows the switch.
     */
    private suspend fun bindSwappedDriver(driver: WebDriver) {
        val bound = when {
            driver is Browser4WebDriver -> driver
            driver is PulsarWebDriver -> Browser4WebDriver.from(driver)
            else -> driver
        }
        session.bindDriver(bound)

        // A swapped driver starts without an isolated-world context cache: it
        // was created *after* the tab's document committed, so neither its own
        // navigation nor the frame-navigated event registered the Browser4
        // runtime (__pulsar_utils__) on this tab.  Evaluations would fall back
        // to the main world, where the runtime never exists, and capture
        // helpers would throw a ReferenceError until the next navigation.
        // Initialize the runtime right away so the first capture on a
        // tab-new target works; best-effort — the capture-side guard in
        // InteractiveBrowserEmulator.ensurePulsarUtils retries lazily when
        // this attempt races an in-flight navigation.
        if (bound is Browser4WebDriver) {
            runCatching { bound.ensurePulsarUtilsInjected() }.onFailure {
                logger.debug("Failed to initialize the dual-world runtime after binding driver {}", it.message)
            }
        }
    }

    /**
     * Handle tab close by rebinding the session to the next available tab driver.
     *
     * After [BrowserToolExecutor.closeTab] calls [Browser.destroyDriver], the closed
     * driver is removed from the browser's driver map but the session may still hold a
     * stale reference via [session.boundDriver].  If the closed tab was the currently
     * bound driver, subsequent operations (including the CLI's post-command snapshot)
     * would operate on a dead driver.
     *
     * This handler rebinds the session to the current front-most driver so that
     * follow-up calls see the correct page.
     */
    private suspend fun onDidCloseTab() {
        val browser = session.boundBrowser
        val oldBoundDriver = session.boundDriver ?: return
        val remainingDrivers = browser?.listDrivers().orEmpty()

        // If the old bound driver is still present in the browser's driver list, the
        // tab was not actually destroyed (edge case or destroyDriver was a no-op).
        // In that case there is nothing to rebind.
        if (oldBoundDriver in remainingDrivers) {
            return
        }

        val newFront = remainingDrivers.firstOrNull()
        if (newFront == null) {
            logger.warn("! All tabs closed — no driver to rebind after closeTab")
            session.unbindDriver(oldBoundDriver)
            return
        }

        // destroyDriver never clears frontDriver, so it dangles whenever the front
        // tab was the one closed.  Repair it to the new front so that listTabs'
        // active flag and a targetless closeTab stay coherent.  The Browser
        // interface only exposes frontDriver as a getter, hence the cast.
        val abstractBrowser = browser as? AbstractBrowser
        val oldGuid = (oldBoundDriver as? AbstractWebDriver)?.guid
        if (abstractBrowser != null && oldGuid != null &&
            (abstractBrowser.frontDriver as? AbstractWebDriver)?.guid == oldGuid
        ) {
            abstractBrowser.frontDriver = newFront
        }

        bindSwappedDriver(newFront)
        logger.info("👀 Session driver rebound after closeTab: {} -> {}",
            oldBoundDriver, newFront)
    }

    /**
     * True when [arguments] already targets a specific tab for closeTab,
     * i.e. carries a non-empty `index` or `tabId`.
     */
    private fun targetsSpecificTab(arguments: Map<String, Any?>): Boolean {
        val index = arguments["index"]
        if (index is Number) return true
        if (index is String && index.trim().isNotEmpty()) return true
        return !arguments["tabId"]?.toString()?.trim().isNullOrEmpty()
    }

    /**
     * TODO: add an option to driver.navigate() to wait
     * */
    @Suppress("UNUSED_PARAMETER")
    private suspend fun onDidNavigate(driver: WebDriver, toolCall: ToolCall, evaluate: TcEvaluate) {
        // waitForNavigation() must not be used here:
        // - the no-arg overload's predicate is `"" != currentUrl()`, which is true as soon
        //   as the page has any URL — it returns immediately without waiting at all;
        // - the oldUrl overload's predicate is `oldUrl != currentUrl()`, which can never
        //   become true for a same-URL navigation (SPA route, fragment jump, same-URL
        //   goto) — it silently burns the whole timeout.
        // Poll document.readyState until 'complete' instead, which covers both
        // URL-changing and same-URL navigations. Best-effort: if the eval fails
        // (e.g. the page context is wedged), fall back to a short settle delay.
        var sawComplete = false
        try {
            val deadline = System.currentTimeMillis() + navigationPollTimeoutMillis
            while (System.currentTimeMillis() < deadline) {
                val state = driver.evaluateValue("document.readyState") as? String
                if (state == "complete") {
                    sawComplete = true
                    break
                }
                delay(navigationPollIntervalMillis)
            }
        } catch (e: Exception) {
            logger.debug("onDidNavigate: exception while polling readyState: ${e.message}")
        }

        if (sawComplete) {
            // The document became ready. The body must already exist — a short
            // DOM-ready budget is enough. Do NOT call the no-timeout
            // waitForSelector("body") overload: its default timeout is 60s, and
            // stacking it on top of the exhausted poll doubles the dead time
            // when the body never appears.
            driver.waitForSelector("body", navigationDomReadyTimeoutMillis)
        } else {
            // The document never became ready (e.g. the page context is
            // wedged and evals return null). Do NOT pile the 60s-default
            // waitForSelector("body") on top of the exhausted poll — surface
            // the problem and move on so the caller can recover.
            logger.warn(
                "onDidNavigate: document never became ready after navigation (url='{}'). " +
                        "Navigation may have failed silently.",
                driver.currentUrl()
            )
        }
        delay(1000.milliseconds)
    }

    /**
     *
     * */
    private fun normalizeDomain(domain: String): String {
        val parts = domain.split(".")
        if (parts.isEmpty()) {
            return domain
        }

        val topDomain = domainAlias.getOrDefault(parts.first(), parts.first())

        return if (parts.size == 1) topDomain else listOf(topDomain).plus(parts.drop(1)).joinToString(".")
    }

    private fun normalizeArguments(
        domain: String,
        method: String,
        arguments: Map<String, Any?>,
        spec: ToolSpec?
    ): MutableMap<String, Any?> {
        if (arguments.isEmpty() || spec == null) {
            if (domain == "tab" && method in setOf("eval", "evaluateValue", "evaluateValueDetail")) {
                return normalizeTabEvaluationArguments(method, arguments)
            }
            return arguments.toMutableMap()
        }

        if (domain == "browser" && method in setOf("switchTab", "closeTab")) {
            return normalizeBrowserTabArguments(arguments, spec)
        }

        if (domain == "tab" && method in setOf("eval", "evaluateValue", "evaluateValueDetail")) {
            return normalizeTabEvaluationArguments(method, arguments)
        }

        val normalized = linkedMapOf<String, Any?>()

        arguments.entries
            .filter { it.key.toIntOrNull() == null }
            .forEach { (key, value) -> normalized[key] = value }

        arguments.entries
            .mapNotNull { entry -> entry.key.toIntOrNull()?.let { it to entry.value } }
            .sortedBy { it.first }
            .forEach { (index, value) ->
                val targetName = spec.arguments.getOrNull(index)?.name ?: index.toString()
                normalized.putIfAbsent(targetName, value)
            }

        return normalized.toMutableMap()
    }

    private fun normalizeBrowserTabArguments(arguments: Map<String, Any?>, spec: ToolSpec): MutableMap<String, Any?> {
        val normalized = linkedMapOf<String, Any?>()

        arguments.entries
            .filter { it.key.toIntOrNull() == null }
            .forEach { (key, value) -> normalized[key] = value }

        val positional = arguments.entries
            .mapNotNull { entry -> entry.key.toIntOrNull()?.let { it to entry.value } }
            .sortedBy { it.first }

        val shouldTreatSinglePositionalAsTabId = positional.size == 1 &&
            positional.first().first == 0 &&
            !normalized.containsKey("index") &&
            !normalized.containsKey("tabId")

        positional.forEach { (index, value) ->
            val targetName = when {
                shouldTreatSinglePositionalAsTabId && value !is Number -> "tabId"
                else -> spec.arguments.getOrNull(index)?.name ?: index.toString()
            }
            normalized.putIfAbsent(targetName, value)
        }

        return normalized.toMutableMap()
    }

    private fun normalizeTabEvaluationArguments(method: String, arguments: Map<String, Any?>): MutableMap<String, Any?> {
        val normalized = linkedMapOf<String, Any?>()

        arguments.entries
            .filter { it.key.toIntOrNull() == null }
            .forEach { (key, value) -> normalized[key] = value }

        val positional = arguments.entries
            .mapNotNull { entry -> entry.key.toIntOrNull()?.let { it to entry.value } }
            .sortedBy { it.first }

        positional.forEach { (index, value) ->
            val targetName = when (index) {
                0 -> "expression"
                1 -> if (method == "eval") "selector" else "functionDeclaration"
                else -> index.toString()
            }
            normalized.putIfAbsent(targetName, value)
        }

        return normalized.toMutableMap()
    }
}
