package ai.platon.pulsar.rest.api.service

import ai.platon.pulsar.agent.tool.UserCommandExecutor
import ai.platon.pulsar.agentic.tools.advanced.agent.AgentSessionContext
import ai.platon.pulsar.agentic.tools.advanced.agent.AgentSessionIndex
import ai.platon.pulsar.agentic.tools.advanced.agent.AgentTaskStatus
import ai.platon.pulsar.common.getLogger
import ai.platon.pulsar.rest.session.ManagedSession
import ai.platon.pulsar.rest.session.SessionKind
import ai.platon.pulsar.skeleton.PulsarSettings
import org.springframework.stereotype.Service

/**
 * The operator view of the agent sessions this backend remembers: which workspaces they
 * ran in, when, and what one session's context contains.
 *
 * This is what the web console's sidebar draws (`agent.html`): a workspace → session tree
 * where clicking a session switches the page to it and restores its transcript.
 *
 * ## Where the data comes from
 *
 * One row per task, newest per task id ([UserCommandExecutor.agentTaskStatuses]), plus the
 * per-session conversation snapshots ([AgentSessionIndex]). A session is known when either
 * source mentions it: a conversation that outlived its tasks still restores, and a session
 * whose context has expired still lists the tasks it ran.
 *
 * ## What "workspace" means
 *
 * The directory the session's tasks actually used. Only a caller-named directory
 * (`agent run --workspace`, [AgentTaskStatus.workspaceExplicit]) is a durable workspace;
 * every other task writes into its own per-task directory under the agent data root, which
 * is throw-away by design, so those sessions are grouped under the **temporary workspace**
 * instead of inventing a workspace per task id.
 *
 * The grouping is a pure function of the two inputs ([AgentSessionGrouping]) so the rules
 * can be tested without a backend.
 */
