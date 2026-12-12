package ai.platon.pulsar.memory.config

import ai.platon.pulsar.agentic.memory.AgentMemory
import ai.platon.pulsar.agentic.memory.AgentMemoryProviders
import ai.platon.pulsar.agentic.memory.MemoryScope
import ai.platon.pulsar.agentic.tools.ToolMount
import ai.platon.pulsar.agentic.tools.builtin.ToolExecutor
import ai.platon.pulsar.memory.DefaultAgentMemory
import ai.platon.pulsar.memory.MemoryAgentMemoryProvider
import ai.platon.pulsar.memory.MemoryToolExecutor
import org.springframework.boot.autoconfigure.AutoConfiguration
import org.springframework.boot.autoconfigure.condition.ConditionalOnProperty
import org.springframework.context.annotation.Bean
import org.springframework.context.annotation.Lazy

/**
 * Registers the `memory.*` tools and installs the memory backend provider.
 *
 * The engine ([ai.platon.pulsar.agentic.agents.RobustBrowserAgent]) resolves its
 * backend through [AgentMemoryProviders]; installing the provider here (during
 * plugin wiring, i.e. before the first run) is what makes per-agent memory work
 * in a Spring host. Non-Spring hosts reach the same class through
 * `META-INF/services`.
 *
 * Enabled by default; opt out with `browser4.agent.memory.enabled=false`.
 */
@AutoConfiguration
@ConditionalOnProperty(
    name = ["browser4.agent.memory.enabled"],
    havingValue = "true",
    matchIfMissing = true,
)
@Lazy
open class MemoryAutoConfiguration : ToolMount {

    override fun getToolExecutors(): List<ToolExecutor> {
        // Eager side effect: plugin wiring runs before the first agent run.
        AgentMemoryProviders.install(MemoryAgentMemoryProvider())
        return listOf(MemoryToolExecutor(fallbackMemoryProvider = { sharedMemory() }))
    }

    /**
     * Shared backend (scope = all agents) used by MCP-level `memory.*` dispatch,
     * where no per-agent [ai.platon.pulsar.agentic.memory.AgentMemoryTool] target
     * is bound.
     */
    @Bean(name = ["agentMemory"], destroyMethod = "close")
    open fun sharedMemory(): AgentMemory = DefaultAgentMemory(MemoryScope(null))

    @Bean(name = ["memoryToolExecutor"])
    open fun memoryToolExecutor(): MemoryToolExecutor =
        MemoryToolExecutor(fallbackMemoryProvider = { sharedMemory() })
}