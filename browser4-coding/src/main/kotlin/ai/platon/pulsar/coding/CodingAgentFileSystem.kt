package ai.platon.pulsar.coding

import ai.platon.pulsar.coding.sandbox.SandboxFileOps
import org.slf4j.LoggerFactory
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import java.io.IOException
import java.nio.ByteBuffer
import java.nio.charset.Charset
import java.nio.charset.CodingErrorAction
import java.nio.charset.StandardCharsets
import java.nio.file.*
import java.nio.file.attribute.BasicFileAttributes
import java.time.Duration
import java.util.concurrent.Callable
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.ExecutionException
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import kotlin.coroutines.CoroutineContext
import kotlin.io.path.*

/**
 * Full filesystem access layer for AI coding agents.
 *
 * Unlike [AgentFileSystem] which is sandboxed to a specific directory and limited
 * to a few file extensions, this class provides the agent with read/write access
 * across the entire filesystem (subject to OS permissions), supports all file types,
 * and includes directory operations, glob-based file search, and content diffing.
 *
 * ## Security
 *
 * Operations outside the [workspaceRoot] log a warning but are permitted when
 * [allowExternalAccess] is true. Destructive operations (delete, move outside
 * workspace) require explicit opt-in.
 *
 * ## Usage
 *
 * ```kotlin
 * val cfs = CodingAgentFileSystem(workspaceRoot = Path.of("/home/user/project"))
 * cfs.writeFile("src/main.kt", code)
 * val content = cfs.readFile("src/main.kt")
 * val results = cfs.glob("src")   // any glob pattern under the workspace
 * ```
 */