@Service
class AgentSessionsService(
    private val commandExecutor: UserCommandExecutor,
    private val sessionIndex: AgentSessionIndexProvider,
) {
    private val logger = getLogger(AgentSessionsService::class)

    /** How long a listing is reused: the sidebar polls, and the task registry is a file. */
    private val cacheMillis = 2_000L

    @Volatile
    private var cachedAt: Long = 0L

    @Volatile
    private var cached: AgentSessionsView? = null

    /**
     * Every workspace with the sessions that ran in it, newest activity first.
     *
     * @param refresh true bypasses the short reuse cache (an explicit "refresh" click).
     */
    fun sessions(refresh: Boolean = false): AgentSessionsView {
        val now = System.currentTimeMillis()
        cached?.let { view ->
            if (!refresh && now - cachedAt <= cacheMillis) return view
        }
        val view = runCatching {
            AgentSessionGrouping.group(
                statuses = commandExecutor.agentTaskStatuses(),
                contexts = sessionIndex.list(),
                liveSessions = commandExecutor.liveAgentSessionIds(),
                now = now,
            )
        }.onFailure { e ->
            // The sidebar must never take the console down: an unreadable registry is
            // reported as an empty tree with the reason in the log.
            logger.warn("Building the agent session tree failed: {}", e.message)
        }.getOrDefault(AgentSessionsView(emptyList(), now))
        cached = view
        cachedAt = now
        return view
    }

    /**
     * One session's restored context, or `null` when this backend does not know it.
     *
     * The response carries both halves an operator needs after clicking the session: the
     * remembered conversation turns (what the next task would inherit) and the tasks it
     * ran (ids, statuses, files, workspace) so a task can still be followed or read.
     */
    fun context(sessionId: String): AgentSessionContextView? {
        val key = sessionId.trim()
        if (key.isEmpty()) return null
        val now = System.currentTimeMillis()
        val statuses = commandExecutor.agentTaskStatuses().filter { it.sessionId?.trim() == key }
        val conversation = sessionIndex.of(key)
        if (statuses.isEmpty() && conversation == null) return null
        val live = commandExecutor.liveAgentSessionIds().contains(key)
        val managed = runCatching { commandExecutor.sessionManager.getSession(key) }.getOrNull()
        val browser = managed?.let { buildSessionBrowserView(it) }
        return AgentSessionGrouping.contextOf(key, statuses, conversation, live, now, browser)
    }

    /**
     * Build a [SessionBrowserView] from a live [ManagedSession], or `null` when the
     * session kind / browser identity cannot be determined (should not happen for a
     * session the manager knows about, but attached sessions before the browser
     * connects do carry a SessionKind without a browser identity yet).
     *
     * The reason string must be **honest, not declarative** — Browser4 does not know
     * whether a capability came from the CLI user, from an AI agent, or from another
     * caller, so it must not say "你指定了" or "AI 选择了". What it *can* state:
     *   - whether a channel was explicitly present in the capabilities map the
     *     caller handed us (identity of the caller unknown), or whether we fell
     *     back to our hardcoded default — the engine, not an AI decision.
     *   - the connection method (launched / cdp attach / extension attach / swarm)
     *     and what that implies about process ownership.
     *   - what browser actually drove, if we can observe it.
     */
    private fun buildSessionBrowserView(session: ManagedSession): SessionBrowserView {
        val kind = session.kind
        val caps = session.capabilities.orEmpty()
        val browser = session.browserIdentity
        val displayMode = runCatching {
            PulsarSettings.parse(session.capabilities).displayMode?.name
        }.getOrNull()
        // Whether capabilities carried a channel key — we know *someone* asked for it,
        // but we do not know who (CLI flag, LLM tool arg, extension, …).
        val requestedChannel = caps["channel"]?.takeIf { it.isNotBlank() }
            ?: caps["browser.channel"]?.takeIf { it.isNotBlank() }
        val hasExplicitChannel = !requestedChannel.isNullOrBlank()

        val connectMethod = when (kind) {
            SessionKind.BROWSER4_LAUNCHED -> "Browser4 启动本地浏览器"
            SessionKind.CDP_ATTACHED -> "通过 CDP 远程调试端口附加"
            SessionKind.EXTENSION_ATTACHED -> "通过 Browser4 扩展 WebSocket 附加"
            SessionKind.SWARM -> "Swarm 并行集群中的共享浏览器池"
        }

        // The actual browser that was driving, with version. "浏览器" as fallback so the
        // chip never shows an empty right half.
        val actualBrowser = browser?.run {
            val name = name ?: family
            if (version != null) "$name $version" else (name ?: "浏览器")
        } ?: "浏览器"

        val reason = when (kind) {
            SessionKind.BROWSER4_LAUNCHED -> {
                // "显式指定" vs "引擎默认" — we do not attribute the explicit case to a
                // specific caller because the engine genuinely cannot tell who set it.
                val channelPart = if (hasExplicitChannel) {
                    val ch = requestedChannel!!
                    val matched = browser?.family?.equals(ch, ignoreCase = true) == true
                    if (matched) "capabilities 指定 channel=$ch"
                    else "capabilities 指定 channel=$ch，实际启动的是 $actualBrowser"
                } else {
                    // Honest: this was a hardcoded engine default, not an AI decision.
                    // Chrome is what PulsarWebDriver picks when nothing pins the channel.
                    "capabilities 未指定 channel，引擎使用默认通道（Chrome）"
                }
                val modePart = displayMode?.let { mode ->
                    val modeVerb = when (mode) {
                        "HEADLESS" -> "显示模式=HEADLESS"
                        "GUI" -> "显示模式=GUI"
                        "SUPERVISED" -> "显示模式=SUPERVISED"
                        else -> "显示模式=$mode"
                    }
                    modeVerb
                } ?: "显示模式未显式指定，使用后端配置默认值"
                "$channelPart；$modePart。Browser4 自主拉起进程，完全控制其生命周期。"
            }
            SessionKind.CDP_ATTACHED -> {
                val ch = session.attachChannel?.takeIf { it.isNotBlank() }?.let { "请求通道 $it，" } ?: ""
                val matched = browser?.family?.let { fam ->
                    session.attachChannel?.let { ch -> fam.equals(ch, ignoreCase = true) }
                }
                val matchPart = when {
                    matched == true -> "目标端点确认为 $actualBrowser"
                    matched == false -> "注意：请求通道与端点实际浏览器 ($actualBrowser) 不匹配"
                    else -> "端点实际浏览器 $actualBrowser"
                }
                "attach --cdp 附加到调用方已经启动的浏览器，Browser4 不拥有进程。$ch$matchPart。"
            }
            SessionKind.EXTENSION_ATTACHED -> {
                val identityPart = browser?.let {
                    "通过扩展握手识别为 $actualBrowser"
                } ?: "等待浏览器侧扩展连接"
                "attach --extension：Browser4 Chrome/Edge 扩展在用户自己的浏览器里建立 WebSocket 通道，Browser4 不拥有进程。$identityPart。"
            }
            SessionKind.SWARM -> {
                val channelPart = if (hasExplicitChannel) {
                    "capabilities 指定 channel=$requestedChannel"
                } else {
                    "capabilities 未指定 channel，使用后端默认浏览器池"
                }
                "swarm create 创建的并行采集集群。$channelPart，Browser4 统一管理池子里的进程生命周期。"
            }
        }

        return SessionBrowserView(
            kind = kind.name,
            connectMethod = connectMethod,
            reason = reason,
            browserName = browser?.name,
            browserFamily = browser?.family,
            browserVersion = browser?.version,
            displayMode = displayMode,
            attachChannel = session.attachChannel,
            ownsBrowser = kind.ownsBrowser,
        )
    }
}

