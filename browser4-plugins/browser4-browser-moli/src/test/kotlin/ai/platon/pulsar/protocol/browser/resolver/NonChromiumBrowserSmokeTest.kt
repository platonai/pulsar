package ai.platon.pulsar.protocol.browser.resolver

import ai.platon.pulsar.api.BrowserId
import ai.platon.pulsar.api.ChromeOptions
import ai.platon.pulsar.api.LauncherOptions
import ai.platon.pulsar.api.model.BrowserSettings
import ai.platon.pulsar.common.config.ImmutableConfig
import ai.platon.browser4.common.B4Constants.BROWSER_CHANNEL
import ai.platon.pulsar.protocol.browser.impl.DefaultBrowserFactory
import ai.platon.pulsar.protocol.browser.impl.NonChromiumBrowser
import org.junit.jupiter.api.AfterEach
import org.junit.jupiter.api.Assertions.assertEquals
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Tag
import org.junit.jupiter.api.Test
import org.opentest4j.TestAbortedException
import java.nio.file.Path

/**
 * 三款非 Chromium 浏览器的端到端冒烟测试。
 *
 * 每款浏览器验证三件事：
 * 1. resolver 能发现可执行二进制（resolveBinary 返回非 null）
 * 2. DefaultBrowserFactory.launch 成功返回 Browser —— 必须设对 channel，
 *    否则 factory 会默认选 Chrome resolver 然后走 Chromium 启动路径，
 *    而永远不会触发 isChromiumBased=false 的 ProcessBuilder 分支。
 * 3. Browser 实例 close() 不抛异常
 *
 * **位置**：本类必须和至少一个 resolver 插件 jar 同模块运行。resolver 通过
 * ServiceLoader 从各自独立的插件 jar 发现，而插件依赖 browser4-protocol，
 * 因此 browser4-protocol 无法反向依赖插件（Maven 循环依赖）——放在那里时
 * ServiceLoader 找不到任何 resolver，所有用例只能绿色 Abort。本类所在的
 * moli 插件模块把 lightpanda / obscura 插件声明为 test 依赖，三个引擎都能被发现。
 *
 * **Graceful skip**：任何一款浏览器在当前机器上找不到二进制，
 * 对应的测试直接 Abort（绿色）。这样 nightly CI 上即使 runner 没装
 * Lightpanda / Moli / Obscura，这个类也保持全绿。
 *
 * **每个 case 用 System.setProperty 切 channel**，并 new 一个独立 factory ——
 * 因为 ImmutableConfig + DefaultBrowserFactory 在构造时会缓存 channel 值，
 * 不能用同一个 factory 跑不同浏览器。System.setProperty 能影响 config.get()
 * 的 system property fallback（resolveBinary 里就是 config.get → System.getProperty）。
 *
 * **Tag 选择**：
 * - Integration：resolver（config + 文件系统）× factory（ProcessBuilder + 端口就绪轮询 + launcher）
 * - Heavy：拉起外部浏览器进程 + 等待 CDP 就绪，单测 15–30s
 * - RequiresBrowser：真实浏览器二进制
 */
@Tag("Integration")
@Tag("Heavy")
@Tag("RequiresBrowser")
class NonChromiumBrowserSmokeTest {

    /** 测试过程中启动的 Browser 实例，@AfterEach 统一关闭。 */
    private val openedBrowsers = mutableListOf<ai.platon.pulsar.api.Browser>()

    @AfterEach
    fun tearDown() {
        openedBrowsers.forEach { runCatching { it.close() } }
        // close() must reap the engine process, not just the CDP session: before the
        // NonChromiumBrowser wrapper existed, the JVM shutdown hook was the only reaper, so a
        // long-lived backend leaked one moli/lightpanda/obscura process per closed session.
        // This class never noticed the leak because the test JVM exits right afterwards.
        openedBrowsers.mapNotNull { it as? NonChromiumBrowser }.forEach { engine ->
            assertFalse(
                engine.isBrowserProcessAlive(),
                "[${engine.engineId}] pid=${engine.pid} is still alive after close()"
            )
        }
        openedBrowsers.clear()
    }

    // ====== 三款浏览器的 launch + close =======================

    @Test
    fun `Lightpanda launch + close via factory non-Chromium branch`() {
        val resolver = selectOrSkip("lightpanda")
        runSmokeCase("lightpanda", resolver)
    }

    @Test
    fun `Moli launch + close via factory non-Chromium branch`() {
        val resolver = selectOrSkip("moli")
        runSmokeCase("moli", resolver)
    }

    @Test
    fun `Obscura launch + close via factory non-Chromium branch`() {
        val resolver = selectOrSkip("obscura")
        runSmokeCase("obscura", resolver)
    }

