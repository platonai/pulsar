package ai.platon.pulsar.agentic.tools

import ai.platon.pulsar.agentic.agents.BasicBrowserAgent
import ai.platon.pulsar.agentic.tools.builtin.BrowserResourceLeaseRegistry
import ai.platon.pulsar.agentic.tools.builtin.BrowserResourceLeases
import ai.platon.pulsar.agentic.tools.builtin.ChannelSelection
import ai.platon.pulsar.coding.PermissionAudit
import io.mockk.mockk
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNotSame
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test
import java.nio.file.Files

/**
 * The gate is run-scoped, not manager-scoped.
 *
 * The manager is shared by the companion agent; arming task A must not expose A's state to
 * task B (or to a caller that carries no run token at all).
 */
@DisplayName("agent tool manager channel gate is run-scoped")
class AgentToolManagerChannelSelectionTest {

    @Test
    @DisplayName("two runs keep separate gate states and clearing one leaves the other")
    fun gateStatesAreKeyedByRun() {
        val manager = AgentToolManager(
            Files.createTempDirectory("agent-tool-channel-gate"),
            mockk<BasicBrowserAgent>(relaxed = true),
        )
        try {
            manager.armChannelSelection("run-a")
            manager.armChannelSelection("run-b")

            assertNotSame(
                manager.channelSelectionForRun("run-a"),
                manager.channelSelectionForRun("run-b"),
            )
            assertNull(manager.channelSelectionForRun(null))

            manager.clearChannelSelection("run-a")
            assertNull(manager.channelSelectionForRun("run-a"))
            assertNotNull(manager.channelSelectionForRun("run-b"))

            manager.clearChannelSelection("run-b")
            assertNull(manager.channelSelectionForRun("run-b"))
        } finally {
            manager.clearChannelSelection()
        }
    }

    @Test
    @DisplayName("ending a task releases the browser resources its run leased")
    fun endingATaskReleasesItsBrowserLeases() {
        val manager = AgentToolManager(
            Files.createTempDirectory("agent-tool-channel-lease"),
            mockk<BasicBrowserAgent>(relaxed = true),
        )
        try {
            // The lease registry is a JVM-wide singleton: another test class may have left a
            // lease on these resources, which would turn this acquisition into a Busy result.
            BrowserResourceLeases.resetForTests()
            manager.armChannelSelection("run-lease")
            assertTrue(
                BrowserResourceLeases.acquire(
                    "run-lease",
                    listOf("slot:work", "cdp:127.0.0.1:9222"),
                ) is BrowserResourceLeaseRegistry.AcquireResult.Acquired
            )
            assertNotNull(BrowserResourceLeases.holder("slot:work"))

            manager.clearChannelSelection("run-lease")

            assertNull(
                BrowserResourceLeases.holder("slot:work"),
                "a finished task must not keep the next task's slot busy"
            )
            assertNull(BrowserResourceLeases.holder("cdp:127.0.0.1:9222"))
        } finally {
            BrowserResourceLeases.resetForTests()
            manager.clearChannelSelection()
        }
    }

    @Test
    @DisplayName("the coding shell veto captures the gate of the run it was built for")
    fun codingShellVetoCapturesTheRunGate() {
        val manager = AgentToolManager(
            Files.createTempDirectory("agent-tool-channel-veto"),
            mockk<BasicBrowserAgent>(relaxed = true),
        )
        try {
            manager.armChannelSelection("run-veto")
            val gate = requireNotNull(manager.channelSelectionForRun("run-veto"))
            val command = "browser4-cli goto https://example.com"

            assertTrue(
                manager.codingShell.explain(command).contains(PermissionAudit.CODE_CHANNEL_NOT_SELECTED),
                manager.codingShell.explain(command),
            )

            gate.selection = ChannelSelection(command = "attach --cdp 9222", reason = "the login lives there")
            assertFalse(
                manager.codingShell.explain(command).contains(PermissionAudit.CODE_CHANNEL_NOT_SELECTED),
                manager.codingShell.explain(command),
            )

            manager.clearChannelSelection("run-veto")
            assertFalse(
                manager.codingShell.explain(command).contains(PermissionAudit.CODE_CHANNEL_NOT_SELECTED),
                manager.codingShell.explain(command),
            )
        } finally {
            manager.clearChannelSelection()
        }
    }
}