/**
 * The persisted per-session conversations, exposed as an injectable bean.
 *
 * [AgentSessionsService] must be unit-testable without touching the real data directory, and
 * the index itself reads a process-wide JSONL file — so the indirection is the seam a test
 * replaces with a stub. Production behaviour is exactly [AgentSessionIndex].
 *
 * The age filter is deliberately off ([AgentSessionIndex.NO_TTL]): the sidebar is a history
 * browser and lists every session the log still holds. A session older than the runner's
 * context TTL stays openable here; the TTL only governs what a *new* task of that session
 * inherits.
 */
@Service
class AgentSessionIndexProvider {

    /** Every remembered session, newest activity first. */
    fun list(): List<AgentSessionContext> =
        AgentSessionIndex.list(ttlMinutes = AgentSessionIndex.NO_TTL)

    /** One session's remembered conversation, or `null` when the log does not hold it. */
    fun of(sessionId: String): AgentSessionContext? =
        AgentSessionIndex.of(sessionId, ttlMinutes = AgentSessionIndex.NO_TTL)
}

/**
 * The pure grouping rules behind [AgentSessionsService].
 *
 * Kept as an object (not private methods) because the rules are the contract the sidebar
 * depends on: which workspace a session belongs to, when a session is "temporary", and
 * what ordering an operator sees.
 */
internal object AgentSessionGrouping {

    /** Group id of sessions whose tasks never named a durable workspace. */
    const val TEMPORARY_GROUP_ID = "__temporary__"

    /** Display name of the temporary group (the page is Chinese-first). */
    const val TEMPORARY_GROUP_NAME = "临时工作区"

    /** Turns a context response may carry; [AgentSessionIndex.MAX_TURNS] is the hard cap. */
    const val MAX_TURNS = AgentSessionIndex.MAX_TURNS

    /** Tasks a context response may carry (newest first). */
    const val MAX_TASKS = 200

    /** Tasks one session summary may carry. */
    const val MAX_SUMMARY_TASKS = 50

    /**
     * Build the workspace tree.
     *
     * A session is filed under the workspace of its **newest** task that named one; if no
     * task did, it is temporary. That is deliberately one group per session: a session is
     * a conversation, and scattering one conversation across every directory its tasks
     * touched would defeat the point of grouping. The other tasks' directories are still
     * visible on the task rows.
     */
    fun group(
        statuses: List<AgentTaskStatus>,
        contexts: List<AgentSessionContext>,
        liveSessions: Set<String>,
        now: Long = System.currentTimeMillis(),
    ): AgentSessionsView {
        val contextsById = contexts.associateBy { it.sessionId }
        val tasksBySession = statuses
            .mapNotNull { status -> status.sessionId?.trim()?.takeIf { it.isNotEmpty() }?.let { it to status } }
            .groupBy({ it.first }, { it.second })

        val sessionIds = (tasksBySession.keys + contextsById.keys).toSortedSet()
        val groups = LinkedHashMap<String, MutableList<AgentSessionSummary>>()

        sessionIds.forEach { sessionId ->
            val tasks = tasksBySession[sessionId].orEmpty().sortedByDescending { it.lastActivity() }
            val conversation = contextsById[sessionId]
            val explicitWorkspace = tasks
                .firstOrNull { it.workspaceExplicit && !it.workspace.isNullOrBlank() }
                ?.workspace
            val group = workspaceGroupOf(explicitWorkspace)
            val activity = maxOf(
                tasks.firstOrNull()?.lastActivity()?.toEpochMilli() ?: 0L,
                conversation?.updatedAt ?: 0L,
            )
            val summary = AgentSessionSummary(
                sessionId = sessionId,
                live = liveSessions.contains(sessionId),
                running = tasks.any { !it.isDone },
                taskCount = maxOf(tasks.size, conversation?.taskCount ?: 0),
                turnCount = conversation?.turns?.size ?: 0,
                lastActivity = activity,
                workspace = group.path,
                temporary = group.temporary,
                lastTask = tasks.firstOrNull()?.let { taskView(it) },
                tasks = tasks.take(MAX_SUMMARY_TASKS).map { taskView(it) },
            )
            groups.getOrPut(group.id) { mutableListOf() }.add(summary)
        }

        val workspaces = groups.map { (id, sessions) ->
            val first = sessions.first()
            AgentSessionWorkspaceGroup(
                id = id,
                name = if (first.temporary) TEMPORARY_GROUP_NAME else workspaceName(first.workspace),
                path = first.workspace,
                temporary = first.temporary,
                sessions = sessions.sortedByDescending { it.lastActivity },
            )
        }.sortedWith(
            // Durable workspaces first (alphabetically, so the list is stable), the
            // temporary pile last: it is the fallback, not the place to look first.
            compareBy<AgentSessionWorkspaceGroup> { it.temporary }
                .thenBy { it.path?.lowercase().orEmpty() }
        )

        return AgentSessionsView(workspaces = workspaces, generatedAt = now)
    }