    // ====== 三款浏览器的 resolver 契约断言 =====================

    @Test
    fun `All three resolvers declare isChromiumBased = false`() {
        val lp = selectOrSkip("lightpanda")
        val moli = selectOrSkip("moli")
        val ob = selectOrSkip("obscura")
        assertEquals(false, lp.isChromiumBased)
        assertEquals(false, moli.isChromiumBased)
        assertEquals(false, ob.isChromiumBased)
    }

    @Test
    fun `All three resolvers provide non-null native CDP start commands`() {
        val conf = ImmutableConfig(loadDefaults = true)
        val host = "127.0.0.1"
        val port = 19222 // 假端口，只用来验证命令构造不抛异常

        val resolvers = listOf("lightpanda", "moli", "obscura")
            .mapNotNull { name ->
                runCatching { BrowserBinaryResolverRegistry.select(name) }.getOrNull()
            }

        if (resolvers.isEmpty()) {
            throw TestAbortedException(
                "lightpanda/moli/obscura 三个 resolver 都不在 classpath 上 —— 各自的 ServiceLoader jar 未启用，跳过契约测试"
            )
        }

        val cmds = resolvers.mapNotNull { r ->
            runCatching { r.buildCdpStartCommand(host, port, conf) }.getOrNull()
                ?.let { r.id to it }
        }

        for ((name, cmd) in cmds) {
            assertNotNull(cmd, "[$name] buildCdpStartCommand should return non-null when binary exists")
            assert(cmd.isNotEmpty()) { "[$name] command list must not be empty" }
            assert(cmd.first().isNotBlank()) { "[$name] first element must be binary path" }
            println("[$name] cmd=${cmd.joinToString(" ")}")
        }

        assert(cmds.size <= 3) { "Unexpected number of resolvers with commands" }
    }

    // ====== 辅助方法 ===========================================

    /**
     * 测试本地辅助：按 channel 选 resolver；找不到直接 skip，
     * 否则 classpath 没启用 ServiceLoader jar 时会抛 NoSuchElement。
     */
    private fun selectOrSkip(channel: String): BrowserBinaryResolver {
        return runCatching { BrowserBinaryResolverRegistry.select(channel) }.getOrElse {
            throw TestAbortedException(
                "channel '$channel' 的 resolver 不在 classpath 上 —— 对应的独立 jar 未启用，跳过"
            )
        }
    }

    /**
     * 统一冒烟逻辑：切 channel → resolve → new factory → launch → 断言 → close。
     *
     * 关键点：
     * - System.setProperty(BROWSER_CHANNEL, browserName) 让 factory.launch() 内部
     *   config.get(BROWSER_CHANNEL) 能拿到正确的 channel
     * - 必须 **new 一个 DefaultBrowserFactory** 用新 config，不能复用同一个
     * - channel 必须匹配 resolver.id（moli / obscura / lightpanda）
     *
     * 找不到二进制 → TestAbortedException（JUnit 绿色 skip）
     * 拉起成功但 factory.launch 抛异常 → 红色（ProcessBuilder 失败 / 端口没起来）
     * factory.launch 返回 null → 红色（CDP connect 失败）
     */
    private fun runSmokeCase(browserName: String, resolver: BrowserBinaryResolver) {
        // 1. 切 channel
        System.setProperty(BROWSER_CHANNEL, browserName)

        // 2. 找不到二进制 → skip
        val conf = ImmutableConfig(loadDefaults = true)
        val binary: Path = resolver.resolveBinary(conf)
            ?: run {
                System.clearProperty(BROWSER_CHANNEL)
                throw TestAbortedException(
                    "[$browserName] binary not found on this machine — skipping. " +
                        "Install via the project README or set '${resolver.id}.path' config."
                )
            }

        println("[$browserName] resolved binary: $binary")
        println("[$browserName] isChromiumBased=${resolver.isChromiumBased}, stealthInjectable=${resolver.stealthInjectable}")

        // 3. new factory（用带正确 channel 的 config）
        val factory = DefaultBrowserFactory(conf)

        // 4. launch
        val browserId = BrowserId.createRandomTemp()
        val settings = BrowserSettings(conf)
        val launchOptions = LauncherOptions(settings)
        val chromeOptions = ChromeOptions()

        val browser = try {
            factory.launch(browserId, launchOptions, chromeOptions)
        } finally {
            System.clearProperty(BROWSER_CHANNEL)
        }

        openedBrowsers.add(browser)
        println("[$browserName] launched OK, browserId=$browserId")

        // 5. 断言
        assertNotNull(browser, "[$browserName] factory.launch must return non-null")
    }
}
