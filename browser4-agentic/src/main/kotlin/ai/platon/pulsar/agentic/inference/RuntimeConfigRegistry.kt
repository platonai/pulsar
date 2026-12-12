package ai.platon.pulsar.agentic.inference

import java.util.concurrent.ConcurrentHashMap

/**
 * Process-wide registry of **runtime configuration overrides** backing the
 * unified REST config interface (`/api/config/{key}`).
 *
 * Design:
 * - Only whitelisted keys ([KEY_DEFS]) can be overridden — no arbitrary
 *   property injection.
 * - Each key carries a validator/normalizer so the REST layer can reject
 *   invalid values with a 400 before anything is stored.
 * - Overrides live in memory only: a restart falls back to the server's
 *   configuration files. This is deliberate — the interface exists to let
 *   the operator allow a halted task to continue without a restart, not to
 *   replace configuration management.
 * - Consumers read the override at use time (e.g.
 *   [RequestTokenLimiter.effectiveMaxTokens]), so already-created
 *   components pick up changes immediately.
 */
object RuntimeConfigRegistry {

    /** Definition of one overridable configuration key. */
    data class KeyDef(
        /** The configuration key, e.g. `agent.llm.maxRequestTokens`. */
        val key: String,
        /** Human-readable description shown by the REST interface. */
        val description: String,
        /** The built-in default when neither override nor config file set a value. */
        val defaultValue: String,
        /** The functional area the key belongs to, used by management UIs to group keys. */
        val group: String,
        /**
         * Validate and normalize a raw value. Returns the normalized string,
         * or null if the value is invalid for this key.
         */
        val validate: (String) -> String?,
    )

    /** Functional areas exposed by [KEY_DEFS]; the config page renders one section per group. */
    object Groups {
        const val LLM = "llm"
        const val AGENT = "agent"
        const val SKILL = "skill"
    }

    /** Keys of the auto skill summary pipeline (`browser4.agent.skill.summary.*`). */
    object SkillKeys {
        const val ENABLED = "browser4.agent.skill.summary.enabled"
        const val REGISTER_MODE = "browser4.agent.skill.summary.registerMode"
        const val MIN_ROUNDS = "browser4.agent.skill.summary.minRounds"
        const val MIN_TOOL_CALLS = "browser4.agent.skill.summary.minToolCalls"
        const val BROWSE_SCORE_GATE = "browser4.agent.skill.summary.browseScoreGate"
        const val BROWSE_MIN_SCORE = "browser4.agent.skill.summary.browseMinScore"
        const val DEDUP_SIMILARITY = "browser4.agent.skill.summary.dedupSimilarity"
        const val COOLDOWN_HOURS = "browser4.agent.skill.summary.cooldownHours"
        const val DRAFTS_DIR = "browser4.agent.skill.summary.draftsDir"
    }