    /** One session's restored context. */
    fun contextOf(
        sessionId: String,
        statuses: List<AgentTaskStatus>,
        conversation: AgentSessionContext?,
        live: Boolean,
        now: Long = System.currentTimeMillis(),
        browser: SessionBrowserView? = null,
    ): AgentSessionContextView {
        val tasks = statuses.sortedByDescending { it.lastActivity() }
        val explicitWorkspace = tasks
            .firstOrNull { it.workspaceExplicit && !it.workspace.isNullOrBlank() }
            ?.workspace
        val group = workspaceGroupOf(explicitWorkspace)
        val turns = (conversation?.turns ?: emptyList())
            .takeLast(MAX_TURNS)
            .map { AgentSessionTurnView(it.role, it.text) }
        val lastActivity = maxOf(
            tasks.firstOrNull()?.lastActivity()?.toEpochMilli() ?: 0L,
            conversation?.updatedAt ?: 0L,
        )
        return AgentSessionContextView(
            sessionId = sessionId,
            workspace = group.path,
            temporary = group.temporary,
            live = live,
            updatedAt = if (lastActivity > 0) lastActivity else now,
            taskCount = maxOf(tasks.size, conversation?.taskCount ?: 0),
            turnCount = turns.size,
            turnsTruncated = conversation?.turnsTruncated == true,
            compressed = conversation?.compressed,
            turns = turns,
            tasks = tasks.take(MAX_TASKS).map { taskView(it) },
            browser = browser,
        )
    }

    private fun taskView(status: AgentTaskStatus): AgentSessionTaskView {
        // The completion report is what `agent result.filesChanged` shows; the mutation log
        // ([AgentTaskStatus.deliverables]) is the fallback for a run that never reported. Using
        // only the mutation log made a task that plainly wrote two files claim "0 文件" in the
        // sidebar, which is exactly the kind of wrong number an operator would trust.
        val reported = status.agentState?.filesChanged?.size?.takeIf { it > 0 }
        return AgentSessionTaskView(
            id = status.id,
            instruction = status.submittedTask?.takeIf { it.isNotBlank() },
            title = status.title?.takeIf { it.isNotBlank() },
            status = status.processState,
            statusCode = status.statusCode,
            cancelled = status.cancelled,
            workspace = status.workspace,
            workspaceExplicit = status.workspaceExplicit,
            startedAt = status.startedTime?.toEpochMilli(),
            finishedAt = status.finishTime?.toEpochMilli(),
            lastActivity = status.lastActivity().toEpochMilli(),
            filesChanged = reported ?: status.deliverables?.size ?: 0,
        )
    }

    private data class WorkspaceGroup(val id: String, val path: String?, val temporary: Boolean)

