package ai.platon.pulsar.boot.plugin

import ai.platon.browser4.behavior.BrowserBehavior
import ai.platon.pulsar.agentic.tools.CustomToolRegistry
import ai.platon.pulsar.common.getLogger
import ai.platon.pulsar.protocol.browser.resolver.BrowserBinaryResolverRegistry
import ai.platon.pulsar.skeleton.plugin.PluginManifest
import org.springframework.context.ApplicationContext
import java.nio.file.Files
import java.nio.file.Path
import java.nio.file.StandardCopyOption
import java.util.jar.JarFile
import kotlin.io.path.*

/**
 * Service for managing runtime plugins in the [pluginDir].
 *
 * Provides operations to list, inspect, install, and remove plugin JARs.
 * All file-system mutations are safe to call at runtime, but newly installed
 * plugins only take effect after an application restart.
 *
 * @param applicationContext  the Spring application context, used to check
 *                            whether a plugin's beans are currently loaded
 * @param pluginDir           the directory where plugin JARs are stored
 *                            (default: `plugins/` relative to the working directory)
 */
class PluginService(
    private val applicationContext: ApplicationContext,
    private val pluginDir: Path = Path.of("plugins"),
    private val loadPolicy: PluginLoadPolicy? = null,
) {

    private val logger = getLogger(PluginService::class)

    private val effectivePolicy: PluginLoadPolicy
        get() = loadPolicy ?: PluginLoadPolicy.fromSystem()

    // ---- Query ----

    /**
     * Lists all plugin JARs found in [pluginDir].
     *
     * Each JAR is inspected for a [PluginManifest]. The [PluginInfo.loaded]
     * flag indicates whether the plugin's auto-configuration beans are currently
     * present in the application context.
     */
    fun listPlugins(): List<PluginInfo> {
        if (!Files.isDirectory(pluginDir)) {
            logger.debug("Plugin directory does not exist: {}", pluginDir.toAbsolutePath())
            return emptyList()
        }

        return Files.list(pluginDir)
            .filter { it.name.endsWith(".jar") }
            .sorted { a, b -> a.name.compareTo(b.name) }
            .map { jarPath -> toPluginInfo(jarPath) }
            .toList()
    }

    /**
     * Finds a single plugin by name.
     *
     * Matching is attempted in order:
     * 1. Exact match against the manifest [PluginManifest.name]
     * 2. Exact match against the JAR file name (with or without `.jar` extension)
     *
     * @return the matching [PluginInfo], or null if no plugin matches
     */
    fun getPlugin(name: String): PluginInfo? {
        return listPlugins().firstOrNull { info ->
            info.manifest?.name == name
                || info.fileName == name
                || info.fileName.removeSuffix(".jar") == name
        }
    }

    // ---- Install ----

    /**
     * Installs a plugin JAR from [source] into [pluginDir].
     *
     * Validates that the source JAR contains a valid `META-INF/browser4-plugin.json`
     * manifest. The JAR is copied into the plugin directory under its original file name.
     *
     * @param source   path to the plugin JAR file
     * @param replace  if true, overwrite an existing JAR with the same file name
     * @return [PluginInfo] describing the installed plugin
     * @throws IllegalArgumentException  if the source is not a valid plugin JAR
     * @throws IllegalStateException     if a plugin with the same name already exists
     *                                   and [replace] is false
     */
    fun installPlugin(source: Path, replace: Boolean = false): PluginInfo {
        require(Files.isRegularFile(source)) {
            "Plugin source is not a regular file: ${source.toAbsolutePath()}"
        }
        require(source.name.endsWith(".jar")) {
            "Plugin source must be a .jar file: ${source.fileName}"
        }

        // Read the manifest to validate this is a real plugin JAR
        val manifest = readManifest(source)
            ?: throw IllegalArgumentException(
                "Not a valid Browser4 plugin: ${source.fileName} -- " +
                    "missing META-INF/browser4-plugin.json"
            )

        // Refuse plugins that require a newer SDK than the running host
        when (val verdict = PluginCompatibility.check(manifest)) {
            is PluginCompatibility.Blocked -> throw IllegalArgumentException(
                "Cannot install '${manifest.name}' (${source.fileName}): ${verdict.reason}"
            )
            is PluginCompatibility.Warn -> logger.warn(
                "Installing '{}' with compatibility warning: {}",
                manifest.name, verdict.reason
            )
            is PluginCompatibility.Compatible -> Unit
        }

        // Ensure the target directory exists
        Files.createDirectories(pluginDir)

        val target = pluginDir.resolve(source.name)

        if (Files.exists(target) && !replace) {
            throw IllegalStateException(
                "Plugin '${manifest.name}' is already installed (${target.fileName}). " +
                    "Use replace=true to overwrite, or remove it first."
            )
        }

        Files.copy(source, target, StandardCopyOption.REPLACE_EXISTING)
        logger.info("Plugin installed: {} v{} -> {}", manifest.name, manifest.version, target.fileName)

        val installed = toPluginInfo(target)
        logger.info(
            "  {} ({} bytes) -- restart the application to activate",
            installed.fileName,
            installed.fileSize
        )
        if (!manifest.defaultEnabled) {
            logger.info(
                "  Plugin '{}' is default-disabled (opt-in). Enable it with " +
                    "-Dbrowser4.plugins.enable={} or browser4.plugins.enable-all=true, then restart.",
                manifest.name, manifest.name
            )
        }

        return installed
    }

    // ---- Remove ----

    /**
     * Removes a plugin JAR from [pluginDir].
     *
     * Matching works the same way as [getPlugin]: by manifest name or JAR file name.
     * The JAR is deleted from disk. Any beans already loaded from this plugin
     * remain in the application context until the next restart.
     *
     * @param name  the plugin name (manifest name or file name)
     * @return [PluginInfo] describing the removed plugin
     * @throws IllegalArgumentException  if no plugin matches [name]
     */
    fun removePlugin(name: String): PluginInfo {
        val info = getPlugin(name)
            ?: throw IllegalArgumentException("No plugin found matching '$name'")

        val jarPath = Path.of(info.path)

        // Close the enhanced classloader to release file handles.
        // Required on Windows where the JVM locks JAR files on the classpath.
        val wasEnhanced = PluginClasspathEnhancer.close()

        try {
            Files.delete(jarPath)
            logger.info("Plugin removed: {} (was {})", info.fileName, info.path)
        } catch (e: java.io.IOException) {
            // Re-enhance with remaining JARs if we had closed a prior enhancement
            if (wasEnhanced) {
                PluginClasspathEnhancer.enhance(pluginDir)
            }
            throw IllegalStateException(
                "Failed to delete plugin '${info.fileName}': ${e.message}. " +
                    "The file may be locked by another process. " +
                    "Stop the application, delete the file manually, then restart."
            )
        }

        // Re-create the classloader with the remaining JARs (only if we closed one)
        if (wasEnhanced) {
            PluginClasspathEnhancer.enhance(pluginDir)
        }

        if (info.loaded) {
            logger.info(
                "  Plugin '{}' was loaded at startup. Beans will be cleaned up on next restart.",
                info.manifest?.name ?: info.fileName
            )
        }

        return info
    }

    // ---- Internal ----

    private fun toPluginInfo(jarPath: Path): PluginInfo {
        val manifest = readManifest(jarPath)
        val loaded = isPluginLoaded(manifest, jarPath)

        return PluginInfo(
            fileName = jarPath.name,
            fileSize = Files.size(jarPath),
            path = jarPath.toAbsolutePath().toString(),
            manifest = manifest,
            loaded = loaded,
            defaultEnabled = manifest?.defaultEnabled ?: true,
            enabled = manifest?.let(effectivePolicy::isEnabled) ?: true,
        )
    }

    /**
     * Determine whether a plugin is currently loaded.
     *
     * Checks (in order):
     * 1. Whether any of the plugin's auto-configuration classes are Spring beans
     * 2. Whether any tools from the plugin's domain are registered in [CustomToolRegistry]
     * 3. Whether an SPI provider declared in the plugin JAR's `META-INF/services`
     *    file is installed: a browser binary resolver discovered by
     *    [BrowserBinaryResolverRegistry], or an interaction humanizer / stealth
     *    provider discovered by [BrowserBehavior]. Plugins such as moli,
     *    lightpanda and ghostcursor contribute only these SPI providers (no
     *    Spring beans, no tool domain), so without this check they would always
     *    report `loaded = false`.
     *
     * Using the thread-context classloader (which includes plugin JARs added by
     * [PluginClasspathEnhancer]) rather than [javaClass.classLoader] ensures we
     * find dynamically-loaded plugin classes.
     */
    private fun isPluginLoaded(manifest: PluginManifest?, jarPath: Path? = null): Boolean {
        if (manifest == null) return false

        // Check 1: auto-configuration class beans
        val hasConfigBean = manifest.autoConfigurationClasses.any { className ->
            try {
                val ctxLoader = Thread.currentThread().contextClassLoader
                val clazz = Class.forName(className, false, ctxLoader)
                applicationContext.getBeanNamesForType(clazz).isNotEmpty()
            } catch (_: Exception) {
                false
            }
        }
        if (hasConfigBean) return true

        // Check 2: tools registered in CustomToolRegistry
        // Derive the tool domain from the plugin manifest name.
        // Plugin names are "browser4-<domain>" (e.g. "browser4-captcha").
        // For the images plugin, the manifest name is "browser4-images" but the
        // tool domain is "image" (singular), so also try stripping a trailing "s".
        val baseName = manifest.name.removePrefix("browser4-")
        val candidateDomains = listOf(baseName, baseName.removeSuffix("s"))
        if (candidateDomains.any { domain ->
                try {
                    CustomToolRegistry.instance.contains(domain)
                } catch (_: Exception) {
                    false
                }
            }
        ) {
            return true
        }

        // Check 3: SPI providers contributed through ServiceLoader
        if (jarPath != null) {
            if (hasActiveServiceProvider(jarPath, BROWSER_BINARY_RESOLVER_SERVICE) {
                    BrowserBinaryResolverRegistry.all().map { it.javaClass.name }
                }
            ) {
                return true
            }
            if (hasActiveServiceProvider(jarPath, INTERACTION_HUMANIZER_SERVICE) {
                    BrowserBehavior.installedHumanizers().map { it.javaClass.name }
                }
            ) {
                return true
            }
            if (hasActiveServiceProvider(jarPath, BROWSER_STEALTH_PROVIDER_SERVICE) {
                    BrowserBehavior.installedStealthProviders().map { it.javaClass.name }
                }
            ) {
                return true
            }
        }

        return false
    }

    /**
     * Whether the plugin JAR declares an SPI provider for [serviceName] that is
     * present in the installed provider set returned by [activeProviderClasses].
     */
    private fun hasActiveServiceProvider(
        jarPath: Path,
        serviceName: String,
        activeProviderClasses: () -> Collection<String>,
    ): Boolean {
        val declared = readServiceProviderClasses(jarPath, serviceName)
        if (declared.isEmpty()) return false
        val active: Set<String> = runCatching { activeProviderClasses().toSet() }.getOrDefault(emptySet())
        return declared.any { it in active }
    }

    /**
     * Reads the provider class names declared in a JAR's
     * `META-INF/services/<serviceName>` file, ignoring comments and blank lines.
     */
    internal fun readServiceProviderClasses(jarPath: Path, serviceName: String): Set<String> {
        return try {
            JarFile(jarPath.toFile()).use { jar ->
                val entry = jar.getJarEntry("META-INF/services/$serviceName")
                if (entry == null) {
                    emptySet()
                } else {
                    jar.getInputStream(entry).bufferedReader(Charsets.UTF_8).useLines { lines ->
                        lines.map { it.substringBefore('#').trim() }
                            .filter { it.isNotEmpty() }
                            .toSet()
                    }
                }
            }
        } catch (e: Exception) {
            logger.debug(
                "Failed to read service file {} from {}: {}",
                serviceName, jarPath.fileName, e.message
            )
            emptySet()
        }
    }

    private fun readManifest(jarPath: Path): PluginManifest? {
        return try {
            JarFile(jarPath.toFile()).use { jar ->
                PluginManifest.fromJar(jar)
            }
        } catch (e: Exception) {
            logger.debug("Failed to read manifest from {}: {}", jarPath.fileName, e.message)
            null
        }
    }

    private companion object {
        private const val BROWSER_BINARY_RESOLVER_SERVICE =
            "ai.platon.pulsar.protocol.browser.resolver.BrowserBinaryResolver"
        private const val INTERACTION_HUMANIZER_SERVICE =
            "ai.platon.browser4.behavior.humanization.InteractionHumanizer"
        private const val BROWSER_STEALTH_PROVIDER_SERVICE =
            "ai.platon.browser4.behavior.stealth.BrowserStealthProvider"
    }
}
