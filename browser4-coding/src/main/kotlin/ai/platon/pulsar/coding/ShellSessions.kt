package ai.platon.pulsar.coding

import org.slf4j.LoggerFactory
import java.nio.file.Path
import java.util.concurrent.ConcurrentHashMap

/**
 * Bounded registry of the shell sessions one [CodingAgentShell] has produced.
 *
 * It replaces an unbounded `ConcurrentHashMap<String, ShellResult>`: a long-lived backend that ran
 * thousands of commands kept every result, and the string in each one, for the life of the process.
 * The bounds are deliberately split in two:
 *
 * - [ShellBackgroundSettings.maxSessions] caps *concurrently running* sessions. A background
 *   command holds a real process and a spool, so the cap answers "how much can this task start at
 *   once" and its refusal tells the caller to `shellKill` or `shellWait` instead of retrying.
 * - [ShellBackgroundSettings.retainMinutes] / [ShellBackgroundSettings.maxRetained] bound the
 *   finished ones, FIFO by completion time. Eviction deletes the session's spool with it, so the
 *   `.shells` directory cannot grow without bound either.
 *
 * Finished synchronous sessions are recorded through [record] and never consume a running slot:
 * `coding.shell` without `background=true` must behave exactly as before.
 */
class ShellSessions(
    private val settings: ShellBackgroundSettings = ShellBackgroundSettings(),
) {
    companion object {
        private val logger = LoggerFactory.getLogger(ShellSessions::class.java)
    }

    private val sessions = ConcurrentHashMap<String, ShellSession>()

    val size: Int get() = sessions.size

    /** Number of sessions whose command has not reached a terminal state. */
    fun runningCount(): Int = sessions.values.count { !it.isTerminal }

    /**
     * Whether one more background session would fit, without reserving the slot.
     *
     * A caller that must do side-effecting work before it can call [register] (launching the
     * process, creating its spool) asks this first so a full registry refuses before anything is
     * created; [register] still re-checks, so two concurrent starts cannot both win.
     *
     * @return `null` when a session may start, otherwise the actionable refusal
     */
    fun admissionError(): String? = synchronized(sessions) {
        pruneLocked(System.currentTimeMillis())
        val running = sessions.values.filter { !it.isTerminal }
        if (running.size >= settings.maxSessions) {
            "Error: too many background shell sessions (${running.size} of ${settings.maxSessions} " +
                "allowed are running: ${running.joinToString(", ") { it.id }}) — finish one first with " +
                "coding.shellWait, or stop it with coding.shellKill, then start this command."
        } else {
            null
        }
    }

    /**
     * Reserve a slot for a background session.
     *
     * @return `null` when the session was admitted, otherwise an actionable refusal for the model
     */
    fun register(session: ShellSession): String? {
        synchronized(sessions) {
            admissionError()?.let { return it }
            sessions[session.id] = session
            return null
        }
    }

    /**
     * Record the terminal snapshot of a synchronous session.
     *
     * [workingDir] is optional because [ShellResult] does not carry it; the caller has it.
     */
    fun record(result: ShellResult, workingDir: Path? = null): ShellSession {
        val session = ShellSession(
            id = result.sessionId,
            command = result.command,
            workingDir = workingDir,
            startedAt = System.currentTimeMillis() - result.durationMs,
        )
        session.finishFrom(result)
        synchronized(sessions) {
            sessions[session.id] = session
            pruneLocked(System.currentTimeMillis())
        }
        return session
    }

    fun get(sessionId: String): ShellSession? = sessions[sessionId]

    /** Every session, oldest start first (stable listing for the model). */
    fun list(): List<ShellSession> = sessions.values.sortedBy { it.startedAt }

    /** Drop expired and over-quota finished sessions, deleting their spools. */
    fun prune(now: Long = System.currentTimeMillis()) {
        synchronized(sessions) { pruneLocked(now) }
    }

    /** Remove every session and its spool. Running processes are the caller's responsibility. */
    fun clear() {
        synchronized(sessions) {
            sessions.values.forEach { runCatching { it.spool?.delete() } }
            sessions.clear()
        }
    }

    private fun pruneLocked(now: Long) {
        val cutoff = now - settings.retainMillis
        sessions.values
            .filter { it.isTerminal && (it.finishedAt ?: now) < cutoff }
            .forEach { evictLocked(it) }
        val finished = sessions.values.filter { it.isTerminal }.sortedBy { it.finishedAt ?: 0L }
        val overflow = finished.size - settings.maxRetained
        if (overflow > 0) {
            finished.take(overflow).forEach { evictLocked(it) }
        }
    }

    private fun evictLocked(session: ShellSession) {
        sessions.remove(session.id)
        runCatching { session.spool?.delete() }.onFailure {
            logger.warn("cannot delete the spool of {}: {}", session.id, it.message)
        }
    }
}