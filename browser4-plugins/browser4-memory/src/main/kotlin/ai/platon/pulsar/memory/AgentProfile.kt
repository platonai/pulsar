package ai.platon.pulsar.memory

import ai.platon.pulsar.agentic.memory.*

import ai.platon.pulsar.common.getLogger
import org.yaml.snakeyaml.DumperOptions
import org.yaml.snakeyaml.Yaml
import java.nio.charset.StandardCharsets
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardCopyOption
import java.nio.file.StandardOpenOption
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean

/**
 * User preference memory (design §9, M3): a lightweight YAML KV per principal
 * (`profiles/<principal>.yaml`).
 *
 * Discipline: only EXPLICIT preferences are recorded — the agent extracts
 * them from completion summaries (e.g. "以后用中文输出" → `language=zh`) and
 * counts the domains tasks actually visited (`domain_count:<domain>`). No
 * implicit inference, so noise stays out of the profile.
 */
class AgentProfile(
    private val baseDir: Path,
    private val principal: String = "default",
) : MemoryProfile {
    private val logger = getLogger(AgentProfile::class)

    private val file: Path = baseDir.resolve("profiles").resolve(sanitize(principal) + ".yaml")

    private val yaml: Yaml by lazy {
        val options = DumperOptions().apply {
            defaultFlowStyle = DumperOptions.FlowStyle.BLOCK
            defaultScalarStyle = DumperOptions.ScalarStyle.PLAIN
        }
        Yaml(options)
    }

    private val values = ConcurrentHashMap<String, String>()
    private val counters = ConcurrentHashMap<String, Long>()
    private val dirty = AtomicBoolean(false)

    companion object {
        /** Allows `:` for scoped keys such as `domain_count:<domain>`. */
        private const val MAX_KEY_LEN = 48
        private val KEY_PATTERN = Regex("[a-zA-Z0-9_.:-]{1,$MAX_KEY_LEN}")
        /** `domain_count:` 前缀长度 —— extractDomain 返回值必须不超过 KEY 上限减去此前缀。 */
        private const val DOMAIN_COUNT_PREFIX = "domain_count:"
        private val LANGUAGE_RE = Regex(
            "(?i)(以后|今后|下次)?(都|就)?(用|使用|以)?(中文|汉语|英文|英语|english)(输出|总结|回答|回复|汇报|沟通)?"
        )

        /**
         * `https?://host/...` → host (best-effort).
         *
         * 处理三类 hostname:
         *   1. IPv6 literal —— `[::1]:8080` → `::1:8080` (保留方括号内容 + 端口)
         *   2. IPv4 literal —— `127.0.0.1:8080` → `127.0.0.1:8080`
         *   3. 域名 —— `www.example.com` → `example.com` (剥离 www.)
         *
         * 防御层: 当 extractUrl 上游因意外未终止时, hostname 会被正则严格清洗,
         * 且返回值会被截断到 MAX_KEY_LEN - DOMAIN_COUNT_PREFIX.length,
         * 确保后续 KEY_PATTERN 校验永远不会因超长而抛异常。
         */
        fun extractDomain(url: String?): String? {
            if (url.isNullOrBlank()) return null
            val m = Regex("https?://([^/\\s]+)").find(url) ?: return null
            val rawHost = m.groupValues[1]

            val host: String? = run {
                // IPv6 literal: [xxxx]:port 或 [xxxx]
                val ipv6Regex = Regex("""\[([0-9a-fA-F:]+)\](?::([0-9]+))?""")
                ipv6Regex.find(rawHost)?.let { ipv6 ->
                    val addr = ipv6.groupValues[1]
                    val port = ipv6.groupValues[2]
                    val full = if (port.isNotEmpty()) "$addr:$port" else addr
                    return@run full.lowercase()
                }
                // 常规 hostname / IPv4 / punycode + 可选端口
                val cleaned = Regex("""([a-zA-Z0-9.-]+)(?::([0-9]+))?""").find(rawHost) ?: return@run null
                val host = cleaned.groupValues[1].removePrefix("www.").lowercase()
                val port = cleaned.groupValues[2]
                if (port.isNotEmpty()) "$host:$port" else host
            }

            // 长度保护: 预留 DOMAIN_COUNT_PREFIX 前缀空间, 避免 KEY_PATTERN 校验失败
            val maxHostLen = MAX_KEY_LEN - DOMAIN_COUNT_PREFIX.length
            return host?.take(maxHostLen)
        }
    }

    init {
        load()
    }

    fun load() {
        runCatching {
            if (!Files.exists(file)) return
            val data = yaml.load<Map<String, Any>>(Files.readString(file, StandardCharsets.UTF_8))
            (data["values"] as? Map<*, *>)?.forEach { (k, v) -> values[k.toString()] = v.toString() }
            (data["counters"] as? Map<*, *>)?.forEach { (k, v) ->
                (v as? Number)?.let { counters[k.toString()] = it.toLong() }
            }
        }.onFailure { logger.warn("memory.profile.load failed: {}", it.message) }
    }

    /** Set one explicit preference; persists immediately. Returns a confirmation. */
    @Synchronized
    fun set(key: String, value: String): String {
        require(KEY_PATTERN.matches(key)) { "Invalid profile key '$key'" }
        values[key] = Sanitizer.brief(value, 100)
        save()
        return "Preference saved: $key=$value"
    }

    override fun get(key: String): String? = values[key]

    /** Count one observation (e.g. a visited domain); persists immediately. */
    @Synchronized
    override fun increment(key: String): Long {
        require(KEY_PATTERN.matches(key)) { "Invalid profile key '$key'" }
        val n = (counters[key] ?: 0) + 1
        counters[key] = n
        save()
        return n
    }

    /**
     * Extract EXPLICIT user preferences from a completion summary / user text
     * (conservative: language switches only, no inference). Persists on change.
     */
    @Synchronized
    override fun applyExplicitPrefs(text: String?) {
        if (text.isNullOrBlank()) return
        var changed = false
        LANGUAGE_RE.find(text)?.let { m ->
            val lang = m.value.lowercase().let {
                when {
                    it.contains("english") || it.contains("英文") || it.contains("英语") -> "en"
                    it.contains("中文") || it.contains("汉语") -> "zh"
                    else -> null
                }
            }
            if (lang != null && values["language"] != lang) {
                values["language"] = lang
                changed = true
            }
        }
        if (changed) save()
    }

    /** Rendered preference line for the recall injection, or null when empty. */
    fun render(): String? = render(300)

    override fun render(maxChars: Int): String? {
        val parts = mutableListOf<String>()
        values.entries.sortedBy { it.key }.forEach { (k, v) ->
            parts.add(renderPreference(k, v))
        }
        counters.entries
            .filter { it.key.startsWith("domain_count:") }
            .sortedByDescending { it.value }
            .take(2)
            .forEach { (k, v) -> parts.add("常访问 ${k.substringAfter(':')}×$v") }
        if (parts.isEmpty()) return null
        return ("- 用户偏好: " + parts.joinToString(" · ")).take(maxChars)
    }

    /** Human-readable label for a preference key/value pair. */
    private fun renderPreference(key: String, value: String): String = when (key) {
        "language" -> when (value.lowercase()) {
            "zh", "zh-cn", "zh-hans" -> "输出语言=简体中文"
            "zh-tw", "zh-hant" -> "输出语言=繁體中文"
            "en", "en-us", "en-gb" -> "输出语言=English"
            else -> "输出语言=$value"
        }
        else -> "$key=$value"
    }

    private fun save() {
        runCatching {
            Files.createDirectories(file.parent)
            val data = linkedMapOf<String, Any>(
                "values" to values.toSortedMap(),
                "counters" to counters.toSortedMap(),
            )
            val tmp = file.resolveSibling("${file.fileName}.tmp")
            Files.writeString(tmp, yaml.dump(data), StandardCharsets.UTF_8,
                StandardOpenOption.CREATE, StandardOpenOption.TRUNCATE_EXISTING)
            Files.deleteIfExists(file)
            Files.move(tmp, file, StandardCopyOption.REPLACE_EXISTING)
            dirty.set(false)
        }.onFailure { logger.warn("memory.profile.save failed: {}", it.message) }
    }

    private fun sanitize(principal: String): String =
        principal.replace(Regex("[^a-zA-Z0-9._-]"), "_").take(40)
}
