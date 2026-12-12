package ai.platon.pulsar.coding

import org.slf4j.LoggerFactory
import java.io.InputStream
import java.nio.ByteBuffer
import java.nio.charset.StandardCharsets
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardOpenOption
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong

/**
 * Append-only byte spool that makes a running command's output readable while it runs.
 *
 * The synchronous shell path captures a finished command's output in memory and returns it in one
 * piece; that cannot work for a process that may run for an hour, so a background session writes
 * its streams to `<workspace>/.b4scratch/.shells/<sessionId>.{out,err}` and the reader asks for a
 * byte range. Two properties matter:
 *
 * - **Bounded memory and disk.** A pump thread copies through a fixed 8 KiB buffer and stops
 *   appending once [capBytes] is reached, counting what it discarded as `droppedBytes`. It keeps
 *   *draining* the pipe afterwards on purpose: a process blocked writing to a full pipe would look
 *   hung, which is exactly what a chatty dev server does.
 * - **Consumable offsets.** [readText] returns `nextOffset` on a UTF-8 code-point boundary, so a
 *   poll loop never duplicates or loses a character — including for CJK output, where a fixed byte
 *   window would otherwise split a 3-byte character.
 */
class ShellSpool(
    workspace: Path,
    val sessionId: String,
    private val capBytes: Long = ShellBackgroundSettings.DEFAULT_LOG_CAP_BYTES,
) {
    companion object {
        private val logger = LoggerFactory.getLogger(ShellSpool::class.java)

        const val SCRATCH_DIR = ".b4scratch"
        const val SHELLS_DIR = ".shells"

        /** Fixed pump buffer; output is never read into memory in one piece. */
        private const val BUFFER_BYTES = 8 * 1024

        /** Longest UTF-8 code point, used as look-behind when cutting a read on a boundary. */
        private const val MAX_UTF8_SEQUENCE = 4
    }

    val dir: Path = workspace.toAbsolutePath().normalize().resolve(SCRATCH_DIR).resolve(SHELLS_DIR)
    val stdoutFile: Path = dir.resolve("$sessionId.out")
    val stderrFile: Path = dir.resolve("$sessionId.err")
    val metaFile: Path = dir.resolve("$sessionId.meta.json")

    private val written = ConcurrentHashMap<Path, AtomicLong>()
    private val dropped = ConcurrentHashMap<Path, AtomicLong>()

    /** One decoded read from the spool. */
    data class Chunk(
        val text: String,
        /** Offset to pass next; lands on a UTF-8 boundary and is never smaller than the input. */
        val nextOffset: Long,
        /** Bytes currently spooled for this stream. */
        val totalBytes: Long,
        /** Bytes the pump discarded because the cap was hit. */
        val droppedBytes: Long,
    )

    /** Create the spool directory and empty both stream files. */
    fun open(): ShellSpool {
        Files.createDirectories(dir)
        // Truncate: an id is unique per shell instance, but a recycled spool must not inherit
        // output from a previous run under the same workspace.
        Files.write(stdoutFile, ByteArray(0))
        Files.write(stderrFile, ByteArray(0))
        written[stdoutFile] = AtomicLong()
        written[stderrFile] = AtomicLong()
        dropped[stdoutFile] = AtomicLong()
        dropped[stderrFile] = AtomicLong()
        return this
    }

    /**
     * Start the daemon thread that copies [input] into [file].
     *
     * The thread is a daemon so a command that detached a child holding the pipe cannot keep the
     * backend alive; callers that need the tail of the output join it with [awaitPumps].
     */
    fun startPump(name: String, input: InputStream, file: Path): Thread {
        val writtenCounter = written.computeIfAbsent(file) { AtomicLong() }
        val droppedCounter = dropped.computeIfAbsent(file) { AtomicLong() }
        val thread = Thread({
            val buffer = ByteArray(BUFFER_BYTES)
            try {
                input.use { stream ->
                    Files.newOutputStream(
                        file,
                        StandardOpenOption.CREATE,
                        StandardOpenOption.APPEND,
                        StandardOpenOption.WRITE,
                    ).use { sink ->
                        while (true) {
                            val read = stream.read(buffer)
                            if (read < 0) break
                            if (read == 0) continue
                            val room = (capBytes - writtenCounter.get()).coerceAtLeast(0L)
                            val accepted = minOf(room, read.toLong()).toInt()
                            if (accepted > 0) {
                                sink.write(buffer, 0, accepted)
                                writtenCounter.addAndGet(accepted.toLong())
                            }
                            if (accepted < read) {
                                droppedCounter.addAndGet((read - accepted).toLong())
                            }
                        }
                    }
                }
            } catch (e: Exception) {
                logger.warn("shell spool pump for {} ({}) stopped: {}", sessionId, name, e.message)
            }
        }, "shell-spool-$sessionId-$name")
        thread.isDaemon = true
        thread.start()
        return thread
    }

    /** Join the pumps, waiting at most [timeoutMs] in total. */
    fun awaitPumps(pumps: Collection<Thread>, timeoutMs: Long) {
        val deadline = System.currentTimeMillis() + timeoutMs
        for (pump in pumps) {
            val remaining = (deadline - System.currentTimeMillis()).coerceAtLeast(0L)
            runCatching { pump.join(remaining) }
        }
    }

    fun writtenBytes(file: Path): Long = written[file]?.get() ?: 0L

    fun droppedBytes(file: Path): Long = dropped[file]?.get() ?: 0L

    /**
     * Read up to [maxBytes] of [file] starting at byte [offset].
     *
     * The returned offset always advances on a code-point boundary, so a poll loop that passes it
     * back as the next `offset` sees every character exactly once. To decide where a character
     * ends, the read window carries up to three lookahead bytes past [maxBytes]; a character that
     * straddles the window is therefore returned whole (at most three bytes over the requested
     * size) instead of being decoded as U+FFFD and split across two reads.
     */
    fun readText(file: Path, offset: Long, maxBytes: Int): Chunk {
        val total = runCatching { Files.size(file) }.getOrDefault(0L)
        val start = offset.coerceIn(0L, total)
        val droppedBytes = droppedBytes(file)
        if (start >= total || maxBytes <= 0) return Chunk("", start, total, droppedBytes)

        val available = total - start
        val window = minOf(available, maxBytes.toLong() + MAX_UTF8_SEQUENCE).toInt()
        val raw = ByteArray(window)
        val read = runCatching {
            Files.newByteChannel(file, StandardOpenOption.READ).use { channel ->
                channel.position(start)
                val buffer = ByteBuffer.wrap(raw)
                var filled = 0
                while (buffer.hasRemaining()) {
                    val n = channel.read(buffer)
                    if (n < 0) break
                    filled += n
                }
                filled
            }
        }.getOrElse {
            logger.warn("cannot read shell spool {} at {}: {}", file.fileName, start, it.message)
            0
        }
        if (read <= 0) return Chunk("", start, total, droppedBytes)

        // A tail shorter than one code point cannot be trimmed (nothing would be left to retry
        // with), so it is decoded as-is; that only happens at the very end of a stream.
        val cut = safeUtf8Cut(raw, read).let { if (it <= 0) read else it }
        val text = CodingAgentShell.decodeProcessOutput(raw.copyOf(cut))
        return Chunk(text, start + cut, total, droppedBytes)
    }

    /** Write the session metadata sidecar; failures are logged, never thrown. */
    fun writeMeta(session: ShellSession) {
        runCatching {
            Files.createDirectories(dir)
            Files.writeString(metaFile, metaJson(session), StandardCharsets.UTF_8)
        }.onFailure {
            logger.warn("cannot write shell spool metadata for {}: {}", sessionId, it.message)
        }
    }

    /** Delete every file this spool owns (retention/close path). */
    fun delete() {
        for (file in listOf(stdoutFile, stderrFile, metaFile)) {
            runCatching { Files.deleteIfExists(file) }
        }
        written.clear()
        dropped.clear()
    }

    private fun metaJson(session: ShellSession): String = buildString {
        append("{\n")
        append("  \"id\": \"").append(json(session.id)).append("\",\n")
        append("  \"command\": \"").append(json(session.command)).append("\",\n")
        append("  \"workingDir\": ")
            .append(session.workingDir?.let { "\"" + json(it.toString()) + "\"" } ?: "null").append(",\n")
        append("  \"pid\": ").append(session.pid ?: "null").append(",\n")
        append("  \"startedAt\": ").append(session.startedAt).append(",\n")
        append("  \"deadlineAt\": ").append(session.deadlineAt ?: "null").append(",\n")
        append("  \"finishedAt\": ").append(session.finishedAt ?: "null").append(",\n")
        append("  \"state\": \"").append(session.state.name).append("\",\n")
        append("  \"stdoutBytes\": ").append(session.stdoutBytes).append(",\n")
        append("  \"stderrBytes\": ").append(session.stderrBytes).append(",\n")
        append("  \"droppedBytes\": ").append(session.droppedBytes).append("\n")
        append("}\n")
    }

    private fun json(value: String): String = buildString(value.length) {
        for (ch in value) {
            when (ch) {
                '"' -> append("\\\"")
                '\\' -> append("\\\\")
                '\n' -> append("\\n")
                '\r' -> append("\\r")
                '\t' -> append("\\t")
                else -> if (ch < ' ') append(String.format("\\u%04x", ch.code)) else append(ch)
            }
        }
    }

    /**
     * Length of the longest prefix of `bytes[0until length]` that ends on a code-point boundary.
     *
     * Scans back over at most three continuation bytes to the lead byte of the last sequence and
     * compares how many bytes that sequence needs with how many are present.
     */
    private fun safeUtf8Cut(bytes: ByteArray, length: Int): Int {
        var index = length - 1
        var back = 0
        while (index >= 0 && back < MAX_UTF8_SEQUENCE && (bytes[index].toInt() and 0xC0) == 0x80) {
            index--
            back++
        }
        if (index < 0) return length
        val lead = bytes[index].toInt() and 0xFF
        val needed = when {
            lead and 0x80 == 0x00 -> 1
            lead and 0xE0 == 0xC0 -> 2
            lead and 0xF0 == 0xE0 -> 3
            lead and 0xF8 == 0xF0 -> 4
            else -> 1
        }
        return if (length - index >= needed) length else index
    }
}