    /**
     * The group a task row's directory belongs to.
     *
     * The path is normalized **lexically**, never through [java.nio.file.Path.toAbsolutePath]:
     * the row was written by this machine, so it is already absolute, and resolving it again
     * would (a) depend on the backend's working directory and (b) make the group id change
     * when a deleted directory can no longer be resolved. Separator style and case are folded
     * only for the id, so `D:\Work\Corpus` and `d:/work/corpus/` are one workspace while the
     * display path stays exactly what the task recorded.
     */
    private fun workspaceGroupOf(explicitWorkspace: String?): WorkspaceGroup {
        val raw = explicitWorkspace?.trim()?.takeIf { it.isNotEmpty() }
            ?: return WorkspaceGroup(TEMPORARY_GROUP_ID, null, true)
        val path = raw.trimEnd('/', '\\')
        return WorkspaceGroup(
            id = path.replace('\\', '/').lowercase(),
            path = path,
            temporary = false,
        )
    }

    private fun workspaceName(path: String?): String {
        if (path.isNullOrBlank()) return TEMPORARY_GROUP_NAME
        val tail = path.trimEnd('/', '\\').substringAfterLast('/').substringAfterLast('\\')
        return tail.ifBlank { path }
    }
}

/** The tree the sidebar draws: workspaces first, the temporary pile last. */
data class AgentSessionsView(
    val workspaces: List<AgentSessionWorkspaceGroup>,
    val generatedAt: Long,
)

/** One workspace and the sessions that ran in it. */
data class AgentSessionWorkspaceGroup(
    val id: String,
    val name: String,
    val path: String?,
    val temporary: Boolean,
    val sessions: List<AgentSessionSummary>,
)

/** One session (a cross-task conversation), as the sidebar and the restore view need it. */
data class AgentSessionSummary(
    val sessionId: String,
    val live: Boolean,
    val running: Boolean,
    val taskCount: Int,
    val turnCount: Int,
    val lastActivity: Long,
    val workspace: String?,
    val temporary: Boolean,
    val lastTask: AgentSessionTaskView?,
    val tasks: List<AgentSessionTaskView>,
)

/** One task of a session. */
data class AgentSessionTaskView(
    val id: String,
    val instruction: String?,
    /** The model-written short name of the task, when it has one (falls back to [instruction]). */
    val title: String?,
    val status: String,
    val statusCode: Int,
    val cancelled: Boolean,
    val workspace: String?,
    val workspaceExplicit: Boolean,
    val startedAt: Long?,
    val finishedAt: Long?,
    val lastActivity: Long,
    val filesChanged: Int,
)

/** One restored session: its remembered conversation plus the tasks it ran. */
data class AgentSessionContextView(
    val sessionId: String,
    val workspace: String?,
    val temporary: Boolean,
    val live: Boolean,
    val updatedAt: Long,
    val taskCount: Int,
    val turnCount: Int,
    val turnsTruncated: Boolean,
    val compressed: String?,
    val turns: List<AgentSessionTurnView>,
    val tasks: List<AgentSessionTaskView>,
    /**
     * How this session connects to its browser — the connection method, the browser that
     * is actually driving, and why that choice was made. `null` when the backend does not
     * have a live ManagedSession for this id (e.g. a session whose tasks/conversation
     * survive a restart but whose in-memory browser object is gone).
     */
    val browser: SessionBrowserView? = null,
)

/**
 * How one session connects to its browser — distilled from [ManagedSession.kind],
 * [ManagedSession.browserIdentity], [ManagedSession.capabilities] and
 * [ManagedSession.attachChannel]. Small and JSON-friendly: the agent console uses
 * this to show "what connects to what, and why".
 */
data class SessionBrowserView(
    /** [SessionKind] name: BROWSER4_LAUNCHED / CDP_ATTACHED / EXTENSION_ATTACHED / SWARM. */
    val kind: String,
    /** Human-readable Chinese label for the connection method. */
    val connectMethod: String,
    /** Human-readable Chinese explanation of why this method was chosen. */
    val reason: String,
    /** Name of the browser actually driving (e.g. "Google Chrome"), or null if unknown. */
    val browserName: String?,
    /** Normalized browser family: chrome / edge / brave / chromium-other / unknown. */
    val browserFamily: String?,
    /** Browser version string, or null if unknown. */
    val browserVersion: String?,
    /** Display mode pinned at session creation: GUI / HEADLESS / SUPERVISED, or null. */
    val displayMode: String?,
    /** Channel name requested at attach time (e.g. "chrome", "msedge"), or null. */
    val attachChannel: String?,
    /** Whether Browser4 owns the browser process lifecycle for this session. */
    val ownsBrowser: Boolean,
)

/** One conversation turn of a restored session. */
data class AgentSessionTurnView(
    val role: String,
    val text: String,
)
