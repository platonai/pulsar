package ai.platon.pulsar.coding

import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Tag
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import java.nio.charset.StandardCharsets
import java.nio.file.Files
import java.nio.file.Path

/**
 * The output spool (spec FR-3/FR-4): bounded on disk, drained past the cap, and readable in
 * byte offsets that never split a UTF-8 character.
 *
 * Both properties were the reason the synchronous capture could not be reused: it reads the whole
 * stream into memory once, so a chatty dev server either blocked on a full pipe or filled the heap.
 */
@Tag("Fast")
@DisplayName("background shell output spool")
class ShellSpoolTest {

    @TempDir
    lateinit var workspace: Path

    @Test
    @DisplayName("the pump stops at the cap, keeps draining, and counts what it dropped")
    fun pumpStopsAtCapAndCountsDroppedBytes() {
        val cap = 4_096L
        val spool = ShellSpool(workspace, "devshell-1", capBytes = cap).open()
        val payload = ByteArray(10_000) { 'a'.code.toByte() }

        val pump = spool.startPump("stdout", payload.inputStream(), spool.stdoutFile)
        pump.join(10_000)

        assertFalse(pump.isAlive, "the pump must finish once the stream is exhausted")
        assertEquals(cap, Files.size(spool.stdoutFile), "the spool file must not exceed the cap")
        assertEquals(cap, spool.writtenBytes(spool.stdoutFile))
        assertEquals(payload.size - cap, spool.droppedBytes(spool.stdoutFile))
    }

    @Test
    @DisplayName("offsets advance on code-point boundaries for CJK output")
    fun offsetsNeverSplitAMultiByteCharacter() {
        val spool = ShellSpool(workspace, "devshell-2").open()
        val text = "中文abc—end"
        spool.startPump("stdout", text.toByteArray(StandardCharsets.UTF_8).inputStream(), spool.stdoutFile)
            .join(10_000)

        // A one-byte window forces the boundary logic on every call.
        val seen = StringBuilder()
        var offset = 0L
        while (offset < Files.size(spool.stdoutFile)) {
            val chunk = spool.readText(spool.stdoutFile, offset, 1)
            assertTrue(chunk.nextOffset > offset, "the offset must advance or a poll loop never ends")
            assertFalse(chunk.text.contains('\uFFFD'), "a character was split at offset $offset: '${chunk.text}'")
            seen.append(chunk.text)
            offset = chunk.nextOffset
        }

        assertEquals(text, seen.toString())
        assertEquals(Files.size(spool.stdoutFile), offset)
    }

    @Test
    @DisplayName("re-reading from an offset is idempotent")
    fun reReadingFromAnOffsetReturnsTheSameBytes() {
        val spool = ShellSpool(workspace, "devshell-3").open()
        val text = "line1\nline2\nline3\n"
        spool.startPump("stdout", text.toByteArray(StandardCharsets.UTF_8).inputStream(), spool.stdoutFile)
            .join(10_000)

        val first = spool.readText(spool.stdoutFile, 0, 6)
        val again = spool.readText(spool.stdoutFile, 0, 6)

        assertEquals(first.text, again.text)
        assertEquals(first.nextOffset, again.nextOffset)
        assertEquals(text, first.text + spool.readText(spool.stdoutFile, first.nextOffset, 4_096).text)
    }

    @Test
    @DisplayName("the metadata sidecar records the session state")
    fun metadataSidecarRecordsTheSession() {
        val spool = ShellSpool(workspace, "devshell-4").open()
        val session = ShellSession("devshell-4", "npm run dev").apply { pid = 4321L }
        session.finish(ShellSessionState.COMPLETED, 0)

        spool.writeMeta(session)

        val meta = Files.readString(spool.metaFile)
        assertTrue(meta.contains("\"id\": \"devshell-4\""), meta)
        assertTrue(meta.contains("\"state\": \"COMPLETED\""), meta)
        assertTrue(meta.contains("\"pid\": 4321"), meta)
    }

    @Test
    @DisplayName("delete removes the spool files")
    fun deleteRemovesEveryFile() {
        val spool = ShellSpool(workspace, "devshell-5").open()
        spool.startPump("stdout", "hello".byteInputStream(), spool.stdoutFile).join(10_000)
        spool.writeMeta(ShellSession("devshell-5", "echo hello"))

        assertTrue(Files.exists(spool.stdoutFile))
        assertTrue(Files.exists(spool.stderrFile))
        assertTrue(Files.exists(spool.metaFile))

        spool.delete()

        assertFalse(Files.exists(spool.stdoutFile))
        assertFalse(Files.exists(spool.stderrFile))
        assertFalse(Files.exists(spool.metaFile))
    }
}