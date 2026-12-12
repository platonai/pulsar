package ai.platon.pulsar.coding

import java.nio.file.Path
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

/**
 * Lifecycle state of one shell session.
 *
 * A session is created [RUNNING] and moves to exactly one terminal state; the terminal state never
 * changes again (a kill that arrives after the process already exited must not rewrite the
 * verdict). [FAILED_TO_START] exists so a launch failure is distinguishable from a command that
 * ran and exited non-zero — the model retries those differently.
 */
enum class ShellSessionState {
    RUNNING,
    COMPLETED,
    FAILED,
    TIMED_OUT,
    KILLED,
    FAILED_TO_START;

    val isTerminal: Boolean get() = this != RUNNING
}

/**
 * One shell command tracked by [CodingAgentShell], running or finished.
 *
 * The synchronous path registers a session only once it has its [ShellResult]; a background
 * session is registered before its process produces any output, so [result] stays `null` while it
 * runs and the caller reads the spool instead ([ShellSpool]).
 */
class ShellSession(
    val id: String,
    val command: String,
    val workingDir: Path? = null,
    /** True when the command was started with `background=true`. */
    val background: Boolean = false,
    val startedAt: Long = System.currentTimeMillis(),
) {
    private val lock = Any()

    /** Signalled when the session reaches a terminal state, so [ShellSessions] waiters wake up. */
    private val done = CountDownLatch(1)

    @Volatile
    var state: ShellSessionState = ShellSessionState.RUNNING
        private set

    /** The live process of a background session (`null` until started, and for synchronous ones). */
    @Volatile
    var process: Process? = null

    /** The spool pump threads of a background session, joined when the session is torn down. */
    @Volatile
    var pumps: List<Thread> = emptyList()

    /** Process id of the launched command, when it could be observed. */
    @Volatile
    var pid: Long? = null

    /** Wall-clock instant the hard timeout fires, when the command is bounded. */
    @Volatile
    var deadlineAt: Long? = null

    @Volatile
    var finishedAt: Long? = null

    @Volatile
    var exitCode: Int? = null

    @Volatile
    var stdoutBytes: Long = 0L

    @Volatile
    var stderrBytes: Long = 0L

    @Volatile
    var droppedBytes: Long = 0L

    /** The output spool, only for background sessions. */
    @Volatile
    var spool: ShellSpool? = null

    /** Terminal snapshot of a finished command; `null` while it runs, and for background sessions. */
    @Volatile
    var result: ShellResult? = null

    /**
     * One line appended to the last output read (timeout/kill explanation).
     *
     * It is kept here instead of appended to the spool file so the reason never pushes a capped
     * stream past its byte limit; a reader sees it on the read that reaches the end of the stream.
     */
    @Volatile
    var tailNote: String? = null

    val spoolDir: Path? get() = spool?.dir

    val isTerminal: Boolean get() = state.isTerminal

    /** Milliseconds since the session started (frozen once it reached a terminal state). */
    val elapsedMs: Long get() = (finishedAt ?: System.currentTimeMillis()) - startedAt

    /** Wait until the session reaches a terminal state; false when [timeoutMs] elapsed first. */
    fun awaitTerminal(timeoutMs: Long): Boolean {
        if (isTerminal) return true
        return runCatching { done.await(timeoutMs.coerceAtLeast(0L), TimeUnit.MILLISECONDS) }.getOrDefault(false)
    }

    fun attachSpool(spool: ShellSpool) {
        this.spool = spool
    }

    /**
     * Move [RUNNING] → [state] and record the outcome.
     *
     * Returns false when the session is already terminal or [state] is [RUNNING]: a late timeout,
     * kill or completion report must not overwrite the verdict that was observed first.
     */
    fun finish(state: ShellSessionState, exitCode: Int? = null, result: ShellResult? = null): Boolean {
        if (!state.isTerminal) return false
        synchronized(lock) {
            if (this.state.isTerminal) return false
            this.state = state
            this.exitCode = exitCode
            this.result = result
            this.finishedAt = System.currentTimeMillis()
            done.countDown()
            return true
        }
    }

    /** [finish] with the state derived from an already-built [ShellResult]. */
    fun finishFrom(result: ShellResult): Boolean {
        val state = when {
            result.timedOut -> ShellSessionState.TIMED_OUT
            result.exitCode == 0 -> ShellSessionState.COMPLETED
            else -> ShellSessionState.FAILED
        }
        return finish(state, result.exitCode, result)
    }

    override fun toString(): String = "ShellSession(id=$id, state=$state, exitCode=$exitCode, command='$command')"
}

/**
 * Tunables of the background execution mode, read once per shell instance from JVM properties.
 *
 * The defaults keep a task that never opts in exactly as it is today: [maxSessions] bounds only
 * *concurrently running* background sessions, and the retention knobs bound the terminal ones that
 * would otherwise accumulate for the lifetime of the backend process.
 */
data class ShellBackgroundSettings(
    /** Hard cap of `timeoutSeconds` for a background command. */
    val maxSeconds: Long = DEFAULT_MAX_SECONDS,
    /** Concurrently running background sessions a shell accepts. */
    val maxSessions: Int = DEFAULT_MAX_SESSIONS,
    /** Bytes kept per stream on disk before output is dropped. */
    val logCapBytes: Long = DEFAULT_LOG_CAP_BYTES,
    /** How long a finished session stays listed. */
    val retainMinutes: Long = DEFAULT_RETAIN_MINUTES,
    /** Upper bound of finished sessions kept, oldest evicted first. */
    val maxRetained: Int = DEFAULT_MAX_RETAINED,
) {
    companion object {
        const val DEFAULT_MAX_SECONDS = 3600L
        const val DEFAULT_MAX_SESSIONS = 8
        const val DEFAULT_LOG_CAP_BYTES = 8L * 1024 * 1024
        const val DEFAULT_RETAIN_MINUTES = 60L
        const val DEFAULT_MAX_RETAINED = 64

        const val PROP_MAX_SECONDS = "browser4.agent.shell.background.maxSeconds"
        const val PROP_MAX_SESSIONS = "browser4.agent.shell.background.maxSessions"
        const val PROP_LOG_CAP_BYTES = "browser4.agent.shell.background.logCapBytes"
        const val PROP_RETAIN_MINUTES = "browser4.agent.shell.background.retainMinutes"
        const val PROP_MAX_RETAINED = "browser4.agent.shell.background.maxRetained"

        /**
         * Read the settings from JVM properties, keeping the default for a missing, blank or
         * non-positive value — a typo must not silently disable the cap it was meant to set.
         */
        fun fromSystemProperties(): ShellBackgroundSettings {
            val defaults = ShellBackgroundSettings()
            return ShellBackgroundSettings(
                maxSeconds = positiveLong(PROP_MAX_SECONDS, defaults.maxSeconds),
                maxSessions = positiveLong(PROP_MAX_SESSIONS, defaults.maxSessions.toLong()).toInt(),
                logCapBytes = positiveLong(PROP_LOG_CAP_BYTES, defaults.logCapBytes),
                retainMinutes = positiveLong(PROP_RETAIN_MINUTES, defaults.retainMinutes),
                maxRetained = positiveLong(PROP_MAX_RETAINED, defaults.maxRetained.toLong()).toInt(),
            )
        }

        private fun positiveLong(key: String, default: Long): Long =
            System.getProperty(key)?.trim()?.toLongOrNull()?.takeIf { it > 0 } ?: default
    }

    /** Milliseconds a finished session is retained before pruning removes it. */
    internal val retainMillis: Long get() = TimeUnit.MINUTES.toMillis(retainMinutes)
}