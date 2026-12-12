package ai.platon.pulsar.agentic.memory

/**
 * User preference memory seen by the engine.
 *
 * Discipline (design §9): only EXPLICIT preferences are recorded — the agent
 * extracts them from completion summaries (e.g. "以后用中文输出" → `language=zh`)
 * and counts the domains tasks actually visited (`domain_count:<domain>`). No
 * implicit inference, so noise stays out of the profile.
 *
 * Storage belongs to the provider (`browser4-memory`); the engine only reads the
 * output-language preference and writes explicit preferences / domain counts.
 */
interface MemoryProfile {

    /** One preference value, or null when unset. */
    fun get(key: String): String?

    /** Count one observation (e.g. a visited domain); persists immediately. */
    fun increment(key: String): Long

    /** Extract EXPLICIT user preferences from a completion summary / user text. */
    fun applyExplicitPrefs(text: String?)

    /** Rendered preference line for the recall injection, or null when empty. */
    fun render(maxChars: Int = 300): String?
}