    /** All configuration keys that support runtime overrides. */
    val KEY_DEFS: List<KeyDef> = listOf(
        KeyDef(
            key = RequestTokenLimiter.CONFIG_KEY,
            description = "Per-request LLM token limit (estimated). A task is halted when a single " +
                "LLM request exceeds it; raise to allow the task to continue",
            defaultValue = RequestTokenLimiter.DEFAULT_MAX_REQUEST_TOKENS.toString(),
            group = Groups.LLM,
            validate = ::validateNonNegativeInt,
        ),
        KeyDef(
            key = AgentTokenBudget.CONFIG_KEY,
            description = "Cumulative token budget per agent run (input + output). Exceeding it " +
                "aborts the agent run",
            defaultValue = AgentTokenBudget.DEFAULT_MAX_TOTAL_TOKENS.toString(),
            group = Groups.AGENT,
            validate = ::validateNonNegativeLong,
        ),
        KeyDef(
            key = SkillKeys.ENABLED,
            description = "Master switch of the auto skill summary: distil a successful task into a " +
                "reusable SKILL draft",
            defaultValue = "false",
            group = Groups.SKILL,
            validate = ::validateBoolean,
        ),
        KeyDef(
            key = SkillKeys.REGISTER_MODE,
            description = "What happens to a generated skill draft: draft (keep for review), " +
                "auto (register when valid), or off",
            defaultValue = "draft",
            group = Groups.SKILL,
            validate = ::validateRegisterMode,
        ),
        KeyDef(
            key = SkillKeys.MIN_ROUNDS,
            description = "Minimum agent rounds a task must reach before a skill summary is considered",
            defaultValue = "1",
            group = Groups.SKILL,
            validate = ::validateNonNegativeInt,
        ),
        KeyDef(
            key = SkillKeys.MIN_TOOL_CALLS,
            description = "Minimum tool calls a task must make before a skill summary is considered",
            defaultValue = "5",
            group = Groups.SKILL,
            validate = ::validateNonNegativeInt,
        ),
        KeyDef(
            key = SkillKeys.BROWSE_SCORE_GATE,
            description = "Whether a run without file changes must pass the reuse score before a " +
                "skill draft is generated",
            defaultValue = "true",
            group = Groups.SKILL,
            validate = ::validateBoolean,
        ),
        KeyDef(
            key = SkillKeys.BROWSE_MIN_SCORE,
            description = "Reuse-score bar for runs without file changes: tool kinds + 3 x strategy " +
                "switches - 2 x verbatim retries",
            defaultValue = "6",
            group = Groups.SKILL,
            validate = ::validateNonNegativeInt,
        ),
        KeyDef(
            key = SkillKeys.DEDUP_SIMILARITY,
            description = "Jaccard similarity threshold (0.0-1.0) that routes a task to an existing " +
                "skill's append path",
            defaultValue = "0.85",
            group = Groups.SKILL,
            validate = ::validateRatio,
        ),
        KeyDef(
            key = SkillKeys.COOLDOWN_HOURS,
            description = "Hours before the same skill fingerprint can be appended to again",
            defaultValue = "6",
            group = Groups.SKILL,
            validate = ::validateNonNegativeLong,
        ),
    )

    private val overrides = ConcurrentHashMap<String, String>()

    /** All supported keys. */
    fun supportedKeys(): List<String> = KEY_DEFS.map { it.key }

    /** True when [key] supports runtime overrides. */
    fun isSupported(key: String): Boolean = KEY_DEFS.any { it.key == key }

    /** The [KeyDef] for [key], or null when unsupported. */
    fun keyDef(key: String): KeyDef? = KEY_DEFS.firstOrNull { it.key == key }

    /**
     * Validate and store an override. Returns the normalized value, or
     * throws [IllegalArgumentException] when the key is unknown or the
     * value is invalid.
     */
    fun setOverride(key: String, value: String): String {
        val def = keyDef(key) ?: throw IllegalArgumentException("Unknown config key '$key'")
        val normalized = def.validate(value.trim())
            ?: throw IllegalArgumentException("Invalid value '$value' for '$key'")
        overrides[key] = normalized
        return normalized
    }

    /** Clear the override for [key] (falls back to configuration values). */
    fun clearOverride(key: String) {
        overrides.remove(key)
    }

    /** The raw override string for [key], or null when none is set. */
    fun getOverride(key: String): String? = overrides[key]

    /** The override for [key] as [Int], or null when unset/unparseable. */
    fun getOverrideAsInt(key: String): Int? = getOverride(key)?.toIntOrNull()

    /** The override for [key] as [Long], or null when unset/unparseable. */
    fun getOverrideAsLong(key: String): Long? = getOverride(key)?.toLongOrNull()

    private fun validateNonNegativeInt(raw: String): String? {
        val v = normalize(raw) ?: return null
        return v.toIntOrNull()?.takeIf { it >= 0 }?.toString()
    }

    private fun validateNonNegativeLong(raw: String): String? {
        val v = normalize(raw) ?: return null
        return v.toLongOrNull()?.takeIf { it >= 0 }?.toString()
    }

    private fun validateBoolean(raw: String): String? =
        when (raw.trim().lowercase()) {
            "true" -> "true"
            "false" -> "false"
            else -> null
        }

    private fun validateRegisterMode(raw: String): String? =
        raw.trim().lowercase().takeIf { it in setOf("draft", "auto", "off") }

    private fun validateRatio(raw: String): String? {
        val v = raw.trim().toDoubleOrNull() ?: return null
        return if (v in 0.0..1.0) v.toString() else null
    }

    private fun normalize(raw: String): String? =
        if (raw.equals("unlimited", ignoreCase = true)) "0" else raw.takeIf { it.isNotEmpty() }
}
