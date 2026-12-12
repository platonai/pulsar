package ai.platon.pulsar.protocol.browser.attach

import ai.platon.pulsar.api.BrowserId
import ai.platon.pulsar.api.model.BrowserSettings
import ai.platon.pulsar.chrome.PulsarBrowser
import org.junit.jupiter.api.Assertions.assertFalse
import org.junit.jupiter.api.Assertions.assertNotNull
import org.junit.jupiter.api.Assertions.assertTrue
import org.junit.jupiter.api.DisplayName
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import java.net.URLClassLoader
import java.nio.file.Files
import java.nio.file.Path

/**
 * 宿主（`PluginClasspathEnhancer.enhance`）在启动线程上包装 classpath，并把加载器显式注册到
 * [CdpBrowserConnectorRegistry]。attach 请求落在别的线程时 contextClassLoader 是父加载器，
 * 只靠 TCCL 会让插件里的 connector 永远找不到 —— 于是「插件提供 root socket driver」这条
 * 链路在真实后端里静默失效（其余单测都在插件自己的 JVM 里，看不到这个差别）。
 */
class CdpBrowserConnectorClassLoaderTest {

    @Test
    @DisplayName("显式注册的加载器让别的线程也能发现插件 connector")
    fun registeredLoaderIsVisibleFromAnyThread(@TempDir tmp: Path) {
        val pluginDir = tmp.resolve("connector-plugin")
        installClass(pluginDir, PluginOnlyTestConnector::class.java)
        writeServiceRegistration(pluginDir, PluginOnlyTestConnector::class.java.name)

        val hidden = setOf(PluginOnlyTestConnector::class.java.name)
        URLClassLoader(pluginUrls(pluginDir), HidingClassLoader(interfaceClassLoader(), hidden))
            .use { pluginLoader ->
                withContextClassLoader(pluginLoader) {
                    CdpBrowserConnectorRegistry.registerProviderClassLoader(pluginLoader)
                }
                try {
                    var foundOnWorker: CdpBrowserConnector? = null
                    val worker = Thread { foundOnWorker = findConnector() }
                    worker.contextClassLoader = interfaceClassLoader()
                    worker.start()
                    worker.join()

                    assertNotNull(
                        foundOnWorker,
                        "显式注册后，其他线程也应发现插件 connector",
                    )
                    assertTrue(foundOnWorker!!.id == PluginOnlyTestConnector.ID)
                } finally {
                    CdpBrowserConnectorRegistry.unregisterProviderClassLoader(pluginLoader)
                }
            }
    }

    @Test
    @DisplayName("注销加载器后插件 connector 不再被发现")
    fun unregisteredLoaderDisappearsFromDiscovery(@TempDir tmp: Path) {
        val pluginDir = tmp.resolve("connector-unregister-plugin")
        installClass(pluginDir, PluginOnlyTestConnector::class.java)
        writeServiceRegistration(pluginDir, PluginOnlyTestConnector::class.java.name)

        val hidden = setOf(PluginOnlyTestConnector::class.java.name)
        URLClassLoader(pluginUrls(pluginDir), HidingClassLoader(interfaceClassLoader(), hidden))
            .use { pluginLoader ->
                CdpBrowserConnectorRegistry.registerProviderClassLoader(pluginLoader)
                assertNotNull(findConnector(), "注册后应能发现插件 connector")

                CdpBrowserConnectorRegistry.unregisterProviderClassLoader(pluginLoader)
                assertFalse(allIds().contains(PluginOnlyTestConnector.ID), "注销后不应再发现: ${allIds()}")
            }
    }

    // -- helpers ---------------------------------------------------------------

    private fun findConnector(): CdpBrowserConnector? =
        CdpBrowserConnectorRegistry.find("ws://127.0.0.1:9944/")

    private fun allIds(): List<String> = CdpBrowserConnectorRegistry.all().map { it.id }

    private fun interfaceClassLoader(): ClassLoader = CdpBrowserConnector::class.java.classLoader

    private fun pluginUrls(pluginDir: Path) = arrayOf(pluginDir.toUri().toURL())

    private fun <T> withContextClassLoader(loader: ClassLoader?, block: () -> T): T {
        val previous = Thread.currentThread().contextClassLoader
        Thread.currentThread().contextClassLoader = loader
        try {
            return block()
        } finally {
            Thread.currentThread().contextClassLoader = previous
        }
    }

    /** 把测试 classpath 上的 class 文件复制到插件目录，模拟「只有插件 loader 能看到」。 */
    private fun installClass(pluginDir: Path, type: Class<*>) {
        val entry = type.name.replace('.', '/') + ".class"
        val target = pluginDir.resolve(entry)
        Files.createDirectories(target.parent)
        val resource = type.classLoader?.getResourceAsStream(entry)
            ?: type.getResourceAsStream("/$entry")
            ?: error("找不到 $entry 的字节码")
        resource.use { input ->
            Files.newOutputStream(target).use { output -> input.copyTo(output) }
        }
    }

    private fun writeServiceRegistration(pluginDir: Path, vararg implementations: String) {
        val file = pluginDir.resolve("META-INF/services/${CdpBrowserConnector::class.java.name}")
        Files.createDirectories(file.parent)
        Files.write(file, implementations.toList())
    }

    /** 把指定类名从父加载器中屏蔽，模拟父加载器看不到插件里的类。 */
    private class HidingClassLoader(parent: ClassLoader, private val hidden: Set<String>) : ClassLoader(parent) {
        override fun loadClass(name: String, resolve: Boolean): Class<*> {
            if (name in hidden) {
                throw ClassNotFoundException(name)
            }
            return super.loadClass(name, resolve)
        }
    }
}

/** 插件侧 connector 的最小实现：只用于发现测试，不会真的连接。 */
class PluginOnlyTestConnector : CdpBrowserConnector {
    companion object {
        const val ID = "plugin-only-test-connector"
    }

    override val id: String = ID

    override fun supports(browserWebSocketUrl: String): Boolean = true

    override fun connect(
        browserWebSocketUrl: String,
        browserId: BrowserId?,
        settings: BrowserSettings,
    ): PulsarBrowser = throw UnsupportedOperationException("test connector")
}
