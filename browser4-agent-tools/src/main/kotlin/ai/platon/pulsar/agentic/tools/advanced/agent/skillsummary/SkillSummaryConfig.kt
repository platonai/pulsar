package ai.platon.pulsar.agentic.tools.advanced.agent.skillsummary

import ai.platon.pulsar.agentic.inference.RuntimeConfigRegistry
import ai.platon.pulsar.agentic.inference.RuntimeConfigRegistry.SkillKeys

/**
 * 任务成功后自动总结为 SKILL 的运行时配置。
 *
 * 全部字段先读 [RuntimeConfigRegistry] 的运行时覆盖，再回落到系统属性
 * （与 [ai.platon.pulsar.agentic.agents.AgentConfig] 同模式），
 * 默认值保守：功能关闭、注册模式为仅草稿。改默认值必须同步更新
 * `application.properties` 中的注释默认值与 `docs/config.md`。
 *
 * 每个解析都降级到默认值：一个非法的 `-D` 值绝不能让任务成功路径抛异常
 * （总结是后置副作用，NFR-1）。
 */
data class SkillSummaryConfig(
    /** 总开关。默认 false：全链路零行为变化。 */
    val enabled: Boolean = boolProp(SkillKeys.ENABLED, false),
    /** 注册策略：DRAFT（默认，只写草稿不注册）、AUTO（校验通过自动注册）、OFF。 */
    val registerMode: RegisterMode = RegisterMode.from(prop(SkillKeys.REGISTER_MODE) ?: "draft"),
    /**
     * 触发总结的最小 agent 轮次数。
     *
     * 默认 1：浏览类任务由 agent 单轮跑完，无论调用多少次工具 `rounds` 恒为 1，
     * 因此工作量门槛由 [minToolCalls] 承担，而不是轮次数。
     */
    val minRounds: Int = intProp(SkillKeys.MIN_ROUNDS, 1).coerceAtLeast(0),
    /** 触发总结的最小工具调用数。 */
    val minToolCalls: Int = intProp(SkillKeys.MIN_TOOL_CALLS, 5).coerceAtLeast(0),
    /**
     * 无文件改动的运行（浏览、研究）是否必须通过 [browseMinScore] 评分。
     *
     * 默认 true：这类运行没有 mutation 可判，改用可复用性评分作为门槛。
     * false 时整段评分被跳过——任何无文件改动的成功运行都会生成草稿，只适合调试。
     * 有文件改动的运行不受本开关影响。
     */
    val browseScoreGate: Boolean = boolProp(SkillKeys.BROWSE_SCORE_GATE, true),
    /**
     * 无文件改动任务（浏览、研究）的可复用性评分门槛。
     *
     * `score = 工具种类数 + 3 × 策略切换次数 − 2 × 原样重试次数`。低于该分视为
     * "一次跑通"或在空转，不生成 skill；策略切换（失败后换做法成功）权重最高，
     * 因为那才是复用时真正省事的知识点。
     */
    val browseMinScore: Int = intProp(SkillKeys.BROWSE_MIN_SCORE, 6)
        .coerceAtLeast(0),
    /** 去重相似度阈值（0.0..1.0），≥ 该值视为同一 skill，走追加而非新建。 */
    val dedupSimilarity: Double = doubleProp(SkillKeys.DEDUP_SIMILARITY, 0.85)
        .coerceIn(0.0, 1.0),
    /** 同一指纹两次生成之间的冷却小时数。 */
    val cooldownHours: Long = longProp(SkillKeys.COOLDOWN_HOURS, 6L).coerceAtLeast(0L),
    /** 草稿区目录；空字符串表示用默认（AgentPaths 同级 skills-drafts）。 */
    val draftsDir: String = prop(SkillKeys.DRAFTS_DIR) ?: "",
) {
    enum class RegisterMode {
        DRAFT, AUTO, OFF;

        companion object {
            fun from(value: String?): RegisterMode = when (value?.trim()?.lowercase()) {
                "auto" -> AUTO
                "off" -> OFF
                else -> DRAFT
            }
        }
    }

    companion object {
        /** 读取当前配置快照。每次调用重新读取，便于测试用 System.setProperty / 运行时覆盖改写。 */
        fun load(): SkillSummaryConfig = SkillSummaryConfig()

        /** 运行时覆盖优先，其次系统属性；两者都没有时返回 null。 */
        private fun prop(key: String): String? =
            RuntimeConfigRegistry.getOverride(key) ?: System.getProperty(key)

        private fun boolProp(key: String, default: Boolean): Boolean =
            prop(key)?.toBooleanStrictOrNull() ?: default

        private fun intProp(key: String, default: Int): Int =
            prop(key)?.toIntOrNull() ?: default

        private fun longProp(key: String, default: Long): Long =
            prop(key)?.toLongOrNull() ?: default

        private fun doubleProp(key: String, default: Double): Double =
            prop(key)?.toDoubleOrNull() ?: default
    }
}