class CodingAgentFileSystem(
    val workspaceRoot: Path,
    private val allowExternalAccess: Boolean = false,
    private val allowDestructive: Boolean = true,
    /**
     * Directory names skipped by recursive searches ([glob]/[grep]/[detectLanguages]).
     * Default excludes the usual build/dependency/vcs noise that makes full-tree
     * walks slow in large repos.
     */
    private val searchExcludedDirs: Set<String> = DEFAULT_SEARCH_EXCLUDED_DIRS,
    /**
     * Repo-critical file names (basenames) that destructive operations must not
     * touch: delete/replace/append are blocked for these. Defaults to the
     * Browser4 governance set (VERSION, AGENTS.md, BOM, root pom).
     */
    private val protectedFiles: Set<String> = DEFAULT_PROTECTED_FILES,
    /**
     * Directories whose whole subtree the agent must never modify. Defaults to the agent's own
     * bookkeeping directory and the CI workflow directory; see [DEFAULT_PROTECTED_DIRS].
     */
    private val protectedDirs: Set<String> = DEFAULT_PROTECTED_DIRS,
    /**
     * Directories outside the workspace that are never readable or writable, even with
     * [allowExternalAccess]. Home-relative entries (`~/.ssh`) are expanded against `user.home`.
     * Paths inside the workspace root are exempt, so a workspace that itself lives under
     * `~/.browser4` (the `--fresh-workspace` case) stays fully accessible.
     */
    private val sensitivePaths: Set<String> = DEFAULT_SENSITIVE_PATHS,
    /**
     * Persist write snapshots under `<workspace>/.browser4/coding-snapshots/`
     * so `revert`/`diff` survive a backend restart (plan P2.3). The directory is
     * git-ignored. Off by default so tests and throw-away workspaces stay
     * pristine; the production wiring (`AgentToolManager`, `MCPToolController`)
     * enables it.
     */
    private val persistSnapshots: Boolean = false,
    /**
     * When true every mutator (`write`/`append`/`replace`/`editLines`/`insertAfter`/`delete`/
     * `mkdir`/`copy`/`move`/`revert`/`protect`) refuses up front with a structured error. This is
     * the lowest layer of the access policy, so a `read`/`read-build` preset cannot be bypassed by
     * a caller that reached the file system directly.
     */
    private val readOnly: Boolean = false,
    /**
     * Live read-only projection (plan P4-1): when set it overrides [readOnly] on every call, so an
     * operator approval issued while the task runs takes effect without rebuilding this instance.
     */
    private val readOnlyProvider: (() -> Boolean)? = null,
    /**
     * Live write-scope projection (plan P4-1): when set, every mutator additionally asks whether
     * the resolved target is covered by an active operator grant. This is the target-level check
     * that keeps an approval for one path from unlocking the whole workspace. `null` means "no
     * target-level check" (direct construction and tests).
     */
    private val writeAllowedProvider: ((Path) -> Boolean)? = null,
    /**
     * The boundary [Authorizer] shared with the shell. When provided, [withinBoundary] pins its
     * request to [CodingComponents.CAP_FS_BOUNDARY] (canonical scope). When null, the instance
     * builds its own boundary authorizer — kept so tests and direct construction still work.
     */
    private val boundaryAuthorizer: Authorizer? = null,
    /**
     * Roots outside the workspace that may be **read** but never written ([ReadablePaths]).
     *
     * Empty for direct construction: a holder that names no roots gets the historical
     * workspace-only scope. The production wiring ([CodingComponents.fs]) passes
     * `ReadablePaths.roots()`, so the agent can read Browser4's own data/checkout folders while
     * writes stay in the workspace.
     */
    private val readableRoots: Set<Path> = emptySet(),
    /**
     * Folders granted to this task besides the workspace (`agent run --add-dir`).
     *
     * They are read **and** write scope, exactly like the workspace; only the boundary authorizer
     * injected by [CodingComponents.fs] needs them for the fallback used by direct construction.
     * The preset still decides whether a write is possible at all ([readOnly]/[readOnlyProvider]),
     * and the credential guard below still refuses the sensitive locations.
     */
    private val additionalDirs: Set<Path> = emptySet(),
    /**
     * Other tasks' workspaces in scope ([TaskWorkspaces], [AgentAccessPolicy.allowTaskWorkspaceWrites]).
     *
     * Read **and** write scope, exactly like [additionalDirs]; only the fallback boundary of a
     * directly constructed file system needs them, because [CodingComponents.fs] injects a
     * boundary that already carries them. The OS write path is told the same roots by
     * [CodingComponents.fileOps].
     */
    private val taskWorkspaceRoots: Set<Path> = emptySet(),
    /**
     * Plan P3-6 — the **write-side OS boundary** for this file system. When the provider returns a
     * [SandboxFileOps], every mutating operation ([writeFile]/[appendFile]/[replaceInFile]/[delete]/
     * [mkdir]/[copy]/[move]/[revert]/…) hands the actual filesystem change to a helper that runs
     * *inside* the task's sandbox, so the boundary is the kernel's decision and not this class's path
     * guard. `null` keeps the historical in-process path.
     *
     * It is a provider rather than an instance because the backend is resolved per task and the
     * ambient `browser4.agent.sandbox` may change between tasks. A provider that *can* return a
     * boundary but fails to start it throws: the tool call is then refused, never performed
     * unconfined (see [SandboxFileOps]).
     */
    private val mutationOpsProvider: (() -> SandboxFileOps?)? = null,
    /**
     * The backend the calling task actually runs under, used by the refusals' boundary clause.
     *
     * A refusal that names the wrong layer is worse than one that names none: on run `4125acaa`
     * (2026-11-19) the hint read "no OS sandbox is active" next to a task whose children were
     * demonstrably low-integrity, which reads as "the boundary is only advisory, try harder". The
     * production wiring ([CodingComponents.fs]) passes the task's resolved backend; a direct
     * construction falls back to the process-wide property.
     */
    private val sandboxIdProvider: () -> String = { SandboxStatus.effectiveId },
) {
    /**
     * The boundary [Authorizer] actually in effect — the injected shared instance, or the
     * per-instance fallback. Exposed for dry-run tools (`coding.explain`) so a model can ask
     * "would this path be allowed?" without executing the operation.
     */
    val activeBoundaryAuthorizer: Authorizer get() = boundaryAuthorizer ?: fallbackBoundaryAuthorizer

    /**
     * One decoded read: the text plus whether the bytes were **not** valid UTF-8.
     *
     * [recoded] is a display fact, not a content fact: the tool layer that answers a human or a
     * model announces it, while [readFile] — which also feeds parsers that read `VERSION`,
     * `pom.xml` and source files — returns [text] unchanged.
     */
    data class TextRead(val text: String, val recoded: Boolean = false)

    companion object {
        const val MAX_READ_SIZE_BYTES = 5 * 1024 * 1024L // 5 MB
        const val MAX_GLOB_RESULTS = 10_000

        /** Upper bound of the per-session mutation log (oldest entries drop out). */
        const val MAX_MUTATION_LOG = 200

        /** Path comparison is case-insensitive on Windows only. */
        private val IS_WINDOWS = System.getProperty("os.name").lowercase().contains("win")

        /**
         * Upper bound for [listDir] recursion. The requested [listDir.maxDepth] is honored
         * up to this bound; anything beyond is capped and reported in the output instead of
         * being silently truncated (agents must not believe a deep listing was complete).
         */
        const val MAX_LIST_DIR_DEPTH = 32

        /**
         * Default number of entries [listDir] prints.
         *
         * A task workspace can hold hundreds of files; printing all of them flooded the
         * model's context with paths it had already seen. 50 + a total/extension summary
         * answers "what is here" without the flood; `limit=0` still prints everything.
         */
        const val DEFAULT_LIST_LIMIT = 50

        /**
         * Default cap on the matches [grep] collects; the scan stops as soon as it is reached.
         *
         * The old 500 was pure waste: only ~1,600 characters of a grep result ever reach the
         * model (`ToolOutcome.BODY_BUDGETS`), i.e. roughly six lines. Scanning until 500 matches
         * were found bought nothing the caller could see.
         */
        const val DEFAULT_GREP_LIMIT = 100

        /** Hard upper bound for a caller-supplied [grep] match cap. */
        const val MAX_GREP_RESULTS = 1_000

        /**
         * Default wall-clock budget of one [grep] call.
         *
         * The cost is per opened file, not per byte (a cold tree pays 3-24 ms per file for the
         * antivirus first touch), so a full-tree scan of a large workspace runs for minutes.
         * `coding_grep` is called behind a 30 s HTTP budget: an unbounded scan is reported to the
         * model as a timeout, which then re-issues the same scan. A labelled partial answer after
         * 10 s is strictly better than blocking.
         */
        const val DEFAULT_GREP_BUDGET_MS = 10_000L

        /** Hard upper bound for a caller-supplied [grep] budget; `budgetMillis <= 0` disables it. */
        const val MAX_GREP_BUDGET_MS = 60_000L

        /** Below this many candidates [grep] scans on the caller's thread (no pool overhead). */
        private const val GREP_MIN_PARALLEL_FILES = 64

        /** Candidates per worker; keeps small slices from paying more pool than I/O. */
        private const val GREP_FILES_PER_THREAD = 32

        /** Concurrent file readers [grep] may use; the server JVM also drives a browser. */
        private const val GREP_MAX_THREADS = 8

        /** Characters of a matching line that are reported. */
        private const val GREP_MATCH_TEXT_CHARS = 200

        /**
         * Leading context kept before the match when the reported line is windowed onto a
         * far-right match. `text` is `…<context><match>…`, so this is how much of the
         * pre-match text survives.
         */
        private const val GREP_MATCH_LEAD_CHARS = 60

        /** How a replacement character renders in a note; `\uFFFD` is unreadable in a log. */
        private const val REPLACEMENT_GLYPH = "U+FFFD"

        /** [grep] walked the tree itself. */
        private const val ENGINE_SCAN = "scan"

        /** [grep] let [RipgrepSupport] list the candidate files. */
        private const val ENGINE_RIPGREP = "ripgrep"

        /**
         * Extra wall-clock time [grep]'s matcher may use after the candidate pass already
         * exhausted the budget, so a cut-short candidate list still yields its matches.
         */
        private const val MATCH_GRACE_MS = 2_000L

        /**
         * How long [grep] walks the tree before handing the candidate collection to ripgrep.
         *
         * A small workspace finishes the walk well inside this and never pays for a process
         * start; a large tree (multi-checkout, dependency dirs that slipped through) gives up
         * here and lets ripgrep scan it in one pass.
         */
        private const val GREP_PROBE_MS = 1_200L

        /** System property that overrides [GREP_PROBE_MS] (tests force the ripgrep path with it). */
        const val PROBE_MS_PROPERTY = "browser4.coding.grep.probeMs"

        /** Regex metacharacters; a pattern without them can be byte-searched before decoding. */
        private val REGEX_METACHARACTERS =
            charArrayOf('\\', '.', '?', '*', '+', '(', ')', '[', ']', '{', '}', '|', '^', '$')

        /** Names the `b4-grep-<n>` worker threads so they are identifiable in a thread dump. */
        private val grepPoolSeq = AtomicInteger(0)

        /** Agent scratch directory inside a workspace (helper scripts, progress notes). */
        private const val SCRATCH_DIR = ".b4scratch"

        /**
         * Default cap on the number of characters returned to the LLM context by
         * [readFile] / [readFileLines] / [diff]. ~120K chars ≈ 35K tokens —
         * enough for most source files, while preventing a single 5 MB read
         * (~1.5M tokens) from blowing out the agent's context window.
         *
         * Content exceeding this is folded head+tail with an omission marker
         * directing the agent to [readFileLines] for targeted ranges.
         */
        const val DEFAULT_MAX_OUTPUT_CHARS = 120_000
        private val logger = LoggerFactory.getLogger(CodingAgentFileSystem::class.java)

        /** Repo-governance files that destructive ops must never modify. */
        val DEFAULT_PROTECTED_FILES: Set<String> = setOf(
            "VERSION",
            "AGENTS.md",
            "CLAUDE.md",
            "pom.xml",          // root aggregator pom — module registration lives here
            "browser4-dependencies/pom.xml", // BOM
            ".github/workflows/ci.yml",
            // Launch path (self-development isolation plan §D8). A task that edits how
            // the backend starts can make the recovery route unusable — the very
            // scripts an operator needs when the checkout no longer builds.
            "b4w.ps1", "b4w.sh", "b4w.bat",
            "bin/build.ps1", "bin/build/build.ps1",
            "bin/recover.ps1", "bin/recover.tests.ps1",
            "browser4-apps/browser4-bundle/build-runtime-bundle.ps1",
            "mvnw", "mvnw.cmd",
        )

        /**
         * Directories whose entire subtree the agent must never modify.
         *
         * - `.browser4` holds the agent's own bookkeeping: file snapshots (the undo history behind
         *   `revert`/`diff`), dev-task checkpoints (trusted by `resumeDevTask`) and isolated git
         *   worktrees. A model that could write here could delete its own undo history or forge a
         *   checkpoint, so the whole subtree is off limits to the tools — the tools write to it
         *   through their own direct file APIs, not through [writeFile]/[delete].
         * - `.github/workflows` holds CI definitions; a single edited file changes what runs on
         *   every push. The explicit file entry above is kept for readability.
         */
        val DEFAULT_PROTECTED_DIRS: Set<String> = setOf(
            ".browser4",
            ".github/workflows",
            // Maven wrapper configuration: part of how the project is built.
            ".mvn",
        )

        /**
         * Locations outside the workspace that hold credentials or the agent's own configuration
         * and must never be read or written by the tools, even when [allowExternalAccess] is on.
         *
         * This is a second line of defence: with `allowExternalAccess=false` (the default) these
         * paths are already unreachable, so the set mainly matters when external access is enabled
         * explicitly, and it is the same set the shell uses for its argument-path guard.
         */
        val DEFAULT_SENSITIVE_PATHS: Set<String> = setOf(
            "~/.ssh",
            "~/.aws",
            "~/.gnupg",
            "~/.config/gcloud",
            "~/.browser4",
        )

        /**
         * Directories skipped by recursive searches by default ([glob], [grep], [listDir],
         * [collectTextFiles]).
         *
         * Two lessons from live runs shaped this list:
         * - it must cover the **dependency and cache** directories of every ecosystem an agent
         *   meets, not just the JVM ones: each missed directory is scanned file by file, and a
         *   cold file open costs milliseconds, so a `vendor/` or `obj/` tree dominates the scan;
         * - `bin` was removed: plenty of repositories (this one included) keep *scripts* in a
         *   top-level `bin/`, and hiding them made `coding.grep`/`glob` silently blind to files
         *   the docs point at. Build-output `bin/` (.NET/IDE layouts) is still skipped — see
         *   [isExcludedSearchDir].
         *
         * The agent's own bookkeeping is excluded from *recursive* scans:
         * `.browser4/coding-snapshots/` holds copies of edited sources (duplicate matches under a
         * different path), `.b4scratch/` holds generated scripts and captured dumps, `.b4inputs/`
         * holds the task's copied input files, `.b4build/` the previous runtime bundle kept for
         * `b4w recover`, and `.test-sessions/`/`.build-state/` hold run artifacts. Naming any of
         * them as the search root still searches it, because the visitor never skips the root
         * itself.
         */
        val DEFAULT_SEARCH_EXCLUDED_DIRS: Set<String> = setOf(
            ".git", ".svn", ".hg",
            "node_modules", "bower_components", "vendor", "deps", "Pods", "site-packages",
            "target", "build", "dist", "out", "obj", "coverage", "DerivedData",
            ".gradle", ".idea", ".vscode", ".claude", ".mvn", ".terraform", ".svelte-kit",
            "__pycache__", ".venv", "venv", ".tox",
            ".next", ".nuxt", ".cache", ".parcel-cache", ".turbo", ".yarn", ".pnpm-store",
            ".pytest_cache", ".mypy_cache", ".ruff_cache",
            ".b4scratch", ".b4build", ".b4inputs", ".browser4", ".test-sessions", ".build-state",
        )

        /**
         * Child names that mark a directory literally called `bin` as a *build output*
         * (.NET `bin/Debug`, `bin/Release`, `bin/x64`, `bin/x86`; Eclipse puts classes there
         * next to a `src/` tree). A `bin/` without any of these stays searchable.
         */
        private val BUILD_OUTPUT_BIN_CHILDREN: Set<String> = setOf("debug", "release", "x64", "x86", "classes")

        /** Prefix of Bazel's convenience symlinks (`bazel-bin`, `bazel-out`, …), never real sources. */
        private const val BAZEL_OUTPUT_PREFIX = "bazel-"

        /** Version-control metadata directories — protected from recursive deletion. */
        val VCS_DIRS: Set<String> = setOf(".git", ".svn", ".hg")

        /** Binary file extensions that should not be read as text */
        val BINARY_EXTENSIONS = setOf(
            "png", "jpg", "jpeg", "gif", "bmp", "ico", "webp", "svgz",
            "mp3", "mp4", "avi", "mov", "mkv", "webm", "wav", "flac",
            "zip", "tar", "gz", "bz2", "xz", "7z", "rar",
            "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx",
            "class", "jar", "war", "ear", "exe", "dll", "so", "dylib",
            "bin", "dat", "db", "sqlite", "sqlite3",
            "ttf", "otf", "woff", "woff2", "eot",
            "wasm", "o", "a", "lib", "obj",
        )

        /** Recognized source code / text extensions */
        val SOURCE_EXTENSIONS = setOf(
            "kt", "kts", "java", "scala", "groovy",
            "rs", "c", "cpp", "cc", "cxx", "h", "hpp", "hh",
            "py", "pyi", "pyx",
            "js", "jsx", "ts", "tsx", "mjs", "cjs",
            "go", "rb", "php", "swift", "cs", "fs",
            "sh", "bash", "zsh", "fish", "ps1", "psm1", "psd1", "bat", "cmd",
            "html", "htm", "css", "scss", "sass", "less",
            "xml", "xsl", "xslt", "svg",
            "json", "jsonc", "json5", "yaml", "yml", "toml", "ini", "cfg", "conf",
            "md", "markdown", "rst", "txt", "text", "log",
            "sql", "graphql", "gql",
            "proto", "thrift", "avsc", "avdl",
            "gradle", "properties", "lock",
            "dockerfile", "makefile", "cmake",
            "tf", "tfvars", "hcl",
            "yml", "yaml",
        )
    }

    private val canonicalRoot: Path by lazy { workspaceRoot.toRealPath() }

    /** [searchExcludedDirs] lowercased: Windows compares directory names case-insensitively. */
    private val excludedDirNamesLower: Set<String> by lazy { searchExcludedDirs.mapTo(HashSet()) { it.lowercase() } }

    /**
     * How long a [grep] call walks the tree before handing the candidate collection to
     * [RipgrepSupport]. Overridable with `-Dbrowser4.coding.grep.probeMs` so tests (and
     * operators tuning a specialist workspace) can force the ripgrep path on a small tree.
     */
    private val grepProbeMillis: Long =
        System.getProperty(PROBE_MS_PROPERTY)?.toLongOrNull()?.coerceAtLeast(0L) ?: GREP_PROBE_MS

    /**
     * True when a recursive search must not descend into [dir].
     *
     * Besides the caller's [searchExcludedDirs] this recognises three shapes that a plain
     * name set cannot express:
     * - a directory literally named `bin` that is a *build output* (.NET/IDE layout), while a
     *   repo-level `bin/` of scripts stays searchable;
     * - Bazel's `bazel-<something>` convenience symlinks;
     * - the same names in a different case on Windows (`Target/`, `Build/`).
     */
    private fun isExcludedSearchDir(dir: Path): Boolean {
        val name = dir.fileName?.toString() ?: return false
        if (isExcludedDirName(name)) return true
        if (name.length > BAZEL_OUTPUT_PREFIX.length && name.startsWith(BAZEL_OUTPUT_PREFIX, ignoreCase = true)) {
            return true
        }
        return name.equals("bin", ignoreCase = true) && isBuildOutputBin(dir)
    }

    private fun isExcludedDirName(name: String): Boolean =
        if (IS_WINDOWS) name.lowercase() in excludedDirNamesLower else name in searchExcludedDirs

    private fun isBuildOutputBin(dir: Path): Boolean {
        val parent = dir.parent
        // Visual Studio writes bin/ and obj/ side by side; either one alone names a build tree.
        if (parent != null && Files.isDirectory(parent.resolve("obj"))) return true
        return try {
            Files.list(dir).use { children ->
                children.anyMatch { child ->
                    Files.isDirectory(child) &&
                        child.fileName.toString().lowercase() in BUILD_OUTPUT_BIN_CHILDREN
                }
            }
        } catch (_: IOException) {
            false
        }
    }

    /**
     * File change tracker for reverting.
     *
     * [checksum] is a real content hash (`sha256:<hex>`), not a timestamp: it
     * backs the optimistic-concurrency guard on writes — a file another process
     * touched must not be overwritten blindly, and a revert target is identified
     * by content (plan P2.3).
     */
    private data class FileSnapshot(
        val path: Path,
        val existed: Boolean,
        val content: String?,
        val checksum: String,
        val trackedAtMillis: Long = System.currentTimeMillis(),
    )

    private val snapshots = ConcurrentHashMap<Path, FileSnapshot>()
    private val changeCounter = AtomicInteger(0)

    /**
     * Ordered log of every mutation this file system performed (write/append/
     * delete/move/copy/revert), bounded.
     *
     * Why: the completion gate can only compare *structured* claims. Without a
     * record of what actually happened, a report saying "I only confirmed the
     * files, they already existed" is indistinguishable from the truth even when
     * the run wrote those files three tool calls earlier. The log turns that
     * narrative into a checkable contradiction.
     */
    private val mutationLog = java.util.concurrent.ConcurrentLinkedDeque<FileMutation>()
    private val mutationCount = AtomicInteger(0)

    /** One file mutation, [op] ∈ {write, append, delete, move, copy, revert}. */
    data class FileMutation(val op: String, val path: String, val ok: Boolean)

    /** Snapshot of the mutation log, oldest first. */
    fun mutationsSnapshot(): List<FileMutation> = mutationLog.toList()

    /**
     * How many mutations this task has recorded — the cheap "did anything change" probe.
     *
     * Plan C1 uses it so a trigger that runs on every model round (a speculative build)
     * does not re-hash the whole source tree when nothing was written since its last look.
     */
    val mutationEpoch: Int get() = mutationCount.get()

    /** Reset the log (a new task started). */
    fun clearMutations() {
        mutationLog.clear()
        mutationCount.set(0)
    }

    /**
     * Task-lifecycle reset invoked at the start of every CLI-engine task
     * (coding-run-isolation-design.md §6.2.1).
     *
     * Order of operations:
     * 1. coding task ([archiveDir] != null): move `<workspace>/.browser4/coding-snapshots/`
     *    into [archiveDir] so previous-task revert snapshots are preserved but no
     *    longer reachable by `revert`. non-coding task: delete that directory.
     * 2. clear the in-memory snapshot map, the change counter, and the mutation log.
     *
     * This is what makes §8's "second task opens with changeSummary=0" hold and
     * prevents `revert` from crossing task boundaries. Failures are logged and
     * swallowed — a reset failure must never block the new task from starting.
     */
    fun beginTask(archiveDir: Path?) {
        runCatching { resetPersistedSnapshots(archiveDir) }
            .onFailure { logger.warn("beginTask: failed to archive persisted snapshots", it) }
        snapshots.clear()
        changeCounter.set(0)
        clearMutations()
        // P0-1: a task boundary also invalidates the build short-circuit for this workspace.
        // The content digest already makes a stale hit impossible; this keeps a long-lived
        // JVM from carrying dozens of dead buckets across tasks.
        runCatching { BuildCache.shared.invalidate(workspaceRoot) }
            .onFailure { logger.warn("beginTask: failed to invalidate the build cache", it) }
    }

    private fun resetPersistedSnapshots(archiveDir: Path?) {
        val snapDir = snapshotDir
        if (!Files.exists(snapDir)) return
        if (archiveDir != null) {
            // Move (same-volume rename) into the archive dir; create parent if needed.
            runCatching { Files.createDirectories(archiveDir) }
            val target = archiveDir.resolve("coding-snapshots")
            runCatching { Files.move(snapDir, target, java.nio.file.StandardCopyOption.REPLACE_EXISTING) }
                .recoverCatching {
                    // Cross-volume move fallback: copy + delete.
                    copyTree(snapDir, target)
                    deleteTree(snapDir)
                }
        } else {
            deleteTree(snapDir)
        }
    }

    private fun copyTree(src: Path, dst: Path) {
        Files.walk(src).use { paths ->
            paths.forEach { p ->
                val rel = src.relativize(p)
                val target = dst.resolve(rel)
                if (Files.isDirectory(p)) Files.createDirectories(target)
                else Files.copy(p, target, java.nio.file.StandardCopyOption.REPLACE_EXISTING)
            }
        }
    }

    private fun deleteTree(root: Path) {
        if (!Files.exists(root)) return
        // We do not follow links: this only ever runs on .browser4/coding-snapshots,
        // which is a plain directory inside the workspace, never a junction.
        Files.walk(root)
            .sorted(Comparator.reverseOrder())
            .forEach { runCatching { Files.deleteIfExists(it) } }
    }

    private fun recordMutation(op: String, path: Path, ok: Boolean) {
        val absolute = path.toAbsolutePath().normalize()
        // A file in an `--add-dir` folder (or an explicitly allowed external write) is not a
        // workspace-relative deliverable: `relativize` would produce a `..` chain (or throw on
        // another drive), which names nothing the report or the finish gate can match. Record the
        // absolute path for those; writes inside the workspace keep their relative form.
        val root = runCatching { workspaceRoot.toAbsolutePath().normalize() }.getOrNull()
        val relative = if (root != null && absolute.startsWith(root)) {
            runCatching { root.relativize(absolute).toString() }.getOrElse { absolute.toString() }
        } else {
            absolute.toString()
        }
        val normalized = relative.replace('\\', '/')
        // Agent state (scratch scripts, tool snapshots, build output) is not a
        // repository change: recording it makes the finish gate reject a *successful*
        // run because its report omits files that were never deliverables (observed:
        // "the run modified 23 file(s) the report does not list: .b4scratch/outline.py, …"
        // right after coding.verify passed).
        if (isNonDeliverableMutationPath(normalized)) return
        // C1: a write makes any build started ahead of the request compile the tree this
        // write just changed. Cancel it at the same funnel that drops the build cache, so
        // the speculative build and the cache entry can never disagree about the sources.
        if (root != null && absolute.startsWith(root)) {
            runCatching { SpeculativeBuild.shared.cancel(BuildCache.rootKey(workspaceRoot)) }
                .onFailure { logger.debug("recordMutation: could not cancel the speculative build", it) }
        }
        mutationLog.addLast(FileMutation(op, normalized, ok))
        if (mutationCount.incrementAndGet() > MAX_MUTATION_LOG) {
            mutationLog.pollFirst()
        }
    }

    /** JSON codec + location for persisted snapshots (plan P2.3). */
    private val snapshotMapper = com.fasterxml.jackson.databind.ObjectMapper()
    private val snapshotDir: Path by lazy { workspaceRoot.resolve(".browser4").resolve("coding-snapshots") }

    // ------------------------------------------------------------------
    // Reading
    // ------------------------------------------------------------------

    /**
     * Read a text file. Path is resolved relative to [workspaceRoot], or absolute
     * when [allowExternalAccess] is true.
     */
    suspend fun readFile(path: String, encoding: Charset = StandardCharsets.UTF_8): String =
        readFileText(path, encoding).text

    /**
     * A decoded file read: [text] as [readFile] returns it, plus whether the bytes were **not**
     * valid UTF-8 and had to be decoded leniently.
     *
     * The flag is separate from [text] on purpose: `readFile` also feeds parsers
     * (`RepoConsistencyReporter` reads `VERSION` / `pom.xml`, `coding.verify`'s trap check reads
     * source files), so a note prepended to the content would corrupt a value. Only the tool layer
     * that talks to a human/model may announce it (see `CodingToolExecutor`).
     */
    suspend fun readFileText(path: String, encoding: Charset = StandardCharsets.UTF_8): TextRead {
        val resolved = resolvePath(path) ?: return TextRead(errorResult(unresolvedPath(path)))
        if (!resolved.exists()) return TextRead(errorResult("File not found: $path"))
        if (resolved.isDirectory()) return TextRead(errorResult("Path is a directory: $path"))
        if (Files.size(resolved) > MAX_READ_SIZE_BYTES) {
            return TextRead(errorResult("File too large (${Files.size(resolved)} bytes, max $MAX_READ_SIZE_BYTES): $path"))
        }

        val ext = resolved.extension.lowercase()
        if (ext in BINARY_EXTENSIONS) {
            return TextRead("[Binary file: $path (${Files.size(resolved)} bytes, type: $ext)]")
        }

        return try {
            withContext(Dispatchers.IO) {
                val bytes = Files.readAllBytes(resolved)
                if (encoding != StandardCharsets.UTF_8) return@withContext TextRead(String(bytes, encoding))
                // Lenient decode: a strict decoder turns a GBK build log (or `cmd.exe` output) into
                // `Failed to read …: Input length = 1`, which reads like a broken tool rather than
                // "this file is not UTF-8" (run `4125acaa`, 2026-11-19: a Chinese `拒绝访问。` in
                // `.b4scratch/dump.err` was unreadable exactly when it mattered).
                val decoded = decodeText(bytes, detectTextEncoding(bytes))
                TextRead(decoded.text, decoded.recoded)
            }.let { TextRead(truncateForContext(it.text, path = path), it.recoded) }
        } catch (e: IOException) {
            TextRead(errorResult("Failed to read '$path': ${e.message}"))
        }
    }

    /**
     * Read a file with surrounding context lines (like head/tail).
     *
     * The returned text is folded to [DEFAULT_MAX_OUTPUT_CHARS] to protect the
     * agent's context budget; pass a larger [maxChars] when a full range is needed.
     */
    suspend fun readFileLines(
        path: String,
        startLine: Int = 1,
        endLine: Int = -1,
        maxChars: Int = DEFAULT_MAX_OUTPUT_CHARS,
    ): String = readFileLinesText(path, startLine, endLine, maxChars).text

    /** [readFileLines] with the lenient-decode flag, for the tool layer that may announce it. */
    suspend fun readFileLinesText(
        path: String,
        startLine: Int = 1,
        endLine: Int = -1,
        maxChars: Int = DEFAULT_MAX_OUTPUT_CHARS,
    ): TextRead {
        val resolved = resolvePath(path) ?: return TextRead(errorResult(unresolvedPath(path)))
        if (!resolved.exists()) return TextRead(errorResult("File not found: $path"))

        return try {
            withContext(Dispatchers.IO) {
                val bytes = Files.readAllBytes(resolved)
                val decoded = decodeText(bytes, detectTextEncoding(bytes))
                val text = decoded.text
                // An empty file has no lines at all, so the old `coerceIn(0, lines.size - 1)` threw
                // "Cannot coerce value to an empty range: maximum -1 is less than minimum 0" — the
                // tool then reported that internal message as the *reason* it could not read the
                // file, hiding "the file is empty" (run `4125acaa`, 2026-11-19: a zero-byte
                // `.b4scratch/posts.json`).
                val lines = text.split('\n').let { if (it.size == 1 && it[0].isEmpty()) emptyList() else it }
                    .let { if (it.isNotEmpty() && it.last().isEmpty()) it.dropLast(1) else it }
                    .map { it.removeSuffix("\r") }
                if (lines.isEmpty()) return@withContext TextRead("", decoded.recoded)
                val s = (startLine - 1).coerceIn(0, lines.size - 1)
                val e = if (endLine < 0) lines.size else endLine.coerceIn(s, lines.size)
                TextRead(lines.subList(s, e).joinToString("\n"), decoded.recoded)
            }.let { TextRead(truncateForContext(it.text, maxChars, path), it.recoded) }
        } catch (e: IOException) {
            TextRead(errorResult("Failed to read '$path': ${e.message}"))
        }
    }

    // ------------------------------------------------------------------
    // Writing
    // ------------------------------------------------------------------

    /**
     * Write content to a file. Creates parent directories if needed.
     * Takes a snapshot before writing for potential revert.
     *
     * The write is atomic (temp file in the same directory + move), so a crash
     * mid-write cannot leave a half-written source file behind — a partial
     * Kotlin file then poisons every later compile (plan P0.8).
     *
     * @param expectedChecksum optimistic concurrency (plan P2.3/P2.5): when
     *   given, the write only proceeds if the file's CURRENT content hashes to
     *   exactly this value (see [checksumOf]). A concurrent edit then fails
     *   loudly instead of being silently overwritten.
     */
    suspend fun writeFile(
        path: String,
        content: String,
        encoding: Charset = StandardCharsets.UTF_8,
        createSnapshot: Boolean = true,
        expectedChecksum: String? = null,
    ): String {
        mutationViolation()?.let { return errorResult(it) }
        val resolved = resolvePath(path, write = true) ?: return errorResult(unresolvedPath(path))
        if (resolved.isDirectory()) return errorResult("Cannot write to a directory: $path")
        protectionViolation(resolved)?.let { return errorResult(it) }
        mutationTargetViolation(resolved)?.let { return errorResult(it) }
        expectedChecksum?.let { expected ->
            concurrencyViolation(resolved, expected)?.let { return errorResult(it) }
        }

        return try {
            // Take snapshot before writing
            if (createSnapshot) {
                snapshotFile(resolved)
            }

            withContext(Dispatchers.IO) {
                writeAtomic(resolved, content, encoding)
            }
            changeCounter.incrementAndGet()
            recordMutation("write", resolved, true)
            "✓ Wrote ${content.length} chars to $path (${Files.size(resolved)} bytes)"
        } catch (e: IOException) {
            errorResult("Failed to write '$path': ${e.message}")
        }
    }

    /**
     * Append content to a file.
     *
     * Implemented as read + atomic rewrite rather than an `APPEND` open so the
     * append cannot interleave with a concurrent writer and cannot leave a
     * torn tail on crash.
     *
     * [expectedChecksum] is the same optimistic-concurrency guard as
     * [writeFile]: a file that changed since it was read refuses the append
     * instead of silently extending someone else's edit.
     */
    suspend fun appendFile(path: String, content: String, expectedChecksum: String? = null): String {
        mutationViolation()?.let { return errorResult(it) }
        val resolved = resolvePath(path, write = true) ?: return errorResult(unresolvedPath(path))
        if (resolved.isDirectory()) return errorResult("Cannot append to a directory: $path")
        protectionViolation(resolved)?.let { return errorResult(it) }
        mutationTargetViolation(resolved)?.let { return errorResult(it) }
        expectedChecksum?.let { expected ->
            concurrencyViolation(resolved, expected)?.let { return errorResult(it) }
        }

        return try {
            snapshotFile(resolved)
            withContext(Dispatchers.IO) {
                val existing = if (resolved.exists()) Files.readString(resolved) else ""
                writeAtomic(resolved, existing + content)
            }
            changeCounter.incrementAndGet()
            recordMutation("append", resolved, true)
            "✓ Appended ${content.length} chars to $path"
        } catch (e: IOException) {
            errorResult("Failed to append to '$path': ${e.message}")
        }
    }

    /**
     * Replace all occurrences of a string in a file.
     */
    suspend fun replaceInFile(
        path: String,
        oldStr: String,
        newStr: String,
        count: Int = -1, // -1 = replace all
    ): String {
        mutationViolation()?.let { return errorResult(it) }
        if (oldStr.isEmpty()) return errorResult("Cannot replace empty string")
        val resolved = resolvePath(path, write = true) ?: return errorResult(unresolvedPath(path))
        if (!resolved.exists()) return errorResult("File not found: $path")
        protectionViolation(resolved)?.let { return errorResult(it) }
        mutationTargetViolation(resolved)?.let { return errorResult(it) }

        return try {
            val original = withContext(Dispatchers.IO) { Files.readString(resolved) }
            if (!original.contains(oldStr)) {
                return "⚠️ '$oldStr' not found in $path — no changes made"
            }

            snapshotFile(resolved)

            val replaced = if (count < 0) {
                original.replace(oldStr, newStr)
            } else {
                var remaining = original
                var c = 0
                var idx = remaining.indexOf(oldStr)
                while (idx >= 0 && c < count) {
                    remaining = remaining.substring(0, idx) + newStr + remaining.substring(idx + oldStr.length)
                    c++
                    idx = remaining.indexOf(oldStr, idx + newStr.length)
                }
                remaining
            }

            withContext(Dispatchers.IO) {
                writeAtomic(resolved, replaced)
            }
            changeCounter.incrementAndGet()
            recordMutation("edit", resolved, true)

            val occurrences = if (count < 0) "all" else "up to $count"
            "✓ Replaced $occurrences occurrence(s) of '$oldStr' → '$newStr' in $path"
        } catch (e: IOException) {
            errorResult("Failed to replace in '$path': ${e.message}")
        }
    }

    /**
     * Replace all matches of a regular expression in a file.
     *
     * @param regex   Java regex pattern; the whole match is replaced by [replacement].
     *                Use `$1`/`${name}` groups with [replacement] as in [String.replace].
     * @param count   max number of matches to replace; -1 = replace all
     */
    suspend fun replaceRegexInFile(
        path: String,
        regex: String,
        replacement: String,
        count: Int = -1,
    ): String {
        mutationViolation()?.let { return errorResult(it) }
        if (regex.isEmpty()) return errorResult("Cannot replace empty regex")
        val resolved = resolvePath(path, write = true) ?: return errorResult(unresolvedPath(path))
        if (!resolved.exists()) return errorResult("File not found: $path")
        protectionViolation(resolved)?.let { return errorResult(it) }
        mutationTargetViolation(resolved)?.let { return errorResult(it) }

        return try {
            val pattern = Regex(regex)
            val original = withContext(Dispatchers.IO) { Files.readString(resolved) }
            val matches = pattern.findAll(original).toList()
            if (matches.isEmpty()) {
                return "⚠️ Regex '$regex' not found in $path — no changes made"
            }

            snapshotFile(resolved)

            val replaced = if (count < 0) {
                original.replace(pattern, replacement)
            } else {
                val sb = StringBuilder()
                var last = 0
                var c = 0
                for (m in matches) {
                    if (c >= count) break
                    sb.append(original, last, m.range.first)
                    sb.append(expandReplacement(m, replacement))
                    last = m.range.last + 1
                    c++
                }
                sb.append(original, last, original.length)
                sb.toString()
            }

            withContext(Dispatchers.IO) {
                writeAtomic(resolved, replaced)
            }
            changeCounter.incrementAndGet()
            recordMutation("replace", resolved, true)

            val occurrences = if (count < 0) "${matches.size}" else "up to $count"
            "✓ Replaced $occurrences regex match(es) of '$regex' → '$replacement' in $path"
        } catch (e: IllegalArgumentException) {
            errorResult("Invalid regex '$regex': ${e.message}")
        } catch (e: IOException) {
            errorResult("Failed to replace in '$path': ${e.message}")
        }
    }

    /**
     * Replace a line range [startLine]..[endLine] (1-based, inclusive) with [content].
     * Uses the snapshot BEFORE the edit as its diff baseline is captured on first write.
     */
    suspend fun editLinesInFile(
        path: String,
        startLine: Int,
        endLine: Int,
        content: String,
    ): String {
        mutationViolation()?.let { return errorResult(it) }
        if (startLine < 1 || endLine < startLine) {
            return errorResult("Invalid line range: start=$startLine end=$endLine (1-based, start <= end)")
        }
        val resolved = resolvePath(path, write = true) ?: return errorResult(unresolvedPath(path))
        if (!resolved.exists()) return errorResult("File not found: $path")
        protectionViolation(resolved)?.let { return errorResult(it) }
        mutationTargetViolation(resolved)?.let { return errorResult(it) }

        return try {
            val original = withContext(Dispatchers.IO) { Files.readString(resolved) }
            val lines = lineList(original)
            if (startLine > lines.size) {
                return errorResult("startLine $startLine beyond file end (${lines.size} lines): $path")
            }

            snapshotFile(resolved)

            val newLines = lines.toMutableList()
            val end = endLine.coerceAtMost(lines.size)
            newLines.subList(startLine - 1, end).clear()
            newLines.addAll(startLine - 1, content.lines())

            withContext(Dispatchers.IO) {
                writeAtomic(resolved, joinLines(newLines, original))
            }
            changeCounter.incrementAndGet()
            recordMutation("replaceLines", resolved, true)

            "✓ Replaced lines $startLine..$endLine in $path with ${content.lines().size} line(s)"
        } catch (e: IOException) {
            errorResult("Failed to edit '$path': ${e.message}")
        }
    }

    /**
     * Insert [content] after the line containing [anchor] (substring match on first hit).
     */
    suspend fun insertAfterInFile(path: String, anchor: String, content: String): String {
        mutationViolation()?.let { return errorResult(it) }
        if (anchor.isEmpty()) return errorResult("Anchor must not be empty")
        val resolved = resolvePath(path, write = true) ?: return errorResult(unresolvedPath(path))
        if (!resolved.exists()) return errorResult("File not found: $path")
        protectionViolation(resolved)?.let { return errorResult(it) }
        mutationTargetViolation(resolved)?.let { return errorResult(it) }

        return try {
            val original = withContext(Dispatchers.IO) { Files.readString(resolved) }
            val lines = lineList(original)
            val idx = lines.indexOfFirst { it.contains(anchor) }
            if (idx < 0) {
                return "⚠️ Anchor '$anchor' not found in $path — no changes made"
            }

            snapshotFile(resolved)

            val newLines = lines.toMutableList()
            newLines.addAll(idx + 1, content.lines())

            withContext(Dispatchers.IO) {
                writeAtomic(resolved, joinLines(newLines, original))
            }
            changeCounter.incrementAndGet()
            recordMutation("insert", resolved, true)

            "✓ Inserted after line ${idx + 1} (anchor '$anchor') in $path"
        } catch (e: IOException) {
            errorResult("Failed to insert in '$path': ${e.message}")
        }
    }

    /**
     * Restore a file to its snapshot (the state before the first tracked write).
     *
     * The snapshot is looked up in memory first and then on disk
     * (`.browser4/coding-snapshots/`), so a revert still works after a backend
     * restart (plan P2.3). Fails if no snapshot exists — use [changeSummary] to
     * see tracked files.
     */
    suspend fun revert(path: String): String {
        mutationViolation()?.let { return errorResult(it) }
        val resolved = resolvePath(path, write = true) ?: return errorResult(unresolvedPath(path))
        mutationTargetViolation(resolved)?.let { return errorResult(it) }
        val snapshot = snapshots[resolved] ?: loadPersistedSnapshot(resolved)
            ?: return errorResult("No snapshot available for revert: $path")
        snapshots.putIfAbsent(resolved, snapshot)

        return try {
            withContext(Dispatchers.IO) {
                if (snapshot.existed && snapshot.content != null) {
                    writeAtomic(resolved, snapshot.content)
                } else if (snapshot.existed) {
                    // Snapshot existed but content was null (binary or unreadable) — leave untouched
                    return@withContext
                } else {
                    // A file that did not exist before this task must be gone again: a delete is a
                    // write like any other, so it goes through the boundary when there is one.
                    val ops = mutationOps()
                    if (ops != null) ops.delete(resolved, recursive = false) else Files.deleteIfExists(resolved)
                }
            }
            changeCounter.incrementAndGet()
            recordMutation("revert", resolved, true)
            "✓ Reverted $path to snapshot"
        } catch (e: IOException) {
            errorResult("Failed to revert '$path': ${e.message}")
        }
    }

    // ------------------------------------------------------------------
    // File / Directory operations
    // ------------------------------------------------------------------

    /**
     * Check if a path exists.
     */
    fun exists(path: String): Boolean {
        return resolvePath(path)?.exists() == true
    }

    /**
     * Get file or directory information.
     */
    fun fileInfo(path: String): String {
        val resolved = resolvePath(path) ?: return errorResult(unresolvedPath(path))
        if (!resolved.exists()) return errorResult("Not found: $path")

        return try {
            val attrs = Files.readAttributes(resolved, BasicFileAttributes::class.java)
            buildString {
                appendLine("Path: $path → ${resolved.toAbsolutePath()}")
                appendLine("Type: ${if (attrs.isDirectory) "directory" else "file"}")
                appendLine("Size: ${attrs.size()} bytes")
                appendLine("Created: ${attrs.creationTime()}")
                appendLine("Modified: ${attrs.lastModifiedTime()}")
                if (!attrs.isDirectory) {
                    try {
                        val lines = Files.readAllLines(resolved).size
                        appendLine("Lines: $lines")
                    } catch (_: Exception) {}
                }
            }.trimEnd()
        } catch (e: IOException) {
            errorResult("Failed to stat '$path': ${e.message}")
        }
    }

    /**
     * Delete a file or empty directory.
     *
     * Hard protections (always active, independent of [allowDestructive]):
     * - the workspace root itself can never be deleted
     * - version-control directories (.git/.svn/.hg) can never be deleted recursively
     */
    suspend fun delete(path: String, recursive: Boolean = false): String {
        mutationViolation()?.let { return errorResult(it) }
        if (!allowDestructive) return errorResult("Destructive operations disabled")
        // The link guard runs on the lexical path first: `resolvePath` judges the *target*, so a
        // junction pointing outside the workspace is refused as PATH_DENIED and the caller never
        // learns that the entry it tried to delete is a link (observed by
        // `CodingAgentFileSystemLinkGuardTest.refusesToDeleteJunction`).
        val lexical = lexicalPath(path)
        if (lexical.startsWith(canonicalRoot)) {
            linkDeleteRefusal(path, lexical)?.let { return errorResult(it) }
        }
        val resolved = resolvePath(path, write = true) ?: return errorResult(unresolvedPath(path))
        if (!resolved.exists()) return errorResult("Not found: $path")

        // Governance protection: never delete repo-critical files.
        protectionViolation(resolved)?.let { return errorResult(it) }
        mutationTargetViolation(resolved)?.let { return errorResult(it) }

        // Hard protection: never delete the workspace root itself.
        if (resolved == canonicalRoot) {
            return errorResult("Refusing to delete the workspace root: $path")
        }
        // Hard protection: never delete VCS metadata directories.
        if (resolved.fileName.toString() in VCS_DIRS) {
            return errorResult("Refusing to delete version-control directory: $path")
        }
        // Hard protection: never delete a link or a junction. Deleting the LINK
        // is at best confusing (the workspace loses a module) and at worst
        // destructive on platforms/APIs that follow the reparse point into the
        // target tree. Observed in practice: an agent deleted the
        // `browser4-coding` junction inside its workspace while trying to "fix"
        // a Maven reactor problem.
        resolveLinkTarget(resolved)?.let { return errorResult(linkRefusal(path, it)) }

        // A recursive delete must not walk through a link either: one junction
        // inside a directory turns "delete this folder" into "wipe a checkout".
        if (recursive && resolved.isDirectory()) {
            val linkedChild = firstLinkedChild(resolved)
            if (linkedChild != null) {
                return errorResult(
                    "Refusing recursive delete of '$path' — it contains a link or junction: " +
                        resolved.relativize(linkedChild)
                )
            }
        }
        // Also refuse deleting a VCS dir when the target is one of its parents and
        // recursive would swallow it — e.g. deleting a directory that *is* a .git
        // parent is allowed, but the walk below never enters VCS dirs.
        if (recursive && resolved.isDirectory() && hasVcsChild(resolved)) {
            return errorResult("Refusing recursive delete of '$path' — it contains a version-control directory")
        }

        if (resolved.isDirectory() && !recursive) {
            return errorResult("Use recursive=true to delete directory: $path")
        }

        return try {
            snapshotFile(resolved)
            withContext(Dispatchers.IO) {
                // Through the boundary when there is one: a delete is a write the OS must judge, and
                // the string layer above is a fast-fail check in front of it, not a substitute.
                val ops = mutationOps()
                if (ops != null) {
                    ops.delete(resolved, resolved.isDirectory() && recursive)
                } else if (resolved.isDirectory() && recursive) {
                    resolved.toFile().deleteRecursively()
                } else {
                    Files.delete(resolved)
                }
            }
            changeCounter.incrementAndGet()
            recordMutation("delete", resolved, true)
            "✓ Deleted: $path"
        } catch (e: IOException) {
            errorResult("Failed to delete '$path': ${e.message}")
        }
    }

    /** Version-control metadata directory names that recursive deletes must not touch. */
    private fun hasVcsChild(dir: Path): Boolean =
        VCS_DIRS.any { vcs -> Files.isDirectory(dir.resolve(vcs)) }

    /**
     * [path] as it was written, with no link followed.
     *
     * Relative paths resolve against the workspace, exactly like [resolvePath], but the result keeps
     * a junction as the junction instead of turning into its target — which is what the delete guard
     * has to look at.
     */
    private fun lexicalPath(path: String): Path {
        val p = Path.of(path)
        return if (p.isAbsolute) p.normalize() else canonicalRoot.resolve(path).normalize()
    }

    /** The message a delete returns when the entry itself is a link to [target]. */
    private fun linkRefusal(path: String, target: Path): String =
        "Refusing to delete a link or junction: $path (it points at $target). " +
            "Delete the target explicitly if that is really intended."

    /** [linkRefusal] when [candidate] is a link/junction, `null` otherwise. */
    private fun linkDeleteRefusal(path: String, candidate: Path): String? =
        resolveLinkTarget(candidate)?.let { linkRefusal(path, it) }

    /**
     * The link/junction target behind [path], or null when [path] is a plain
     * file/directory.
     *
     * A junction (Windows reparse point) is not a symbolic link to NIO, so
     * `isSymbolicLink` misses it; comparing the real path with the absolute
     * path catches both kinds without platform-specific APIs.
     */
    private fun resolveLinkTarget(path: Path): Path? = runCatching {
        val absolute = path.toAbsolutePath().normalize()
        val real = path.toRealPath()
        if (samePath(real, absolute)) null else real
    }.getOrNull()

    private fun samePath(a: Path, b: Path): Boolean =
        if (IS_WINDOWS) a.toString().equals(b.toString(), ignoreCase = true) else a == b

    /** The first direct child of [dir] that is a link/junction, or null. */
    private fun firstLinkedChild(dir: Path): Path? = runCatching {
        Files.list(dir).use { stream ->
            stream.filter { resolveLinkTarget(it) != null }.findFirst().orElse(null)
        }
    }.getOrNull()

    /**
     * Create a directory (and parents if needed).
     */
    suspend fun mkdir(path: String): String {
        mutationViolation()?.let { return errorResult(it) }
        val resolved = resolvePath(path, write = true) ?: return errorResult(unresolvedPath(path))
        // A directory under a protected subtree is a write like any other — without this the tools
        // could shape (and later reason about) the agent's own bookkeeping tree.
        protectionViolation(resolved)?.let { return errorResult(it) }
        mutationTargetViolation(resolved)?.let { return errorResult(it) }

        return try {
            withContext(Dispatchers.IO) {
                val ops = mutationOps()
                if (ops != null) ops.mkdirs(resolved) else Files.createDirectories(resolved)
            }
            "✓ Created directory: $path"
        } catch (e: IOException) {
            errorResult("Failed to create directory '$path': ${e.message}")
        }
    }

    /**
     * Copy a file or directory.
     */
    suspend fun copy(source: String, dest: String): String {
        mutationViolation()?.let { return errorResult(it) }
        if (!allowDestructive) return errorResult("Destructive operations disabled")
        val src = resolvePath(source) ?: return errorResult("Source not resolved: $source")
        val dst = resolvePath(dest, write = true) ?: return errorResult("Dest not resolved: $dest")
        if (!src.exists()) return errorResult("Source not found: $source")
        // A copy into a governance file is a replace in disguise.
        protectionViolation(dst)?.let { return errorResult(it) }
        mutationTargetViolation(dst)?.let { return errorResult(it) }

        return try {
            withContext(Dispatchers.IO) {
                val ops = mutationOps()
                if (ops != null) {
                    ops.copy(src, dst, src.isDirectory())
                } else if (src.isDirectory()) {
                    src.toFile().copyRecursively(dst.toFile(), overwrite = true)
                } else {
                    Files.createDirectories(dst.parent)
                    Files.copy(src, dst, StandardCopyOption.REPLACE_EXISTING)
                }
            }
            changeCounter.incrementAndGet()
            recordMutation("copy", dst, true)
            "✓ Copied $source → $dest"
        } catch (e: IOException) {
            errorResult("Failed to copy '$source' → '$dest': ${e.message}")
        }
    }

    /**
     * Move/rename a file or directory.
     */
    suspend fun move(source: String, dest: String): String {
        mutationViolation()?.let { return errorResult(it) }
        if (!allowDestructive) return errorResult("Destructive operations disabled")
        val src = resolvePath(source) ?: return errorResult("Source not resolved: $source")
        val dst = resolvePath(dest, write = true) ?: return errorResult("Dest not resolved: $dest")
        if (!src.exists()) return errorResult("Source not found: $source")
        // A move deletes the source and replaces the destination — both ends
        // must respect governance protection.
        protectionViolation(src)?.let { return errorResult(it) }
        protectionViolation(dst)?.let { return errorResult(it) }
        mutationTargetViolation(src)?.let { return errorResult(it) }
        mutationTargetViolation(dst)?.let { return errorResult(it) }

        return try {
            snapshotFile(src)
            withContext(Dispatchers.IO) {
                val ops = mutationOps()
                if (ops != null) {
                    ops.move(src, dst)
                } else {
                    Files.createDirectories(dst.parent)
                    Files.move(src, dst, StandardCopyOption.REPLACE_EXISTING)
                }
            }
            changeCounter.incrementAndGet()
            recordMutation("move", dst, true)
            "✓ Moved $source → $dest"
        } catch (e: IOException) {
            errorResult("Failed to move '$source' → '$dest': ${e.message}")
        }
    }

    // ------------------------------------------------------------------
    // Listing and search
    // ------------------------------------------------------------------

    /**
     * List files in a directory (relative to workspace root).
     *
     * The listing is **bounded by default**: a task workspace can hold hundreds of
     * files (a live run left 125 helper scripts behind), and dumping all of them into
     * the model's context was pure noise — the model then re-read paths it had
     * already seen. The first [limit] entries are printed, followed by the total and
     * an extension summary, so a truncated listing still answers "what is here".
     *
     * @param path directory to list, relative to the workspace root
     * @param maxDepth recursion depth (capped at [MAX_LIST_DIR_DEPTH])
     * @param limit maximum entries to print; `0` prints everything
     * @param summary print the total + extension breakdown (default true)
     */
    suspend fun listDir(
        path: String = ".",
        maxDepth: Int = 1,
        limit: Int = DEFAULT_LIST_LIMIT,
        summary: Boolean = true,
    ): String {
        val resolved = resolvePath(path) ?: return errorResult(unresolvedPath(path))
        if (!resolved.exists()) return errorResult("Not found: $path")
        if (!resolved.isDirectory()) return errorResult("Not a directory: $path")

        return try {
            // Honor the requested depth up to a generous bound; if the caller asked for more,
            // tell them in the output rather than silently walking only 5 levels.
            val effectiveDepth = maxDepth.coerceAtLeast(1).coerceAtMost(MAX_LIST_DIR_DEPTH)
            val depthCapped = maxDepth > MAX_LIST_DIR_DEPTH
            val entries: List<Path> = withContext(Dispatchers.IO) {
                Files.walk(resolved, effectiveDepth)
                    .filter { it != resolved }
                    .sorted()
                    .toList()
            }

            if (entries.isEmpty()) return "Directory is empty: $path"
            val shown = if (limit <= 0) entries else entries.take(limit)

            buildString {
                val capNote = if (depthCapped) " (depth capped at $MAX_LIST_DIR_DEPTH)" else ""
                appendLine("Contents of $path (${entries.size} entries)$capNote:")
                for (entry in shown) {
                    val relPath = resolved.relativize(entry)
                    val prefix = if (entry.isDirectory()) "📁" else "📄"
                    val size = try {
                        if (!entry.isDirectory()) " (${Files.size(entry)} bytes)" else ""
                    } catch (_: Exception) { "" }
                    appendLine("  $prefix $relPath$size")
                }
                val hidden = entries.size - shown.size
                if (hidden > 0) {
                    appendLine("  … $hidden more entries (raise limit=, narrow path=, or use glob/grep)")
                }
                if (summary) {
                    appendLine(extensionSummary(path, entries))
                    // S11: a multi-item task is expected to record what it collected
                    // in `.b4scratch/progress.txt` while it works. The prompt says so,
                    // but the listing is where the absence is visible — a run that
                    // wrote 58 scripts and no progress file lost its ids and re-crawled
                    // the same pages four times (2026-10-28).
                    progressFileHint(resolved)?.let { appendLine(it) }
                }
            }.trimEnd()
        } catch (e: IOException) {
            errorResult("Failed to list '$path': ${e.message}")
        }
    }

    /** Total + extension breakdown, e.g. `Summary: 65 files, 4 dirs · .kt 40, .md 22, .json 3`. */
    private fun extensionSummary(path: String, entries: List<Path>): String {
        val files = entries.filter { !it.isDirectory() }
        val dirs = entries.size - files.size
        val byExtension = files
            .map { it.fileName?.toString()?.substringAfterLast('.', missingDelimiterValue = "") ?: "" }
            .map { extension -> if (extension.length in 1..8) ".$extension" else "(none)" }
            .groupingBy { it }
            .eachCount()
            .entries
            .sortedWith(compareByDescending<Map.Entry<String, Int>> { it.value }.thenBy { it.key })
            .take(8)
            .joinToString(", ") { "${it.key} ${it.value}" }
        val suffix = byExtension.takeIf { it.isNotBlank() }?.let { " · $it" } ?: ""
        return "Summary: ${files.size} file(s), $dirs dir(s)$suffix"
    }

    /**
     * `progress.txt` reminder for a workspace root listing, or null.
     *
     * Only when the task already created `.b4scratch/` (so it is working there) and the
     * file is missing: the hint belongs to exactly the state it corrects.
     */
    private fun progressFileHint(resolved: Path): String? {
        val scratch = resolved.resolve(SCRATCH_DIR)
        if (!Files.isDirectory(scratch)) return null
        if (Files.isRegularFile(scratch.resolve("progress.txt"))) return null
        return "Hint: no $SCRATCH_DIR/progress.txt — for multi-item tasks keep the ids/rows " +
            "collected so far there (append as you go); a round can be cut off before the " +
            "data reaches your report."
    }

    /**
     * Workspace-relative paths matching a glob [pattern] (e.g. a recursive glob for Foo.kt),
     * sorted, at most [maxResults].
     *
     * Used to resolve a bare filename mentioned in a dev task to the module that
     * owns it — the planner cannot guess a directory from `PulsarWebDriver.kt`
     * (eval K1), and walking the tree is the caller's job (I/O stays here).
     */
    suspend fun findFiles(pattern: String, maxResults: Int = 50): List<String> {
        val (baseDir, globPart) = splitGlobPattern(pattern)
        if (!baseDir.exists()) return emptyList()
        val matches = try {
            withContext(Dispatchers.IO) { walkGlob(baseDir, globPart, maxResults) }
        } catch (_: IOException) {
            return emptyList()
        }
        return matches.sortedBy { it.toString() }
            .map { canonicalRoot.relativize(it).toString().replace('\\', '/') }
            .take(maxResults)
    }

    /** Split a glob pattern into the non-wildcard base directory and the glob part. */
    private fun splitGlobPattern(pattern: String): Pair<Path, String> {
        if (!pattern.contains("**") && !pattern.contains("*")) return canonicalRoot to pattern
        // Find the FIRST wildcard segment: everything before it is the base directory.
        // Split on '/' and '\\' manually — Path.of() rejects wildcard characters on Windows.
        val allParts = pattern.replace('\\', '/').split('/').filter { it.isNotEmpty() }
        val firstWildcard = allParts.indexOfFirst { it.contains("*") || it.contains("?") }
        val baseDir = if (firstWildcard > 0) {
            canonicalRoot.resolve(allParts.take(firstWildcard).joinToString("/"))
        } else {
            canonicalRoot
        }
        val globPart = if (firstWildcard >= 0) {
            allParts.drop(firstWildcard).joinToString("/")
        } else {
            allParts.joinToString("/")
        }
        return baseDir to globPart
    }

    private fun walkGlob(baseDir: Path, globPart: String, maxResults: Int): List<Path> {
        val pathMatcher = FileSystems.getDefault().getPathMatcher("glob:$globPart")
        // JDK glob semantics: "**/*" requires at least one directory level, so it silently
        // misses files directly under the base dir. Add a second matcher with the leading
        // "**/" stripped ("**" matches zero or more directories) to catch root-level files.
        val rootLevelMatcher = if (globPart.startsWith("**/")) {
            FileSystems.getDefault().getPathMatcher("glob:${globPart.removePrefix("**/")}")
        } else {
            null
        }
        val results = mutableListOf<Path>()

        Files.walkFileTree(baseDir, object : SimpleFileVisitor<Path>() {
            override fun preVisitDirectory(dir: Path, attrs: BasicFileAttributes): FileVisitResult {
                if (dir != baseDir && isExcludedSearchDir(dir)) {
                    return FileVisitResult.SKIP_SUBTREE
                }
                return FileVisitResult.CONTINUE
            }

            override fun visitFile(file: Path, attrs: BasicFileAttributes): FileVisitResult {
                val rel = baseDir.relativize(file)
                if (pathMatcher.matches(rel) ||
                    (rootLevelMatcher != null && rootLevelMatcher.matches(rel)) ||
                    pathMatcher.matches(file.fileName)
                ) {
                    results.add(file)
                    if (results.size >= maxResults) return FileVisitResult.TERMINATE
                }
                return FileVisitResult.CONTINUE
            }

            override fun visitFileFailed(file: Path, exc: IOException): FileVisitResult {
                return FileVisitResult.SKIP_SUBTREE
            }
        })
        return results
    }

    /**
     * Search for files matching a glob pattern.
     * Supports ** for recursive matching.
     */
    suspend fun glob(pattern: String, maxResults: Int = MAX_GLOB_RESULTS): String {
        val (baseDir, globPart) = splitGlobPattern(pattern)
        if (!baseDir.exists()) return "Base directory not found: $baseDir"

        return try {
            val results = withContext(Dispatchers.IO) { walkGlob(baseDir, globPart, maxResults) }

            if (results.isEmpty()) {
                "No files matching '$pattern'"
            } else {
                buildString {
                    val truncated = results.size >= maxResults
                    appendLine("Found ${results.size}${if (truncated) "+" else ""} file(s) matching '$pattern':")
                    for (file in results.sortedBy { it.toString() }.take(200)) {
                        val rel = canonicalRoot.relativize(file)
                        val size = try { Files.size(file) } catch (_: Exception) { 0L }
                        appendLine("  $rel (${formatSize(size)})")
                    }
                    if (truncated) appendLine("  ... (results truncated at $maxResults)")
                }.trimEnd()
            }
        } catch (e: IOException) {
            errorResult("Glob failed for '$pattern': ${e.message}")
        }
    }

    /**
     * Search file contents for a regex pattern (like grep -r).
     *
     * The cost of a scan is dominated by the number of files it **opens**, not by their
     * byte count: on a cold Windows tree an open costs 3-24 ms (antivirus first touch)
     * against ~0.15 ms warm, so an unconditional full-tree scan of a large workspace runs
     * for minutes. The call is therefore bounded four ways:
     *
     * - it stops once [maxResults] matches are collected;
     * - it opens files from a small fixed pool — the walk itself stays sequential and is
     *   cheap (~30 ms per 25,000 files), the per-file open is what parallelism amortises;
     * - it honours [budgetMillis] and returns the matches found so far with an explicit
     *   `partial:` footer. `coding_grep` sits behind a 30 s HTTP budget, so an unbounded
     *   scan is reported to the model as a timeout and then repeated — a labelled partial
     *   answer is strictly better than blocking for minutes;
     * - for a plain literal [pattern] it searches the raw bytes first, so a file that cannot
     *   match is never decoded; a file that is not valid UTF-8 is decoded with replacement
     *   instead of being dropped (a GBK/UTF-16 source file must not read as "no such text"),
     *   and UTF-16 BOMs are honoured.
     *
     * [filePattern] is matched against the file name (`*.kt`), or against the path relative to
     * `path` when it contains a separator (`src/**/*.kt`).
     *
     * Matches are sorted by path then line, so the same tree renders the same text. When
     * the match cap or the budget cuts the scan short, the result says so explicitly: an
     * empty result from a partial scan must never read as "the workspace has no such text".
     *
     * @param maxResults match cap, clamped to 1..[MAX_GREP_RESULTS].
     * @param budgetMillis wall-clock budget; values <= 0 disable the budget, otherwise
     *   clamped to 1..[MAX_GREP_BUDGET_MS]. Defaults to [DEFAULT_GREP_BUDGET_MS].
     */
    suspend fun grep(
        pattern: String,
        path: String = ".",
        filePattern: String = "*",
        ignoreCase: Boolean = false,
        maxResults: Int = DEFAULT_GREP_LIMIT,
        budgetMillis: Long = DEFAULT_GREP_BUDGET_MS,
    ): String {
        val resolved = resolvePath(path) ?: return errorResult(unresolvedPath(path))
        if (!resolved.exists()) return errorResult("Not found: $path")

        val regex = try {
            if (ignoreCase) Regex(pattern, RegexOption.IGNORE_CASE) else Regex(pattern)
        } catch (e: Exception) {
            return errorResult("Invalid regex pattern: $pattern — ${e.message}")
        }
        val pathMatcher = try {
            FileSystems.getDefault().getPathMatcher("glob:$filePattern")
        } catch (e: Exception) {
            return errorResult("Invalid filePattern '$filePattern' — ${e.message}")
        }

        val limit = maxResults.coerceIn(1, MAX_GREP_RESULTS)
        val budget = if (budgetMillis <= 0) 0L else budgetMillis.coerceIn(1L, MAX_GREP_BUDGET_MS)
        // A pattern without regex metacharacters can be byte-searched before decoding.
        val literal = if (ignoreCase) null else literalBytesOrNull(pattern)
        // `filePattern` names a path only when it carries a separator; otherwise it is a
        // name glob and must keep matching plain file names (`*.kt` in any subdirectory).
        val matchRelativePath = filePattern.contains('/') || filePattern.contains('\\')
        val callContext = currentCoroutineContext()

        val scan = try {
            withContext(Dispatchers.IO) {
                scanForMatches(
                    resolved, pathMatcher, matchRelativePath, pattern, ignoreCase,
                    regex, literal, limit, budget, callContext,
                )
            }
        } catch (e: IOException) {
            return errorResult("Grep failed: ${e.message}")
        }

        return renderGrep(scan, pattern, path, limit, budget)
    }

    /** One reported match: path relative to the search root, 1-based line, trimmed text. */
    private data class GrepMatch(val rel: String, val line: Int, val text: String)

    /** Outcome of one bounded scan: the matches plus why the scan stopped. */
    private class GrepScan(
        val matches: List<GrepMatch>,
        val candidates: Int,
        val scanned: Int,
        /** Files that were not valid UTF-8 and were matched after byte replacement. */
        val recoded: Int,
        /** Candidate files whose bytes could not be read at all. */
        val unreadable: Int,
        val elapsedMillis: Long,
        val budgetExhausted: Boolean,
        val limitReached: Boolean,
        /** Which engine produced the candidate list: [ENGINE_SCAN] or [ENGINE_RIPGREP]. */
        val engine: String = ENGINE_SCAN,
    )

    /**
     * Walk [root] (or let ripgrep list the candidate files), then match them from a bounded pool.
     *
     * The walk only collects paths (attributes are already in hand from `walkFileTree`),
     * so it costs ~30 ms per 25,000 files; the expensive part is opening each file, which
     * is what the pool amortises. When ripgrep is available it does the "which files can
     * match" pass instead ([RipgrepSupport]); the result rendering is unchanged either way.
     */
    private fun scanForMatches(
        root: Path,
        pathMatcher: PathMatcher,
        matchRelativePath: Boolean,
        pattern: String,
        ignoreCase: Boolean,
        regex: Regex,
        literal: ByteArray?,
        limit: Int,
        budgetMillis: Long,
        callContext: CoroutineContext,
    ): GrepScan {
        val startedAt = System.nanoTime()
        val deadline = if (budgetMillis <= 0) Long.MAX_VALUE else startedAt + budgetMillis * 1_000_000L
        var engine = ENGINE_SCAN

        // 1) Cheap probe first: for the usual workspace the built-in walk answers in tens of
        //    milliseconds, faster than starting a process (measured: 110 ms vs 128 ms on a
        //    3,950-file / 77 MB checkout). So ripgrep is only consulted when the tree is too
        //    large to walk inside the probe window.
        val probeDeadline = minOf(deadline, startedAt + grepProbeMillis * 1_000_000L)
        val probe = collectGrepCandidates(root, pathMatcher, matchRelativePath, probeDeadline, callContext)
        var candidates = probe.files
        var walkExpired = probe.expired

        // 2) Too large for the probe: let ripgrep list the candidate files in one pass instead
        //    of opening every file from the JVM. Without ripgrep the walk resumes with the
        //    caller's full budget.
        if (walkExpired) {
            val remainingBudget =
                if (deadline == Long.MAX_VALUE) 0L else ((deadline - System.nanoTime()) / 1_000_000L).coerceAtLeast(0L)
            val narrowing = if (budgetMillis > 0 && remainingBudget <= 0) {
                null
            } else {
                callContext.ensureActive()
                RipgrepSupport.narrow(root, pattern, ignoreCase, searchExcludedDirs, remainingBudget)
            }
            if (narrowing != null) {
                engine = ENGINE_RIPGREP
                walkExpired = narrowing.timedOut
                val narrowed = ArrayList<Path>(minOf(narrowing.files.size, 512))
                for (file in narrowing.files) {
                    val size = try {
                        Files.size(file)
                    } catch (_: IOException) {
                        continue
                    }
                    grepCandidateOrNull(file, size, root, pathMatcher, matchRelativePath)?.let { narrowed.add(it) }
                }
                candidates = narrowed
            } else {
                val resumed = collectGrepCandidates(root, pathMatcher, matchRelativePath, deadline, callContext)
                candidates = resumed.files
                walkExpired = resumed.expired
            }
        }

        val scanned = AtomicInteger(0)
        val recoded = AtomicInteger(0)
        val unreadable = AtomicInteger(0)
        val found = AtomicInteger(0)
        // A candidate list that was cut short (walk or ripgrep hit the budget) must still be
        // matched: reporting "0 comments scanned" would waste the work already done. The
        // matcher therefore gets a small grace window past the deadline.
        val matchDeadline = if (walkExpired) System.nanoTime() + MATCH_GRACE_MS * 1_000_000L else deadline
        val expired = AtomicBoolean(false)
        val capped = AtomicBoolean(false)
        val collected = ArrayList<GrepMatch>(minOf(limit, 256))

        val threads = grepThreadCount(candidates.size)
        if (candidates.isNotEmpty()) {
            if (threads <= 1) {
                collected += scanRange(
                    candidates, root, 0, candidates.size, regex, literal, limit,
                    matchDeadline, callContext, scanned, recoded, unreadable, found, expired, capped,
                )
            } else {
                val pool = Executors.newFixedThreadPool(threads) { runnable ->
                    Thread(runnable, "b4-grep-${grepPoolSeq.incrementAndGet()}").apply { isDaemon = true }
                }
                try {
                    val futures = (0 until threads).map { index ->
                        val from = candidates.size * index / threads
                        val to = candidates.size * (index + 1) / threads
                        pool.submit(Callable {
                            scanRange(
                                candidates, root, from, to, regex, literal, limit,
                                matchDeadline, callContext, scanned, recoded, unreadable, found, expired, capped,
                            )
                        })
                    }
                    for (future in futures) {
                        collected += try {
                            future.get()
                        } catch (e: ExecutionException) {
                            throw e.cause ?: e
                        }
                    }
                } finally {
                    pool.shutdownNow()
                }
            }
        }

        val ordered = collected
            .sortedWith(compareBy({ it.rel }, { it.line }))
            .take(limit)
        return GrepScan(
            matches = ordered,
            candidates = candidates.size,
            scanned = scanned.get(),
            recoded = recoded.get(),
            unreadable = unreadable.get(),
            elapsedMillis = (System.nanoTime() - startedAt) / 1_000_000L,
            budgetExhausted = expired.get() || walkExpired,
            limitReached = capped.get() || ordered.size >= limit,
            engine = engine,
        )
    }

    /** Candidate files of one tree walk, and whether the walk ran out of time. */
    private class GrepCandidates(val files: ArrayList<Path>, val expired: Boolean)

    /**
     * Walk [root] and collect the files [grep] would open, honouring [deadline].
     *
     * Attributes come from the walk itself, so this costs no extra `stat`; a deadline hit is
     * reported instead of silently truncating the list.
     */
    private fun collectGrepCandidates(
        root: Path,
        pathMatcher: PathMatcher,
        matchRelativePath: Boolean,
        deadline: Long,
        callContext: CoroutineContext,
    ): GrepCandidates {
        val files = ArrayList<Path>(512)
        var expired = false
        Files.walkFileTree(root, object : SimpleFileVisitor<Path>() {
            override fun preVisitDirectory(dir: Path, attrs: BasicFileAttributes): FileVisitResult {
                if (dir != root && isExcludedSearchDir(dir)) {
                    return FileVisitResult.SKIP_SUBTREE
                }
                if (System.nanoTime() > deadline) {
                    expired = true
                    return FileVisitResult.TERMINATE
                }
                callContext.ensureActive()
                return FileVisitResult.CONTINUE
            }

            override fun visitFile(file: Path, attrs: BasicFileAttributes): FileVisitResult {
                val candidate = grepCandidateOrNull(file, attrs.size(), root, pathMatcher, matchRelativePath)
                    ?: return FileVisitResult.CONTINUE
                if (System.nanoTime() > deadline) {
                    expired = true
                    return FileVisitResult.TERMINATE
                }
                files.add(candidate)
                return FileVisitResult.CONTINUE
            }

            override fun visitFileFailed(file: Path, exc: IOException): FileVisitResult {
                return FileVisitResult.CONTINUE
            }
        })
        return GrepCandidates(files, expired)
    }

    /**
     * The candidate predicate both engines share: readable text, inside the size cap, not
     * under an excluded directory, and matching `filePattern`.
     *
     * The directory-chain check is what keeps ripgrep narrowing honest: ripgrep's own glob
     * exclusions are case-sensitive and cannot express the "`bin/` unless it is a build
     * output" rule, so the listed files are re-checked here.
     */
    private fun grepCandidateOrNull(
        file: Path,
        size: Long,
        root: Path,
        pathMatcher: PathMatcher,
        matchRelativePath: Boolean,
    ): Path? {
        // Empty files cannot contain a match; oversized ones are skipped like today.
        if (size == 0L || size > MAX_READ_SIZE_BYTES) return null
        if (file.extension.lowercase() in BINARY_EXTENSIONS) return null
        if (isUnderExcludedSearchDir(file, root)) return null
        val target = if (matchRelativePath) {
            runCatching { root.relativize(file) }.getOrNull() ?: file.fileName
        } else {
            file.fileName
        }
        if (target == null || !pathMatcher.matches(target)) return null
        return file
    }

    private fun isUnderExcludedSearchDir(file: Path, root: Path): Boolean {
        var dir = file.parent
        while (dir != null && dir != root && dir.startsWith(root)) {
            if (isExcludedSearchDir(dir)) return true
            dir = dir.parent
        }
        return false
    }

    /**
     * Match the candidate slice `[from, to)` and return its matches, obeying the shared
     * cap/budget/cancellation flags. Slices are contiguous so the scan keeps the walk's
     * on-disk locality; the caller sorts the merged result, so slice scheduling cannot
     * change the rendered order.
     */
    private fun scanRange(
        candidates: List<Path>,
        root: Path,
        from: Int,
        to: Int,
        regex: Regex,
        literal: ByteArray?,
        limit: Int,
        deadline: Long,
        callContext: CoroutineContext,
        scanned: AtomicInteger,
        recoded: AtomicInteger,
        unreadable: AtomicInteger,
        found: AtomicInteger,
        expired: AtomicBoolean,
        capped: AtomicBoolean,
    ): List<GrepMatch> {
        val matches = ArrayList<GrepMatch>(16)
        for (index in from until to) {
            if (found.get() >= limit) {
                capped.set(true)
                break
            }
            if (expired.get()) break
            if (System.nanoTime() > deadline) {
                expired.set(true)
                break
            }
            callContext.ensureActive()

            val file = candidates[index]
            scanned.incrementAndGet()
            val scan = try {
                matchFile(file, regex, literal, limit - found.get())
            } catch (_: IOException) {
                unreadable.incrementAndGet()
                null
            }
            if (scan == null) continue
            if (scan.recoded) recoded.incrementAndGet()
            if (scan.lines.isEmpty()) continue

            val rel = try {
                root.relativize(file).toString()
            } catch (_: Exception) {
                file.toString()
            }
            for ((lineNumber, text) in scan.lines) {
                matches.add(GrepMatch(rel, lineNumber, text))
                if (found.incrementAndGet() >= limit) {
                    capped.set(true)
                    break
                }
            }
        }
        return matches
    }

    /** Matches found in one file; [recoded] marks a file that was not valid UTF-8. */
    private class FileMatches(val lines: List<Pair<Int, String>>, val recoded: Boolean = false)

    /**
     * Match one file, honouring [remaining] (the caller's leftover match budget).
     *
     * With a literal [pattern] the raw bytes are searched first, so files that cannot match
     * are never decoded. A file that is not valid UTF-8 is decoded with replacement rather
     * than dropped: a GBK/UTF-16 source file used to disappear from the result entirely
     * (`Files.readAllLines` uses a strict decoder), which reads exactly like "no such text".
     * UTF-16 BOMs are decoded as UTF-16 — their bytes interleave NULs, so the literal
     * pre-filter cannot see the needle and must be skipped for them.
     */
    private fun matchFile(
        file: Path,
        regex: Regex,
        literal: ByteArray?,
        remaining: Int,
    ): FileMatches {
        if (remaining <= 0) return FileMatches(emptyList())
        val bytes = Files.readAllBytes(file)
        val encoding = detectTextEncoding(bytes)
        // The byte pre-filter only proves a *miss* for ASCII needles in an ASCII-compatible
        // encoding (UTF-8/GBK/Shift-JIS/Latin-1): a UTF-16 file interleaves NULs, and a
        // non-ASCII needle is stored in the file's own encoding, not as UTF-8 bytes.
        if (literal != null && isAscii(literal) && encoding == TextEncoding.UTF8 && !hasUtf8Bom(bytes)) {
            if (indexOfBytes(bytes, literal) < 0) return FileMatches(emptyList())
        }
        val decoded = decodeText(bytes, encoding)
        return FileMatches(matchLines(decoded.text, regex, remaining), decoded.recoded)
    }

    private fun isAscii(bytes: ByteArray): Boolean = bytes.all { it >= 0 }

    /** Line matches of one decoded file. */
    private fun matchLines(text: String, regex: Regex, remaining: Int): List<Pair<Int, String>> {
        val matches = ArrayList<Pair<Int, String>>(4)
        var lineNumber = 0
        for (line in text.lineSequence()) {
            lineNumber++
            val found = regex.find(line) ?: continue
            matches.add(lineNumber to grepMatchText(line, found.range.first))
            if (matches.size >= remaining) break
        }
        return matches
    }

    /** Text encoding of a file, decided by its BOM (text without a BOM is treated as UTF-8). */
    private enum class TextEncoding { UTF8, UTF16LE, UTF16BE }

    /** Decoded file text; [recoded] marks a file that was not valid UTF-8. */
    private class DecodedText(val text: String, val recoded: Boolean)

    private fun hasUtf8Bom(bytes: ByteArray): Boolean =
        bytes.size >= 3 &&
            bytes[0] == 0xEF.toByte() && bytes[1] == 0xBB.toByte() && bytes[2] == 0xBF.toByte()

    private fun detectTextEncoding(bytes: ByteArray): TextEncoding {
        if (bytes.size >= 2) {
            if (bytes[0] == 0xFF.toByte() && bytes[1] == 0xFE.toByte()) return TextEncoding.UTF16LE
            if (bytes[0] == 0xFE.toByte() && bytes[1] == 0xFF.toByte()) return TextEncoding.UTF16BE
        }
        return TextEncoding.UTF8
    }

    /**
     * Decode [bytes] as [encoding], never throwing on malformed input.
     *
     * UTF-8 is attempted strictly first so the usual case stays byte-exact; a file that fails is
     * re-decoded — first as **GB18030** (a GBK superset, i.e. what a Chinese Windows writes into a
     * console log), then with replacement ([DecodedText.recoded] = true). Replacement alone kept the
     * ASCII part readable but turned the interesting part of a build log into `����`; a strict
     * decoder was worse still, failing the whole read with `Input length = 1`.
     */
    private fun decodeText(bytes: ByteArray, encoding: TextEncoding): DecodedText {
        val offset = when {
            encoding != TextEncoding.UTF8 -> 2
            hasUtf8Bom(bytes) -> 3
            else -> 0
        }
        val length = bytes.size - offset
        if (length <= 0) return DecodedText("", false)
        return when (encoding) {
            TextEncoding.UTF16LE ->
                DecodedText(String(bytes, offset, length, StandardCharsets.UTF_16LE), false)

            TextEncoding.UTF16BE ->
                DecodedText(String(bytes, offset, length, StandardCharsets.UTF_16BE), false)

            TextEncoding.UTF8 -> runCatching {
                decodeStrict(bytes, offset, length, StandardCharsets.UTF_8)
            }.map { DecodedText(it, false) }.getOrElse {
                val gb18030 = runCatching { Charset.forName("GB18030") }.getOrNull()
                val viaGb = gb18030?.let { charset ->
                    runCatching { decodeStrict(bytes, offset, length, charset) }.getOrNull()
                }
                DecodedText(viaGb ?: String(bytes, offset, length, StandardCharsets.UTF_8), true)
            }
        }
    }

    /** Strict decode of `bytes[offset, offset+length)` — throws on malformed input. */
    private fun decodeStrict(bytes: ByteArray, offset: Int, length: Int, charset: Charset): String {
        val decoder = charset.newDecoder()
            .onMalformedInput(CodingErrorAction.REPORT)
            .onUnmappableCharacter(CodingErrorAction.REPORT)
        return decoder.decode(ByteBuffer.wrap(bytes, offset, length)).toString()
    }

    /**
     * The reported text of a matching line, windowed around the match.
     *
     * The old `line.trim().take(200)` cut the match itself out of the output whenever it sat
     * past column 200 (minified JS, single-line JSON): the model saw a "match" line with
     * nothing matched in it. The window keeps the plain prefix for normal lines and shifts to
     * `…<context>` for far-right matches.
     */
    private fun grepMatchText(line: String, matchStart: Int): String {
        val indent = line.indexOfFirst { !it.isWhitespace() }.let { if (it < 0) 0 else it }
        val content = line.substring(indent)
        val offset = (matchStart - indent).coerceAtLeast(0)
        if (offset <= GREP_MATCH_TEXT_CHARS - GREP_MATCH_LEAD_CHARS) return content.take(GREP_MATCH_TEXT_CHARS)
        val from = (offset - GREP_MATCH_LEAD_CHARS).coerceAtLeast(0)
        return "…" + content.substring(from).take(GREP_MATCH_TEXT_CHARS)
    }

    /** Plain needle search over bytes; there is no `ByteArray.indexOf(ByteArray)` in the JDK. */
    private fun indexOfBytes(haystack: ByteArray, needle: ByteArray): Int {
        if (needle.isEmpty() || haystack.size < needle.size) return -1
        val last = haystack.size - needle.size
        val first = needle[0]
        var i = 0
        while (i <= last) {
            if (haystack[i] == first) {
                var j = 1
                while (j < needle.size && haystack[i + j] == needle[j]) j++
                if (j == needle.size) return i
            }
            i++
        }
        return -1
    }

    /** The pattern's bytes when it is a plain literal (no regex metacharacters), else null. */
    private fun literalBytesOrNull(pattern: String): ByteArray? {
        if (pattern.isEmpty()) return null
        if (pattern.any { it in REGEX_METACHARACTERS }) return null
        return pattern.toByteArray(StandardCharsets.UTF_8)
    }

    private fun grepThreadCount(candidateCount: Int): Int {
        if (candidateCount < GREP_MIN_PARALLEL_FILES) return 1
        val cores = Runtime.getRuntime().availableProcessors().coerceAtLeast(1)
        return minOf(GREP_MAX_THREADS, cores, candidateCount / GREP_FILES_PER_THREAD).coerceAtLeast(2)
    }

    /**
     * Render the scan. The footer is not decoration: a partial or capped result must be
     * distinguishable from "the text is not in the workspace", or the model re-runs the
     * same expensive search (observed on large workspaces before the budget existed).
     */
    private fun renderGrep(scan: GrepScan, pattern: String, path: String, limit: Int, budgetMillis: Long): String {
        return buildString {
            if (scan.matches.isEmpty()) {
                // A cut-short scan must never read as "the workspace does not contain it".
                if (scan.budgetExhausted) {
                    append(
                        "No matches for '$pattern' in the ${scan.scanned} of ${scan.candidates} " +
                            "candidate file(s) scanned so far"
                    )
                } else {
                    append("No matches for '$pattern' in $path")
                }
            } else {
                appendLine("Found ${scan.matches.size} match(es) for '$pattern':")
                for (match in scan.matches) {
                    appendLine("  ${match.rel}:${match.line}: ${match.text}")
                }
                if (scan.limitReached) {
                    appendLine("  ... (stopped at the $limit match cap — narrow `path`/`filePattern` or raise `limit`)")
                }
            }
            if (scan.budgetExhausted) {
                val source = if (scan.engine == ENGINE_RIPGREP) "ripgrep candidate scan stopped early; " else ""
                appendLine(
                    "partial: $source" + "scanned ${scan.scanned} of ${scan.candidates} candidate file(s) in " +
                        "${scan.elapsedMillis} ms (budget ${budgetMillis} ms exhausted) — this result is " +
                        "INCOMPLETE; narrow `path`/`filePattern` instead of re-running the same search"
                )
            }
            if (scan.recoded > 0) {
                appendLine(
                    "note: ${scan.recoded} file(s) were not valid UTF-8; their text was still searched " +
                        "after replacement (non-ASCII bytes are shown as $REPLACEMENT_GLYPH)"
                )
            }
            if (scan.unreadable > 0) {
                appendLine("note: ${scan.unreadable} candidate file(s) could not be read")
            }
        }.trimEnd()
    }

    /**
     * Collect all text files under [path] (recursively) as relative-path →
     * content, skipping [searchExcludedDirs], binary extensions, and files over
     * [MAX_READ_SIZE_BYTES]. Returns an empty map when nothing readable is found
     * or the path is not a directory.
     *
     * Used by the multi-file live-template extraction (`coding.scaffoldFromExample`
     * with a directory path) and other whole-subtree operations.
     */
    suspend fun collectTextFiles(path: String = "."): Map<String, String> {
        val resolved = resolvePath(path) ?: return emptyMap()
        if (!resolved.isDirectory()) return emptyMap()

        val results = mutableMapOf<String, String>()
        try {
            withContext(Dispatchers.IO) {
                Files.walkFileTree(resolved, object : SimpleFileVisitor<Path>() {
                    override fun preVisitDirectory(dir: Path, attrs: BasicFileAttributes): FileVisitResult {
                        if (dir != resolved && isExcludedSearchDir(dir)) {
                            return FileVisitResult.SKIP_SUBTREE
                        }
                        return FileVisitResult.CONTINUE
                    }

                    override fun visitFile(file: Path, attrs: BasicFileAttributes): FileVisitResult {
                        val ext = file.extension.lowercase()
                        if (ext in BINARY_EXTENSIONS) return FileVisitResult.CONTINUE
                        if (ext.isNotEmpty() && ext !in SOURCE_EXTENSIONS) return FileVisitResult.CONTINUE
                        try {
                            if (Files.size(file) > MAX_READ_SIZE_BYTES) return FileVisitResult.CONTINUE
                            val content = Files.readString(file)
                            val rel = resolved.relativize(file).toString().replace('\\', '/')
                            results[rel] = content
                        } catch (_: Exception) {}
                        return FileVisitResult.CONTINUE
                    }

                    override fun visitFileFailed(file: Path, exc: IOException): FileVisitResult {
                        return FileVisitResult.SKIP_SUBTREE
                    }
                })
            }
        } catch (_: Exception) {}
        return results
    }

    /**
     * Get a unified diff between the snapshot and current content of a file.
     *
     * @param algorithm "myers" (default, fastest, edit-distance optimal) or
     *                  "patience" (anchors on unique lines — reads better for
     *                  code moves and repeated boilerplate).
     */
    suspend fun diff(path: String, algorithm: String = "myers"): String {
        val resolved = resolvePath(path) ?: return errorResult(unresolvedPath(path))
        val snapshot = snapshots[resolved] ?: return "No snapshot available for diff: $path"

        val current = try {
            if (resolved.exists()) withContext(Dispatchers.IO) { Files.readString(resolved) } else "(deleted)"
        } catch (_: Exception) { "(unreadable)" }

        val oldContent = snapshot.content ?: "(did not exist)"

        if (oldContent == current) return "No changes in $path"

        val oldLines = oldContent.lines()
        val newLines = current.lines()
        val edits = DiffEngine.diff(oldLines, newLines, algorithm)
        val unified = DiffEngine.toUnified(path, path, edits) ?: return "No changes in $path"
        return truncateForContext("diff $path ($algorithm)\n$unified", path = path)
    }

    /**
     * Get change summary since tracking started.
     *
     * Change tracking lives on this filesystem instance. Long-lived shared instances
     * (e.g. the session-less standalone coding shell) accumulate entries from every
     * caller, so a [maxAge] window (default 24h) filters out stale noise from other
     * callers/earlier sessions; hidden entries are counted and reported so agents know
     * the listing is windowed. `diff`/`revert` still see snapshots of any age.
     */
    fun changeSummary(maxAge: Duration = Duration.ofHours(24)): String {
        if (snapshots.isEmpty()) return "No changes tracked."
        val cutoff = System.currentTimeMillis() - maxAge.toMillis()
        val recent = snapshots.values.filter { it.trackedAtMillis >= cutoff }
        val hidden = snapshots.size - recent.size
        if (recent.isEmpty()) {
            return "No changes tracked in the last ${maxAge.toHours()}h ($hidden older snapshot(s) hidden)."
        }
        return buildString {
            appendLine("Changes tracked: ${changeCounter.get()} operations on ${recent.size} files" +
                if (hidden > 0) " (${hidden} older snapshot(s) hidden — age > ${maxAge.toHours()}h)" else "")
            for (snap in recent.sortedBy { it.path.toString() }) {
                val path = snap.path
                val current = try {
                    if (path.exists()) Files.readString(path) else "(deleted)"
                } catch (_: Exception) { "(unreadable)" }
                val status = when {
                    !snap.existed && path.exists() -> "created"
                    snap.existed && !path.exists() -> "deleted"
                    snap.content != current -> "modified"
                    else -> "unchanged"
                }
                val rel = canonicalRoot.relativize(path)
                appendLine("  $rel: $status")
            }
        }.trimEnd()
    }

    /**
     * Get the workspace root path.
     */
    fun getWorkspaceRoot(): String = canonicalRoot.toString()

    /**
     * Resolve a path against the workspace sandbox and return the absolute path string.
     *
     * Returns null when the path is blocked (external access without [allowExternalAccess],
     * or traversal outside [workspaceRoot]) — same policy as [readFile]/[writeFile].
     * Use this for tools that hand the path to third-party validators that do raw IO
     * (e.g. `ArtifactValidator.validatePlugin`), so they cannot escape the sandbox.
     */
    fun resolvePathString(path: String): String? = resolvePath(path)?.toString()

    /**
     * Detect the programming languages used in the workspace.
     */
    fun detectLanguages(): Map<String, Int> {
        val counts = mutableMapOf<String, Int>()
        try {
            Files.walkFileTree(canonicalRoot, object : SimpleFileVisitor<Path>() {
                override fun visitFile(file: Path, attrs: BasicFileAttributes): FileVisitResult {
                    val ext = file.extension.lowercase()
                    val lang = when (ext) {
                        "kt", "kts" -> "Kotlin"
                        "java" -> "Java"
                        "rs" -> "Rust"
                        "py" -> "Python"
                        "js", "jsx", "mjs", "cjs" -> "JavaScript"
                        "ts", "tsx" -> "TypeScript"
                        "go" -> "Go"
                        "c", "h" -> "C"
                        "cpp", "cc", "cxx", "hpp", "hh" -> "C++"
                        "cs" -> "C#"
                        "rb" -> "Ruby"
                        "php" -> "PHP"
                        "swift" -> "Swift"
                        "sh", "bash" -> "Shell"
                        "sql" -> "SQL"
                        "html", "htm" -> "HTML"
                        "css", "scss", "less" -> "CSS"
                        "xml" -> "XML"
                        "json" -> "JSON"
                        "yaml", "yml" -> "YAML"
                        "md", "markdown" -> "Markdown"
                        "tf", "hcl" -> "Terraform"
                        "dockerfile" -> "Dockerfile"
                        else -> null
                    }
                    if (lang != null) {
                        counts[lang] = (counts[lang] ?: 0) + 1
                    }
                    return FileVisitResult.CONTINUE
                }

                override fun visitFileFailed(file: Path, exc: IOException): FileVisitResult {
                    return FileVisitResult.SKIP_SUBTREE
                }
            })
        } catch (_: Exception) {}

        return counts.toSortedMap()
    }

    // ------------------------------------------------------------------
    // Internal helpers
    // ------------------------------------------------------------------

    /**
     * Resolves [path] against the workspace and enforces the boundary and credential guards.
     *
     * @param write `true` when the caller is about to mutate the path (B5). A write the boundary
     *   would refuse, but which `allowExternalAccess` permits, is recorded as
     *   [PermissionAudit.CODE_OUT_OF_SCOPE_WRITE] before it happens: the file tools resolve the real
     *   path, so this is a fact, not a guess. Reads are never recorded — only the write side changes
     *   repository state, and a report that counts reads as escapes would be noise.
     */
    private fun resolvePath(path: String, write: Boolean = false): Path? {
        val p = Path.of(path)
        val resolved = if (p.isAbsolute) p.normalize() else canonicalRoot.resolve(path).normalize()

        // Boundary: the real path must be readable — inside the workspace or one of its mirrored
        // module roots, or inside a readable root ([ReadablePaths]) — and, for a mutation, writable,
        // which only the workspace and its mirrors are. The decision runs on canonical (real) paths
        // through [boundaryAuthorizer], so a junction inside the workspace that points at the source
        // checkout is still allowed — its real target is in the scope — while a path that genuinely
        // escapes is refused. `allowExternalAccess` short-circuits the boundary exactly as before;
        // the credential guard below still runs regardless.
        if (!allowExternalAccess && !withinBoundary(resolved, write)) {
            if (write && ReadablePaths.isReadable(resolved, resolvedReadableRoots)) {
                // Reading this root is allowed on purpose; writing it is not. Say which one it was:
                // the shared "outside the workspace" line made a read-only refusal look like a
                // missing path, and the model retried the write.
                logger.warn("Write into read-only root denied: $path resolves to $resolved")
                PermissionAudit.record("coding.fs", PermissionAudit.CODE_READ_ONLY)
            } else {
                logger.warn("Path outside workspace boundary denied: $path resolves to $resolved")
                PermissionAudit.record("coding.fs", PermissionAudit.CODE_PATH_OUTSIDE_WORKSPACE)
            }
            return null
        }

        // B5: the override is a documented escape hatch, not a silent widening. Record every write
        // that it lets through so `coding.permissions` can show how far the run actually went.
        if (write && allowExternalAccess && !withinBoundary(resolved, true)) {
            PermissionAudit.writeEvent(
                tool = "coding.fs",
                code = PermissionAudit.CODE_OUT_OF_SCOPE_WRITE,
                detail = "write to '$resolved' is outside the workspace capability scope and was allowed " +
                    "only because external access is enabled for this task",
            )
        }

        // Security: credential locations stay off limits even when external access is enabled.
        // The workspace exemption is decided on the REAL path as well, because a link inside the
        // workspace can point into a credential location (`--fresh-workspace` mirrors module
        // junctions, and a checkout may contain symlinks). Deciding on the lexical path alone let
        // `<workspace>/link/id_rsa` read a private key.
        if (isSensitiveLocation(resolved)) {
            logger.warn("Sensitive path access denied: $path resolves to $resolved")
            PermissionAudit.record("coding.fs", PermissionAudit.CODE_SENSITIVE_PATH)
            return null
        }

        return resolved
    }

    /**
     * Whether [path]'s real location is reachable: inside the workspace, or inside one of the
     * mirrored module roots the workspace links to, or — for a read — inside a readable root
     * ([ReadablePaths]).
     *
     * The check is a single [Authorizer] decision, the same one the shell and the build runner will
     * eventually use. The effect matters: a readable root is in the grant's `readPaths` only, so a
     * mutation there is refused. This is why the method takes [write] instead of asking for both
     * effects at once (which is what it did before readable roots existed, and which would have
     * made every readable root unwritable *and* unreadable).
     */
    private fun withinBoundary(path: Path, write: Boolean = false): Boolean {
        val decision = activeBoundaryAuthorizer.decide(
            Request(
                tool = "coding.fs",
                effects = if (write) setOf(Effect.FS_WRITE) else setOf(Effect.FS_READ),
                targets = listOf(Target.PathTarget(path)),
                capabilityId = CodingComponents.CAP_FS_BOUNDARY,
            ),
        )
        return decision is Decision.Allow || decision is Decision.AllowWithBudget
    }

    /**
     * Fallback boundary [Authorizer] used when none was injected. Holds a single canonical-scope
     * grant over the workspace real root, every mirrored module root [MirrorRoots] finds, the
     * checkout those mirrors come from ([MirrorRoots.sourceRoot] — writable, so a self-development
     * task can edit the repository it runs from), plus the readable roots for reads only
     * ([ReadablePaths]) and the folders `agent run --add-dir` granted for reads and writes, and the
     * other tasks' workspaces this policy puts in scope ([taskWorkspaceRoots]). Built lazily so the
     * mirror scan runs once per instance and only when a path is actually resolved.
     */
    private val fallbackBoundaryAuthorizer: Authorizer by lazy {
        val roots = (
            setOf(canonicalRoot) + MirrorRoots.derive(workspaceRoot) +
                listOfNotNull(MirrorRoots.sourceRoot(workspaceRoot)) + resolvedAdditionalDirs +
                taskWorkspaceRoots.map { it.toAbsolutePath().normalize() }
            ).toSet()
        Authorizer(
            listOf(
                Capability(
                    id = CodingComponents.CAP_FS_BOUNDARY,
                    effects = setOf(Effect.FS_READ, Effect.FS_WRITE),
                    scope = Scope(
                        readPaths = roots + resolvedReadableRoots,
                        writePaths = roots,
                    ),
                    source = CapabilitySource.PRESET,
                ),
            ),
        )
    }

    /** [additionalDirs] as absolute normalised paths; resolved once per instance. */
    private val resolvedAdditionalDirs: List<Path> by lazy {
        additionalDirs.map { it.toAbsolutePath().normalize() }
    }

    /** [readableRoots] as absolute normalised paths; resolved once per instance. */
    private val resolvedReadableRoots: List<Path> by lazy {
        readableRoots.map { it.toAbsolutePath().normalize() }
    }

    /** Home-expanded [sensitivePaths], resolved once per instance. */
    private val sensitiveRoots: List<Path> by lazy { SensitivePaths.roots(sensitivePaths) }

    /**
     * Whether [candidate] must be refused as a credential location.
     *
     * A path that is inside the workspace *and* whose real path is still inside it is the agent's
     * own tree and therefore exempt — a `--fresh-workspace` workspace lives under `~/.browser4`, so
     * treating the whole tree as sensitive would make every file tool call fail. A path that is
     * inside the workspace only lexically, while the link resolves elsewhere, is *not* exempt.
     *
     * Everything else goes through [SensitivePaths.isRefused], which lets a readable root
     * ([ReadablePaths]) relax the sensitive list — the Browser4 data root is on that list, and
     * reading the agent's own logs/data is the point of the readable roots — while the OS
     * credential stores ([ReadablePaths.ALWAYS_REFUSED]) stay refused.
     */
    private fun isSensitiveLocation(candidate: Path): Boolean {
        val real = runCatching { if (Files.exists(candidate)) candidate.toRealPath() else null }.getOrNull()
        if (candidate.startsWith(canonicalRoot) && (real == null || real.startsWith(canonicalRoot))) {
            return false
        }
        return SensitivePaths.isRefused(candidate, sensitiveRoots, resolvedReadableRoots)
    }

    private fun snapshotFile(path: Path) {
        if (snapshots.containsKey(path)) return // already snapshotted
        val existed = path.exists()
        val content = if (existed && !path.isDirectory()) {
            try {
                val ext = path.extension.lowercase()
                if (ext !in BINARY_EXTENSIONS) Files.readString(path) else null
            } catch (_: Exception) { null }
        } else null
        val snapshot = FileSnapshot(path, existed, content, checksumString(content))
        snapshots[path] = snapshot
        persistSnapshot(snapshot)
    }

    /**
     * `sha256:<hex>` of a file's current content, or null when the file is
     * absent/binary. Feed it back as `write(..., expectedChecksum=…)` for
     * optimistic concurrency (plan P2.3/P2.5).
     */
    fun checksumOf(path: String): String? {
        val resolved = resolvePath(path) ?: return null
        if (!resolved.exists() || resolved.isDirectory()) return null
        if (resolved.extension.lowercase() in BINARY_EXTENSIONS) return null
        return runCatching { checksumString(Files.readString(resolved)) }.getOrNull()
    }

    private fun checksumString(content: String?): String {
        if (content == null) return "absent"
        val digest = java.security.MessageDigest.getInstance("SHA-256")
            .digest(content.toByteArray(StandardCharsets.UTF_8))
        return "sha256:" + digest.take(16).joinToString("") { "%02x".format(it) }
    }

    /** Optimistic-concurrency guard: null when the current content matches [expected]. */
    private fun concurrencyViolation(resolved: Path, expected: String): String? {
        val actual = if (resolved.exists() && !resolved.isDirectory() && !isBinary(resolved)) {
            runCatching { checksumString(Files.readString(resolved)) }.getOrNull()
        } else if (!resolved.exists()) {
            "absent"
        } else {
            null
        }
        if (actual == null) return null // binary/unreadable: cannot verify, do not block
        if (actual == expected) return null
        val rel = runCatching { canonicalRoot.relativize(resolved).toString().replace('\\', '/') }
            .getOrDefault(resolved.toString())
        return "Refusing to write '$rel': content changed since it was read " +
            "(expected $expected, found $actual). Re-read the file and retry."
    }

    private fun isBinary(path: Path): Boolean = path.extension.lowercase() in BINARY_EXTENSIONS

    /** Persist one snapshot so a revert survives a restart (plan P2.3). */
    private fun persistSnapshot(snapshot: FileSnapshot) {
        if (!persistSnapshots) return
        runCatching {
            Files.createDirectories(snapshotDir)
            val node = snapshotMapper.createObjectNode()
            val rel = runCatching { canonicalRoot.relativize(snapshot.path).toString().replace('\\', '/') }
                .getOrDefault(snapshot.path.toString())
            node.put("path", rel)
            node.put("existed", snapshot.existed)
            node.put("checksum", snapshot.checksum)
            node.put("trackedAtMillis", snapshot.trackedAtMillis)
            snapshot.content?.let { node.put("content", it) }
            // Bookkeeping, not a deliverable: the store lives inside the workspace and its path is
            // chosen here, so it stays on the in-process path even when the task has a boundary.
            writeBookkeepingAtomic(snapshotDir.resolve(snapshotFileName(snapshot.path)), node.toString())
        }
    }

    private fun loadPersistedSnapshot(path: Path): FileSnapshot? {
        if (!persistSnapshots) return null
        return runCatching {
            val file = snapshotDir.resolve(snapshotFileName(path))
            if (!Files.isRegularFile(file)) return null
            val node = snapshotMapper.readTree(Files.readString(file))
            val contentNode = node.get("content")
            FileSnapshot(
                path = path,
                existed = node.get("existed")?.asBoolean() ?: false,
                content = contentNode?.takeIf { !it.isNull }?.asText(),
                checksum = node.get("checksum")?.asText() ?: "absent",
                trackedAtMillis = node.get("trackedAtMillis")?.asLong() ?: 0L,
            )
        }.getOrNull()
    }

    /** Stable per-path snapshot file name (SHA-256 of the workspace-relative path). */
    private fun snapshotFileName(path: Path): String {
        val rel = runCatching { canonicalRoot.relativize(path).toString().replace('\\', '/') }
            .getOrDefault(path.toString())
        val digest = java.security.MessageDigest.getInstance("SHA-256")
            .digest(rel.toByteArray(StandardCharsets.UTF_8))
        return digest.take(16).joinToString("") { "%02x".format(it) } + ".json"
    }

    /**
     * Atomically replace [target] with [content] — **inside the OS boundary** when the task has one.
     *
     * Every agent-facing content mutation funnels through here (write/append/replace/edit/insert/
     * revert), so routing this one method is what turns `coding.write` from a policy-layer promise
     * into a kernel decision. Bookkeeping writes use [writeBookkeepingAtomic] instead: their paths are
     * chosen by this class, not by the model, and paying a sandboxed launch per snapshot would tax
     * every edit for no boundary gain.
     *
     * @throws IOException when the boundary refuses or cannot start; the callers already turn that
     *   into the structured tool error, so a refused write can never look like a successful one.
     */
    private fun writeAtomic(
        target: Path,
        content: String,
        encoding: Charset = StandardCharsets.UTF_8,
    ) {
        val ops = mutationOps()
        if (ops != null) {
            ops.write(target, content.toByteArray(encoding))
            return
        }
        writeBookkeepingAtomic(target, content, encoding)
    }

    /**
     * The in-process atomic write, used for the two cases that must not pay a sandboxed launch: no
     * boundary at all, and this class's own bookkeeping (`<workspace>/.browser4/coding-snapshots/`).
     */
    private fun writeBookkeepingAtomic(
        target: Path,
        content: String,
        encoding: Charset = StandardCharsets.UTF_8,
    ) {
        val dir = target.toAbsolutePath().parent
            ?: throw IOException("Cannot resolve parent directory of $target")
        Files.createDirectories(dir)
        val tmp = Files.createTempFile(dir, ".b4-write-", ".tmp")
        try {
            Files.writeString(tmp, content, encoding, StandardOpenOption.TRUNCATE_EXISTING)
            try {
                Files.move(
                    tmp, target,
                    StandardCopyOption.REPLACE_EXISTING,
                    StandardCopyOption.ATOMIC_MOVE,
                )
            } catch (_: AtomicMoveNotSupportedException) {
                Files.move(tmp, target, StandardCopyOption.REPLACE_EXISTING)
            }
        } finally {
            runCatching { Files.deleteIfExists(tmp) }
        }
    }

    /**
     * The sandboxed write path in force for this task, or `null` when the historical in-process path
     * applies (no backend, or one that cannot execute file operations inside its boundary).
     *
     * A provider failure is deliberately **not** swallowed: it is turned into an [IOException] (the
     * shape every caller already reports) naming the real cause. Treating "the sandbox could not
     * start" as "write it myself" is the one behaviour this seam must never have.
     */
    private fun mutationOps(): SandboxFileOps? = try {
        mutationOpsProvider?.invoke()
    } catch (e: RuntimeException) {
        throw IOException("the OS boundary for file operations could not be resolved: ${e.message}", e)
    }

    /**
     * Split [text] into lines, dropping the empty element produced by a
     * trailing newline, so callers can re-join with [joinLines] without
     * inventing or losing a final line.
     */
    private fun lineList(text: String): List<String> {
        if (text.isEmpty()) return emptyList()
        val lines = text.lines().toMutableList()
        if (lines.isNotEmpty() && lines.last().isEmpty()) lines.removeAt(lines.size - 1)
        return lines
    }

    /**
     * Re-join [lines] using the ORIGINAL file's newline style and trailing
     * newline presence. Line-range edits must not rewrite a CRLF file as LF
     * (that produced whole-file diffs and broke CRLF-preserving tooling).
     */
    private fun joinLines(lines: List<String>, original: String): String {
        val eol = when {
            original.contains("\r\n") -> "\r\n"
            original.contains('\n') -> "\n"
            original.contains('\r') -> "\r"
            else -> "\n"
        }
        val trailingNewline = original.isEmpty() ||
            original.endsWith("\n") || original.endsWith("\r")
        if (lines.isEmpty()) return ""
        val body = lines.joinToString(eol)
        return if (trailingNewline) body + eol else body
    }

    private fun errorResult(message: String): String = "Error: $message"

    /**
     * Fold [content] to at most [maxChars] characters for LLM context.
     *
     * Keeps the first 60% and last 40% of the allowed budget, joined by an
     * omission marker that reports the total size and hints the agent to use
     * [readFileLines] for the skipped middle. No-op when content already fits.
     */
    private fun truncateForContext(
        content: String,
        maxChars: Int = DEFAULT_MAX_OUTPUT_CHARS,
        path: String? = null,
    ): String {
        if (content.length <= maxChars) return content
        val headLen = (maxChars * 6 / 10)
        val tailLen = maxChars - headLen
        val head = content.substring(0, headLen)
        val tail = content.substring(content.length - tailLen)
        val omitted = content.length - maxChars
        val loc = if (path != null) " of '$path'" else ""
        val marker = "\n\n[… omitted $omitted chars (total ${content.length} chars$loc). " +
            "Use readFileLines(startLine, endLine) to inspect the middle section …]\n\n"
        return head + marker + tail
    }


    /**
     * Structured refusal when the access policy forbids source mutation ([readOnly]).
     *
     * Checked before path resolution so the caller learns the *policy* reason instead of a
     * generic "path not resolved" message.
     */
    private fun mutationViolation(): String? = if (readOnlyProvider?.invoke() ?: readOnly) {
        PermissionAudit.denied(
            tool = "coding.fs",
            code = PermissionAudit.CODE_READ_ONLY,
            detail = "file mutations are disabled by the access policy (read-only workspace)",
            hint = "request operator approval with " +
                "coding.requestAccess(effect=\"fs.write\", target=\"<path>\") — it returns " +
                "immediately with a pending requestId, and the task keeps running meanwhile",
            needed = Effect.FS_WRITE.id,
        )
    } else null

    /**
     * Structured refusal when [resolved] is not covered by an active operator grant.
     *
     * Called after [resolvePath] and the rails, so the path has already been judged by the
     * workspace boundary and the protected/credential checks; this is the remaining question
     * "was *this* concrete path approved?" A preset that grants mutation returns `true` from the
     * provider immediately, so the historical behaviour is unchanged.
     */
    private fun mutationTargetViolation(resolved: Path): String? {
        val provider = writeAllowedProvider ?: return null
        if (provider(resolved)) return null
        val rel = runCatching { canonicalRoot.relativize(resolved).toString().replace('\\', '/') }
            .getOrDefault(resolved.toString())
        return PermissionAudit.denied(
            tool = "coding.fs",
            code = PermissionAudit.CODE_TOOL_DENIED,
            detail = "file mutation at '$rel' is not covered by an active operator grant",
            hint = "request operator approval with " +
                "coding.requestAccess(effect=\"fs.write\", target=\"$rel\") — the grant covers " +
                "that path and its descendants only",
            needed = Effect.FS_WRITE.id,
        )
    }

    /**
     * Refusal text for a path the policy would not resolve.
     *
     * [resolvePath] records the precise cause ([PermissionAudit.CODE_PATH_OUTSIDE_WORKSPACE] or
     * [PermissionAudit.CODE_SENSITIVE_PATH]) because only it knows which branch refused; this only
     * formats the message the caller hands back.
     */
    private fun unresolvedPath(path: String): String = PermissionAudit.format(
        tool = "coding.fs",
        code = PermissionAudit.CODE_PATH_DENIED,
        detail = "path '$path' is outside the workspace (readable roots are read-only), lies in a " +
            "sensitive location, or is protected",
        hint = "writes go under the workspace or under a folder granted with `agent run --add-dir` " +
            "(coding.permissions lists them); reading is allowed for the readable roots listed by " +
            "coding.permissions (add your own with -Dbrowser4.agent.readPaths=...), and the " +
            "deprecated allowExternalAccess opt-in still relaxes the boundary check only — " +
            SandboxStatus.boundaryClauseFor(effectiveSandboxId()) + ", and credential locations stay refused either way",
    )

    /** The backend this file system's task runs under, for the refusals' boundary clause. */
    private fun effectiveSandboxId(): String =
        runCatching { sandboxIdProvider() }.getOrDefault(SandboxStatus.effectiveId)

    /**
     * Reject destructive ops on repo-governance files (VERSION, AGENTS.md, poms, ...)
     * or session-dynamically protected files ([protect]).
     * Returns an error string when the resolved path is protected, else null.
     *
     * The relative path is computed from the REAL path when that still lands inside the workspace,
     * so a link inside the workspace pointing at `.browser4` or `.github/workflows` cannot be used
     * to write into the protected subtree. A module junction resolves outside the workspace and is
     * therefore judged by its lexical path — writing through it is the documented
     * `--fresh-workspace` behaviour.
     */
    private fun protectionViolation(resolved: Path): String? {
        val real = runCatching { if (Files.exists(resolved)) resolved.toRealPath() else null }.getOrNull()
        val effective = if (real != null && real.startsWith(canonicalRoot)) real else resolved
        // A path outside the workspace (an `--add-dir` folder, possibly on another drive) has no
        // workspace-relative form: `relativize` would throw for a different root. Such a path is
        // outside the protected subtree by definition, so the checks below cannot match it.
        val rel = if (effective.startsWith(canonicalRoot)) {
            canonicalRoot.relativize(effective).toString().replace('\\', '/')
        } else {
            effective.toString().replace('\\', '/')
        }
        val protected = protectedFiles.any { p ->
            // Exact relative path, or basename match for single-file governance
            // entries (VERSION, AGENTS.md, CLAUDE.md). pom.xml is matched only by
            // exact root path so module poms stay editable.
            if (p == "pom.xml" || p.contains('/')) p == rel
            else rel.substringAfterLast('/') == p
        } || dynamicProtected.contains(rel)
        val protectedDir = protectedDirs.firstOrNull { d -> rel == d || rel.startsWith("$d/") }
        return when {
            protectedDir != null -> PermissionAudit.denied(
                tool = "coding.fs",
                code = PermissionAudit.CODE_PROTECTED_PATH,
                detail = "path '$rel' is inside protected directory '$protectedDir' — write/delete blocked; " +
                    "the agent must not edit its own bookkeeping or CI definitions",
                hint = "choose a path outside '$protectedDir'",
            )
            protected -> PermissionAudit.denied(
                tool = "coding.fs",
                code = PermissionAudit.CODE_PROTECTED_PATH,
                detail = "file '$rel' is protected — delete/replace blocked",
                hint = "change a different file, or ask the operator to adjust the protected set " +
                    "(coding.protect(path=..., on=false) removes a dynamic protection only)",
            )
            else -> null
        }
    }

    // ------------------------------------------------------------------
    // Dynamic protection (session-level)
    // ------------------------------------------------------------------

    /**
     * Dynamically protected files added at runtime via [protect] (exact relative
     * paths, session-scoped). Repo-governance defaults ([protectedFiles]) cannot
     * be removed this way.
     */
    private val dynamicProtected: MutableSet<String> = ConcurrentHashMap.newKeySet()

    /**
     * Add (or remove) a session-level protection on a specific file.
     *
     * @param path file path (resolved against the workspace root)
     * @param on true = protect (destructive ops blocked), false = unprotect
     * @return confirmation message
     */
    fun protect(path: String, on: Boolean = true): String {
        mutationViolation()?.let { return errorResult(it) }
        val resolved = resolvePath(path) ?: return errorResult(unresolvedPath(path))
        mutationTargetViolation(resolved)?.let { return errorResult(it) }
        val rel = canonicalRoot.relativize(resolved).toString().replace('\\', '/')
        return if (on) {
            if (dynamicProtected.add(rel)) "✓ Protected $rel from destructive operations (session)"
            else "Already protected: $rel"
        } else {
            if (dynamicProtected.remove(rel)) "✓ Removed dynamic protection on $rel"
            else "Not dynamically protected: $rel"
        }
    }

    /** List the session-level dynamic protections. */
    fun protectedList(): String {
        if (dynamicProtected.isEmpty()) return "No dynamic protections."
        return buildString {
            appendLine("Dynamically protected (${dynamicProtected.size}):")
            dynamicProtected.sorted().forEach { appendLine("  $it") }
        }.trimEnd()
    }

    /**
     * Expand `$1`, `$2`, `${name}` capture-group references in a regex replacement
     * for a given [MatchResult] (Kotlin equivalent of java Matcher.appendReplacement).
     */
    private fun expandReplacement(match: MatchResult, replacement: String): String {
        val groupRef = Regex("""\$(?:\{([a-zA-Z_][a-zA-Z0-9_]*)\}|([1-9][0-9]*))""")
        return groupRef.replace(replacement) { m ->
            val name = m.groupValues[1]
            val number = m.groupValues[2]
            if (name.isNotEmpty()) {
                match.groups[name]?.value ?: ""
            } else {
                val idx = number.toInt()
                match.groupValues.getOrNull(idx) ?: ""
            }
        }
    }

    private fun formatSize(bytes: Long): String = when {
        bytes < 1024 -> "$bytes B"
        bytes < 1024 * 1024 -> "${bytes / 1024} KB"
        bytes < 1024 * 1024 * 1024 -> "${bytes / (1024 * 1024)} MB"
        else -> "${bytes / (1024 * 1024 * 1024)} GB"
    }
}


/**
 * True when a workspace-relative path is agent state rather than a repository
 * change: scratch scripts (`.b4scratch/…` — the coding prompt tells the model to
 * keep its helper scripts there), tool snapshots (`.browser4/…`) and Maven build
 * output (`target/…`).
 *
 * These must stay out of the mutation log because that log *is* the finish gate's
 * evidence: it is compared against the completion report's `filesChanged`, and an
 * unlisted entry fails the run. A live refactor was rejected with
 * "the run modified 23 file(s) the report does not list: .b4scratch/outline.py, …"
 * even though `coding.verify` had just passed — the extra files were the model's
 * own scratch scripts, never deliverables.
 */
internal fun isNonDeliverableMutationPath(relative: String): Boolean {
    val path = relative.replace('\\', '/').removePrefix("./").trimStart('/')
    if (path.isEmpty()) return false
    if (path.startsWith(".b4scratch/") || path == ".b4scratch") return true
    if (path.startsWith(".browser4/") || path == ".browser4") return true
    if (path.startsWith("target/") || path.contains("/target/")) return true
    return false
}
