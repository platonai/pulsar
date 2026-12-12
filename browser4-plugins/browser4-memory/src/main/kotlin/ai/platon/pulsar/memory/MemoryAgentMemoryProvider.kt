package ai.platon.pulsar.memory

import ai.platon.pulsar.agentic.memory.AgentMemory
import ai.platon.pulsar.agentic.memory.AgentMemoryProvider
import ai.platon.pulsar.agentic.memory.MemoryScope
import java.nio.file.Path

/**
 * `ServiceLoader` entry point of the memory plugin.
 *
 * Discovered through `META-INF/services/ai.platon.pulsar.agentic.memory.AgentMemoryProvider`
 * by non-Spring hosts; Spring hosts install it from
 * [ai.platon.pulsar.memory.config.MemoryAutoConfiguration].
 */
class MemoryAgentMemoryProvider : AgentMemoryProvider {

    override fun create(scope: MemoryScope, rootDir: Path, knowledgeDir: Path?): AgentMemory =
        DefaultAgentMemory(scope, rootDir, knowledgeDir = knowledgeDir)
}