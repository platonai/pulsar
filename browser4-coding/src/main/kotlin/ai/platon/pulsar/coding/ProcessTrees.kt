package ai.platon.pulsar.coding

import org.slf4j.LoggerFactory
import java.util.concurrent.TimeUnit

/**
 * Terminate a launched command **and the children it spawned**.
 *
 * `Process.destroyForcibly()` kills exactly one process. A shell command that starts a compiler
 * daemon, a dev server or a `cmd /c start`ed helper leaves those children running, and they keep
 * the pipes open (the synchronous capture then waits out its grace period) or keep holding a port.
 * Measured on the `b4.run` path and on the timeout path of `coding.shell`, this is the difference
 * between "the command stopped" and "the command's work stopped".
 *
 * Killing is best effort by design: a child may already be gone or may run under an account this
 * JVM cannot signal. Failures are logged and the verdict is reported as "the tree is gone", never
 * thrown — a kill path that throws would mask the real outcome of the command.
 */
object ProcessTrees {
    private val logger = LoggerFactory.getLogger(ProcessTrees::class.java)

    /**
     * Kill [process] and every descendant, then wait up to [graceMs] for the root to disappear.
     *
     * Idempotent: calling it on an already-dead tree is a no-op.
     *
     * @return true when the whole tree is gone afterwards (also when it was already gone)
     */
    fun kill(process: Process, graceMs: Long = 2_000L): Boolean {
        val handle = runCatching { process.toHandle() }.getOrNull() ?: return false

        val descendants = ArrayList<ProcessHandle>()
        runCatching {
            handle.descendants().use { stream -> stream.forEach { descendants.add(it) } }
        }.onFailure {
            logger.warn("cannot enumerate the children of pid {}: {}", handle.pid(), it.message)
        }

        // Children first: killing the root first can reparent (POSIX) or orphan (Windows) the
        // grandchildren before they are addressed.
        for (child in descendants) {
            runCatching { child.destroyForcibly() }
                .onFailure { logger.warn("cannot kill child pid {}: {}", child.pid(), it.message) }
        }
        runCatching { process.destroyForcibly() }
            .onFailure { logger.warn("cannot kill pid {}: {}", handle.pid(), it.message) }

        if (graceMs > 0) {
            runCatching { process.waitFor(graceMs, TimeUnit.MILLISECONDS) }
        }
        val treeGone = !process.isAlive && descendants.none { it.isAlive }
        if (!treeGone) {
            logger.warn(
                "process tree of pid {} is still alive {}ms after the kill",
                handle.pid(),
                graceMs,
            )
        }
        return treeGone
    }
}