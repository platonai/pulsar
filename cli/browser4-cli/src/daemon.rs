//! Server daemon management for the Browser4 CLI.
//!
//! Ensures a Browser4 server is running before executing commands.
//! Only manages localhost instances; remote servers are not touched.
//! The server is launched from the `browser4-apps/browser4-bundle` runtime
//! bundle — a self-contained distribution with a minimal jlink JRE and all
//! dependency jars. When running inside a Browser4 repository checkout the
//! bundle is auto-built from source; otherwise it falls back to downloading
//! a pre-built release.

use std::env;
use std::fs;
use std::io;
use std::io::{IsTerminal, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use reqwest::Client;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::managed_processes::{
    recorded_server_version, register_managed_server_process, remove_managed_server_process,
    shutdown_managed_server_processes_on_port, ManagedServerProcess,
};
use crate::state::{
    read_state, resolve_default_state_dir, resolve_runtime_cache_dir, resolve_runtime_data_dir,
};

const EXISTING_SERVER_READY_TIMEOUT: Duration = Duration::from_secs(120);
const JAR_SERVER_READY_TIMEOUT: Duration = Duration::from_secs(120);
/// Delay before the first readiness probe after the backend process was
/// spawned.  Deliberately short: a local `/actuator/health` GET costs nothing,
/// and a fixed multi-second grace period used to hide a backend that was
/// already ready (AOT-accelerated starts answer in ~2.2 s) behind a blind wait.
const SERVER_READY_FIRST_PROBE_DELAY: Duration = Duration::from_millis(150);
/// Fast poll cadence while the JVM is expected to be binding the port.
const SERVER_READY_FAST_POLL: Duration = Duration::from_millis(200);
/// Slower poll cadence once the fast window has passed, so a long startup does
/// not spin the probe loop at 5 Hz for two minutes.
const SERVER_READY_SLOW_POLL: Duration = Duration::from_secs(1);
/// How long the fast cadence applies.  Within this window the difference
/// between "ready at 2.2 s" and "noticed at 2.4 s" is directly user-visible;
/// after it, a slow start no longer needs sub-second resolution.
const SERVER_READY_FAST_POLL_WINDOW: Duration = Duration::from_secs(10);

/// Windows: stdin / stdout / stderr pseudo handle ids (`GetStdHandle`).
#[cfg(windows)]
const STD_INPUT_HANDLE_ID: u32 = 0xFFFF_FFF6; // -10 as u32
#[cfg(windows)]
const STD_OUTPUT_HANDLE_ID: u32 = 0xFFFF_FFF5; // -11 as u32
#[cfg(windows)]
const STD_ERROR_HANDLE_ID: u32 = 0xFFFF_FFF4; // -12 as u32

/// Process-creation flags for the long-lived backend JVM on Windows.
///
/// `DETACHED_PROCESS` gives the backend a console of its own — that is, no
/// console at all.  Windows force-terminates every process still attached to a
/// console when that console goes away, and a backend attached to the console
/// the CLI ran in therefore dies with the command: no log line after the boot
/// window, no `hs_err_pid*.log`, and the only symptom the CLI can report is
/// `Process exited early with status exit code: 0xffffffff`.
///
/// `CREATE_NEW_PROCESS_GROUP` keeps a Ctrl+C or Ctrl+Break aimed at the CLI
/// from reaching a backend that is supposed to outlive it.
#[cfg(windows)]
const BACKEND_CREATION_FLAGS: u32 = {
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
};

/// Windows: creation flags for the background AOT training run.
///
/// The training run has the same lifetime problem as the backend — an attached
/// console is torn down when the CLI's terminal goes away, and the process is
/// force-terminated while `-XX:AOTCacheOutput` may still be writing.  So it
/// must not share the caller's console.
///
/// It must not put a console *window* on the user's desktop either, and here
/// it cannot reuse [`BACKEND_CREATION_FLAGS`]: the training run is not the
/// direct child.  [`spawn_aot_training`] starts `cmd.exe /d /c training.cmd`
/// and the JVM is what `cmd.exe` launches, so `DETACHED_PROCESS` would only
/// strip the console from `cmd.exe`.  Windows gives a console-subsystem
/// program started by a console-less parent a brand-new console, and the
/// default terminal host displays that as a visible terminal tab titled with
/// the java command line for the whole run (measured: a fresh `conhost.exe`
/// parented by `java.exe` plus a visible `CASCADIA_HOSTING_WINDOW_CLASS`
/// window over ~60–180 s of training).
///
/// `CREATE_NO_WINDOW` gives `cmd.exe` a console of its own that has no window;
/// the JVM inherits it, nothing is ever displayed, and the console is still
/// not the caller's — the lifetime guarantee stays.  The two flags are not
/// additive: with both set, `DETACHED_PROCESS` wins and the window comes back
/// (measured), so `DETACHED_PROCESS` must stay out of this set.
/// `CREATE_BELOW_NORMAL_PRIORITY_CLASS` keeps the run from competing with the
/// server launch the user is waiting on.
#[cfg(windows)]
const AOT_TRAINING_CREATION_FLAGS: u32 = {
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | CREATE_BELOW_NORMAL_PRIORITY_CLASS
};

/// Windows: `HANDLE_FLAG_INHERIT` — the bit `SetHandleInformation` toggles.
#[cfg(windows)]
const HANDLE_FLAG_INHERIT: u32 = 0x0000_0001;

/// Windows: `CREATE_BREAKAWAY_FROM_JOB` — ask Windows to create the child
/// outside the job object this process belongs to.
///
/// Windows terminates every process in a job when that job goes away, so a
/// host shell that puts each command in a `KILL_ON_JOB_CLOSE` job (which some
/// environments do) would kill the "detached" backend as soon as the command
/// that started it returns. `DETACHED_PROCESS` does not help: it only detaches
/// the console.
///
/// In practice, modern host shells kill children by walking the
/// `ParentProcessId` chain rather than a job object, and `IsProcessInJob`
/// returns 0 under them. Only those shells (detected by
/// `windows_host_tree_kills_shell_descendants`, e.g. the Trae IDE shell tool)
/// bypass `CreateProcess` and spawn the backend through the WMI provider
/// (`Win32_Process.Create`, parented under `WmiPrvSE.exe`); everywhere else the
/// plain spawn path below runs unchanged. See `spawn_backend_command`.
///
/// The flag is only honoured when the host job sets
/// `JOB_OBJECT_LIMIT_BREAKAWAY_OK` (or `JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK`);
/// otherwise `CreateProcess` fails with `ERROR_ACCESS_DENIED`. That refusal is
/// detected at the spawn and answered by `spawn_outside_windows_job`, which asks
/// a process outside the job (the WMI provider) to create the backend.
#[cfg(windows)]
const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;

/// Windows: `ERROR_ACCESS_DENIED`, the error `CreateProcess` reports when the
/// calling job does not permit breakaway.
#[cfg(windows)]
const ERROR_ACCESS_DENIED: i32 = 5;

/// Windows: is this CLI process inside a job object?
///
/// The distinction decides how the backend is created: outside a job a plain
/// detached spawn already survives the CLI; inside a job the child has to break
/// away (or be created by a process that is not in the job).
///
/// The job's own limits are deliberately not queried: `QueryInformationJobObject`
/// needs a job handle this process does not have, so the `CreateProcess` result
/// is the authoritative answer to "may I break away?".
#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowsJobMembership {
    /// Not in a job object.
    NotInJob,
    /// Inside a job object — breakaway may or may not be permitted.
    InJob,
}

#[cfg(windows)]
fn windows_job_membership() -> WindowsJobMembership {
    extern "system" {
        fn IsProcessInJob(
            process_handle: *mut core::ffi::c_void,
            job_handle: *mut core::ffi::c_void,
            result: *mut i32,
        ) -> i32;
    }

    let mut in_job: i32 = 0;
    // SAFETY: both handles are NULL, which asks Windows about *this* process and
    // *any* job; `in_job` is a valid out-parameter for the duration of the call.
    // A failed query is treated as "not in a job" so the ordinary spawn path is
    // used.
    let queried = unsafe { IsProcessInJob(std::ptr::null_mut(), std::ptr::null_mut(), &mut in_job) };
    if queried != 0 && in_job != 0 {
        WindowsJobMembership::InJob
    } else {
        WindowsJobMembership::NotInJob
    }
}

/// Prevents the long-lived backend JVM from inheriting this process's std
/// handles while it is being spawned.
///
/// On Windows, `CreateProcess` with `bInheritHandles = TRUE` (what Rust's
/// `Command::spawn` uses) hands *every* inheritable handle to the child, not
/// just the ones named by the `Stdio` configuration.  Redirecting the child's
/// stdio to `NUL`/files therefore does NOT stop it from also inheriting the
/// caller's std handles.
///
/// That matters when the CLI runs inside a shell pipeline, e.g.
/// `./b4w.ps1 open <url> | Out-File log.txt`: PowerShell keeps the pipeline
/// open until every writer of the pipe has closed it.  The detached backend
/// JVM (and the Chrome processes it launches in turn) inherited the pipe's
/// write end, so the pipeline never completed — the CLI finished in seconds
/// while the calling script hung forever, which looks exactly like "the CLI
/// command hangs".  Clearing the inherit bit around the spawn keeps the pipe
/// private to the CLI process.
///
/// The previous handle flags are restored on drop; a handle that cannot be
/// read or re-flagged is left untouched (best effort — this must never make
/// spawning the server fail).
#[cfg(windows)]
pub(crate) struct StdHandleInheritanceGuard {
    saved: Vec<(*mut core::ffi::c_void, u32)>,
}

#[cfg(windows)]
impl StdHandleInheritanceGuard {
    pub(crate) fn drop_inheritance() -> Self {
        extern "system" {
            fn GetStdHandle(n_std_handle: u32) -> *mut core::ffi::c_void;
            fn GetHandleInformation(h_object: *mut core::ffi::c_void, lpdw_flags: *mut u32) -> i32;
            fn SetHandleInformation(
                h_object: *mut core::ffi::c_void,
                dw_mask: u32,
                dw_flags: u32,
            ) -> i32;
        }

        let mut saved = Vec::new();
        for id in [
            STD_INPUT_HANDLE_ID,
            STD_OUTPUT_HANDLE_ID,
            STD_ERROR_HANDLE_ID,
        ] {
            // SAFETY: the three calls are plain Win32 handle queries/mutations
            // on this process's own std handles; every handle is checked before
            // use and failures are ignored.
            unsafe {
                let handle = GetStdHandle(id);
                if handle.is_null() || handle as isize == -1 {
                    continue;
                }
                let mut flags: u32 = 0;
                if GetHandleInformation(handle, &mut flags) == 0 {
                    continue;
                }
                if flags & HANDLE_FLAG_INHERIT == 0 {
                    continue;
                }
                if SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) == 0 {
                    continue;
                }
                saved.push((handle, flags));
            }
        }
        Self { saved }
    }
}

#[cfg(windows)]
impl Drop for StdHandleInheritanceGuard {
    fn drop(&mut self) {
        extern "system" {
            fn SetHandleInformation(
                h_object: *mut core::ffi::c_void,
                dw_mask: u32,
                dw_flags: u32,
            ) -> i32;
        }
        for (handle, flags) in self.saved.drain(..) {
            // SAFETY: handles were validated when they were recorded.
            unsafe {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, flags & HANDLE_FLAG_INHERIT);
            }
        }
    }
}

/// No-op stand-in for non-Windows platforms (Unix sets `FD_CLOEXEC` on the
/// descriptors it creates, so a detached child cannot hold a shell pipe open).
#[cfg(not(windows))]
pub(crate) struct StdHandleInheritanceGuard;

#[cfg(not(windows))]
impl StdHandleInheritanceGuard {
    pub(crate) fn drop_inheritance() -> Self {
        Self
    }
}
const CLI_TEMP_DIR_COMPONENTS: [&str; 2] = ["tmp", "cli"];
/// Subdirectory of the runtime data dir that holds versioned installs.
const RUNTIME_VERSIONS_DIR_NAME: &str = "runtime";
/// Symlink (or tag file on Windows) that points to the currently active version.
const CURRENT_TAG_FILE_NAME: &str = "current.tag";
/// How many versioned runtime installs to keep on disk after an update.
const RETAINED_RUNTIME_VERSIONS: usize = 3;
/// Name of the directory inside each versioned install that holds dependency JARs.
const BROWSER4_LIB_DIR_NAME: &str = "lib";
/// Name of the directory inside each versioned install that holds the bundled JRE.
const BROWSER4_RUNTIME_DIR_NAME: &str = "runtime";
/// Name of the directory inside each versioned install that holds launcher scripts.
const BROWSER4_BIN_DIR_NAME: &str = "bin";
/// Name of the directory inside each versioned install that holds plugin JARs.
///
/// Load-bearing: the bundled server enhances its classpath with
/// `Path.of("plugins")` relative to its working directory — which the CLI sets
/// to the install dir — so a plugin shipped in the archive must be copied here
/// or the backend it provides reports itself as not installed.
const BROWSER4_PLUGINS_DIR_NAME: &str = "plugins";
/// Build manifest shipped at the root of every runtime bundle.
const BROWSER4_BUNDLE_MANIFEST_FILE_NAME: &str = "runtime-bundle.json";
/// Subdirectory of the runtime data dir for cached downloads.
const DOWNLOADS_DIR_NAME: &str = "downloads";
const BROWSER4_MAIN_CLASS: &str = "ai.platon.pulsar.apps.Browser4BundleApplicationKt";
const BROWSER4_INSTALL_METADATA_FILE_NAME: &str = "browser4-installation.json";
/// Subdirectory of the CLI state dir that holds the trained JVM AOT cache.
///
/// The cache lives under the **state** dir (`~/.browser4`, preserved across
/// uninstall/reinstall) rather than the runtime data dir so a reinstall of the
/// same version never pays the one-time training cost again.
///
/// This is a root directory, not a single cache slot: each invalidation key
/// (version tag + jar list + JVM flags) owns `<root>/<key>/`.  Keeping the
/// keys apart means an older runtime's cache is never deleted by a newer one
/// computing a different key, and two runtimes cannot fight over one marker.
const AOT_CACHE_DIR_NAME: &str = "aot-cache";
/// How many per-key cache directories to keep.  One trained cache is on the
/// order of 100 MB, so keeping every key across upgrades would leak disk;
/// pruning keeps the current key plus the most recently used ones.
const AOT_CACHE_KEEP_DIRS: usize = 3;
/// The trained AOT cache artifact (JEP 483 class loading & linking + JEP 515
/// method profiles).
const AOT_CACHE_FILE_NAME: &str = "app.aot";
/// Temporary output of the training run.  The wrapper script renames it to
/// [`AOT_CACHE_FILE_NAME`] **only** when the JVM exits 0 and the file is not
/// obviously truncated, so a killed or crashed training run never leaves a
/// partial cache for the backend to attach (the launch path only checks
/// `is_file`).
const AOT_TRAINING_OUTPUT_FILE_NAME: &str = "app.aot.tmp";
/// Smallest training output the wrapper will promote to [`AOT_CACHE_FILE_NAME`].
///
/// The exit code alone is not enough: when the JVM cannot write the cache it
/// still exits 0 — verified on Temurin 25, where an unwritable output path
/// produced `[error][aot] Unable to create AOT cache ... (I/O error)`,
/// reported `creation is complete ... 0 bytes` and returned status 0.  A
/// zero-length or missing output would otherwise be renamed into place and
/// then treated as a trained cache forever.  1 MiB is far below a real cache
/// (tens of MB for the bundle, ~8 MB for a bare `-version` run) and far above
/// anything a failed write leaves behind.
const AOT_CACHE_MIN_COMMIT_BYTES: u64 = 1024 * 1024;

/// Minimum JDK major version for the AOT cache (JEP 483 shipped in JDK 24;
/// the one-step `-XX:AOTCacheOutput` workflow and method profiles need JDK 25).
const AOT_CACHE_MIN_JDK: u32 = 24;
/// Marker file recording that a background training run is in flight.  It
/// lives inside `<root>/<key>/`, so the marker is already scoped to one
/// invalidation key and needs no key content of its own.
const AOT_TRAINING_MARKER_FILE_NAME: &str = "training.lock";
/// Log file for the background training run's stdout/stderr.
const AOT_TRAINING_LOG_FILE_NAME: &str = "training.log";
/// Fixed-name Java `@argfile` for the training run, kept inside the cache dir
/// so the JVM cannot race its deletion; any leftover is removed on the next
/// cache check.
const AOT_TRAINING_ARGFILE_FILE_NAME: &str = "training-args.txt";
/// PID of the background training wrapper, written right after a successful
/// spawn, followed by its start time (epoch seconds) on the second line.
/// Lets the next launch detect a **dead** training run (crash, kill, OOM)
/// immediately and retrain instead of waiting for the stale-marker window —
/// the failure-recovery fast path.
const AOT_TRAINING_PID_FILE_NAME: &str = "training.pid";
/// Windows recycles PIDs quickly, so a recorded PID alone can point at an
/// unrelated process and hold the marker for the whole stale window.  The
/// recorded start time is compared (within this tolerance, since the PID is
/// written a moment after the process was created) to tell a recycled PID
/// from the real training wrapper.
const AOT_TRAINING_START_TIME_TOLERANCE_SECS: u64 = 10;
/// Wrapper script for the training run: it starts the JVM and commits
/// `app.aot.tmp` → `app.aot` only on a zero exit code.  The CLI spawns the
/// training JVM without waiting for it, so a shell is the only place where
/// the exit code can still gate the commit.
const AOT_TRAINING_SCRIPT_FILE_NAME: &str = if cfg!(windows) {
    "training.cmd"
} else {
    "training.sh"
};
/// A training marker older than this is considered stale (the training run
/// crashed, was killed, or otherwise failed to finish) and is reclaimed by
/// the next launch.  This is the failure-recovery fallback window (the PID
/// check above covers the common crash case immediately); a failed training
/// run self-heals — the next launch simply trains again.  Concurrent
/// retraining of the same key is harmless: both runs write `app.aot.tmp` and
/// the wrapper only renames a complete cache, so the result is a whole file
/// replacing a whole file.  The window only needs to exceed a realistic
/// training run, not bound it tightly.
const AOT_TRAINING_MARKER_STALE_AFTER: Duration = Duration::from_secs(5 * 60);
/// JVM flag that switches the backend into AOT-training mode: the Spring
/// context skips the heavyweight eager beans (the MCP HTTP session — and with
/// it the browser launch) so the training run records class loading with the
/// minimal startup surface.  Must match `browser4.aot.training` in
/// `McpHttpServerConfiguration` (browser4-rest).
const AOT_TRAINING_JVM_FLAG: &str = "-Dbrowser4.aot.training=true";
/// Env var override for the browser binary path.  When set to an existing
/// executable file it is used regardless of other browser search heuristics.
/// The value is also forwarded to the server via `-Dchrome.path`.
const BROWSER4_BROWSER_PATH_ENV: &str = "BROWSER4_BROWSER_PATH";
/// Env var with space-separated JVM options injected into the server launch
/// command (e.g. `-Dapp.name=test -Xmx512m`).  Only consulted when the CLI
/// itself starts the backend; ignored for externally-managed servers.
const BROWSER4_SERVER_OPTS_ENV: &str = "BROWSER4_SERVER_OPTS";
const BROWSER4_RELEASES_BASE_URL_ENV: &str = "BROWSER4_RELEASES_BASE_URL";
/// Path to the mirror configuration file, relative to the runtime data dir.
const MIRRORS_CONFIG_FILE_NAME: &str = "mirrors.json";
/// Env var to override the mirror config file path.
const MIRRORS_CONFIG_FILE_ENV: &str = "BROWSER4_MIRRORS_CONFIG";
/// Default timeout for mirror reachability checks (seconds).
const MIRROR_REACHABILITY_TIMEOUT_SECS: u64 = 5;
/// Env var to override the mirror reachability timeout (seconds).
const MIRROR_REACHABILITY_TIMEOUT_ENV: &str = "BROWSER4_CLI_MIRROR_CHECK_TIMEOUT_SECS";
/// Number of bytes to download from each mirror during speed tests (10 MB).
const SPEED_TEST_PROBE_BYTES: u64 = 10 * 1024 * 1024;
/// Default per-mirror timeout for speed-test downloads (seconds).
const MIRROR_SPEED_TEST_TIMEOUT_SECS: u64 = 30;
/// Env var to override the speed-test per-mirror timeout (seconds).
const MIRROR_SPEED_TEST_TIMEOUT_ENV: &str = "BROWSER4_CLI_MIRROR_SPEED_TEST_TIMEOUT_SECS";
/// Default TTL for a cached mirror preference (24 hours).
const MIRROR_PREFERENCE_TTL_SECS: u64 = 86400;
/// Env var to override the mirror preference TTL (seconds).
const MIRROR_PREFERENCE_TTL_ENV: &str = "BROWSER4_CLI_MIRROR_PREFERENCE_TTL_SECS";
/// Env var to override the download timeout (seconds).  Default: 1800 (30 min).
const DOWNLOAD_TIMEOUT_ENV: &str = "BROWSER4_CLI_DOWNLOAD_TIMEOUT_SECS";
/// Env var to disable speed testing (set to "1") — forces TCP-only fallback.
const DISABLE_MIRROR_SPEED_TEST_ENV: &str = "BROWSER4_CLI_DISABLE_MIRROR_SPEED_TEST";
/// Name of the mirror preference cache file inside the runtime cache dir.
const MIRROR_PREFERENCE_CACHE_FILE: &str = "mirror-preference.json";
/// Name of the lock directory used to serialise concurrent install/upgrade runs.
const INSTALL_LOCK_DIR_NAME: &str = ".install.lock";
/// Maximum time to wait for a concurrent install/upgrade to finish (seconds).
const INSTALL_LOCK_TIMEOUT_SECS: u64 = 300;
const ROOT_SEARCH_START_DIR_ENV: &str = "BROWSER4_CLI_INVOKE_DIR";
/// Absolute path of the CLI binary that launched the backend.
///
/// `b4.run` resolves `browser4-cli` as a subprocess of the backend, preferring
/// the copy shipped in the runtime bundle's `bin/`.  A dev bundle can ship a
/// much older binary than the checkout the user just built — observed as a
/// 4.14.0-rc.6 CLI panicking on `attach --extension msedge` and connecting a
/// bare `--extension` to Chrome — so the launcher pins the child to the binary
/// that started this server.  Read by `CliBinaryResolver`.
pub const CLI_BIN_ENV: &str = "BROWSER4_CLI_BIN";
/// When set to `1`, `true`, `yes`, or `on`, forces the CLI to download the
/// Browser4 runtime bundle from a remote release instead of building it from
/// a local Browser4 repository checkout.  Useful in environments where
/// Maven / jlink are unavailable or unreliable (e.g. CI behind a proxy).
const FORCE_REMOTE_BUNDLE_ENV: &str = "BROWSER4_CLI_FORCE_REMOTE_BUNDLE";
/// When set to `1`, `true`, `yes`, or `on`, forces the CLI to rebuild the
/// Browser4 runtime bundle from source even if the build artifacts already
/// exist.  Useful in development when the source code has changed but cached
/// artifacts appear up-to-date.  Public so the e2e harness can assert that
/// `--force-rebuild-bundle` sets the variable this code actually reads.
pub const FORCE_REBUILD_BUNDLE_ENV: &str = "BROWSER4_CLI_FORCE_REBUILD_BUNDLE";
/// When set to `1`, `true`, `yes`, or `on`, disables the plugin warm restart:
/// the CLI will no longer restart a running local server when the contents of
/// its `plugins/` directory change since the server was started.  Plugins then
/// only take effect after a manual restart, as before.
const DISABLE_PLUGIN_WARM_RESTART_ENV: &str = "BROWSER4_CLI_DISABLE_PLUGIN_WARM_RESTART";
/// When set to `1`, `true`, `yes`, or `on`, disables the JVM AOT cache
/// (JEP 483/515) training step entirely and skips attaching any trained cache
/// when launching the server.  Useful in CI / test harnesses that must not
/// spawn background training JVMs or attach caches; the server then starts
/// without AOT acceleration.
const DISABLE_AOT_CACHE_ENV: &str = "BROWSER4_CLI_DISABLE_AOT_CACHE";
/// Name of the plugins fingerprint store inside the CLI state dir.  Records,
/// per port, the plugins directory the server was launched with and a
/// fingerprint of its JAR set at launch time.
const PLUGINS_FINGERPRINT_FILE_NAME: &str = "server-plugins-fingerprint.json";
/// Graceful-stop timeout for the plugin warm restart (ms).
const PLUGIN_WARM_RESTART_STOP_TIMEOUT_MS: u64 = 15_000;
/// Poll interval while waiting for the old server to exit before a warm
/// restart (ms).
const PLUGIN_WARM_RESTART_STOP_POLL_MS: u64 = 250;
/// When set to `1`, `true`, `yes`, or `on`, dev mode starts the server against
/// the existing local runtime bundle even though it does not match the
/// checked-out sources.
///
/// This is the ONLY opt-out from the default "dev mode runs the checked-out
/// code" rule: without it a stale bundle is a hard startup failure, because a
/// backend that silently predates the checkout invalidates every test run made
/// against it.  Note that this is not the same lever as
/// `BROWSER4_CLI_FORCE_REBUILD_BUNDLE` ("rebuild now"): this one means "run the
/// old build anyway".  Public so the e2e harness can assert agreement on the
/// name this code actually reads.
pub const ALLOW_STALE_BUNDLE_ENV: &str = "BROWSER4_CLI_ALLOW_STALE_BUNDLE";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuntimeBundleArchiveKind {
    Zip,
    TarGz,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuntimeBundlePlatform {
    WindowsX64,
    LinuxX64,
    MacOsX64,
    MacOsArm64,
}

impl RuntimeBundlePlatform {
    fn asset_name(self) -> String {
        match self {
            RuntimeBundlePlatform::WindowsX64 => "browser4-bundle-runtime-windows-x64.zip",
            RuntimeBundlePlatform::LinuxX64 => "browser4-bundle-runtime-linux-x64.tar.gz",
            RuntimeBundlePlatform::MacOsX64 => "browser4-bundle-runtime-darwin-x64.tar.gz",
            RuntimeBundlePlatform::MacOsArm64 => "browser4-bundle-runtime-darwin-arm64.tar.gz",
        }
        .to_string()
    }

    fn archive_kind(self) -> RuntimeBundleArchiveKind {
        match self {
            RuntimeBundlePlatform::WindowsX64 => RuntimeBundleArchiveKind::Zip,
            RuntimeBundlePlatform::LinuxX64
            | RuntimeBundlePlatform::MacOsX64
            | RuntimeBundlePlatform::MacOsArm64 => RuntimeBundleArchiveKind::TarGz,
        }
    }

    /// The directory name inside `_work/` — the asset name without the archive
    /// extension (e.g. `browser4-bundle-runtime-windows-x64`).
    fn bundle_dir_name(self) -> String {
        let asset = self.asset_name();
        if let Some(name) = asset.strip_suffix(".zip") {
            name.to_string()
        } else if let Some(name) = asset.strip_suffix(".tar.gz") {
            name.to_string()
        } else {
            asset
        }
    }

    /// Build script filename relative to `browser4-apps/browser4-bundle/`.
    fn build_script_name(self) -> &'static str {
        "build-runtime-bundle.ps1"
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstalledBrowser4RuntimeMetadata {
    pub tag: String,
    pub asset_name: String,
    pub download_url: String,
    pub installed_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledBrowser4Runtime {
    pub tag: String,
    pub asset_name: String,
    pub download_url: String,
    pub install_dir: PathBuf,
    pub lib_dir: PathBuf,
    pub jar_path: PathBuf,
    pub java_path: PathBuf,
    pub reused_existing: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DownloadedFile {
    final_url: String,
    bytes_written: u64,
}

// ---------------------------------------------------------------------------
// Release metadata — used to resolve the latest version tag from mirrors
// that publish a `latest-release.json` file (Aliyun OSS, custom mirrors).
// ---------------------------------------------------------------------------

/// Minimal representation of the `latest-release.json` file published by
/// release workflows.  Contains only public, non-sensitive fields.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct LatestReleaseInfo {
    pub(crate) tag: String,
    #[serde(default)]
    pub(crate) version: Option<String>,
    #[serde(default)]
    pub(crate) published_at: Option<String>,
    #[serde(default)]
    pub(crate) release_url: Option<String>,
    #[serde(default)]
    assets: Vec<ReleaseAssetInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ReleaseAssetInfo {
    name: String,
    #[serde(default)]
    size: Option<u64>,
}

// ---------------------------------------------------------------------------
// Download mirror configuration
// ---------------------------------------------------------------------------

/// A single download mirror entry.
///
/// Each mirror provides a `base_url` that hosts release assets.  Tagged
/// downloads always use `<base_url>/download/<tag>/<asset>`.  For the
/// latest release the URL is `<base_url>/<latest_path>/<asset>`, where
/// `latest_path` defaults to `latest/download` (GitHub Releases layout).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct DownloadMirror {
    /// Human-readable name shown in log messages (e.g. "github", "aliyun-oss").
    name: String,
    /// Base URL for release downloads (e.g. `https://github.com/platonai/Browser4/releases`).
    base_url: String,
    /// Whether this mirror supports resolving the latest release without an
    /// explicit tag.  When `false`, "latest" downloads must resolve the tag
    /// before constructing the download URL (e.g. via a release-metadata
    /// endpoint or user-supplied `--tag`).
    #[serde(default)]
    supports_latest_resolution: bool,
    /// Path segment inserted between `base_url` and `asset_name` for latest
    /// downloads.  Defaults to `latest/download` (GitHub Releases layout).
    /// Mirrors that use a different layout (e.g. Aliyun OSS uses
    /// `download/latest`) can override this.
    #[serde(default)]
    latest_path: Option<String>,
}

/// Top-level structure of the mirrors.json config file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct MirrorsConfig {
    mirrors: Vec<DownloadMirror>,
}

/// Result of a single-mirror speed test.
#[derive(Debug, Clone)]
struct SpeedTestResult {
    mirror: DownloadMirror,
    #[allow(dead_code)]
    duration: Duration,
    #[allow(dead_code)]
    bytes_downloaded: u64,
    /// Throughput in bytes per second (higher is better).
    speed_bps: f64,
}

/// Cached mirror preference written to disk so we can skip re-testing on every
/// install.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct MirrorPreference {
    /// The mirror that was fastest during the last speed test.
    selected_mirror: DownloadMirror,
    /// When the speed test was performed (UTC, RFC 3339).
    tested_at: String,
    /// Measured throughput in bytes per second.
    download_speed_bps: u64,
}

/// Built-in default mirrors used when no config file exists.
fn builtin_mirrors() -> Vec<DownloadMirror> {
    builtin_mirrors_for_locale(is_china_locale())
}

/// Return the built-in mirror list, optionally placing the Aliyun OSS mirror
/// first when the caller knows the user is in China mainland.
fn builtin_mirrors_for_locale(china_locale: bool) -> Vec<DownloadMirror> {
    let mut mirrors = vec![
        DownloadMirror {
            name: "github".to_string(),
            base_url: "https://github.com/platonai/Browser4/releases".to_string(),
            supports_latest_resolution: true,
            latest_path: None,
        },
        DownloadMirror {
            name: "aliyun-oss".to_string(),
            base_url: "https://browser4.oss-cn-beijing.aliyuncs.com/releases".to_string(),
            supports_latest_resolution: true,
            latest_path: Some("download/latest".to_string()),
        },
    ];
    if china_locale {
        mirrors.swap(0, 1);
    }
    mirrors
}

/// Check whether the system locale suggests the user is in China mainland.
///
/// Uses only local environment variables and filesystem probes — no network
/// calls.  Returns `false` when all probes are ambiguous or empty, which is
/// the safe default.
fn is_china_locale() -> bool {
    // 1 — Locale environment variables (works on Linux, macOS, Git Bash/WSL
    //     on Windows, and most Docker/CI environments).
    for var in ["LC_ALL", "LANG", "LC_CTYPE", "LC_MESSAGES"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if trimmed.starts_with("zh_CN")
                || trimmed.starts_with("zh-CN")
                || trimmed.eq_ignore_ascii_case("Chinese (Simplified)_China")
            {
                return true;
            }
        }
    }

    // 2 — TZ environment variable (covers Docker/CI where locale is C but
    //     timezone is explicitly set to a China mainland zone).
    if let Ok(tz) = std::env::var("TZ") {
        if is_china_timezone(tz.trim()) {
            return true;
        }
    }

    // 3 — /etc/timezone on Debian/Ubuntu (only when TZ is not set:
    //     an explicit TZ takes precedence over the system default).
    #[cfg(unix)]
    {
        if std::env::var("TZ").is_err() {
            if let Ok(content) = std::fs::read_to_string("/etc/timezone") {
                if is_china_timezone(content.trim()) {
                    return true;
                }
            }
        }
    }

    false
}

/// Check whether `tz` is a China mainland timezone identifier.
fn is_china_timezone(tz: &str) -> bool {
    matches!(
        tz,
        "Asia/Shanghai" | "Asia/Chongqing" | "Asia/Urumqi" | "Asia/Harbin"
    )
}

/// Path to the mirror configuration file.
///
/// 1. `BROWSER4_MIRRORS_CONFIG` env var, if set and non-empty.
/// 2. `{runtime_data_dir}/mirrors.json` otherwise.
fn mirrors_config_path() -> PathBuf {
    if let Ok(env_path) = env::var(MIRRORS_CONFIG_FILE_ENV) {
        let trimmed = env_path.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    resolve_runtime_data_dir().join(MIRRORS_CONFIG_FILE_NAME)
}

/// Load the mirror list.
///
/// If `BROWSER4_RELEASES_BASE_URL` is set it takes full precedence — the
/// env var is treated as a single-mirror override and no config file is read.
///
/// Otherwise the mirrors are loaded from `mirrors.json`.  When the file is
/// missing or unreadable the built-in defaults (GitHub → Aliyun OSS) are used.
pub(crate) fn load_mirrors() -> Vec<DownloadMirror> {
    // Single-source override: BROWSER4_RELEASES_BASE_URL completely bypasses
    // the mirror system for backward compatibility.
    if let Ok(env_url) = env::var(BROWSER4_RELEASES_BASE_URL_ENV) {
        let trimmed = env_url.trim().trim_end_matches('/').to_string();
        if !trimmed.is_empty() {
            return vec![DownloadMirror {
                name: "custom".to_string(),
                base_url: trimmed,
                supports_latest_resolution: true,
                latest_path: None,
            }];
        }
    }

    let config_path = mirrors_config_path();
    match fs::read_to_string(&config_path) {
        Ok(contents) => match serde_json::from_str::<MirrorsConfig>(&contents) {
            Ok(config) if !config.mirrors.is_empty() => {
                eprintln!(
                    "Loaded {} mirror(s) from {}",
                    config.mirrors.len(),
                    config_path.display()
                );
                return config.mirrors;
            }
            Ok(_) => {
                eprintln!(
                    "Mirror config file {} has an empty mirror list; using built-in defaults.",
                    config_path.display()
                );
            }
            Err(e) => {
                eprintln!(
                    "Failed to parse mirror config {}: {}; using built-in defaults.",
                    config_path.display(),
                    e
                );
            }
        },
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // Warn when the user explicitly set BROWSER4_MIRRORS_CONFIG to a
            // path that doesn't exist — silently falling back to built-ins
            // would mean their custom mirrors are not active and they might
            // not notice.  Only be silent when no env var was set (the
            // default mirrors.json simply doesn't exist yet).
            if env::var(MIRRORS_CONFIG_FILE_ENV)
                .ok()
                .map_or(false, |v| !v.trim().is_empty())
            {
                eprintln!(
                    "Warning: {MIRRORS_CONFIG_FILE_ENV} points to {} which does not exist; \
                     using built-in defaults.",
                    config_path.display()
                );
            }
        }
        Err(e) => {
            eprintln!(
                "Cannot read mirror config {}: {}; using built-in defaults.",
                config_path.display(),
                e
            );
        }
    }

    builtin_mirrors()
}

/// Build a download URL for the given mirror, release tag, and asset name.
fn mirror_download_url(mirror: &DownloadMirror, tag: Option<&str>, asset_name: &str) -> String {
    let base = mirror.base_url.trim_end_matches('/');
    match normalize_release_tag(tag) {
        Some(tag) => format!("{base}/download/{tag}/{asset_name}"),
        None => {
            let latest = mirror.latest_path.as_deref().unwrap_or("latest/download");
            format!("{base}/{latest}/{asset_name}")
        }
    }
}

/// Check whether a mirror is reachable via a fast TCP connect to its host:443.
///
/// Parses the host from the mirror's `base_url` and attempts a single
/// `TcpStream::connect_timeout`.  This is intentionally a connectivity probe
/// rather than an HTTP round-trip — it's resilient to rate limits and
/// redirects.
fn mirror_is_reachable(mirror: &DownloadMirror) -> bool {
    use std::net::{TcpStream, ToSocketAddrs};

    let timeout_secs = env::var(MIRROR_REACHABILITY_TIMEOUT_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&s| s > 0)
        .unwrap_or(MIRROR_REACHABILITY_TIMEOUT_SECS);

    // Parse the host from the base URL.  reqwest::Url handles the scheme and
    // port extraction for us.
    let (host, port) = match reqwest::Url::parse(&mirror.base_url) {
        Ok(parsed) => {
            let host = parsed.host_str().unwrap_or("").to_string();
            if host.is_empty() {
                return false;
            }
            let port = parsed.port().unwrap_or(443);
            (host, port)
        }
        Err(_) => return false,
    };

    // Resolve the host to a SocketAddr.  Try parsing as a literal IP first
    // to avoid getaddrinfo / AI_ADDRCONFIG issues: in containerised
    // environments (Docker, GitHub Actions runners) IPv6 is often disabled
    // at the sysctl level, so getaddrinfo filters out IPv6 loopback even
    // though binding and connecting to [::1] works fine.  For hostnames
    // that need real DNS resolution we fall back to ToSocketAddrs.
    let addr: std::net::SocketAddr = {
        use std::net::{IpAddr, SocketAddr};
        if let Ok(ip) = host.parse::<IpAddr>() {
            SocketAddr::new(ip, port)
        } else {
            // Use the (host, port) tuple form of ToSocketAddrs rather than a
            // "host:port" string.  The tuple form avoids an IPv6 ambiguity:
            // reqwest strips the brackets from IPv6 addresses
            // (e.g. [::1] → ::1), so a formatted string like "::1:443" would
            // be mis-parsed as a bare IPv6 address with the port becoming the
            // last hextet.
            match (host.as_str(), port)
                .to_socket_addrs()
                .ok()
                .and_then(|mut a| a.next())
            {
                Some(addr) => addr,
                None => return false,
            }
        }
    };

    let timeout = Duration::from_secs(timeout_secs);
    match TcpStream::connect_timeout(&addr, timeout) {
        Ok(_) => true,
        Err(_) => false,
    }
}

/// Select the first reachable mirror from the list.
///
/// If no mirror is reachable, returns the first mirror anyway so the user
/// gets a clear download error rather than a confusing "no mirrors" message.
fn select_reachable_mirror(mirrors: &[DownloadMirror]) -> (&DownloadMirror, bool) {
    for mirror in mirrors {
        if mirror_is_reachable(mirror) {
            return (mirror, true);
        }
        eprintln!(
            "Mirror '{}' is unreachable; trying next mirror...",
            mirror.name
        );
    }
    // All mirrors failed the reachability check — fall back to the first
    // mirror so the download attempt produces a clear HTTP error.
    let fallback = &mirrors[0];
    eprintln!(
        "No mirror is reachable. Falling back to '{}' (download may fail).",
        fallback.name
    );
    (fallback, false)
}

// ---------------------------------------------------------------------------
// Mirror preference cache (persists the fastest mirror across install runs)
// ---------------------------------------------------------------------------

/// Normalize a mirror base URL for comparison purposes, stripping the
/// trailing slash so that `https://example.com/releases` and
/// `https://example.com/releases/` are treated as the same mirror.
fn normalize_base_url_for_comparison(url: &str) -> &str {
    url.trim_end_matches('/')
}

/// Path to the mirror preference cache file.
fn mirror_preference_cache_path() -> PathBuf {
    resolve_runtime_cache_dir().join(MIRROR_PREFERENCE_CACHE_FILE)
}

/// Load the cached mirror preference.
///
/// Returns `None` when the file is missing, corrupt, the cached mirror is no
/// longer in the provided mirror list, or the preference has expired.
fn load_mirror_preference(mirrors: &[DownloadMirror]) -> Option<MirrorPreference> {
    let path = mirror_preference_cache_path();
    let contents = fs::read_to_string(&path).ok()?;
    let pref: MirrorPreference = serde_json::from_str(&contents).ok()?;
    // Validate: the cached mirror must be in the current mirror list.
    // Normalize trailing slashes so that a trivial config change (e.g.
    // adding or removing a trailing / in mirrors.json) doesn't silently
    // invalidate a valid cached preference.
    if !mirrors.iter().any(|m| {
        normalize_base_url_for_comparison(&m.base_url)
            == normalize_base_url_for_comparison(&pref.selected_mirror.base_url)
    }) {
        eprintln!(
            "Cached mirror '{}' is not in the current mirror list; ignoring.",
            pref.selected_mirror.name
        );
        return None;
    }
    Some(pref)
}

/// Check whether a cached mirror preference is still within its TTL.
fn is_mirror_preference_valid(pref: &MirrorPreference) -> bool {
    let ttl_secs = env::var(MIRROR_PREFERENCE_TTL_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&s| s > 0)
        .unwrap_or(MIRROR_PREFERENCE_TTL_SECS);

    match chrono::DateTime::parse_from_rfc3339(&pref.tested_at) {
        Ok(tested_at) => {
            let tested_at_utc: chrono::DateTime<chrono::Utc> = tested_at.into();
            let elapsed = chrono::Utc::now().signed_duration_since(tested_at_utc);
            elapsed.num_seconds() >= 0 && elapsed.num_seconds() < ttl_secs as i64
        }
        Err(_) => {
            // Unparseable timestamp — treat as invalid.
            false
        }
    }
}

/// Atomically save a mirror preference to the cache file.
fn save_mirror_preference(pref: &MirrorPreference) {
    let path = mirror_preference_cache_path();
    if let Some(parent) = path.parent() {
        if let Err(e) = fs::create_dir_all(parent) {
            eprintln!("  (skipping mirror cache: cannot create cache dir: {e})");
            return;
        }
    }
    // Write atomically via temp file + rename.
    let tmp_path = path.with_extension("json.tmp");
    match serde_json::to_string_pretty(pref) {
        Ok(json) => {
            if let Err(e) = fs::write(&tmp_path, &json) {
                eprintln!("  (skipping mirror cache: write failed: {e})");
                return;
            }
            if let Err(e) = fs::rename(&tmp_path, &path) {
                eprintln!("  (skipping mirror cache: rename failed: {e})");
                let _ = fs::remove_file(&tmp_path);
            }
        }
        Err(e) => eprintln!("  (skipping mirror cache: serialization failed: {e})"),
    }
}

/// Delete the mirror preference cache file.
fn delete_mirror_preference_cache() {
    let path = mirror_preference_cache_path();
    let _ = fs::remove_file(&path);
}

// ---------------------------------------------------------------------------
// Mirror speed testing
// ---------------------------------------------------------------------------

/// Run speed tests against all mirrors concurrently and return results sorted
/// by speed (fastest first).
///
/// Each mirror is probed by downloading the first `SPEED_TEST_PROBE_BYTES` of
/// the runtime bundle asset via an HTTP Range request.  This keeps the probe
/// small (~10 MB) while exercising the same CDN endpoints that will serve the
/// full download.
///
/// Returns an empty `Vec` when every mirror fails or speed testing is disabled
/// via `BROWSER4_CLI_DISABLE_MIRROR_SPEED_TEST`.
async fn run_speed_tests(mirrors: &[DownloadMirror], tag: Option<&str>) -> Vec<SpeedTestResult> {
    // Honour the disable flag.
    if env::var(DISABLE_MIRROR_SPEED_TEST_ENV).ok().as_deref() == Some("1") {
        return vec![];
    }

    let timeout_secs = env::var(MIRROR_SPEED_TEST_TIMEOUT_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&s| s > 0)
        .unwrap_or(MIRROR_SPEED_TEST_TIMEOUT_SECS);

    // Resolve the runtime bundle asset name for the current platform so we
    // probe the exact same CDN path that the full download will use.
    let platform = match detect_current_runtime_bundle_platform() {
        Ok(p) => p,
        Err(_) => return vec![],
    };
    let asset_name = platform.asset_name();

    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("Failed to create HTTP client for speed tests: {e}");
            return vec![];
        }
    };

    // Fire all speed tests concurrently — serial fallback would make the total
    // latency the sum of all mirror timeouts (worst case).
    let mut handles = Vec::new();
    for mirror in mirrors {
        // When the user wants "latest" but this mirror doesn't support
        // /latest/download/ redirects, skip the speed test — it would
        // always 404.  The mirror can still be used when the user passes
        // an explicit --tag; TCP reachability covers the connectivity
        // check in that case.
        if tag.is_none() && !mirror.supports_latest_resolution {
            eprintln!(
                "  Skipping speed test for '{}' (does not support /latest/download/).",
                mirror.name
            );
            continue;
        }

        // Use the user-requested tag for the speed test when available so
        // the probe hits the exact CDN path that the full download will use.
        let url = mirror_download_url(mirror, tag, &asset_name);
        let client = client.clone();
        let mirror = mirror.clone();

        handles.push(tokio::spawn(async move {
            eprintln!("  Speed-testing mirror '{}'...", mirror.name);
            let start = Instant::now();

            let range_header = format!("bytes=0-{}", SPEED_TEST_PROBE_BYTES - 1);
            match client.get(&url).header("Range", &range_header).send().await {
                Ok(response) => {
                    let status = response.status();
                    // Accept 206 (Partial Content — Range honoured) and 200
                    // (server ignored Range header and sent the full asset).
                    if !status.is_success()
                        && status != reqwest::StatusCode::PARTIAL_CONTENT
                        && status != reqwest::StatusCode::OK
                    {
                        eprintln!(
                            "  Mirror '{}' speed test failed: HTTP {}",
                            mirror.name, status
                        );
                        return None;
                    }
                    match response.bytes().await {
                        Ok(bytes) => {
                            let elapsed = start.elapsed();
                            let speed_bps = if elapsed.as_secs_f64() > 0.0 {
                                bytes.len() as f64 / elapsed.as_secs_f64()
                            } else {
                                bytes.len() as f64
                            };
                            eprintln!(
                                "  Mirror '{}' speed: {:.2} MB/s ({:.0} ms for {} bytes)",
                                mirror.name,
                                speed_bps / 1_048_576.0,
                                elapsed.as_secs_f64() * 1000.0,
                                bytes.len()
                            );
                            Some(SpeedTestResult {
                                mirror,
                                duration: elapsed,
                                bytes_downloaded: bytes.len() as u64,
                                speed_bps,
                            })
                        }
                        Err(e) => {
                            eprintln!(
                                "  Mirror '{}' speed test failed (body read): {e}",
                                mirror.name
                            );
                            None
                        }
                    }
                }
                Err(e) => {
                    if e.is_timeout() {
                        eprintln!(
                            "  Mirror '{}' speed test timed out after {}s",
                            mirror.name, timeout_secs
                        );
                    } else {
                        eprintln!("  Mirror '{}' speed test failed: {e}", mirror.name);
                    }
                    None
                }
            }
        }));
    }

    let mut results: Vec<SpeedTestResult> = Vec::new();
    for handle in handles {
        match handle.await {
            Ok(Some(result)) => results.push(result),
            Ok(None) => {} // This mirror failed — skip it.
            Err(join_err) => {
                eprintln!("  Speed test task panicked: {join_err}");
            }
        }
    }

    // Sort descending by speed (fastest first).
    results.sort_by(|a, b| {
        b.speed_bps
            .partial_cmp(&a.speed_bps)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    results
}

/// Select the best mirror for the runtime download.
///
/// Decision order:
/// 1. Cached preference (if valid and the mirror is still in the list).
/// 2. Concurrent speed tests across all mirrors.
/// 3. TCP reachability fallback (when all speed tests fail).
///
/// Returns `(selected_mirror, was_speed_tested)` — the caller uses
/// `was_speed_tested` to decide whether to invalidate the cache and retry on
/// download failure.
async fn select_best_mirror<'a>(
    mirrors: &'a [DownloadMirror],
    tag: Option<&str>,
) -> (&'a DownloadMirror, bool) {
    // --- cached preference ---
    if let Some(pref) = load_mirror_preference(mirrors) {
        if is_mirror_preference_valid(&pref) {
            if let Some(mirror) = mirrors.iter().find(|m| {
                normalize_base_url_for_comparison(&m.base_url)
                    == normalize_base_url_for_comparison(&pref.selected_mirror.base_url)
            }) {
                eprintln!(
                    "Using cached mirror '{}' (tested at {}, {:.2} MB/s)",
                    mirror.name,
                    &pref.tested_at[..19.min(pref.tested_at.len())],
                    pref.download_speed_bps as f64 / 1_048_576.0
                );
                return (mirror, true);
            }
        }
    }

    // --- speed tests ---
    let results = run_speed_tests(mirrors, tag).await;

    if results.is_empty() {
        eprintln!("All speed tests failed; falling back to TCP reachability check.");
        return select_reachable_mirror(mirrors);
    }

    // Cache the best result for future runs.
    let best = &results[0];
    let pref = MirrorPreference {
        selected_mirror: best.mirror.clone(),
        tested_at: chrono::Utc::now().to_rfc3339(),
        download_speed_bps: best.speed_bps as u64,
    };
    save_mirror_preference(&pref);

    let idx = mirrors
        .iter()
        .position(|m| {
            normalize_base_url_for_comparison(&m.base_url)
                == normalize_base_url_for_comparison(&best.mirror.base_url)
        })
        .unwrap_or(0);
    (&mirrors[idx], true)
}

/// Capture process startup cwd once for Browser4 root discovery.
///
/// We only set this when the caller did not already provide an override,
/// so tests and advanced invocations can keep explicit control.
pub fn init_root_search_start_dir_from_startup() {
    if env::var_os(ROOT_SEARCH_START_DIR_ENV).is_some() {
        return;
    }

    if let Ok(current_dir) = env::current_dir() {
        // Rust 2024 marks process-wide env mutation as unsafe.
        unsafe {
            env::set_var(ROOT_SEARCH_START_DIR_ENV, current_dir);
        }
    }
}

/// The runtime version tag the CLI would launch for a fresh localhost server:
/// `"local"` when a repository checkout with a bundle module is detected (the
/// source-built bundle is preferred there), otherwise the installed runtime's
/// `current.tag` (e.g. `"v4.13.5"`).  Returns `None` when no version can be
/// determined (no checkout, no installed runtime) — callers then skip the
/// version check and reuse whatever server is running.
fn expected_runtime_tag() -> Option<String> {
    if !should_force_remote_bundle() {
        if let Some(root) = find_browser4_root() {
            if root.join("browser4-apps").join("browser4-bundle").is_dir() {
                return Some("local".to_string());
            }
        }
    }
    read_current_tag()
}

/// Canonicalize a runtime version string for comparison:
/// - `"v4.13.5"` → `"4.13.5"` (release tags)
/// - `"local"`, `"4.13.6-SNAPSHOT"`, `"4.13.7-rc.1"`, `""` → `"local"` (source-built bundle)
fn canonical_runtime_version(tag: &str) -> String {
    let trimmed = tag.trim().to_ascii_lowercase();
    let without_v = trimmed.strip_prefix('v').unwrap_or(&trimmed).to_string();
    if without_v.is_empty()
        || without_v == "local"
        || without_v.contains("-snapshot")
        || without_v.contains("-dev")
        || without_v.contains("-rc")
    {
        "local".to_string()
    } else {
        without_v
    }
}

/// `true` when the running server's version differs from the version this CLI
/// would launch, after canonicalization (release tags compare exactly; any
/// source-built marker — "local", "-SNAPSHOT" — compares equal to "local").
fn server_version_mismatch(actual: &str, expected: &str) -> bool {
    canonical_runtime_version(actual) != canonical_runtime_version(expected)
}

/// Probe the version reported by a running server via `GET /api/system/build`.
/// Returns `None` when the endpoint is missing or unparseable — older or
/// non-Browser4 servers — so the caller can fall back to reusing the server.
async fn probe_server_version(client: &Client, base_url: &str) -> Option<String> {
    let url = format!("{}/api/system/build", base_url.trim_end_matches('/'));
    let response = client.get(&url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body: serde_json::Value = response.json().await.ok()?;
    body.get("version").and_then(|v| v.as_str()).map(String::from)
}

/// Version of the server currently running on [port]: the version recorded in
/// the managed process registry when the CLI launched it, falling back to an
/// HTTP probe for servers the CLI did not launch (or launched before the
/// version field existed).
async fn running_server_version(client: &Client, base_url: &str, port: u16) -> Option<String> {
    if let Some(recorded) = recorded_server_version(port, None) {
        return Some(recorded);
    }
    probe_server_version(client, base_url).await
}

/// Env var the dev wrappers (`b4w.ps1` / `b4w.sh`) set so a hint can name the command the user
/// actually typed instead of `browser4-cli.exe`.
pub const INVOKE_HINT_ENV: &str = "BROWSER4_CLI_INVOKE_HINT";

/// [INVOKE_HINT_ENV] when set and non-blank, else [fallback].
///
/// The single place that reads the variable: `daemon.rs` compiles into both the library and the
/// binary, and a hint that spells the variable differently on one side would silently fall back.
pub fn invocation_hint_or(fallback: &str) -> String {
    std::env::var(INVOKE_HINT_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

/// Notice for `BROWSER4_CLI_FORCE_REBUILD_BUNDLE=1` when a server is already
/// running, or `None` when the flag is unset.
///
/// The forced rebuild lives on the server-start path only
/// ([`try_build_local_runtime_bundle`] is reached from
/// [`resolve_server_launch_spec`]), so a healthy managed server makes the flag a
/// no-op.  Saying so beats the silent skip: a user who set the flag believes a
/// rebuild happened, and then diagnoses a "stale" bundle that was never rebuilt
/// (this cost a full diagnostic cycle during the plugin fix).
///
/// Deliberately a notice rather than an auto stop/rebuild/restart: silently
/// killing a running server would throw away live browser sessions. It is also
/// deliberately **not** an error (exit code unchanged): `-Rebuild` is set by
/// habit on routine dev commands, and failing them would only teach people to
/// ignore the message. What the notice must spell out is the one thing the flag
/// cannot do — the command that follows runs against the server that is already
/// up, so its jars may predate the edit that prompted the rebuild.
fn force_rebuild_ignored_message(port: u16) -> Option<String> {
    if !should_force_rebuild_bundle() {
        return None;
    }
    // The hint names the wrapper the user typed (`./b4w.ps1 stop`), which is what they can paste
    // back; `daemon::invocation_hint_or` is shared with the binary so the env var cannot drift.
    let bin = invocation_hint_or("browser4-cli");
    Some(format!(
        "\u{26A0}  ignoring {FORCE_REBUILD_BUNDLE_ENV}=1 (b4w.ps1 `-Rebuild`): a Browser4 server is already running on port {port}.\n\
         \x20  The runtime bundle is only rebuilt when this command itself starts the server, so this run\n\
         \x20  uses the server that is up — its jars may be older than the sources you just changed.\n\
         \x20  To rebuild it now:  {bin} stop   (then re-run this command)"
    ))
}

/// Decide what to do with an existing, ready server: check for plugin
/// fingerprint changes, then (when enforcement is active) check that the
/// running backend matches the version this CLI would launch and restart it
/// on the same port when it does not.
async fn on_existing_server_ready(
    client: &Client,
    base_url: &str,
    port: u16,
    enforce_version: bool,
) -> Result<(), String> {
    // Explain the no-op before any early return: a forced rebuild cannot happen
    // while this server keeps the port.
    if let Some(notice) = force_rebuild_ignored_message(port) {
        eprintln!("{notice}");
    }

    if plugins_changed_since_server_start(port) {
        return restart_server_for_plugin_change(base_url, port).await;
    }

    if enforce_version {
        if let Some(expected) = expected_runtime_tag() {
            if let Some(actual) = running_server_version(client, base_url, port).await {
                if server_version_mismatch(&actual, &expected) {
                    return restart_server_for_version_change(base_url, port, &actual, &expected)
                        .await;
                }
            }
        }
    }

    Ok(())
}

/// Ensure a Browser4 server is running at [base_url], starting one when the
/// port is free.  When [enforce_version] is set (the URL was not explicitly
/// chosen by the user), a running server whose version differs from the
/// version this CLI would launch is restarted on the same port so the CLI
/// never talks to a stale backend by accident.
pub async fn ensure_server_running(base_url: &str, enforce_version: bool) -> Result<(), String> {
    // Skip remote servers
    if !base_url.contains("localhost") && !base_url.contains("127.0.0.1") {
        return Ok(());
    }

    let port = extract_port(base_url);
    if !is_local_port_open(base_url) {
        print_server_starting_message(port);
        let launch_spec = resolve_server_launch_spec(port).await?;
        return start_server(&launch_spec, base_url, port).await;
    }

    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        // Disable the proxy for the readiness probe (see the comment in
        // `start_server`): reqwest honours HTTP(S)_PROXY but not NO_PROXY, so
        // probing localhost would otherwise go through the proxy and stall.
        .no_proxy()
        .build()
        .map_err(|e| e.to_string())?;

    match probe_server_state(&client, base_url).await {
        ServerState::Ready => {
            return on_existing_server_ready(&client, base_url, port, enforce_version).await;
        }
        ServerState::Starting(_) => {
            return wait_for_server_ready(&client, base_url, EXISTING_SERVER_READY_TIMEOUT, None)
                .await;
        }
        ServerState::Unreachable(error) => {
            // Port is open but the health endpoint didn't answer.  The
            // server may be mid-startup (TCP bound, HTTP not ready).
            // Wait a short grace period and retry once before assuming
            // the port holder is not a Browser4 server.
            eprintln!(
                "Port {} is open but the health check failed ({}); retrying in 3 s...",
                port,
                truncate_status_for_log(&error),
            );
            tokio::time::sleep(Duration::from_secs(3)).await;
            match probe_server_state(&client, base_url).await {
                ServerState::Ready => {
                    return on_existing_server_ready(&client, base_url, port, enforce_version).await;
                }
                ServerState::Starting(_) => {
                    return wait_for_server_ready(
                        &client,
                        base_url,
                        EXISTING_SERVER_READY_TIMEOUT,
                        None,
                    )
                    .await;
                }
                ServerState::Unreachable(_) => {
                    eprintln!(
                        "Port {} is still unreachable after retry; starting a new server.",
                        port
                    );
                }
            }
        }
    }

    print_server_starting_message(port);

    let launch_spec = resolve_server_launch_spec(port).await?;

    start_server(&launch_spec, base_url, port).await
}

pub fn extract_port(base_url: &str) -> u16 {
    if let Ok(url) = reqwest::Url::parse(base_url) {
        url.port().unwrap_or(18182)
    } else {
        18182
    }
}

// ---------------------------------------------------------------------------
// Development-mode ports: one backend per checkout
// ---------------------------------------------------------------------------
//
// Several Browser4 checkouts (4.13, 4.14, worktrees, …) are routinely used side
// by side.  A single fixed port would make the second checkout either adopt the
// first checkout's backend or fail to bind, and a single shared CLI state file
// would make the two flip each other's `baseUrl` (and therefore each other's
// sessions) on every command.  Development mode fixes both:
//
//   * every checkout gets its own state namespace
//     (`~/.browser4/workspaces/<checkout>-<hash>/`, see `state.rs`), and
//   * every checkout gets its own backend port, allocated by scanning upward
//     from `DEV_SERVER_PORT_START` and skipping ports that are already taken.
//
// Production installs are untouched: they keep the documented 18182 default and
// the flat `~/.browser4` state.

/// First port a development checkout tries for its backend.  Chosen far from
/// the production default (18182) so a dev server and an installed server can
/// run at the same time without colliding.
pub const DEV_SERVER_PORT_START: u16 = 8282;

/// How many consecutive ports the development allocator scans before giving
/// up (8282–8313).
pub const DEV_SERVER_PORT_SCAN_LIMIT: u16 = 32;

/// Timeout for a single loopback probe during port allocation.
///
/// This budget is the per-command price of the development-mode port decision,
/// so it is deliberately tiny. A listening loopback socket completes the TCP
/// handshake in kernel time (sub-millisecond), so "no answer within this budget"
/// already meant "not ours" long before the number was lowered. What it costs is
/// the opposite case: on a host whose loopback filters SYNs, a *closed* port only
/// reports ECONNREFUSED after ~2 s (measured here), so every probe of a free port
/// burns the whole budget. At 250 ms that was the 256 ms that every development
/// command paid inside a checkout (evaluation §12.5, E-3); at 30 ms it is noise.
/// Reuse of a port this workspace already owns no longer probes at all (see
/// `dev_port_is_usable`).
const DEV_PORT_PROBE_TIMEOUT: Duration = Duration::from_millis(30);

static DEV_WORKSPACE_ROOT: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();

/// Root of the Browser4 repository checkout the CLI was invoked from, or
/// `None` for installed/production runs.
///
/// `BROWSER4_CLI_FORCE_REMOTE_BUNDLE` disables development mode entirely: that
/// switch already forces the released runtime, so the CLI must then keep
/// production ports and state as well.
pub fn dev_workspace_root() -> Option<PathBuf> {
    DEV_WORKSPACE_ROOT
        .get_or_init(|| {
            if should_force_remote_bundle() {
                return None;
            }
            find_browser4_root()
        })
        .clone()
}

/// True when the CLI runs from a Browser4 source checkout.
pub fn is_dev_mode() -> bool {
    dev_workspace_root().is_some()
}

/// Stable, filesystem-safe state-directory name for [root]: the checkout
/// directory name plus a short hash of its absolute path, so two checkouts
/// that share a folder name still get separate state namespaces.
pub fn workspace_state_slug(root: &Path) -> String {
    let canonical = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let normalized = normalize_jvm_windows_path_text(&canonical.to_string_lossy());
    let name = canonical
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("workspace");
    let sanitized: String = name
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || ch == '.' {
                ch
            } else {
                '-'
            }
        })
        .take(48)
        .collect();
    format!("{}-{:08x}", sanitized, fnv1a_32(normalized.as_bytes()))
}

/// FNV-1a (32-bit).  Implemented locally so the slug stays byte-for-byte
/// stable across Rust releases — `DefaultHasher` explicitly does not.
fn fnv1a_32(bytes: &[u8]) -> u32 {
    let mut hash: u32 = 0x811c_9dc5;
    for byte in bytes {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

/// True when a TCP listener accepts connections on `127.0.0.1:port`.
fn is_tcp_port_in_use(port: u16) -> bool {
    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    TcpStream::connect_timeout(&addr, DEV_PORT_PROBE_TIMEOUT).is_ok()
}

/// True when [port] is usable by this checkout: nothing is listening, or the
/// listener is a Browser4 server this checkout started (registry entry with a
/// live PID — the registry itself is per-workspace).
///
/// The registry is consulted first and *replaces* the TCP probe when it answers:
/// a live entry proves the port is ours, and reading it is a small local JSON
/// file (sub-millisecond), while the probe costs a full timeout on a host that
/// filters loopback SYNs (E-3). Every `b4.run` inside a development checkout goes
/// through this function, so the difference is per-action.
fn dev_port_is_usable(port: u16) -> bool {
    let ours = crate::managed_processes::managed_port_has_live_server(port);
    if crate::timing::tracing() {
        crate::timing::mark(&format!("port-{port}-registry"));
    }
    if ours {
        return true;
    }
    let in_use = is_tcp_port_in_use(port);
    if crate::timing::tracing() {
        crate::timing::mark(&format!("port-{port}-connect"));
    }
    !in_use
}

/// First port in `DEV_SERVER_PORT_START..+DEV_SERVER_PORT_SCAN_LIMIT` that this
/// workspace may bind, or `None` when the whole range is taken.
fn first_available_dev_port() -> Option<u16> {
    (0..DEV_SERVER_PORT_SCAN_LIMIT)
        .map(|offset| DEV_SERVER_PORT_START + offset)
        .find(|port| dev_port_is_usable(*port))
}

/// Loopback port of [base_url], or `None` when the URL is not a loopback one
/// (a remote server, or something unparseable).
///
/// Public because `stop` uses it to decide whether the resolved server URL can
/// name a *local* backend at all.
pub fn local_backend_port(base_url: &str) -> Option<u16> {
    let parsed = reqwest::Url::parse(base_url).ok()?;
    if !is_loopback_base_url(&parsed) {
        return None;
    }
    Some(parsed.port().unwrap_or(18182))
}

/// True when [parsed] points at a loopback host — i.e. a backend on this
/// machine rather than a remote server.
fn is_loopback_base_url(parsed: &reqwest::Url) -> bool {
    match parsed.host_str() {
        Some("localhost") => true,
        // IPv6 literals arrive bracketed (`[::1]`) from `Url::host_str`.
        Some(host) => host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false),
        None => false,
    }
}

/// True when [port] belongs to the development port range.
fn is_dev_port(port: u16) -> bool {
    (DEV_SERVER_PORT_START..DEV_SERVER_PORT_START + DEV_SERVER_PORT_SCAN_LIMIT).contains(&port)
}

/// True when [port] is a privileged port (below 1024).
///
/// A development backend can never own one: on Unix binding it needs root, and
/// the allocator only ever hands out [`DEV_SERVER_PORT_START`]-and-up.  A
/// recorded loopback URL on such a port is therefore corrupt state — it was
/// never produced by this CLI and must not be honoured forever (a workspace
/// whose state file recorded `http://127.0.0.1:1` kept starting its backend on
/// port 1 and reporting that as its server URL).
fn is_privileged_port(port: u16) -> bool {
    port < 1024
}

/// Why [`decide_dev_base_url`] returned the URL it did — so `status` can show
/// where the resolved URL came from instead of leaving a stale value
/// undiagnosable without reading the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DevBaseUrlDecision {
    /// The recorded URL was reused: a dev port still free/ours, or an explicit
    /// server (remote host, non-dev port) that is always honoured.
    ReusedRecorded,
    /// The recorded URL was rejected as stale and a free dev port was allocated.
    Allocated,
    /// The whole dev range is taken; the recorded URL is the only remaining option.
    FellBackToRecorded,
}

/// Decide which backend URL a development checkout should talk to.
///
/// * No state recorded yet (`has_state == false`) → allocate the first free
///   port at or above [`DEV_SERVER_PORT_START`], so a second checkout landing
///   on an occupied 8282 moves to 8283 instead of adopting the neighbour's
///   backend.
/// * A previously recorded dev port → reuse it while it is free or still held
///   by this checkout's own server (sticky across restarts); re-allocate when
///   another workspace has taken it over.
/// * A recorded loopback URL on a privileged port (below 1024) → stale beyond
///   repair: a dev backend cannot own such a port, so re-allocate rather than
///   staying stuck on the bad value forever.
/// * Anything else (a remote host, an explicit `--server`, a non-privileged
///   loopback port such as the production 18182) → honoured untouched.
/// Core of the development-mode URL decision; the port probes are injected so
/// the decision table can be unit-tested without touching real ports.  Returns
/// the URL plus *why* it was chosen.
fn decide_dev_base_url(
    recorded: &str,
    has_state: bool,
    is_usable: &dyn Fn(u16) -> bool,
    first_available: &dyn Fn() -> Option<u16>,
) -> (String, DevBaseUrlDecision) {
    let recorded = recorded.trim().trim_end_matches('/');

    // A state file exists, so its URL is a recorded choice.  Everything except
    // a dev-range port that somebody else has taken over since — and a
    // privileged port no dev backend could ever own — is honoured.
    if has_state {
        if let Ok(parsed) = reqwest::Url::parse(recorded) {
            // `port_or_known_default` (not `port`) so `http://127.0.0.1:80` and
            // a bare `http://127.0.0.1` both resolve to their effective port
            // instead of silently falling back to the production default.
            let port = parsed.port_or_known_default().unwrap_or(18182);
            let privileged_loopback = is_loopback_base_url(&parsed) && is_privileged_port(port);
            if !privileged_loopback
                && (!is_loopback_base_url(&parsed) || !is_dev_port(port) || is_usable(port))
            {
                return (recorded.to_string(), DevBaseUrlDecision::ReusedRecorded);
            }
        }
    }

    match first_available() {
        Some(port) => (
            format!("http://127.0.0.1:{port}"),
            DevBaseUrlDecision::Allocated,
        ),
        None => {
            // 32 checkouts with live backends — implausible, but say so loudly
            // rather than silently falling back to a port that belongs to
            // production.
            eprintln!(
                "browser4-cli: no free development port in {DEV_SERVER_PORT_START}-{}; \
                 falling back to {recorded}",
                DEV_SERVER_PORT_START + DEV_SERVER_PORT_SCAN_LIMIT - 1
            );
            (
                recorded.to_string(),
                DevBaseUrlDecision::FellBackToRecorded,
            )
        }
    }
}

/// Persist the backend URL this checkout just started, so later commands
/// resolve to the same port without re-running the allocation scan.
fn record_dev_workspace_base_url(base_url: &str) {
    let mut state = read_state(None, None);
    if state.base_url == base_url {
        return;
    }
    state.base_url = base_url.to_string();
    if let Err(error) = crate::state::write_state(&state, None, None) {
        eprintln!("browser4-cli: could not record the development server URL: {error}");
    }
}

fn print_server_starting_message(port: u16) {
    match dev_workspace_root() {
        Some(root) => {
            let name = root
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("workspace");
            eprintln!(
                "Starting Browser4 dev server for workspace '{name}' on port {port} \
                 (first launch ~10s for JVM + Spring Boot; subsequent starts faster)..."
            );
            if let Some(app_data) = workspace_app_data_path() {
                eprintln!("  workspace: {}", root.display());
                eprintln!(
                    "  app data:  {} (isolated browser profiles, data and memory)",
                    app_data.display()
                );
            }
        }
        None => {
            eprintln!("Starting Browser4 server (first launch ~10s for JVM + Spring Boot; subsequent starts faster)...");
        }
    }
}

// ---------------------------------------------------------------------------
// Development-mode app data: one backend state root per checkout
// ---------------------------------------------------------------------------
//
// Ports and CLI state keep two checkouts from talking to the same *server*, but
// the backend itself would still write everything into the shared `~/.browser4`
// (the Pulsar SDK's `AppContext.APP_DATA_DIR`, derived from `app.name`):
//
//   * `browser/chrome/...` — the Chrome `--user-data-dir`.  The default profile
//     mode is `DEFAULT`, i.e. ONE shared profile directory, so a second headed
//     browser either hits Chrome's `SingletonLock` or silently adopts the first
//     one's window and session.
//   * `data/` — embedded H2/WebDB files, which are locked by whoever opens them
//     first.
//   * `logs/`, `memory/`, `agent/`, `coworker/`, `archive/` — interleaved state.
//
// `-Dapp.data.dir` overrides `APP_DATA_DIR` (checked before the `app.name`
// fallback), so development mode points the backend at
// `<workspace-state>/app-data/`.  The one thing that must NOT be isolated is
// the user's configuration (`<APP_DATA_DIR>/config/conf-enabled` holds the LLM
// API keys), so that directory is linked back to the user-global one.

/// Subdirectory of the workspace state dir used as the backend's app data root.
const WORKSPACE_APP_DATA_DIR_NAME: &str = "app-data";

/// Name of the directory the backend reads its configuration from.
const APP_DATA_CONFIG_DIR_NAME: &str = "config";

/// Browser prototype context dir, relative to an app data root.  Every
/// `SEQUENTIAL` / `TEMPORARY` browser context is copied from this tree, which
/// is why it is shared across workspaces instead of being duplicated.
///
/// Stored as path components, not as a `"browser/chrome/prototype"` string:
/// `Path::join` would keep the forward slashes on Windows, and `cmd /C mklink`
/// then reads them as switch prefixes ("Invalid switch - chrome").
const BROWSER_PROTOTYPE_COMPONENTS: &[&str] = &["browser", "chrome", "prototype"];

/// Records which config tree a copied `config` dir was seeded from.
const CONFIG_SEED_MARKER_NAME: &str = ".seeded-from";

static WORKSPACE_APP_DATA: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();

/// App data root this checkout's backend should use, or `None` outside
/// development mode.
///
/// Pure path computation — callers that are about to *launch* a backend use
/// [`workspace_app_data_dir`], which also prepares the directory.
pub fn workspace_app_data_path() -> Option<PathBuf> {
    dev_workspace_root()?;
    Some(crate::state::resolve_default_state_dir().join(WORKSPACE_APP_DATA_DIR_NAME))
}

/// [`workspace_app_data_path`] with the directory created and the shared
/// configuration tree seeded, memoized for the lifetime of this process.
///
/// Returns `None` (and warns once) when preparation fails, in which case the
/// caller must not inject `-Dapp.data.dir` — the backend then keeps using the
/// shared `~/.browser4`, which is the pre-existing behaviour.
pub fn workspace_app_data_dir() -> Option<PathBuf> {
    WORKSPACE_APP_DATA
        .get_or_init(|| {
            let dir = workspace_app_data_path()?;
            match prepare_workspace_app_data(&dir) {
                Ok(()) => Some(dir),
                Err(error) => {
                    eprintln!(
                        "browser4-cli: warning: cannot isolate the backend app data dir ({}); \
                         falling back to the shared ~/.browser4 — parallel workspaces may \
                         contend for browser profiles",
                        error
                    );
                    None
                }
            }
        })
        .clone()
}

/// Short, regex-safe token identifying this checkout in a browser command line
/// (the workspace slug appears in its `--user-data-dir`).
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn workspace_match_token() -> Option<String> {
    Some(workspace_state_slug(&dev_workspace_root()?))
}

/// Browser data roots this checkout's backend uses, for launcher-marker scans.
pub fn workspace_browser_data_roots() -> Vec<PathBuf> {
    workspace_app_data_path()
        .map(|dir| vec![dir.join("browser").join("chrome")])
        .unwrap_or_default()
}

/// Create the app data root and make the *shared* parts of the user's setup
/// visible inside it.
fn prepare_workspace_app_data(app_data: &Path) -> Result<(), String> {
    fs::create_dir_all(app_data)
        .map_err(|e| format!("cannot create {}: {e}", app_data.display()))?;

    for entry in SHARED_APP_DATA_ENTRIES {
        let source = join_components(&production_app_data_dir(), entry.global_relative);
        let target = join_components(app_data, entry.relative);
        match entry.kind {
            SharedEntryKind::Config => seed_config_from(&source, &target)?,
            SharedEntryKind::BrowserPrototype => share_browser_prototype(&source, &target),
        }
    }
    Ok(())
}

/// Paths inside a development workspace's app data root that are *not*
/// workspace-private but linked to the user-global app data root.
///
/// Only things whose whole purpose is to be shared belong here.  Browser
/// profiles for actual sessions must NOT be shared — keeping those private is
/// what lets two workspaces run headed browsers simultaneously.
struct SharedAppDataEntry {
    /// Path components relative to the workspace app data root.
    relative: &'static [&'static str],
    /// Path components relative to the user-global app data root
    /// (`$HOME/.browser4`).
    global_relative: &'static [&'static str],
    kind: SharedEntryKind,
}

enum SharedEntryKind {
    /// Config tree: link, or copy + re-sync where links are unavailable.
    Config,
    /// Browser prototype: link only — copying a profile tree is expensive and
    /// goes stale, so a failure leaves the workspace with its own prototype.
    BrowserPrototype,
}

const SHARED_APP_DATA_ENTRIES: &[SharedAppDataEntry] = &[
    SharedAppDataEntry {
        relative: &[APP_DATA_CONFIG_DIR_NAME],
        global_relative: &[APP_DATA_CONFIG_DIR_NAME],
        kind: SharedEntryKind::Config,
    },
    SharedAppDataEntry {
        relative: BROWSER_PROTOTYPE_COMPONENTS,
        global_relative: BROWSER_PROTOTYPE_COMPONENTS,
        kind: SharedEntryKind::BrowserPrototype,
    },
];

/// Join path [components] onto [root] with the platform's separators.
fn join_components(root: &Path, components: &[&str]) -> PathBuf {
    components
        .iter()
        .fold(root.to_path_buf(), |path, part| path.join(part))
}

/// App data root a *production* backend uses.
///
/// The Pulsar SDK's `AppContext` derives `APP_DATA_DIR` from `app.name`
/// (`$HOME/.<app.name>`), and the CLI launches the backend with
/// `-Dapp.name=browser4`.  Deliberately not `resolve_global_state_dir()`: the
/// CLI state dir can be relocated with `BROWSER4_CLI_STATE_DIR` (or fall back to
/// a workspace-relative directory), while the backend's production app data
/// root stays `$HOME/.browser4` — which is where the user's configuration and
/// browser prototype actually live.
fn production_app_data_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".browser4")
}

/// Share the user-global browser prototype with this workspace.
///
/// Every `SEQUENTIAL` / `TEMPORARY` context is *copied from* the prototype, so
/// sharing it means one login/seed state on the machine instead of one per
/// checkout, and hundreds of megabytes of profile data are not duplicated.
///
/// A copy is never made: the source tree is large and a stale copy is worse
/// than no sharing, so when linking is impossible the workspace simply keeps its
/// own prototype (and the user is told).
fn share_browser_prototype(source: &Path, target: &Path) {
    if is_directory_link(target) {
        return; // already shared
    }

    if target.exists() {
        // A real directory is already there.  Replace it only when it holds no
        // files at all (the backend creates an empty prototype skeleton on
        // first launch, which is not user data); otherwise leave it alone and
        // explain how to share the global prototype.
        if !directory_contains_files(target, 0) {
            if let Err(error) = fs::remove_dir_all(target) {
                eprintln!(
                    "browser4-cli: note: cannot replace the empty prototype dir {} ({error}); \
                     this workspace keeps its own browser prototype",
                    target.display()
                );
                return;
            }
        } else {
            eprintln!(
                "browser4-cli: note: {} already holds a workspace-private browser prototype; \
                 leaving it as-is. To share the global one, move it aside and re-run \
                 (global prototype: {})",
                target.display(),
                source.display()
            );
            return;
        }
    }

    // Make sure the global prototype exists so it can be the single source.
    if !source.exists() {
        if let Err(error) = fs::create_dir_all(source) {
            eprintln!(
                "browser4-cli: note: cannot create the global browser prototype {} ({error}); \
                 this workspace keeps its own",
                source.display()
            );
            return;
        }
    }

    if let Err(error) = create_directory_link(source, target) {
        eprintln!(
            "browser4-cli: note: cannot link the shared browser prototype {target} -> {source} \
             ({error}); this workspace keeps its own prototype directory",
            target = target.display(),
            source = source.display()
        );
    }
}

/// True when [dir] contains at least one *file* anywhere below it.
///
/// Empty directories and directory skeletons (the prototype skeleton the
/// backend creates on first launch) do not count as user data, so they may be
/// replaced by a link.  Unreadable entries and cycles are treated as data —
/// the conservative answer that never deletes anything unexpected.
fn directory_contains_files(dir: &Path, depth: usize) -> bool {
    const MAX_DEPTH: usize = 8;

    if depth > MAX_DEPTH {
        return true;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return true;
    };
    for entry in entries.flatten() {
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => {
                if directory_contains_files(&entry.path(), depth + 1) {
                    return true;
                }
            }
            Ok(_) => return true,
            Err(_) => return true,
        }
    }
    false
}

/// Expose the user-global config tree at [target].
///
/// Preferred: a directory link (Windows junction / POSIX symlink) so there is
/// exactly one source of truth — editing `~/.browser4/config/conf-enabled/`
/// keeps working for every workspace, and the backend's own config rewriting
/// lands in the shared tree.  Where links are unavailable (some network or
/// exotic filesystems) the tree is copied and re-synced whenever it changes;
/// the copy is additive, so nothing the user put in the workspace copy is lost.
fn seed_config_from(source: &Path, target: &Path) -> Result<(), String> {
    if is_directory_link(target) {
        // Already linked to *some* global config dir; nothing to sync.
        return Ok(());
    }

    if !source.is_dir() {
        // Nothing configured yet — create an empty config dir so the backend
        // does not log a missing directory.
        return fs::create_dir_all(target)
            .map_err(|e| format!("cannot create {}: {e}", target.display()));
    }

    if target.exists() {
        // Seeded by an earlier copy: refresh in place.
        return sync_config_copy(source, target);
    }

    match create_directory_link(source, target) {
        Ok(()) => Ok(()),
        Err(error) => {
            eprintln!(
                "browser4-cli: note: cannot link the config directory ({}); \
                 copying {} into the workspace instead",
                error,
                source.display()
            );
            sync_config_copy(source, target)
        }
    }
}

/// True when [path] is a directory link (Windows junction/reparse point or
/// POSIX symlink) rather than a real directory.
fn is_directory_link(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Ok(meta) => meta.file_type().is_symlink() || {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
                meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
            }
            #[cfg(not(windows))]
            {
                false
            }
        },
        Err(_) => false,
    }
}

/// Create a directory link at [target] pointing to [source].
fn create_directory_link(source: &Path, target: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        // `cmd` treats a forward slash as a switch prefix, so a path such as
        // `…\app-data\browser/chrome/prototype` fails with
        // "Invalid switch - chrome".  Normalize to native backslashes.
        let native = |path: &Path| path.to_string_lossy().replace('/', "\\");
        // A junction needs no elevation (unlike a directory symlink, which
        // requires SeCreateSymbolicLinkPrivilege or Developer Mode).
        let output = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(native(target))
            .arg(native(source))
            .output()
            .map_err(|e| format!("mklink failed to start: {e}"))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(format!(
                "mklink /J exited with {}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            ))
        }
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(source, target)
            .map_err(|e| format!("symlink failed: {e}"))
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = (source, target);
        Err("directory links are not supported on this platform".to_string())
    }
}

/// Copy `source` into `target` when the source tree changed since the last
/// sync, and record what was copied in `<target>/.seeded-from`.
fn sync_config_copy(source: &Path, target: &Path) -> Result<(), String> {
    let fingerprint = config_tree_fingerprint(source);
    let marker = target.join(CONFIG_SEED_MARKER_NAME);
    let expected = format!("{}\n{}\n", source.display(), fingerprint);

    if fs::read_to_string(&marker).map(|raw| raw == expected).unwrap_or(false) {
        return Ok(());
    }

    copy_dir_recursive(source, target)?;
    fs::write(&marker, expected)
        .map_err(|e| format!("cannot record the config seed marker: {e}"))?;
    Ok(())
}

/// Cheap change detector for a config tree: path, size and mtime of every file,
/// hashed.  Only used to decide whether a copy needs refreshing.
fn config_tree_fingerprint(root: &Path) -> String {
    fn walk(dir: &Path, prefix: &str, parts: &mut Vec<String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let relative = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => walk(&path, &relative, parts),
                Ok(_) => {
                    let Ok(meta) = entry.metadata() else { continue };
                    let mtime = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_nanos())
                        .unwrap_or_default();
                    parts.push(format!("{relative}|{}|{mtime}", meta.len()));
                }
                Err(_) => {}
            }
        }
    }

    let mut parts: Vec<String> = Vec::new();
    walk(root, "", &mut parts);
    parts.sort();
    let joined = parts.join("\n");
    format!("{:08x}-{}", fnv1a_32(joined.as_bytes()), parts.len())
}

// ---- Plugins warm restart ----
//
// Runtime plugins live in `<server working dir>/plugins/*.jar` and are wired
// into the Spring context during startup (PluginClasspathEnhancer +
// AutoConfiguration.imports), so installing or removing a plugin JAR at
// runtime only takes effect after a restart.  To make that transparent, the
// CLI fingerprints the plugins directory at launch time and, on later
// commands, restarts the local server when the fingerprint has changed.  With
// the trained AOT cache (JEP 483) a restart completes in seconds, so this
// "warm restart" is cheap enough to happen automatically.

/// A recorded plugins fingerprint for one server port.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PluginsFingerprintEntry {
    pub port: u16,
    /// Absolute path of the plugins directory the server was launched with
    /// (relative to the server working directory).  Recorded so later CLI
    /// invocations recompute the fingerprint from exactly the same directory,
    /// regardless of the CLI's own cwd.
    #[serde(rename = "pluginsDir")]
    pub plugins_dir: String,
    /// Fingerprint of the plugin JAR set at server launch time.
    pub fingerprint: String,
    #[serde(rename = "recordedAt")]
    pub recorded_at: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PluginsFingerprintStore {
    entries: Vec<PluginsFingerprintEntry>,
}

fn plugins_fingerprint_file() -> PathBuf {
    resolve_default_state_dir().join(PLUGINS_FINGERPRINT_FILE_NAME)
}

fn load_plugins_fingerprint_store(path: &Path) -> PluginsFingerprintStore {
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<PluginsFingerprintStore>(&raw).ok())
        .unwrap_or_default()
}

fn save_plugins_fingerprint_store(store: &PluginsFingerprintStore, path: &Path) {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_string_pretty(store) {
        let _ = fs::write(path, json);
    }
}

/// Record the plugins fingerprint for the server just launched on [port].
///
/// Called from `start_server` after the server reports ready.  The entry is
/// keyed by port; an existing entry for the same port is replaced.
fn record_plugins_fingerprint(port: u16, plugins_dir: &Path) {
    let path = plugins_fingerprint_file();
    let mut store = load_plugins_fingerprint_store(&path);
    store.entries.retain(|e| e.port != port);
    store.entries.push(PluginsFingerprintEntry {
        port,
        plugins_dir: plugins_dir.to_string_lossy().to_string(),
        fingerprint: compute_plugins_fingerprint(plugins_dir),
        recorded_at: chrono::Utc::now().to_rfc3339(),
    });
    save_plugins_fingerprint_store(&store, &path);
}

/// Remove the recorded plugins fingerprint for [port] (e.g. when the port is
/// now owned by a server this CLI did not launch).
fn clear_plugins_fingerprint(port: u16) {
    let path = plugins_fingerprint_file();
    let mut store = load_plugins_fingerprint_store(&path);
    let before = store.entries.len();
    store.entries.retain(|e| e.port != port);
    if store.entries.len() != before {
        save_plugins_fingerprint_store(&store, &path);
    }
}

/// Compute a stable fingerprint over the plugin JARs in [plugins_dir].
///
/// Each JAR contributes its file name, size, and modification time; the list
/// is order-independent (sorted by file name).  A missing directory and an
/// empty directory produce the same fingerprint — neither contributes any
/// JAR.  Metadata-based fingerprinting keeps this cheap enough to run before
/// every command; content changes normally alter size or mtime too.
fn compute_plugins_fingerprint(plugins_dir: &Path) -> String {
    let mut jar_keys: Vec<String> = Vec::new();

    if let Ok(entries) = fs::read_dir(plugins_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("jar") {
                continue;
            }
            if !path.is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            let (size, mtime) = match fs::metadata(&path) {
                Ok(meta) => (
                    meta.len(),
                    meta.modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_nanos())
                        .unwrap_or(0),
                ),
                Err(_) => (0, 0),
            };
            jar_keys.push(format!("{name}|{size}|{mtime}"));
        }
    }

    jar_keys.sort();

    let mut digest = Sha256::new();
    digest.update(jar_keys.len().to_le_bytes());
    for key in &jar_keys {
        digest.update(key.as_bytes());
        digest.update([0u8]);
    }

    digest
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn plugin_warm_restart_disabled() -> bool {
    matches!(
        env::var(DISABLE_PLUGIN_WARM_RESTART_ENV)
            .unwrap_or_default()
            .to_lowercase()
            .as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Whether JVM AOT cache training/attachment is explicitly disabled via
/// `BROWSER4_CLI_DISABLE_AOT_CACHE`.  Mirrors [`plugin_warm_restart_disabled`].
fn aot_cache_disabled() -> bool {
    matches!(
        env::var(DISABLE_AOT_CACHE_ENV)
            .unwrap_or_default()
            .to_lowercase()
            .as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// Whether the plugins directory of the server on [port] has changed since
/// that server was launched by this CLI.
///
/// Returns false when there is no recorded entry (e.g. the server was started
/// externally, or by an older CLI) — servers this CLI did not launch are
/// never restarted.
fn plugins_changed_since_server_start(port: u16) -> bool {
    if plugin_warm_restart_disabled() {
        return false;
    }

    let entry = match load_plugins_fingerprint_store(&plugins_fingerprint_file())
        .entries
        .into_iter()
        .find(|e| e.port == port)
    {
        Some(entry) => entry,
        None => return false,
    };

    let current = compute_plugins_fingerprint(Path::new(&entry.plugins_dir));
    current != entry.fingerprint
}

/// Restart the local server on [port] so newly installed/removed plugin JARs
/// take effect, then wait for the fresh server to become ready.
///
/// Only processes registered by this CLI are stopped (see
/// `shutdown_managed_server_processes_on_port`); if the port is still open
/// afterwards it is now owned by some other server, and the restart degrades
/// to a no-op rather than launching onto an occupied port.
async fn restart_server_for_plugin_change(base_url: &str, port: u16) -> Result<(), String> {
    restart_server_on_port(
        base_url,
        port,
        "Plugins changed since the server started - restarting Browser4 server to activate them (warm restart)...",
    )
    .await
}

/// Restart the local server on [port] because the running backend's version
/// no longer matches the version this CLI would launch (e.g. the installed
/// release is running while the CLI now prefers the source-built local
/// bundle).  Same stop-and-relaunch semantics as the plugin warm restart.
async fn restart_server_for_version_change(
    base_url: &str,
    port: u16,
    actual: &str,
    expected: &str,
) -> Result<(), String> {
    restart_server_on_port(
        base_url,
        port,
        &format!(
            "Server on port {} is running version {}, but this CLI expects {} — \
             restarting it to match (the current browser session will be stopped).",
            port, actual, expected
        ),
    )
    .await
}

/// Shared stop-and-relaunch used by the plugin warm restart and the
/// version-drift restart: stop the managed server on [port], verify the port
/// is free, then launch a fresh server on the same port.
async fn restart_server_on_port(base_url: &str, port: u16, reason: &str) -> Result<(), String> {
    eprintln!("{reason}");

    let shutdown = shutdown_managed_server_processes_on_port(
        false,
        None,
        port,
        PLUGIN_WARM_RESTART_STOP_TIMEOUT_MS,
        PLUGIN_WARM_RESTART_STOP_POLL_MS,
    );
    if !shutdown.remaining_pids.is_empty() {
        return Err(format!(
            "Browser4 server on port {port} could not be stopped for the restart \
             (pids still running: {:?}). Stop it manually and re-run the command.",
            shutdown.remaining_pids
        ));
    }

    // The managed processes are gone; if the port is still open another
    // server (started outside this CLI) now owns it.  Leave it alone.
    if is_local_port_open(base_url) {
        eprintln!(
            "Port {port} is still served by a server not started by this CLI; skipping the restart."
        );
        clear_plugins_fingerprint(port);
        return Ok(());
    }

    print_server_starting_message(port);
    let launch_spec = resolve_server_launch_spec(port).await?;
    start_server(&launch_spec, base_url, port).await
}

pub fn is_local_port_open(base_url: &str) -> bool {
    match local_backend_port(base_url) {
        Some(port) => is_tcp_port_in_use(port),
        None => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ServerLaunchKind {
    Jar,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ServerLaunchSpec {
    kind: ServerLaunchKind,
    program: PathBuf,
    args: Vec<String>,
    working_dir: PathBuf,
    registry_target: PathBuf,
    description: String,
    /// Runtime version tag of the launched backend ("local" for a source-built
    /// bundle, "v4.13.5" for an installed release).  Recorded in the managed
    /// process registry so later invocations can detect version drift between
    /// the running server and the version this CLI would launch.
    version: Option<String>,
}

struct PreparedLaunchCommand {
    command: Command,
    cleanup_dir: Option<PathBuf>,
    /// Path to the Java `@argfile` the command was switched to when the
    /// fully-enumerated classpath would exceed the Windows command-line
    /// limit.  Kept for startup-log diagnostics.
    argfile: Option<PathBuf>,
}

fn detect_current_runtime_bundle_platform() -> Result<RuntimeBundlePlatform, String> {
    match (env::consts::OS, env::consts::ARCH) {
        ("windows", "x86_64") => Ok(RuntimeBundlePlatform::WindowsX64),
        ("linux", "x86_64") => Ok(RuntimeBundlePlatform::LinuxX64),
        ("macos", "x86_64") => Ok(RuntimeBundlePlatform::MacOsX64),
        ("macos", "aarch64") => Ok(RuntimeBundlePlatform::MacOsArm64),
        (os, arch) => Err(format!(
            "browser4-cli install does not yet publish a bundled Browser4 runtime for {os}/{arch}. Please install Java 25+ and use the Browser4.jar release asset instead."
        )),
    }
}

// ---------------------------------------------------------------------------
// Runtime data directory layout
// ---------------------------------------------------------------------------
//
//   {runtime_data_dir}/                  e.g. ~/.local/share/browser4/
//   ├── runtime/                         versioned installs
//   │   ├── current.tag                  plain-text file: "v4.11.0"
//   │   │                               (or symlink on Unix when possible)
//   │   ├── v4.10.0/
//   │   │   ├── lib/                     dependency JARs
//   │   │   ├── runtime/                 bundled JRE
//   │   │   ├── bin/                     launcher scripts
//   │   │   └── browser4-installation.json
//   │   └── v4.11.0/
//   │       └── ...
//   └── downloads/                       cached downloaded archives
//       └── v4.10.0/
//           └── browser4-bundle-runtime-….zip
//
// The `current.tag` file (or `current` symlink on Unix) is the single source
// of truth for which version is active.  `browser4_install_dir()` resolves it
// to the versioned directory.
// ---------------------------------------------------------------------------

/// The directory that holds versioned runtime installs.
fn runtime_versions_dir() -> PathBuf {
    resolve_runtime_data_dir().join(RUNTIME_VERSIONS_DIR_NAME)
}

/// Path to a specific versioned install directory.
pub(crate) fn versioned_install_dir(tag: &str) -> PathBuf {
    runtime_versions_dir().join(tag)
}

/// Path to the `current.tag` marker file that records the active version tag.
fn current_tag_file_path() -> PathBuf {
    runtime_versions_dir().join(CURRENT_TAG_FILE_NAME)
}

/// Read the currently active tag from the marker file.  Returns `None` when
/// no runtime has been installed yet or the file is corrupt.
///
/// When `current.tag` is missing, empty, or points to a non-existent version
/// directory, this function attempts auto-repair by scanning for versioned
/// install directories and rewriting the marker.
pub fn read_current_tag() -> Option<String> {
    let path = current_tag_file_path();
    if !path.exists() {
        return try_migrate_legacy_runtime().or_else(|| {
            // No legacy install either — try to find any versioned directory.
            find_newest_versioned_install()
        });
    }
    let raw = fs::read_to_string(&path).ok()?;
    let tag = raw.trim().to_string();
    if tag.is_empty() {
        // current.tag exists but is empty — treat as missing.
        return find_newest_versioned_install();
    }
    // Verify the versioned directory actually exists and is complete.
    let dir = versioned_install_dir(&tag);
    if !install_dir_contains_runtime(&dir) {
        // current.tag points to a non-existent or corrupt directory.
        // Try to find another valid install and repair the marker.
        return find_newest_versioned_install();
    }
    Some(tag)
}

/// Record `tag` as the currently active version.
///
/// On Unix this also attempts to create a `current` symlink for convenience,
/// but the `current.tag` file is always the authoritative source.
pub(crate) fn write_current_tag(tag: &str) -> Result<(), String> {
    let parent = runtime_versions_dir();
    fs::create_dir_all(&parent).map_err(|e| e.to_string())?;

    let tag_path = current_tag_file_path();
    fs::write(&tag_path, format!("{tag}\n")).map_err(|e| e.to_string())?;

    // Best-effort symlink on Unix for shell-friendliness.
    // Remove the existing symlink first — symlink(2) returns EEXIST when the
    // path already exists, so without this removal every call after the first
    // install would silently leave the `current` pointer stale.
    #[cfg(unix)]
    {
        let symlink_path = parent.join("current");
        let target = versioned_install_dir(tag);
        let _ = std::fs::remove_file(&symlink_path);
        let _ = std::os::unix::fs::symlink(&target, &symlink_path);
    }

    Ok(())
}

/// Whether a directory name looks like a runtime version tag (`v4.16.3`,
/// `4.16.3`, `v4.16.3-rc.1`).  Guards the pruner against deleting unrelated
/// entries such as `current`, `current.tag` or `.staging-*` directories.
fn looks_like_version_tag(name: &str) -> bool {
    let trimmed = name.trim_start_matches('v');
    let mut parts = trimmed.split('.');
    let major = parts.next().unwrap_or_default();
    let minor = parts.next().unwrap_or_default();
    !major.is_empty()
        && !minor.is_empty()
        && major.bytes().all(|b| b.is_ascii_digit())
        && minor.bytes().all(|b| b.is_ascii_digit())
}

/// Delete superseded versioned runtime installs so repeated updates do not
/// grow the user's disk usage without bound.
///
/// Keeps the newest `retain` versions plus the active `current.tag` and any
/// pending tag (a pre-downloaded runtime waiting for activation), so updating
/// can never delete the version that is about to be used.
///
/// Best-effort by design: on Windows a running backend keeps its JVM files
/// open, so deleting that version fails and is silently retried on a later
/// launch (see the call in `start_server`); a failed delete never fails an
/// install.
pub(crate) fn prune_old_runtime_versions(retain: usize) {
    let versions_dir = runtime_versions_dir();
    let Ok(entries) = fs::read_dir(&versions_dir) else {
        return;
    };

    let active = fs::read_to_string(current_tag_file_path())
        .ok()
        .map(|raw| raw.trim().to_string())
        .filter(|tag| !tag.is_empty());
    let pending = crate::update_check::load_state().pending_tag;

    let mut tags: Vec<String> = entries
        .flatten()
        .filter(|entry| entry.path().is_dir())
        .filter_map(|entry| entry.file_name().to_str().map(str::to_string))
        .filter(|name| looks_like_version_tag(name))
        .collect();
    // Newest first, so the first `retain` entries form the keep set.
    tags.sort_by(|a, b| compare_semver_tags(b, a));

    let mut keep: Vec<&str> = tags.iter().take(retain).map(String::as_str).collect();
    if let Some(tag) = active.as_deref() {
        keep.push(tag);
    }
    if let Some(tag) = pending.as_deref() {
        keep.push(tag);
    }

    for tag in &tags {
        if keep.contains(&tag.as_str()) {
            continue;
        }
        if remove_path_if_exists(&versioned_install_dir(tag)).is_ok() {
            eprintln!("Removed old Browser4 runtime {tag} to free disk space.");
        }
    }

    // Cached archives for pruned versions are dead weight too: the runtime is
    // already unpacked, so keeping the zip of a deleted version buys nothing.
    if let Ok(entries) = fs::read_dir(browser4_download_cache_dir()) {
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if !looks_like_version_tag(&name) || keep.contains(&name.as_str()) {
                continue;
            }
            let _ = remove_path_if_exists(&entry.path());
        }
    }
}

/// Resolve the currently active runtime install directory.
///
/// Reads `current.tag`, validates the versioned directory exists, and returns
/// its path.  Returns `None` when no runtime is installed.
///
/// `read_current_tag()` already performs auto-repair when `current.tag` is
/// missing, empty, or points to a corrupt/non-existent directory.  The
/// secondary check here handles the race where the directory disappears
/// between the call to `read_current_tag()` and this function.
fn resolve_current_install_dir() -> Option<PathBuf> {
    let tag = read_current_tag()?;
    let dir = versioned_install_dir(&tag);
    if install_dir_contains_runtime(&dir) {
        Some(dir)
    } else {
        // Race or corruption: the tag was valid a moment ago but the directory
        // is now broken.  Try one more repair pass.
        let _ = fs::remove_file(current_tag_file_path());
        let repaired_tag = find_newest_versioned_install()?;
        let repaired_dir = versioned_install_dir(&repaired_tag);
        if install_dir_contains_runtime(&repaired_dir) {
            Some(repaired_dir)
        } else {
            None
        }
    }
}

/// The active runtime install directory.  Panics when no runtime is installed
/// — only call this after confirming a runtime exists.
fn browser4_install_dir() -> PathBuf {
    resolve_current_install_dir().unwrap_or_else(|| {
        // Fallback: return the versions dir itself (caller will find nothing
        // and trigger a download).
        runtime_versions_dir()
    })
}

/// Compare two version tags like "v4.10.0" and "v4.9.0" using natural
/// numeric ordering so "v4.10.0" > "v4.9.0".
pub(crate) fn compare_semver_tags(a: &str, b: &str) -> std::cmp::Ordering {
    let a_parts: Vec<u64> = a
        .trim_start_matches('v')
        .split('.')
        .filter_map(|s| s.parse::<u64>().ok())
        .collect();
    let b_parts: Vec<u64> = b
        .trim_start_matches('v')
        .split('.')
        .filter_map(|s| s.parse::<u64>().ok())
        .collect();
    for (ap, bp) in a_parts.iter().zip(b_parts.iter()) {
        match ap.cmp(bp) {
            std::cmp::Ordering::Equal => continue,
            other => return other,
        }
    }
    a_parts.len().cmp(&b_parts.len())
}

/// Look for the newest versioned install directory when `current.tag` is
/// missing (e.g. after manual cleanup or migration).
fn find_newest_versioned_install() -> Option<String> {
    let parent = runtime_versions_dir();
    let entries = fs::read_dir(&parent).ok()?;
    let mut tags: Vec<String> = entries
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            // Only consider directories that look like version tags (v*).
            if name.starts_with('v') && install_dir_contains_runtime(&parent.join(&name)) {
                Some(name)
            } else {
                None
            }
        })
        .collect();
    if tags.is_empty() {
        return None;
    }
    // Sort by version using natural numeric ordering so v4.10.0 > v4.9.0.
    tags.sort_by(|a, b| compare_semver_tags(a, b));
    let newest = tags.last()?.clone();
    // Re-write the marker file so the next lookup is fast.
    let _ = write_current_tag(&newest);
    Some(newest)
}

/// One-shot migration from the legacy `~/.browser4/lib/` layout to the new
/// versioned layout under the platform data directory.  Reads the old
/// metadata to determine the tag, moves the files, and writes `current.tag`.
fn try_migrate_legacy_runtime() -> Option<String> {
    // The legacy layout predates the per-checkout state namespace, so the old
    // install always lives in the user-global state dir.
    let legacy_install_dir = crate::state::resolve_global_state_dir().join("lib");
    if !install_dir_contains_runtime(&legacy_install_dir) {
        return None;
    }

    let legacy_metadata_path = legacy_install_dir.join(BROWSER4_INSTALL_METADATA_FILE_NAME);
    let metadata: InstalledBrowser4RuntimeMetadata =
        serde_json::from_str(&fs::read_to_string(&legacy_metadata_path).ok()?).ok()?;

    let tag = metadata.tag;
    let target_dir = versioned_install_dir(&tag);

    // Don't overwrite if the target already exists.
    if target_dir.exists() {
        // Both exist — just set the current tag and clean up the legacy dir.
        let _ = write_current_tag(&tag);
        let _ = fs::remove_dir_all(&legacy_install_dir);
        return Some(tag);
    }

    eprintln!(
        "Migrating Browser4 runtime from legacy location {} to {}",
        legacy_install_dir.display(),
        target_dir.display()
    );

    // Move the legacy install into the versioned directory.
    if let Some(parent) = target_dir.parent() {
        let _ = fs::create_dir_all(parent);
    }
    match fs::rename(&legacy_install_dir, &target_dir) {
        Ok(()) => {
            let _ = write_current_tag(&tag);
            eprintln!("  Migration complete.");
            Some(tag)
        }
        Err(e) => {
            eprintln!("  Migration by rename failed ({}); copying instead...", e);
            // Fallback: copy recursively.
            copy_dir_recursive(&legacy_install_dir, &target_dir).ok()?;
            let _ = fs::remove_dir_all(&legacy_install_dir);
            let _ = write_current_tag(&tag);
            Some(tag)
        }
    }
}

/// Platform java executable name (`java.exe` on Windows, `java` elsewhere).
/// Thin wrapper over the shared [`crate::java::executable_name`].
fn browser4_java_executable_name() -> &'static str {
    crate::java::executable_name()
}

fn browser4_install_metadata_path() -> PathBuf {
    browser4_install_dir().join(BROWSER4_INSTALL_METADATA_FILE_NAME)
}

/// Path of the JRE inside a runtime install directory.  Thin wrapper over
/// the shared [`crate::java::java_in_install_dir`].
fn java_path_in_install_dir(install_dir: &Path) -> PathBuf {
    crate::java::java_in_install_dir(install_dir)
}

pub fn read_installed_browser4_runtime_metadata() -> Option<InstalledBrowser4RuntimeMetadata> {
    let path = browser4_install_metadata_path();
    let contents = fs::read_to_string(path).ok()?;
    serde_json::from_str(&contents).ok()
}

/// Read metadata from a specific install directory (does not go through `current.tag`).
fn read_installed_browser4_runtime_metadata_for(
    install_dir: &Path,
) -> Option<InstalledBrowser4RuntimeMetadata> {
    let path = install_dir.join(BROWSER4_INSTALL_METADATA_FILE_NAME);
    let contents = fs::read_to_string(path).ok()?;
    serde_json::from_str(&contents).ok()
}

pub(crate) fn install_dir_contains_runtime(install_dir: &Path) -> bool {
    // Verify the metadata file exists — a missing file signals a truncated
    // or partially-committed install that should be re-downloaded.
    if !install_dir
        .join(BROWSER4_INSTALL_METADATA_FILE_NAME)
        .is_file()
    {
        return false;
    }
    let lib_dir = install_dir.join(BROWSER4_LIB_DIR_NAME);
    let has_lib = lib_dir.is_dir()
        && std::fs::read_dir(&lib_dir)
            .map(|mut entries| {
                entries.any(|entry| {
                    entry
                        .ok()
                        .map(|e| {
                            e.path()
                                .extension()
                                .map(|ext| ext == "jar")
                                .unwrap_or(false)
                        })
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false);
    if !has_lib {
        return false;
    }
    let java = java_path_in_install_dir(install_dir);
    if !java.is_file() {
        return false;
    }
    // On Unix also verify the binary has at least one execute bit set so
    // that a non-executable file extracted from a broken archive (or from a
    // `noexec`-mounted filesystem) doesn't silently pass the check.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(&java) {
            if meta.permissions().mode() & 0o111 == 0 {
                return false;
            }
        }
    }
    true
}

fn materialize_installed_runtime(
    metadata: InstalledBrowser4RuntimeMetadata,
    reused_existing: bool,
) -> InstalledBrowser4Runtime {
    let install_dir = versioned_install_dir(&metadata.tag);
    let lib_dir = install_dir.join(BROWSER4_LIB_DIR_NAME);
    InstalledBrowser4Runtime {
        tag: metadata.tag,
        asset_name: metadata.asset_name,
        download_url: metadata.download_url,
        lib_dir: lib_dir.clone(),
        jar_path: lib_dir,
        java_path: java_path_in_install_dir(&install_dir),
        install_dir,
        reused_existing,
    }
}

fn normalize_release_tag(tag: Option<&str>) -> Option<String> {
    let trimmed = tag?.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("latest") {
        return None;
    }
    if trimmed.starts_with('v') {
        Some(trimmed.to_string())
    } else {
        Some(format!("v{trimmed}"))
    }
}

/// Interpret a boolean-ish environment value as `true`.
///
/// Only the spellings below count: an unset variable, or a typo, must never
/// silently change which backend the CLI serves.  Pure so the parsing is
/// unit-testable without touching the process environment.
fn env_flag_is_on(raw: Option<&str>) -> bool {
    matches!(raw, Some("1" | "true" | "TRUE" | "yes" | "YES" | "on" | "ON"))
}

/// Check whether `BROWSER4_CLI_FORCE_REMOTE_BUNDLE` is set.
///
/// When this flag is active the CLI skips the local Maven/jlink build
/// and downloads a pre-built runtime bundle directly from the release
/// server.  This is primarily useful in CI / corporate environments
/// where Maven or jlink dependencies are unavailable.
fn should_force_remote_bundle() -> bool {
    env_flag_is_on(env::var(FORCE_REMOTE_BUNDLE_ENV).ok().as_deref())
}

/// Check whether `BROWSER4_CLI_FORCE_REBUILD_BUNDLE` is set.
///
/// When this flag is active the CLI forces a local Maven/jlink rebuild of
/// the Browser4 runtime bundle, even if the build artifacts already exist.
/// This is useful when the source changed but the timestamps/cache make
/// the existing artifacts appear up-to-date.
fn should_force_rebuild_bundle() -> bool {
    env_flag_is_on(env::var(FORCE_REBUILD_BUNDLE_ENV).ok().as_deref())
}

/// Check whether `BROWSER4_CLI_ALLOW_STALE_BUNDLE` is set.
///
/// When this flag is active dev mode starts the server against a local runtime
/// bundle that does not match the checked-out sources instead of failing fast.
/// It exists so the refusal has exactly one documented escape hatch for the
/// (rare) case of deliberately testing an older backend.
fn should_allow_stale_bundle() -> bool {
    env_flag_is_on(env::var(ALLOW_STALE_BUNDLE_ENV).ok().as_deref())
}

/// Return `true` when `s` looks like a version tag: starts with `v` followed
/// by a dotted numeric version (e.g. `v4.11.2`, `v4.11.9-rc.1`).
fn is_valid_version_tag(s: &str) -> bool {
    let s = s.trim();
    let rest = match s.strip_prefix('v') {
        Some(r) => r,
        None => return false,
    };
    if rest.is_empty() || rest.starts_with('.') || rest.ends_with('.') {
        return false;
    }
    let mut has_digit = false;
    let mut in_prerelease = false;
    for ch in rest.chars() {
        if ch.is_ascii_digit() {
            has_digit = true;
        } else if ch == '.' {
            // dots are fine (both in semver and pre-release)
        } else if ch == '-' {
            in_prerelease = true;
        } else if in_prerelease && (ch.is_ascii_lowercase() || ch == '_') {
            // pre-release labels like -rc.1, -alpha.2, -beta.3, -dry_run.1
        } else {
            return false;
        }
    }
    has_digit
}

fn parse_release_tag_from_url(url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(url).ok()?;
    let segments = parsed.path_segments()?.collect::<Vec<_>>();
    let download_index = segments.iter().position(|segment| *segment == "download")?;
    let candidate = segments.get(download_index + 1)?.to_string();
    if is_valid_version_tag(&candidate) {
        Some(candidate)
    } else {
        None
    }
}

/// Attempt to extract the GitHub owner and repo from a mirror's `base_url`.
///
/// Returns `Some((owner, repo))` when the mirror is a GitHub Releases URL
/// (e.g. `https://github.com/platonai/Browser4/releases`), or `None` for
/// non-GitHub mirrors.
fn parse_github_owner_repo(mirror: &DownloadMirror) -> Option<(String, String)> {
    let parsed = reqwest::Url::parse(&mirror.base_url).ok()?;
    let host = parsed.host_str()?;
    if host != "github.com" {
        return None;
    }
    let segments: Vec<&str> = parsed.path_segments()?.collect();
    // Expected: ["{owner}", "{repo}", "releases"]
    if segments.len() >= 2 {
        Some((segments[0].to_string(), segments[1].to_string()))
    } else {
        None
    }
}

/// Query the GitHub REST API for the latest release tag.
///
/// Calls `GET /repos/{owner}/{repo}/releases/latest` and extracts `tag_name`
/// from the JSON response.  Returns `None` on any error (non-fatal — callers
/// fall through to the next mirror).
async fn resolve_latest_tag_from_github_api(owner: &str, repo: &str) -> Option<String> {
    let url = format!("https://api.github.com/repos/{owner}/{repo}/releases/latest");
    let client = reqwest::Client::builder()
        .user_agent("browser4-cli")
        .build()
        .ok()?;
    let response = client
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body = response.text().await.ok()?;
    let json: serde_json::Value = serde_json::from_str(&body).ok()?;
    json.get("tag_name")?.as_str().map(String::from)
}

/// Fetch `latest-release.json` from a mirror and return the parsed metadata.
///
/// The metadata file is published at `{base_url}/latest-release.json` and
/// contains the latest release tag and other public, non-sensitive fields.
async fn resolve_latest_tag_from_oss_metadata(
    mirror: &DownloadMirror,
) -> Option<LatestReleaseInfo> {
    let base = mirror.base_url.trim_end_matches('/');
    let metadata_url = format!("{base}/latest-release.json");
    let response = reqwest::get(&metadata_url).await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    response.json::<LatestReleaseInfo>().await.ok()
}

/// Resolve the latest release tag from the configured mirrors.
///
/// Tries each mirror that has `supports_latest_resolution` set:
/// - GitHub mirrors: uses the REST API (`/repos/{owner}/{repo}/releases/latest`)
/// - Other mirrors: fetches `{base_url}/latest-release.json`
///
/// Returns the first successfully resolved `(tag, full_metadata)` pair, or
/// `None` when all mirrors fail to report their latest version.
pub(crate) async fn resolve_latest_tag(
    mirrors: &[DownloadMirror],
) -> Option<(String, LatestReleaseInfo)> {
    for mirror in mirrors {
        if !mirror.supports_latest_resolution {
            continue;
        }
        // GitHub mirrors — use the REST API (fast, no download overhead).
        if let Some((owner, repo)) = parse_github_owner_repo(mirror) {
            if let Some(tag) = resolve_latest_tag_from_github_api(&owner, &repo).await {
                let info = LatestReleaseInfo {
                    tag: tag.clone(),
                    version: Some(tag.trim_start_matches('v').to_string()),
                    published_at: None,
                    release_url: Some(format!(
                        "https://github.com/{owner}/{repo}/releases/tag/{tag}"
                    )),
                    assets: Vec::new(),
                };
                return Some((tag, info));
            }
            continue;
        }
        // Non-GitHub mirrors — fetch `latest-release.json`.
        if let Some(info) = resolve_latest_tag_from_oss_metadata(mirror).await {
            let tag = info.tag.clone();
            return Some((tag, info));
        }
    }
    None
}

/// Whether `tag` is a release-candidate tag such as `v4.14.0-rc.1`.
///
/// Only tags whose pre-release label starts with `rc` qualify — CI tags
/// (`v4.14.0-ci.3`) and other pre-release labels (`alpha`, `beta`, `dry_run`)
/// are deliberately excluded so the upgrade hint only points at real release
/// candidates.
fn is_rc_tag(tag: &str) -> bool {
    let normalized = tag.trim_start_matches('v');
    normalized
        .split_once('-')
        .map_or(false, |(_, label)| {
            label.to_ascii_lowercase().starts_with("rc")
        })
}

/// Compare two tags by their numeric core — the part before any `-`
/// pre-release suffix.
///
/// This makes `v4.14.0-rc.1` compare equal to `v4.14.0` (a release candidate
/// of the *current* stable version is not newer than it) and still greater
/// than `v4.13.11`.  Plain [`compare_semver_tags`] would rank
/// `v4.14.0-rc.1` above `v4.14.0` because the `rc.1` suffix leaks into the
/// numeric parts, which produces a misleading "newer RC" hint.
fn compare_base_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let base_a = a.split('-').next().unwrap_or(a);
    let base_b = b.split('-').next().unwrap_or(b);
    compare_semver_tags(base_a, base_b)
}

/// Pick the newest tag in `tags` that is strictly newer than `stable_tag`.
///
/// "Newer" is judged on the numeric core ([`compare_base_versions`]) so a
/// release candidate of the same version as the stable release never
/// qualifies.  Ties between candidates of the same core version are broken
/// by full tag comparison (so `v4.14.0-rc.2` wins over `v4.14.0-rc.1`).
/// Returns `None` when no tag qualifies.
fn pick_newest_tag_newer_than(tags: &[String], stable_tag: &str) -> Option<String> {
    tags.iter()
        .filter(|tag| compare_base_versions(tag, stable_tag) == std::cmp::Ordering::Greater)
        .max_by(|a, b| compare_semver_tags(a, b))
        .cloned()
}

/// Query the GitHub REST API for the newest release-candidate tag that is
/// newer than `stable_tag`.
///
/// `GET /repos/{owner}/{repo}/releases?per_page=100` returns up to 100
/// releases including prereleases (unlike `/releases/latest`, which only
/// ever returns the newest stable release).  Only pre-release tags with an
/// `rc` label are considered.  Best-effort — returns `None` on any error so
/// the install/upgrade flow never fails over this.
async fn resolve_newer_rc_tag_from_github_api(
    owner: &str,
    repo: &str,
    stable_tag: &str,
) -> Option<String> {
    let url = format!("https://api.github.com/repos/{owner}/{repo}/releases?per_page=100");
    let client = reqwest::Client::builder()
        .user_agent("browser4-cli")
        .build()
        .ok()?;
    let response = client
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .await
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body = response.text().await.ok()?;
    let releases: serde_json::Value = serde_json::from_str(&body).ok()?;
    let rc_tags: Vec<String> = releases
        .as_array()?
        .iter()
        .filter(|release| {
            release
                .get("prerelease")
                .and_then(|p| p.as_bool())
                .unwrap_or(false)
        })
        .filter_map(|release| release.get("tag_name").and_then(|t| t.as_str()))
        .filter(|tag| is_valid_version_tag(tag) && is_rc_tag(tag))
        .map(String::from)
        .collect();
    pick_newest_tag_newer_than(&rc_tags, stable_tag)
}

/// Fetch `latest-rc.json` from a mirror and return the release-candidate tag.
///
/// Mirrors that publish release metadata (e.g. Aliyun OSS) host this file
/// next to `latest-release.json`; it is only published when a pre-release
/// (RC) release exists.
async fn resolve_latest_rc_tag_from_oss_metadata(mirror: &DownloadMirror) -> Option<String> {
    let base = mirror.base_url.trim_end_matches('/');
    let metadata_url = format!("{base}/latest-rc.json");
    let response = reqwest::get(&metadata_url).await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let info: LatestReleaseInfo = response.json().await.ok()?;
    Some(info.tag)
}

/// Resolve the newest release-candidate tag that is newer than `stable_tag`.
///
/// Best-effort and non-fatal — returns `None` when no mirror can report a
/// newer RC (e.g. mirrors that only publish stable metadata).  Tries each
/// mirror in order:
/// - GitHub mirrors: the REST releases list (includes prereleases).
/// - Other mirrors: `{base_url}/latest-rc.json`.
async fn resolve_newer_rc_tag(mirrors: &[DownloadMirror], stable_tag: &str) -> Option<String> {
    for mirror in mirrors {
        if !mirror.supports_latest_resolution {
            continue;
        }
        if let Some((owner, repo)) = parse_github_owner_repo(mirror) {
            if let Some(tag) =
                resolve_newer_rc_tag_from_github_api(&owner, &repo, stable_tag).await
            {
                return Some(tag);
            }
            continue;
        }
        if let Some(tag) = resolve_latest_rc_tag_from_oss_metadata(mirror).await {
            if compare_base_versions(&tag, stable_tag) == std::cmp::Ordering::Greater {
                return Some(tag);
            }
        }
    }
    None
}

/// Build a `reqwest::Proxy` from the given URL string.
/// The URL must include a scheme (http://, https://, or socks5://).
fn proxy_from_url(raw: &str) -> Option<reqwest::Proxy> {
    let trimmed = raw.trim().to_string();
    if trimmed.is_empty() {
        return None;
    }
    match reqwest::Proxy::all(&trimmed) {
        Ok(proxy) => Some(proxy),
        Err(error) => {
            eprintln!("Warning: failed to configure download proxy from ({trimmed}): {error}");
            None
        }
    }
}

/// Resolve a download proxy for the reqwest HTTP client.
///
/// # Search order (first match wins)
/// 1. `BROWSER4_CLI_PROXY` env var — set by `--proxy <url>` on the CLI,
///    giving the user explicit control over the download proxy.
/// 2. Standard env vars (`https_proxy`, `HTTPS_PROXY`, `http_proxy`, …) —
///    the portable path, used on Unix, in CI, and in Docker.
/// 3. On Windows: the system-wide proxy configured via Internet Options,
///    which is stored in the registry and surfaced by `netsh winhttp`.
///
/// Returns `None` when no proxy is configured, so the download uses a
/// direct connection.
pub(crate) fn resolve_download_proxy() -> Option<reqwest::Proxy> {
    // 1 — Explicit CLI override (--proxy flag).
    let cli_proxy = std::env::var("BROWSER4_CLI_PROXY")
        .ok()
        .filter(|v| !v.trim().is_empty());
    if let Some(ref url) = cli_proxy {
        return proxy_from_url(url);
    }

    // 2 — Environment variables (portable; primary on Unix).
    // On Windows, `std::env::var` is backed by `GetEnvironmentVariableW`,
    // which does case-insensitive matching, so the first variant already
    // catches both `HTTPS_PROXY` and `https_proxy`.  The explicit
    // fallbacks are here for Unix (case-sensitive).
    let env_proxy = std::env::var("https_proxy")
        .or_else(|_| std::env::var("HTTPS_PROXY"))
        .or_else(|_| std::env::var("http_proxy"))
        .or_else(|_| std::env::var("HTTP_PROXY"))
        .or_else(|_| std::env::var("all_proxy"))
        .or_else(|_| std::env::var("ALL_PROXY"))
        .ok()
        .filter(|v| !v.trim().is_empty());
    if let Some(ref url) = env_proxy {
        return proxy_from_url(url);
    }

    // 3 — Windows system proxy (WinHTTP / Internet Options).
    #[cfg(windows)]
    {
        if let Some(proxy) = resolve_windows_system_proxy() {
            return Some(proxy);
        }
    }

    None
}

/// Read the system-wide proxy configured under Internet Options on Windows.
///
/// Checks two sources (in order):
/// 1. `netsh winhttp show proxy` — the WinHTTP proxy used by system services.
/// 2. The registry key `HKCU\…\Internet Settings` — the IE / Edge proxy
///    (surfaced in the GUI as "LAN Settings").
///
/// Returns the proxy URL with a scheme added when necessary
/// (the registry stores `host:port` without a scheme by default).
#[cfg(windows)]
fn resolve_windows_system_proxy() -> Option<reqwest::Proxy> {
    // 2a — WinHTTP proxy (netsh).
    if let Some(url) = read_winhttp_proxy() {
        return proxy_from_url(&url);
    }

    // 2b — IE proxy via registry.
    if let Some(url) = read_ie_proxy_from_registry() {
        return proxy_from_url(&url);
    }

    None
}

#[cfg(windows)]
fn read_winhttp_proxy() -> Option<String> {
    let output = std::process::Command::new("netsh")
        .args(["winhttp", "show", "proxy"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    for line in stdout.lines() {
        let line = line.trim();
        if let Some(server) = line.strip_prefix("Proxy Server(s):") {
            let server = server.trim();
            if !server.is_empty() && !server.eq_ignore_ascii_case("direct") {
                return Some(ensure_proxy_scheme(server));
            }
        }
    }

    None
}

/// Add a default `http://` scheme to a `host:port` proxy URL if one is
/// not already present.
#[cfg(windows)]
fn ensure_proxy_scheme(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("socks5://")
    {
        return trimmed.to_string();
    }
    format!("http://{trimmed}")
}

/// Read the Internet Explorer proxy from
/// `HKCU\Software\Microsoft\Windows\CurrentVersion\Internet Settings`.
///
/// The registry value `ProxyServer` may be a plain `host:port` or a
/// semicolon-delimited list like `http=proxy1:8080;https=proxy2:8080`.
/// This function prefers the `https=` entry when present (our download
/// target is GitHub, served over HTTPS), falling back to the plain form.
#[cfg(windows)]
fn read_ie_proxy_from_registry() -> Option<String> {
    // PowerShell one-liner: read ProxyEnable + ProxyServer from the
    // IE registry key.  We use PowerShell rather than linking against
    // winreg to avoid adding a new crate dependency.
    let ps_command = r#"
$key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Internet Settings'
$enabled = (Get-ItemProperty -Path $key -Name ProxyEnable -ErrorAction SilentlyContinue).ProxyEnable
if ($enabled -ne 1) { exit 1 }
$server = (Get-ItemProperty -Path $key -Name ProxyServer -ErrorAction SilentlyContinue).ProxyServer
if (-not $server) { exit 1 }
$server
"#;

    let output = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", ps_command])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;

    if !output.status.success() {
        return None;
    }

    let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if raw.is_empty() {
        return None;
    }

    // The server may be protocol-specific: "http=host:port;https=host:port".
    // For HTTPS downloads we prefer the https= entry.
    if let Some(https_proxy) = raw
        .split(';')
        .find_map(|entry| entry.trim().strip_prefix("https="))
    {
        return Some(ensure_proxy_scheme(https_proxy.trim()));
    }

    // Single server — use as-is.
    Some(ensure_proxy_scheme(&raw))
}

/// Remove stale install temp directories that are older than the given age.
/// These are left behind by killed or crashed processes and would otherwise
/// accumulate unboundedly in the system temp directory.
fn cleanup_stale_install_temp_dirs(max_age: std::time::Duration) {
    let install_tmp_root = browser4_cli_temp_root_dir().join("install");
    let now = std::time::SystemTime::now();
    let entries = match fs::read_dir(&install_tmp_root) {
        Ok(e) => e,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        // Only touch directories that match our naming pattern.
        let dir_name = match path.file_name().and_then(|n| n.to_str()) {
            Some(n) => n,
            None => continue,
        };
        if !dir_name.starts_with("runtime-") {
            continue;
        }
        match entry.metadata().and_then(|m| m.modified()) {
            Ok(mtime) => {
                if let Ok(age) = now.duration_since(mtime) {
                    if age > max_age {
                        let _ = fs::remove_dir_all(&path);
                    }
                }
            }
            Err(_) => {
                // Can't stat — remove it to be safe.
                let _ = fs::remove_dir_all(&path);
            }
        }
    }
}

fn create_runtime_install_temp_dir() -> Result<PathBuf, String> {
    // Best-effort cleanup of orphaned temp dirs from previous crashed/killed
    // processes before creating a new one.
    cleanup_stale_install_temp_dirs(std::time::Duration::from_secs(3600));

    let path = browser4_cli_temp_root_dir().join("install").join(format!(
        "runtime-{}-{}",
        std::process::id(),
        chrono::Utc::now().format("%Y%m%dT%H%M%S%.3fZ")
    ));
    fs::create_dir_all(&path).map_err(|e| {
        format!(
            "Failed to create Browser4 runtime install temp directory {}: {e}",
            path.display()
        )
    })?;
    Ok(path)
}

async fn download_file(url: &str, target_path: &Path) -> Result<DownloadedFile, String> {
    let url = url.to_string();
    let target_path = target_path.to_path_buf();
    tokio::task::spawn_blocking(move || download_file_blocking(&url, &target_path))
        .await
        .map_err(|e| format!("Download task join failed: {e}"))?
}

fn download_file_blocking(url: &str, target_path: &Path) -> Result<DownloadedFile, String> {
    if let Some(dir) = target_path.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }

    let download_timeout_secs = env::var(DOWNLOAD_TIMEOUT_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&s| s > 0)
        .unwrap_or(1800);
    let mut client_builder =
        reqwest::blocking::Client::builder().timeout(Duration::from_secs(download_timeout_secs));

    // Honour proxy environment variables and system proxy settings.
    // Reqwest processes NO_PROXY / no_proxy automatically when a proxy
    // is configured via the env-var form.
    if let Some(proxy) = resolve_download_proxy() {
        client_builder = client_builder.proxy(proxy);
    }

    let client = client_builder.build().map_err(|e| e.to_string())?;

    let response = client.get(url).send();
    match response {
        Ok(mut response) => {
            if !response.status().is_success() {
                let status = response.status();
                let mut msg = format!("Download failed with status: {status}\n  URL: {url}");
                if status == reqwest::StatusCode::NOT_FOUND {
                    msg.push_str("\n\n  The runtime bundle asset was not found on the release.");
                    msg.push_str("\n  This may happen when the release does not include pre-built runtime bundles.");
                    msg.push_str("\n  Try one of the following:");
                    msg.push_str("\n    - Use a specific tag that includes runtime bundles: browser4-cli install --tag v4.8.0");
                    msg.push_str("\n    - Build the runtime from source inside the Browser4 repo and use --skip-install");
                    msg.push_str("\n    - Set BROWSER4_RELEASES_BASE_URL to a custom server hosting the runtime bundle");
                }
                return Err(msg);
            }

            let final_url = response.url().to_string();
            let mut file = fs::File::create(target_path).map_err(|e| e.to_string())?;

            // Copy with frequent progress reporting so long-running downloads
            // don't appear hung.
            let total_size = response.content_length();
            let mut downloaded: u64 = 0;
            let mut last_report = std::time::Instant::now();
            let report_interval = std::time::Duration::from_secs(5);
            let download_start = std::time::Instant::now();
            let mut buf = [0u8; 8192];

            // Print the total size up front so the user knows what to expect.
            if let Some(total) = total_size {
                eprintln!("  Downloading {:.1} MB...", total as f64 / 1_048_576.0);
            } else {
                eprintln!("  Downloading (size unknown)...");
            }

            loop {
                let n = response.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
                downloaded += n as u64;
                if last_report.elapsed() >= report_interval {
                    if let Some(total) = total_size {
                        let pct = if total > 0 {
                            (downloaded as f64 / total as f64) * 100.0
                        } else {
                            0.0
                        };
                        let elapsed = download_start.elapsed().as_secs_f64();
                        let speed_bps = if elapsed > 0.0 {
                            downloaded as f64 / elapsed
                        } else {
                            0.0
                        };
                        eprintln!(
                            "  Downloaded {:.1} / {:.1} MB ({:.0}%) — {:.1} MB/s",
                            downloaded as f64 / 1_048_576.0,
                            total as f64 / 1_048_576.0,
                            pct,
                            speed_bps / 1_048_576.0,
                        );
                    } else {
                        eprintln!("  Downloaded {:.1} MB", downloaded as f64 / 1_048_576.0);
                    }
                    last_report = std::time::Instant::now();
                }
            }
            let bytes_written = downloaded;
            file.flush().map_err(|e| e.to_string())?;

            // Validate download completeness against Content-Length when
            // available.  A truncated response (dropped connection, CDN
            // glitch) produces a corrupt archive that would fail extraction
            // with a confusing "corrupt archive" error; catch it early.
            if let Some(expected) = total_size {
                if bytes_written != expected {
                    return Err(format!(
                        "Download incomplete: received {bytes_written} of {expected} bytes \
                         (connection may have been interrupted).  Retry the command or \
                         try a different mirror."
                    ));
                }
            }

            Ok(DownloadedFile {
                final_url,
                bytes_written,
            })
        }
        Err(reqwest_error) => {
            // On Windows, fall back to PowerShell's Invoke-WebRequest which
            // uses the system WinINET proxy stack natively — no manual
            // proxy configuration needed.
            #[cfg(windows)]
            {
                eprintln!(
                    "Download via reqwest failed ({}); falling back to PowerShell.",
                    reqwest_error
                );
                return download_file_via_powershell(url, target_path);
            }

            #[cfg(not(windows))]
            {
                Err(format!("Download failed: {reqwest_error}"))
            }
        }
    }
}

/// Download a file using PowerShell's `Invoke-WebRequest`, which uses the
/// Windows WinINET proxy stack natively and handles system proxy (Internet
/// Options) automatically — no manual proxy configuration needed.
#[cfg(windows)]
fn download_file_via_powershell(url: &str, target_path: &Path) -> Result<DownloadedFile, String> {
    let url = url.to_string();
    let target_path = target_path.to_path_buf();

    // Escape single quotes in the URL and path for the PowerShell script.
    let ps_url = url.replace('\'', "''");
    let ps_outfile = target_path.to_string_lossy().replace('\'', "''");

    // Runtime bundle is typically ~130 MB.
    eprintln!(
        "  Downloading via PowerShell (~{:.0} MB, no progress bar — please wait)...",
        130.0,
    );

    let ps_script = format!(
        // Use Continue (not SilentlyContinue) so PowerShell shows progress
        // when the calling terminal supports it.
        "$ProgressPreference = 'Continue'; \
         Invoke-WebRequest -Uri '{ps_url}' -OutFile '{ps_outfile}' -UseBasicParsing; \
         if (-not (Test-Path '{ps_outfile}')) {{ throw 'Download produced no output file.' }}; \
         $length = (Get-Item '{ps_outfile}').Length; \
         Write-Output \"DOWNLOADED:$length\"; \
         Write-Output \"FINAL_URL:{ps_url}\""
    );

    let output = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &ps_script])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .output()
        .map_err(|e| format!("Failed to spawn PowerShell downloader: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("PowerShell download failed: {}", stderr.trim()));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut bytes_written: u64 = 0;
    let mut final_url = url.clone();

    for line in stdout.lines() {
        if let Some(size) = line.trim().strip_prefix("DOWNLOADED:") {
            bytes_written = size.trim().parse::<u64>().unwrap_or(0);
        }
        if let Some(redirect_url) = line.trim().strip_prefix("FINAL_URL:") {
            final_url = redirect_url.trim().to_string();
        }
    }

    if bytes_written == 0 {
        // Fallback: read the file size directly.
        bytes_written = target_path.metadata().map(|m| m.len()).map_err(|e| {
            format!(
                "PowerShell download appeared to succeed but the output file is unreadable: {e}"
            )
        })?;
    }

    eprintln!("  PowerShell download complete: {} bytes", bytes_written);

    Ok(DownloadedFile {
        final_url,
        bytes_written,
    })
}

fn extract_runtime_bundle_archive(
    archive_path: &Path,
    destination_dir: &Path,
    archive_kind: RuntimeBundleArchiveKind,
) -> Result<(), String> {
    fs::create_dir_all(destination_dir).map_err(|e| e.to_string())?;
    match archive_kind {
        RuntimeBundleArchiveKind::Zip => extract_zip_archive(archive_path, destination_dir),
        RuntimeBundleArchiveKind::TarGz => extract_tar_gz_archive(archive_path, destination_dir),
    }
}

fn extract_zip_archive(archive_path: &Path, destination_dir: &Path) -> Result<(), String> {
    let file = fs::File::open(archive_path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;

    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).map_err(|e| e.to_string())?;
        let Some(relative_path) = entry.enclosed_name().map(|path| path.to_path_buf()) else {
            continue;
        };
        let output_path = destination_dir.join(relative_path);

        if entry.is_dir() {
            fs::create_dir_all(&output_path).map_err(|e| e.to_string())?;
            continue;
        }

        if let Some(parent) = output_path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }

        let mut output = fs::File::create(&output_path).map_err(|e| e.to_string())?;
        io::copy(&mut entry, &mut output).map_err(|e| e.to_string())?;

        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&output_path, fs::Permissions::from_mode(mode))
                .map_err(|e| e.to_string())?;
        }
    }

    Ok(())
}

fn extract_tar_gz_archive(archive_path: &Path, destination_dir: &Path) -> Result<(), String> {
    let file = fs::File::open(archive_path).map_err(|e| e.to_string())?;
    let decoder = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(decoder);
    for entry in archive.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let entry_path = entry.path().map_err(|e| e.to_string())?;
        // Reject path-traversal attempts (entries with `..` components).
        if entry_path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
        {
            return Err(format!(
                "Malicious archive: entry contains path traversal: {}",
                entry_path.display()
            ));
        }
        entry
            .unpack_in(destination_dir)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Check whether `path` contains the runtime bundle directory structure
/// (lib/ with at least one .jar and a java executable).  Unlike
/// `install_dir_contains_runtime` this does *not* require an installation
/// metadata file, because freshly-extracted bundles don't have one yet.
fn is_runtime_bundle_root(path: &Path) -> bool {
    let lib_dir = path.join(BROWSER4_LIB_DIR_NAME);
    let has_lib = lib_dir.is_dir()
        && std::fs::read_dir(&lib_dir)
            .map(|mut entries| {
                entries.any(|entry| {
                    entry
                        .ok()
                        .map(|e| {
                            e.path()
                                .extension()
                                .map(|ext| ext == "jar")
                                .unwrap_or(false)
                        })
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false);
    has_lib && java_path_in_install_dir(path).is_file()
}

fn resolve_runtime_bundle_root(extracted_dir: &Path) -> Result<PathBuf, String> {
    if is_runtime_bundle_root(extracted_dir) {
        return Ok(extracted_dir.to_path_buf());
    }

    for entry in fs::read_dir(extracted_dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if path.is_dir() {
            if is_runtime_bundle_root(&path) {
                return Ok(path);
            }
            // Search one additional level to handle archives that wrap the
            // bundle in two nested directories (e.g. archive → outer/ → bundle/).
            if let Ok(sub_entries) = fs::read_dir(&path) {
                for sub_entry in sub_entries.flatten() {
                    let sub_path = sub_entry.path();
                    if sub_path.is_dir() && is_runtime_bundle_root(&sub_path) {
                        return Ok(sub_path);
                    }
                }
            }
        }
    }

    Err(format!(
        "Downloaded Browser4 runtime bundle did not contain lib/ and runtime/ directories under {}.",
        extracted_dir.display()
    ))
}

/// Query available disk space on the filesystem containing `path`.
///
/// Uses `df` on Unix to get the available space in bytes.  On non-Unix
/// platforms returns `u64::MAX` (skip check — the install will fail
/// naturally with a clear error if the disk is truly full).
fn fs_disk_space_available(path: &Path) -> Result<u64, String> {
    // Walk up to find an existing ancestor if `path` doesn't exist yet.
    let probe_path = if path.exists() {
        path.to_path_buf()
    } else {
        let mut probe = path.to_path_buf();
        loop {
            if probe.exists() {
                break;
            }
            if !probe.pop() {
                return Err("Cannot find an existing ancestor for disk space check".to_string());
            }
        }
        probe
    };

    #[cfg(unix)]
    {
        // `df -B1 <path>` prints available space in bytes.
        // Output format (POSIX):
        //   Filesystem    1B-blocks        Used    Available Use% Mounted on
        //   /dev/sda1   12345678901  2345678901  10000000000  20% /home
        match std::process::Command::new("df")
            .args(["-B1", &probe_path.to_string_lossy()])
            .output()
        {
            Ok(output) if output.status.success() => {
                let stdout = String::from_utf8_lossy(&output.stdout);
                // Parse the second line, fourth column (Available).
                if let Some(data_line) = stdout.lines().nth(1) {
                    let columns: Vec<&str> = data_line.split_whitespace().collect();
                    if columns.len() >= 4 {
                        if let Ok(bytes) = columns[3].parse::<u64>() {
                            return Ok(bytes);
                        }
                    }
                }
                Err(format!(
                    "Could not parse 'df' output for {}: {}",
                    probe_path.display(),
                    stdout,
                ))
            }
            Ok(output) => Err(format!(
                "'df' command failed for {}: {}",
                probe_path.display(),
                String::from_utf8_lossy(&output.stderr).trim(),
            )),
            Err(e) => Err(format!("Failed to run 'df' for disk space check: {e}")),
        }
    }

    #[cfg(not(unix))]
    {
        let _ = probe_path;
        Ok(u64::MAX)
    }
}

fn remove_path_if_exists(path: &Path) -> Result<(), String> {
    if path.is_dir() {
        fs::remove_dir_all(path).map_err(|e| e.to_string())?;
    } else if path.exists() {
        fs::remove_file(path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn copy_dir_recursive(source: &Path, destination: &Path) -> Result<(), String> {
    fs::create_dir_all(destination).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(source).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let source_path = entry.path();
        let destination_path = destination.join(entry.file_name());
        let file_type = entry.file_type().map_err(|e| e.to_string())?;
        if file_type.is_dir() {
            copy_dir_recursive(&source_path, &destination_path)?;
        } else {
            if let Some(parent) = destination_path.parent() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            fs::copy(&source_path, &destination_path).map_err(|e| e.to_string())?;

            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(&source_path)
                    .map_err(|e| e.to_string())?
                    .permissions()
                    .mode();
                fs::set_permissions(&destination_path, fs::Permissions::from_mode(mode))
                    .map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(())
}

/// Copy the optional — but load-bearing — top-level members of a freshly
/// extracted bundle into an install directory (or its staging area).
///
/// `runtime/` and `lib/` are mandatory and validated by the caller.  The
/// members handled here are not validated, because older bundles may
/// legitimately lack them, but they must never be dropped silently:
///
/// * `plugins/` — `Browser4BundleApplication` runs
///   `PluginClasspathEnhancer.enhance(Path.of("plugins"))` with a path relative
///   to the server's working directory, which the CLI sets to the install dir.
///   A plugin shipped in the archive but not copied here is simply absent at
///   runtime, so the backend it provides answers "not installed": v4.14.0-rc.7
///   shipped `plugins/browser4-swarm-*.jar` and lost it exactly this way,
///   making every `/api/swarm/**` call return `503 Swarm not installed`.
/// * `bin/` — the launcher scripts (`start.sh`, `start.bat`).
/// * `runtime-bundle.json` — the bundle build manifest, kept so the install
///   directory stays self-describing.
///
/// Returns the names that were actually copied.
fn copy_optional_bundle_members(
    extracted_root: &Path,
    target_dir: &Path,
) -> Result<Vec<String>, String> {
    let mut copied = Vec::new();

    for name in [BROWSER4_BIN_DIR_NAME, BROWSER4_PLUGINS_DIR_NAME] {
        let source = extracted_root.join(name);
        if !source.is_dir() {
            continue;
        }
        copy_dir_recursive(&source, &target_dir.join(name))?;
        copied.push(name.to_string());
    }

    let manifest = extracted_root.join(BROWSER4_BUNDLE_MANIFEST_FILE_NAME);
    if manifest.is_file() {
        fs::copy(&manifest, target_dir.join(BROWSER4_BUNDLE_MANIFEST_FILE_NAME))
            .map_err(|e| e.to_string())?;
        copied.push(BROWSER4_BUNDLE_MANIFEST_FILE_NAME.to_string());
    }

    Ok(copied)
}

fn write_installed_browser4_runtime_metadata(
    metadata: &InstalledBrowser4RuntimeMetadata,
) -> Result<(), String> {
    // Write directly to the versioned install directory instead of going
    // through browser4_install_metadata_path() → browser4_install_dir() →
    // resolve_current_install_dir() → install_dir_contains_runtime().  The
    // latter requires the metadata file to already exist (it signals a
    // complete install), so using it here would be a chicken-and-egg problem.
    let path = versioned_install_dir(&metadata.tag).join(BROWSER4_INSTALL_METADATA_FILE_NAME);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let contents = serde_json::to_string_pretty(metadata).map_err(|e| e.to_string())?;
    fs::write(path, contents).map_err(|e| e.to_string())
}

fn commit_installed_browser4_runtime(
    extracted_root: &Path,
    metadata: InstalledBrowser4RuntimeMetadata,
    release_info: Option<&LatestReleaseInfo>,
) -> Result<InstalledBrowser4Runtime, String> {
    let install_dir = versioned_install_dir(&metadata.tag);
    let source_runtime = extracted_root.join(BROWSER4_RUNTIME_DIR_NAME);
    let source_lib = extracted_root.join(BROWSER4_LIB_DIR_NAME);

    if !source_runtime.is_dir() {
        return Err(format!(
            "Downloaded Browser4 runtime bundle is missing runtime/ JRE directory {}",
            source_runtime.display()
        ));
    }
    if !source_lib.is_dir() {
        return Err(format!(
            "Downloaded Browser4 runtime bundle is missing lib/ directory {}",
            source_lib.display()
        ));
    }

    // Stage into a sibling directory first, then atomically rename into
    // place.  This prevents a crash or kill signal mid-copy from leaving
    // `install_dir` in a half-written state that passes
    // `install_dir_contains_runtime` (which only checks for the .jar +
    // java binary) but is functionally broken.
    let staging_dir = install_dir
        .parent()
        .map(|p| p.join(format!(".staging-{}-{}", metadata.tag, std::process::id())))
        .unwrap_or_else(|| install_dir.with_extension("staging"));
    let _ = remove_path_if_exists(&staging_dir);
    fs::create_dir_all(&staging_dir).map_err(|e| e.to_string())?;

    let stage_runtime = staging_dir.join(BROWSER4_RUNTIME_DIR_NAME);
    let stage_lib = staging_dir.join(BROWSER4_LIB_DIR_NAME);
    copy_dir_recursive(&source_runtime, &stage_runtime)?;
    copy_dir_recursive(&source_lib, &stage_lib)?;
    // bin/, plugins/ and the bundle manifest are optional, but a plugin
    // shipped in the archive MUST land here — see copy_optional_bundle_members.
    copy_optional_bundle_members(extracted_root, &staging_dir)?;
    // Write the metadata file into staging so the directory is fully
    // populated before it becomes visible.
    let meta_path = staging_dir.join(BROWSER4_INSTALL_METADATA_FILE_NAME);
    let contents = serde_json::to_string_pretty(&metadata).map_err(|e| e.to_string())?;
    if let Some(parent) = meta_path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    fs::write(&meta_path, contents).map_err(|e| e.to_string())?;

    // Save a copy of the release metadata alongside the installation metadata
    // so the versioned install directory is self-describing.
    if let Some(info) = release_info {
        let release_meta_path = staging_dir.join("latest-release.json");
        if let Ok(contents) = serde_json::to_string_pretty(info) {
            let _ = fs::write(&release_meta_path, contents);
        }
    }

    // Atomically swap staging → install_dir.  On the same filesystem this is
    // a single directory rename (instantaneous).  If rename fails (e.g.
    // cross-filesystem — extremely rare for temp dirs) fall back to the
    // copy-in-place approach so the install still succeeds.
    let _ = remove_path_if_exists(&install_dir);
    if let Err(_e) = fs::rename(&staging_dir, &install_dir) {
        // Fallback: copy from staging into install_dir directly.
        let _ = remove_path_if_exists(&staging_dir);
        let target_runtime = install_dir.join(BROWSER4_RUNTIME_DIR_NAME);
        let target_lib = install_dir.join(BROWSER4_LIB_DIR_NAME);
        fs::create_dir_all(&install_dir).map_err(|e| e.to_string())?;
        copy_dir_recursive(&source_runtime, &target_runtime)?;
        copy_dir_recursive(&source_lib, &target_lib)?;
        copy_optional_bundle_members(extracted_root, &install_dir)?;
        write_installed_browser4_runtime_metadata(&metadata)?;
        // Also save release metadata in the fallback path.
        if let Some(info) = release_info {
            let release_meta_path =
                versioned_install_dir(&metadata.tag).join("latest-release.json");
            if let Ok(contents) = serde_json::to_string_pretty(info) {
                let _ = fs::write(&release_meta_path, contents);
            }
        }
    }
    // Write the current-tag marker *after* install_dir is fully populated so
    // a crash between the rename and this write leaves current.tag pointing
    // to a complete (though not yet current) version rather than nothing.
    write_current_tag(&metadata.tag)?;

    // Drop superseded installs now that the new version is active; anything
    // still locked by a running backend is retried on the next launch.
    prune_old_runtime_versions(RETAINED_RUNTIME_VERSIONS);

    Ok(materialize_installed_runtime(metadata, false))
}

// ---------------------------------------------------------------------------
// Checksum utilities — used by the download cache to verify archive
// integrity on restore (self-consistency check, not external verification).
// ---------------------------------------------------------------------------

/// Compute the SHA-256 digest of a file, returning the hex-encoded string.
fn compute_file_sha256(path: &Path) -> Result<String, String> {
    let mut file =
        fs::File::open(path).map_err(|e| format!("Cannot open file for checksum: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Cannot read file for checksum: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Verify that `path` has the expected SHA-256 digest.
fn verify_file_sha256(path: &Path, expected_sha256: &str) -> Result<(), String> {
    let actual = compute_file_sha256(path)?;
    // Constant-time-ish comparison: compare lengths first, then hex strings.
    if actual.len() != expected_sha256.len() || actual != expected_sha256 {
        return Err(format!(
            "Checksum mismatch for {}:\n  expected sha256: {}\n  actual   sha256: {}",
            path.file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_else(|| path.to_string_lossy()),
            expected_sha256,
            actual
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Download cache — avoids re-downloading the same runtime bundle on every
// `install --force` (stress tests exercise this path heavily).
// ---------------------------------------------------------------------------

fn browser4_download_cache_dir() -> PathBuf {
    resolve_runtime_cache_dir().join(DOWNLOADS_DIR_NAME)
}

/// Path where a downloaded archive for the given *normalized* tag and
/// asset name would be cached.  Returns `None` when the tag is unknown
/// (i.e. `latest`) — we don't cache those because "latest" drifts.
fn cached_download_path(normalized_tag: &str, asset_name: &str) -> PathBuf {
    browser4_download_cache_dir()
        .join(normalized_tag)
        .join(asset_name)
}

/// Path to the checksum sidecar file for a cached archive.
fn cached_checksum_path(normalized_tag: &str, asset_name: &str) -> PathBuf {
    let mut base = cached_download_path(normalized_tag, asset_name).into_os_string();
    base.push(".sha256");
    PathBuf::from(base)
}

/// Copy `src` into the download cache so the next install of the same
/// tag can skip the network fetch.  A `.sha256` sidecar is written
/// alongside the archive for integrity verification on later restores.
///
/// Both files are written atomically (temp file → rename) to prevent
/// concurrent readers from observing partial writes.  Errors are swallowed
/// — a full or broken cache is never fatal.
fn try_cache_downloaded_archive(src: &Path, normalized_tag: &str, asset_name: &str) {
    let dest = cached_download_path(normalized_tag, asset_name);
    if dest.exists() {
        return; // already cached
    }
    if let Some(parent) = dest.parent() {
        if let Err(e) = fs::create_dir_all(parent) {
            eprintln!("  (skipping download cache: cannot create cache dir: {e})");
            return;
        }
    }

    // Compute the SHA-256 checksum of the source file first.
    let sha256 = match compute_file_sha256(src) {
        Ok(digest) => digest,
        Err(e) => {
            eprintln!("  (skipping download cache: cannot compute checksum: {e})");
            return;
        }
    };

    // Write archive to a temporary path and rename atomically.
    let mut dest_tmp = dest.clone();
    dest_tmp.set_extension("tmp");
    if let Err(e) = fs::copy(src, &dest_tmp) {
        eprintln!("  (skipping download cache: copy failed: {e})");
        let _ = fs::remove_file(&dest_tmp);
        return;
    }
    if let Err(e) = fs::rename(&dest_tmp, &dest) {
        eprintln!("  (skipping download cache: atomic rename failed: {e})");
        let _ = fs::remove_file(&dest_tmp);
        return;
    }

    // Write checksum sidecar atomically.
    let checksum_path = cached_checksum_path(normalized_tag, asset_name);
    let mut checksum_tmp = checksum_path.clone();
    checksum_tmp.set_extension("sha256.tmp");
    if let Err(e) = fs::write(&checksum_tmp, &sha256) {
        eprintln!("  (skipping download cache: cannot write checksum: {e})");
        let _ = fs::remove_file(&checksum_tmp);
        return;
    }
    if let Err(e) = fs::rename(&checksum_tmp, &checksum_path) {
        eprintln!("  (skipping download cache: checksum rename failed: {e})");
        let _ = fs::remove_file(&checksum_tmp);
        return;
    }

    eprintln!(
        "  Cached downloaded archive to {} (sha256: {})",
        dest.display(),
        sha256
    );
}

/// If a previously-downloaded archive for this tag+asset is cached,
/// copy it into `dest_path`, verify its integrity against the stored
/// checksum, and return `true`.
///
/// A corrupt cache entry (missing sidecar or checksum mismatch) is
/// cleaned up and `false` is returned so the caller falls back to a
/// fresh download.
fn try_restore_from_download_cache(
    normalized_tag: &str,
    asset_name: &str,
    dest_path: &Path,
) -> bool {
    let cached = cached_download_path(normalized_tag, asset_name);
    let checksum_path = cached_checksum_path(normalized_tag, asset_name);

    if !cached.exists() || !checksum_path.exists() {
        // If only one of the pair exists, clean up the orphan.
        if cached.exists() {
            eprintln!(
                "  Cached archive {} is missing its checksum file; discarding.",
                cached.display()
            );
            let _ = fs::remove_file(&cached);
        }
        if checksum_path.exists() {
            let _ = fs::remove_file(&checksum_path);
        }
        return false;
    }

    // Read the expected checksum from the sidecar file.
    let expected_sha256 = match fs::read_to_string(&checksum_path) {
        Ok(s) => s.trim().to_string(),
        Err(e) => {
            eprintln!(
                "  Cannot read cached checksum {}: {}; will re-download.",
                checksum_path.display(),
                e
            );
            let _ = fs::remove_file(&cached);
            let _ = fs::remove_file(&checksum_path);
            return false;
        }
    };

    if expected_sha256.is_empty() {
        eprintln!(
            "  Cached checksum {} is empty; will re-download.",
            checksum_path.display()
        );
        let _ = fs::remove_file(&cached);
        let _ = fs::remove_file(&checksum_path);
        return false;
    }

    // Copy the cached archive to the destination, then verify.
    if let Some(parent) = dest_path.parent() {
        let _ = fs::create_dir_all(parent);
    }

    eprintln!("  Restoring {} from download cache...", asset_name);

    match fs::copy(&cached, dest_path) {
        Ok(bytes) => {
            eprintln!(
                "  Copied {} from cache ({} bytes); verifying integrity...",
                asset_name, bytes
            );

            match verify_file_sha256(dest_path, &expected_sha256) {
                Ok(()) => {
                    eprintln!("  Checksum verified successfully.");
                    true
                }
                Err(e) => {
                    eprintln!(
                        "  Cached archive is corrupt: {}. Cleaning up and re-downloading.",
                        e
                    );
                    let _ = fs::remove_file(&cached);
                    let _ = fs::remove_file(&checksum_path);
                    let _ = fs::remove_file(dest_path);
                    false
                }
            }
        }
        Err(e) => {
            eprintln!(
                "  Cached archive exists but copy failed ({}); will re-download.",
                e
            );
            false
        }
    }
}

/// Evict old entries from the download cache, keeping only the newest `MAX`
/// versioned directories.  Non-version directories (e.g. `latest`) are left
/// untouched.  Errors are swallowed — cache eviction is best-effort and
/// never causes an install to fail.
fn evict_old_download_cache_entries() {
    const MAX_CACHED_VERSIONS: usize = 3;

    let cache_dir = browser4_download_cache_dir();
    if !cache_dir.is_dir() {
        return;
    }

    let entries = match fs::read_dir(&cache_dir) {
        Ok(e) => e,
        Err(_) => return,
    };

    let mut versioned: Vec<(Vec<u64>, PathBuf)> = Vec::new();

    for entry in entries.filter_map(|e| e.ok()) {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let dir_name = match path.file_name().and_then(|n| n.to_str()) {
            Some(name) => name,
            None => continue,
        };
        // Only consider version-tag directories (e.g. "v4.10.0").
        let parts: Vec<u64> = dir_name
            .trim_start_matches('v')
            .split('.')
            .filter_map(|s| s.parse::<u64>().ok())
            .collect();
        if parts.is_empty() || parts.len() < 2 {
            continue; // skip non-version dirs like "latest"
        }
        versioned.push((parts, path));
    }

    if versioned.len() <= MAX_CACHED_VERSIONS {
        return;
    }

    // Sort descending (newest first), then delete everything after MAX.
    versioned.sort_by(|(a, _), (b, _)| {
        for (ap, bp) in a.iter().zip(b.iter()) {
            match bp.cmp(ap) {
                std::cmp::Ordering::Equal => continue,
                other => return other,
            }
        }
        b.len().cmp(&a.len())
    });

    for (_, path) in versioned.iter().skip(MAX_CACHED_VERSIONS) {
        eprintln!("  Evicting old cached runtime: {}", path.display());
        let _ = fs::remove_dir_all(path);
    }
}

// ---------------------------------------------------------------------------
// Concurrent install protection
// ---------------------------------------------------------------------------

/// Advisory lock that serialises concurrent `install` / `upgrade` runs.
///
/// Uses a directory-creation approach (`mkdir`) which is atomic on all
/// mainstream filesystems.  The lock is released when the guard is dropped.
struct RuntimeInstallLock {
    lock_dir: PathBuf,
    acquired: bool,
}

/// Check whether a process with the given PID is still running.
fn is_pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // Signal 0 performs error checking but sends no signal.
        // Returns 0 if the process exists, -1 with ESRCH if it doesn't.
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        unsafe { kill(pid as i32, 0) == 0 }
    }
    #[cfg(windows)]
    {
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        extern "system" {
            fn OpenProcess(dwDesiredAccess: u32, bInheritHandle: i32, dwProcessId: u32) -> isize;
            fn CloseHandle(hObject: isize) -> i32;
        }
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle == 0 {
                return false;
            }
            CloseHandle(handle);
            true
        }
    }
}

/// Read the PID recorded in the lock directory, if any.
fn read_lock_pid(lock_dir: &Path) -> Option<u32> {
    let pid_file = lock_dir.join("pid");
    match fs::read_to_string(&pid_file) {
        Ok(contents) => contents.trim().parse::<u32>().ok(),
        Err(_) => None,
    }
}

impl RuntimeInstallLock {
    /// Attempt to acquire the install lock, blocking up to `timeout` seconds.
    fn acquire(timeout: Duration) -> Result<Self, String> {
        let lock_dir = runtime_versions_dir().join(INSTALL_LOCK_DIR_NAME);
        // Ensure the parent directory exists before we attempt the atomic
        // mkdir — create_dir only creates the leaf and fails if intermediate
        // directories are missing (e.g. on a fresh install where the runtime
        // versions directory hasn't been created yet).
        fs::create_dir_all(runtime_versions_dir())
            .map_err(|e| format!("Failed to create runtime versions directory: {e}"))?;
        let deadline = Instant::now() + timeout;

        loop {
            match fs::create_dir(&lock_dir) {
                Ok(()) => {
                    // Write our PID into the lock directory for debugging.
                    let pid_file = lock_dir.join("pid");
                    let _ = fs::write(&pid_file, std::process::id().to_string());
                    return Ok(RuntimeInstallLock {
                        lock_dir,
                        acquired: true,
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    // Check whether the lock holder is still alive.
                    let lock_stale = read_lock_pid(&lock_dir)
                        .map(|pid| !is_pid_alive(pid))
                        .unwrap_or(false);
                    if lock_stale {
                        // The process that created this lock is gone — clean it up.
                        let _ = fs::remove_dir_all(&lock_dir);
                        // Retry the acquisition immediately (the next loop iteration
                        // will attempt create_dir again).
                        continue;
                    }
                    if Instant::now() >= deadline {
                        // The lock holder is still alive after our full timeout.
                        let _ = fs::remove_dir_all(&lock_dir);
                        return Err(format!(
                            "Another browser4-cli install or upgrade is already in progress \
                             and did not finish within {} seconds.  \
                             If you are sure no other install is running, remove \
                             {} manually and retry.",
                            timeout.as_secs(),
                            lock_dir.display()
                        ));
                    }
                    eprintln!(
                        "Another browser4-cli install/upgrade is in progress; waiting... \
                         ({:.0}s remaining)",
                        deadline
                            .saturating_duration_since(Instant::now())
                            .as_secs_f64()
                            .max(0.0)
                    );
                    std::thread::sleep(Duration::from_millis(500));
                }
                Err(e) => {
                    return Err(format!(
                        "Failed to acquire install lock at {}: {e}",
                        lock_dir.display()
                    ));
                }
            }
        }
    }
}

impl Drop for RuntimeInstallLock {
    fn drop(&mut self) {
        if self.acquired {
            let _ = fs::remove_dir_all(&self.lock_dir);
        }
    }
}

/// Reuse a fully installed runtime for `tag` instead of downloading it again.
///
/// Marks `tag` as current on the way.  Called twice by [`install_browser4_runtime`]:
/// before the install lock (the fast path) and again after acquiring it — a
/// concurrent CLI may have installed the very same version while this process
/// was queued, and without the second check two racing auto-updaters each
/// re-download the ~200 MB bundle.
fn reuse_installed_runtime(tag: Option<&str>, force: bool) -> Option<InstalledBrowser4Runtime> {
    if force {
        return None;
    }
    let tag = tag?;
    let versioned_dir = versioned_install_dir(tag);
    if !install_dir_contains_runtime(&versioned_dir) {
        return None;
    }
    let metadata = read_installed_browser4_runtime_metadata_for(&versioned_dir)?;
    if read_current_tag().as_deref() != Some(tag) {
        let _ = write_current_tag(tag);
    }
    Some(materialize_installed_runtime(metadata, true))
}

pub async fn install_browser4_runtime(
    tag: Option<&str>,
    force: bool,
) -> Result<InstalledBrowser4Runtime, String> {
    let platform = detect_current_runtime_bundle_platform()?;
    let mut requested_tag = normalize_release_tag(tag);
    let mut release_info: Option<LatestReleaseInfo> = None;

    // When the caller asked for "latest" (no explicit --tag), try to resolve
    // the concrete version tag from the mirror's metadata API.  This avoids
    // relying on URL redirect parsing (which breaks with CDN-backed mirrors
    // like GitHub) and enables the download cache and early-exit fast-path.
    if requested_tag.is_none() {
        let mirrors = load_mirrors();
        if let Some((resolved, info)) = resolve_latest_tag(&mirrors).await {
            eprintln!(
                "Resolved latest release: {} (from mirror metadata)",
                resolved
            );
            // Best-effort: surface a newer release candidate (e.g. v4.14.0-rc.1)
            // so users on the stable track can opt into the RC explicitly.
            // Skipped when the currently installed tag already IS that RC
            // (otherwise the hint would be confusing on the RC track).
            if let Some(rc_tag) = resolve_newer_rc_tag(&mirrors, &resolved).await {
                let already_on_rc = read_current_tag().as_deref() == Some(rc_tag.as_str());
                if !already_on_rc {
                    eprintln!(
                        "💡 A newer release candidate is available: {rc_tag}\n   \
                         To try it: browser4-cli upgrade --tag {rc_tag}"
                    );
                }
            }
            requested_tag = Some(resolved);
            release_info = Some(info);
        } else {
            eprintln!(
                "Note: could not resolve the latest release tag from mirror metadata. \
                 Falling back to /latest/download/ URL redirect."
            );
        }
    }

    if let Some(runtime) = reuse_installed_runtime(requested_tag.as_deref(), force) {
        return Ok(runtime);
    }

    let asset_name = platform.asset_name();
    // Acquire an advisory lock to prevent concurrent install/upgrade runs
    // from corrupting the versioned install directory.
    let _install_lock =
        RuntimeInstallLock::acquire(Duration::from_secs(INSTALL_LOCK_TIMEOUT_SECS))?;

    // Re-check under the lock: the fast path above ran before this process
    // queued behind another install, which may have completed this exact
    // version in the meantime.
    if let Some(runtime) = reuse_installed_runtime(requested_tag.as_deref(), force) {
        return Ok(runtime);
    }

    // Check available disk space before downloading.  We need at least
    // ~2 GB free (200 MB download + 200 MB extraction + headroom).
    // This is a best-effort check — the actual free space may change
    // between the check and the download.
    {
        let check_path = runtime_versions_dir();
        if let Ok(available) = fs_disk_space_available(&check_path) {
            const MIN_FREE_BYTES: u64 = 2 * 1024 * 1024 * 1024; // 2 GB
            if available < MIN_FREE_BYTES {
                return Err(format!(
                    "Insufficient disk space at {}: only {:.1} MB available, \
                     need at least {:.0} MB.  Free up space or set \
                     BROWSER4_RUNTIME_DIR to a filesystem with more room.",
                    check_path.display(),
                    available as f64 / 1_048_576.0,
                    MIN_FREE_BYTES as f64 / 1_048_576.0,
                ));
            }
        }
    }

    let mirrors = load_mirrors();
    // Determine whether BROWSER4_RELEASES_BASE_URL is in effect — when it is
    // there is only a single custom mirror and speed testing is pointless.
    let is_single_mirror_override = env::var(BROWSER4_RELEASES_BASE_URL_ENV)
        .ok()
        .map_or(false, |v| !v.trim().is_empty());
    let temp_dir = create_runtime_install_temp_dir()?;
    let archive_path = temp_dir.join(&asset_name);
    let extraction_dir = temp_dir.join("extract");

    // If we have a concrete tag, try the download cache first so repeated
    // install runs don't re-fetch the same ~200 MB bundle from the network
    // every time.  When --force is given the user explicitly wants a fresh
    // download, so skip the cache in that case.
    let cache_hit = if force {
        false
    } else {
        match requested_tag.as_deref() {
            Some(normalized) => {
                try_restore_from_download_cache(normalized, &asset_name, &archive_path)
            }
            None => false,
        }
    };

    let install_result = async {
        if cache_hit {
            // Already staged in archive_path — skip download.
            eprintln!(
                "Using cached Browser4 runtime bundle for {} (skip download).",
                asset_name
            );
            // We need a DownloadedFile for the metadata below.
            // Reconstruct it from what we know.  The final_url is set to a
            // sentinel value rather than the first mirror's URL so that
            // inspecting browser4-installation.json doesn't mislead the user
            // into thinking this file was just downloaded from that URL.
            let downloaded = DownloadedFile {
                final_url: "(restored from download cache)".to_string(),
                bytes_written: fs::metadata(&archive_path).map(|m| m.len()).unwrap_or(0),
            };
            extract_runtime_bundle_archive(
                &archive_path,
                &extraction_dir,
                platform.archive_kind(),
            )?;
            let extracted_root = resolve_runtime_bundle_root(&extraction_dir)?;
            let resolved_tag = requested_tag
                .as_deref()
                .map(String::from)
                .unwrap_or_else(|| {
                    let fallback =
                        format!("unknown-{}", chrono::Utc::now().format("%Y%m%dT%H%M%S"));
                    eprintln!(
                        "⚠  Could not determine the release version tag (cache-hit path). \
                         Using fallback identifier: {fallback}"
                    );
                    fallback
                });
            let metadata = InstalledBrowser4RuntimeMetadata {
                tag: resolved_tag,
                asset_name: asset_name.clone(),
                download_url: downloaded.final_url,
                installed_at: chrono::Utc::now().to_rfc3339(),
            };
            commit_installed_browser4_runtime(&extracted_root, metadata, None)
        } else {
            // Build a prioritised list of mirrors to try.
            // The first mirror is either the single override or the result of
            // speed-test / cached-preference selection.  Remaining mirrors
            // follow in the order they appear in the config, deduplicated.
            let (preferred_mirror, _was_speed_tested) = if is_single_mirror_override {
                (&mirrors[0], false)
            } else {
                select_best_mirror(&mirrors, tag).await
            };

            let mut ordered_mirrors: Vec<&DownloadMirror> = Vec::with_capacity(mirrors.len());
            ordered_mirrors.push(preferred_mirror);
            for mirror in &mirrors {
                if normalize_base_url_for_comparison(&mirror.base_url)
                    != normalize_base_url_for_comparison(&preferred_mirror.base_url)
                {
                    ordered_mirrors.push(mirror);
                }
            }

            // Warn about mirrors that don't support /latest/ resolution when
            // no explicit --tag was given (they will be skipped below).
            if requested_tag.is_none() {
                let unsupported: Vec<&str> = ordered_mirrors
                    .iter()
                    .filter(|m| !m.supports_latest_resolution)
                    .map(|m| m.name.as_str())
                    .collect();
                if !unsupported.is_empty() {
                    eprintln!(
                        "Note: mirror(s) {} do not resolve \"latest\" automatically. \
                         If all downloads fail, specify an exact --tag.",
                        unsupported.join(", ")
                    );
                }
            }

            let mut last_error = String::new();
            let mut download_succeeded = false;
            let mut downloaded = DownloadedFile {
                final_url: String::new(),
                bytes_written: 0,
            };

            for (attempt, mirror) in ordered_mirrors.iter().enumerate() {
                // Skip mirrors that don't support latest resolution when no
                // explicit --tag was given — they would 404.
                if requested_tag.is_none() && !mirror.supports_latest_resolution {
                    eprintln!(
                        "Skipping mirror '{}' (does not support /latest/ resolution).",
                        mirror.name
                    );
                    continue;
                }

                if attempt > 0 {
                    eprintln!("Retrying with mirror '{}'...", mirror.name);
                }

                let download_url = mirror_download_url(mirror, tag, &asset_name);
                eprintln!(
                    "Downloading Browser4 runtime bundle from {}...",
                    download_url
                );

                match download_file(&download_url, &archive_path).await {
                    Ok(d) => {
                        downloaded = d;
                        download_succeeded = true;
                        break;
                    }
                    Err(e) => {
                        eprintln!("Download from '{}' failed: {e}", mirror.name);
                        last_error = e;
                        // Continue to the next mirror.
                    }
                }
            }

            if !download_succeeded {
                // All mirrors exhausted — invalidate the preference cache so
                // the next run doesn't pick the same failing mirror.
                delete_mirror_preference_cache();
                let help = if is_single_mirror_override {
                    format!(
                        "The configured {BROWSER4_RELEASES_BASE_URL_ENV} is unreachable; \
                         update it to point to a working release server."
                    )
                } else {
                    format!(
                        "Help: configure additional mirrors in {} or set \
                         {BROWSER4_RELEASES_BASE_URL_ENV} to point to a working release server.",
                        mirrors_config_path().display()
                    )
                };
                return Err(format!(
                    "Failed to download from all {} mirror(s). Last error: {last_error}\n{help}",
                    ordered_mirrors.len(),
                ));
            }

            eprintln!(
                "Downloaded {} bytes for Browser4 runtime bundle.",
                downloaded.bytes_written
            );

            // Compute SHA-256 of the downloaded archive for self-consistency.
            // If a previously-cached archive exists for this tag+asset, compare
            // checksums — a mismatch signals a corrupt or tampered download.
            if let Some(normalized) = requested_tag.as_deref() {
                match compute_file_sha256(&archive_path) {
                    Ok(fresh_checksum) => {
                        let cached_checksum_path = cached_checksum_path(normalized, &asset_name);
                        if cached_checksum_path.exists() {
                            if let Ok(expected) = fs::read_to_string(&cached_checksum_path) {
                                let expected = expected.trim();
                                if !expected.is_empty() && fresh_checksum != expected {
                                    eprintln!(
                                        "⚠  Checksum mismatch with previously cached archive! \
                                         The new download may be corrupt. \
                                         Evicting stale cache entry."
                                    );
                                    let _ = fs::remove_file(&cached_download_path(
                                        normalized,
                                        &asset_name,
                                    ));
                                    let _ = fs::remove_file(&cached_checksum_path);
                                }
                            }
                        }
                    }
                    Err(e) => {
                        eprintln!("⚠  Could not compute checksum of downloaded archive: {e}");
                    }
                }
            }

            // Cache the downloaded archive for future runs (only when we have
            // a concrete tag — "latest" is too ephemeral).
            if let Some(normalized) = requested_tag.as_deref() {
                try_cache_downloaded_archive(&archive_path, normalized, &asset_name);
            }

            eprintln!(
                "Extracting Browser4 runtime bundle ({} bytes)...",
                fs::metadata(&archive_path).map(|m| m.len()).unwrap_or(0)
            );
            extract_runtime_bundle_archive(
                &archive_path,
                &extraction_dir,
                platform.archive_kind(),
            )?;
            eprintln!("Extraction complete.");

            let extracted_root = resolve_runtime_bundle_root(&extraction_dir)?;
            let resolved_tag = parse_release_tag_from_url(&downloaded.final_url)
                .or(requested_tag.clone())
                .unwrap_or_else(|| {
                    let fallback =
                        format!("unknown-{}", chrono::Utc::now().format("%Y%m%dT%H%M%S"));
                    eprintln!(
                        "⚠  Could not determine the release version tag from the download URL. \
                         Using fallback identifier: {fallback}"
                    );
                    fallback
                });
            let metadata = InstalledBrowser4RuntimeMetadata {
                tag: resolved_tag,
                asset_name: asset_name.clone(),
                download_url: downloaded.final_url,
                installed_at: chrono::Utc::now().to_rfc3339(),
            };
            commit_installed_browser4_runtime(&extracted_root, metadata, release_info.as_ref())
        }
    }
    .await;

    // Best-effort eviction of old cached versions to prevent unbounded
    // disk growth on CI machines and long-lived developer workstations.
    evict_old_download_cache_entries();

    cleanup_prepared_launch_dir(Some(temp_dir));
    install_result
}

// ---------------------------------------------------------------------------
// Chrome / Chromium detection and auto-install
// ---------------------------------------------------------------------------

/// Try to locate an installed Google Chrome or Chromium executable.
// ---------------------------------------------------------------------------
// Playwright browser discovery
// ---------------------------------------------------------------------------
//
// Playwright installs browsers under a platform-specific cache directory:
//   Windows: %USERPROFILE%\AppData\Local\ms-playwright\
//   macOS:   ~/Library/Caches/ms-playwright/
//   Linux:   ~/.cache/ms-playwright/
//
// Each browser lives in a versioned subdirectory:
//   chromium-1114/chrome-win/chrome.exe       (Windows)
//   chromium-1114/chrome-mac/Chromium.app/…   (macOS)
//   chromium-1114/chrome-linux/chrome         (Linux)
//
// The `PLAYWRIGHT_BROWSERS_PATH` env var overrides the default root.
// ---------------------------------------------------------------------------

/// Return the list of root directories where Playwright may have installed
/// browsers.  The `PLAYWRIGHT_BROWSERS_PATH` env var takes precedence;
/// otherwise the platform default is returned.
fn playwright_install_roots() -> Vec<PathBuf> {
    // 1. Explicit env var override — can contain multiple paths separated by
    //    the platform path separator (":" on Unix, ";" on Windows).
    if let Ok(raw) = env::var("PLAYWRIGHT_BROWSERS_PATH") {
        let trimmed = raw.trim().to_string();
        if !trimmed.is_empty() {
            return env::split_paths(&trimmed).collect();
        }
    }

    // 2. Platform default.
    let home = match dirs::home_dir() {
        Some(h) => h,
        None => return vec![],
    };

    if cfg!(target_os = "windows") {
        vec![home.join("AppData").join("Local").join("ms-playwright")]
    } else if cfg!(target_os = "macos") {
        vec![home.join("Library").join("Caches").join("ms-playwright")]
    } else {
        // Linux: both XDG and legacy locations.
        vec![
            home.join(".cache").join("ms-playwright"),
            home.join("ms-playwright"),
        ]
    }
}

/// Platform-specific relative path from a Playwright browser version directory
/// to the Chromium / Chrome binary.
fn playwright_chromium_relative_exe_path() -> &'static [&'static str] {
    if cfg!(target_os = "windows") {
        // Playwright on 64-bit Windows uses "chrome-win64"; the 32-bit
        // "chrome-win" is also possible.  Prefer the full browser, then
        // the headless shell variant.
        &[
            "chrome-win64\\chrome.exe",
            "chrome-win\\chrome.exe",
            "chrome-headless-shell-win64\\chrome-headless-shell.exe",
            "chrome-headless-shell-win\\chrome-headless-shell.exe",
        ]
    } else if cfg!(target_os = "macos") {
        &["chrome-mac/Chromium.app/Contents/MacOS/Chromium"]
    } else {
        // Linux
        &[
            "chrome-linux/chrome",
            "chrome-headless-shell-linux/chrome-headless-shell",
        ]
    }
}

/// Platform-specific relative path from a Playwright browser version directory
/// to the Microsoft Edge binary.
fn playwright_edge_relative_exe_path() -> &'static [&'static str] {
    if cfg!(target_os = "windows") {
        &["chrome-win64\\msedge.exe", "chrome-win\\msedge.exe"]
    } else if cfg!(target_os = "macos") {
        &["chrome-mac/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"]
    } else {
        &["chrome-linux/msedge"]
    }
}

/// Search Playwright install directories for a browser binary matching
/// `browser_prefixes` (e.g. `["chromium", "chrome"]`) and the given
/// platform-specific relative exe paths.
fn find_browser_in_playwright(
    browser_prefixes: &[&str],
    relative_exe_paths: &[&str],
) -> Option<PathBuf> {
    for root in playwright_install_roots() {
        let entries = match fs::read_dir(&root) {
            Ok(e) => e,
            Err(_) => continue,
        };

        let mut version_dirs: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
            .map(|e| e.path())
            .collect();

        // Sort descending so newer versions (higher build numbers) are tried
        // first.  Build numbers are monotonic integers.
        version_dirs.sort_by(|a, b| {
            let a_name = a.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let b_name = b.file_name().and_then(|n| n.to_str()).unwrap_or("");
            // Reverse: higher build number → tried first.
            b_name.cmp(a_name)
        });

        for version_dir in &version_dirs {
            let dir_name = version_dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("");

            // Check whether this directory matches one of the requested browser
            // prefixes (e.g. "chromium-1114" matches prefix "chromium").
            let matches_prefix = browser_prefixes
                .iter()
                .any(|prefix| dir_name == *prefix || dir_name.starts_with(&format!("{prefix}-")));
            if !matches_prefix {
                continue;
            }

            for rel in relative_exe_paths {
                let candidate = version_dir.join(rel);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    None
}

/// Locate a Chromium / Chrome executable installed by Playwright.
fn find_chrome_in_playwright() -> Option<PathBuf> {
    find_browser_in_playwright(
        &["chromium", "chrome"],
        playwright_chromium_relative_exe_path(),
    )
}

/// Locate a Microsoft Edge executable installed by Playwright.
fn find_edge_in_playwright() -> Option<PathBuf> {
    find_browser_in_playwright(&["msedge", "edge"], playwright_edge_relative_exe_path())
}

pub fn find_chrome_executable() -> Option<std::path::PathBuf> {
    let candidates: &[&str] = if cfg!(target_os = "windows") {
        &[
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        ]
    } else if cfg!(target_os = "macos") {
        &[
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
        ]
    } else {
        // Linux: check common install locations before falling back to PATH.
        &[
            "/opt/google/chrome/chrome",
            "/opt/google/chrome-stable/chrome",
            "/opt/google/chromium/chromium",
            "/usr/bin/google-chrome",
            "/usr/bin/google-chrome-stable",
            "/usr/bin/chromium-browser",
            "/usr/bin/chromium",
            "/usr/lib64/chromium-browser/chromium-browser",
        ]
    };

    for path in candidates {
        if std::path::Path::new(path).exists() {
            // On Unix, verify the file is actually executable — not just a
            // broken symlink, data file, or script without +x.  The Java side
            // does its own isExecutable() check, but filtering here avoids
            // passing a useless path via -Dchrome.path that would cause the
            // JVM to throw a RuntimeException before even trying to launch.
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Ok(meta) = std::fs::metadata(path) {
                    if meta.permissions().mode() & 0o111 != 0 {
                        return Some(std::path::PathBuf::from(path));
                    }
                }
                // Not executable — keep searching.
                continue;
            }
            #[cfg(not(unix))]
            {
                return Some(std::path::PathBuf::from(path));
            }
        }
    }
    // Playwright-installed Chromium / Chrome (cross-platform)
    if let Some(path) = find_chrome_in_playwright() {
        return Some(path);
    }

    // Linux / fallback: check PATH
    for name in &[
        "google-chrome",
        "google-chrome-stable",
        "chromium-browser",
        "chromium",
    ] {
        if let Some(path) = find_in_path(name) {
            return Some(path);
        }
    }

    None
}

/// Try to locate an installed Microsoft Edge executable.
/// Searched after Chrome/Chromium — Edge is a fallback.
pub fn find_edge_executable() -> Option<PathBuf> {
    let candidates: &[&str] = if cfg!(target_os = "windows") {
        &[
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
        ]
    } else if cfg!(target_os = "macos") {
        &["/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"]
    } else {
        // Linux
        &[
            "/opt/microsoft/msedge/msedge",
            "/usr/bin/microsoft-edge",
            "/usr/bin/microsoft-edge-stable",
        ]
    };

    for path in candidates {
        if Path::new(path).exists() {
            return Some(PathBuf::from(path));
        }
    }

    // Playwright-installed Microsoft Edge (cross-platform)
    if let Some(path) = find_edge_in_playwright() {
        return Some(path);
    }

    // Linux / fallback: check PATH
    for name in &["microsoft-edge", "microsoft-edge-stable", "msedge"] {
        if let Some(path) = find_in_path(name) {
            return Some(path);
        }
    }

    None
}

/// Locate a usable browser binary by checking, in order:
///   1. The `BROWSER4_BROWSER_PATH` env var
///   2. `find_chrome_executable()` (Chrome / Chromium)
///   3. `find_edge_executable()` (Microsoft Edge fallback)
///
/// Returns `None` when every strategy fails.
pub fn find_browser_executable() -> Option<PathBuf> {
    // 1. Env var override (highest priority)
    if let Ok(path) = env::var(BROWSER4_BROWSER_PATH_ENV) {
        let trimmed = path.trim().to_string();
        if !trimmed.is_empty() {
            let p = PathBuf::from(&trimmed);
            if p.exists() {
                eprintln!(
                    "Using browser from {}: {}",
                    BROWSER4_BROWSER_PATH_ENV, trimmed
                );
                return Some(p);
            }
            eprintln!(
                "Warning: {} is set to {:?} but that path does not exist; falling back.",
                BROWSER4_BROWSER_PATH_ENV, trimmed
            );
        }
    }

    // 2. Chrome / Chromium (existing logic)
    if let Some(chrome) = find_chrome_executable() {
        return Some(chrome);
    }

    // 3. Microsoft Edge (fallback)
    find_edge_executable()
}

// ---------------------------------------------------------------------------
// Browser channel resolution for `attach --cdp <channel>`
// ---------------------------------------------------------------------------

/// The channel names `--cdp <channel>` accepts, as one string for error
/// messages and help text.
pub const SUPPORTED_BROWSER_CHANNELS: &str = "chrome, chrome-beta, chrome-dev, chrome-canary, \
     msedge, msedge-beta, msedge-dev, msedge-canary, brave, brave-beta, ego-lite";

/// The channel names `--extension <channel>` accepts, as one string for error
/// messages and help text.
///
/// Narrower than [SUPPORTED_BROWSER_CHANNELS]: the Browser4 extension relay is
/// only exercised in Chrome and Edge, so `ego-lite` (CDP-only) is refused there
/// instead of opening a connect page in a browser the extension may never
/// answer from.
pub const SUPPORTED_EXTENSION_CHANNELS: &str =
    "chrome, chrome-beta, chrome-dev, chrome-canary, msedge, msedge-beta, msedge-dev, msedge-canary";

/// Known browser channels for `attach --cdp <channel>` / `attach --extension <channel>`.
#[derive(Debug, Clone, PartialEq)]
pub enum BrowserChannel {
    Chrome,
    ChromeBeta,
    ChromeDev,
    ChromeCanary,
    MsEdge,
    MsEdgeBeta,
    MsEdgeDev,
    MsEdgeCanary,
    /// Brave Browser — Chromium fork with privacy/shield defaults; supports
    /// standard CDP debugging port like Chrome/Edge.
    Brave,
    BraveBeta,
    /// Citro Labs "ego (lite)" — a Chromium fork (verified Chromium 156) that
    /// serves CDP but neither writes a `DevToolsActivePort` file nor announces
    /// itself under a product name of its own (`/json/version` reports
    /// `Chrome/<version>` exactly like Chrome).
    EgoLite,
}

impl BrowserChannel {
    /// Parse a channel name string (case-insensitive).
    pub fn from_str(s: &str) -> Option<BrowserChannel> {
        match s.to_ascii_lowercase().as_str() {
            "chrome" | "google-chrome" | "google chrome" => Some(BrowserChannel::Chrome),
            "chrome-beta" | "google-chrome-beta" => Some(BrowserChannel::ChromeBeta),
            "chrome-dev" | "google-chrome-dev" => Some(BrowserChannel::ChromeDev),
            "chrome-canary" | "google-chrome-canary" => Some(BrowserChannel::ChromeCanary),
            "msedge" | "edge" | "microsoft-edge" | "microsoft edge" => Some(BrowserChannel::MsEdge),
            "msedge-beta" | "edge-beta" | "microsoft-edge-beta" => Some(BrowserChannel::MsEdgeBeta),
            "msedge-dev" | "edge-dev" | "microsoft-edge-dev" => Some(BrowserChannel::MsEdgeDev),
            "msedge-canary" | "edge-canary" | "microsoft-edge-canary" => {
                Some(BrowserChannel::MsEdgeCanary)
            }
            "brave" | "brave-browser" | "brave browser" => Some(BrowserChannel::Brave),
            "brave-beta" | "brave-browser-beta" => Some(BrowserChannel::BraveBeta),
            "ego-lite" | "ego" | "ego lite" | "egolite" => Some(BrowserChannel::EgoLite),
            _ => None,
        }
    }

    /// Default remote debugging port for this channel.
    pub fn default_debug_port(&self) -> u16 {
        match self {
            BrowserChannel::Chrome => 9222,
            BrowserChannel::ChromeBeta => 9223,
            BrowserChannel::ChromeDev => 9224,
            BrowserChannel::ChromeCanary => 9225,
            BrowserChannel::MsEdge => 9222,
            BrowserChannel::MsEdgeBeta => 9223,
            BrowserChannel::MsEdgeDev => 9224,
            BrowserChannel::MsEdgeCanary => 9225,
            BrowserChannel::Brave => 9222,
            BrowserChannel::BraveBeta => 9226,
            // Not a conventional port (ego lite has none); this is only the
            // value the "start it with a debug port" recipes suggest.
            BrowserChannel::EgoLite => 9222,
        }
    }

    /// Executable name used to filter running processes (without extension).
    pub fn executable_name(&self) -> &'static str {
        match self {
            BrowserChannel::Chrome
            | BrowserChannel::ChromeBeta
            | BrowserChannel::ChromeDev
            | BrowserChannel::ChromeCanary => "chrome",
            BrowserChannel::MsEdge
            | BrowserChannel::MsEdgeBeta
            | BrowserChannel::MsEdgeDev
            | BrowserChannel::MsEdgeCanary => "msedge",
            BrowserChannel::Brave | BrowserChannel::BraveBeta => "brave",
            // `ego.exe` — the launcher of a normal ego (lite) install.
            BrowserChannel::EgoLite => "ego",
        }
    }

    /// Whether a conventional debug port (9222/…) may be probed for this
    /// channel.
    ///
    /// Chrome and Edge publish one, and the channel family decides which of
    /// them owns port 9222. ego lite is a Chromium fork with an *identical*
    /// CDP product string, so a probe on 9222 can only tell "a Chromium is
    /// listening", never which one — it would bind a Chrome running there and
    /// call it ego lite. Its endpoints are therefore derived from its own
    /// processes (command line and listening sockets) only.
    pub fn has_conventional_debug_port(&self) -> bool {
        !matches!(self, BrowserChannel::EgoLite)
    }
}

/// Resolve a channel name to its browser executable name.
///
/// For known channels, returns the executable name (e.g. "chrome", "msedge").
/// Unknown channels are returned as-is, allowing users to specify raw executable
/// names.
impl std::fmt::Display for BrowserChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            BrowserChannel::Chrome => "chrome",
            BrowserChannel::ChromeBeta => "chrome-beta",
            BrowserChannel::ChromeDev => "chrome-dev",
            BrowserChannel::ChromeCanary => "chrome-canary",
            BrowserChannel::MsEdge => "msedge",
            BrowserChannel::MsEdgeBeta => "msedge-beta",
            BrowserChannel::MsEdgeDev => "msedge-dev",
            BrowserChannel::MsEdgeCanary => "msedge-canary",
            BrowserChannel::Brave => "brave",
            BrowserChannel::BraveBeta => "brave-beta",
            BrowserChannel::EgoLite => "ego-lite",
        };
        write!(f, "{}", s)
    }
}

impl BrowserChannel {
    /// Whether this is the stable release of its family.
    ///
    /// Stable channels may fall back to the family's generic executable finder
    /// (Playwright downloads, snap/flatpak wrappers, custom PATH entries); a
    /// Beta/Dev/Canary build is a DIFFERENT browser, never a substitute for it.
    pub fn is_stable(&self) -> bool {
        matches!(self, BrowserChannel::Chrome | BrowserChannel::MsEdge | BrowserChannel::Brave)
    }

    /// Browser family this channel belongs to: `"chrome"`, `"edge"`, `"brave"`,
    /// or `"ego"`.
    pub fn family(&self) -> &'static str {
        match self {
            BrowserChannel::Chrome
            | BrowserChannel::ChromeBeta
            | BrowserChannel::ChromeDev
            | BrowserChannel::ChromeCanary => "chrome",
            BrowserChannel::MsEdge
            | BrowserChannel::MsEdgeBeta
            | BrowserChannel::MsEdgeDev
            | BrowserChannel::MsEdgeCanary => "edge",
            BrowserChannel::Brave | BrowserChannel::BraveBeta => "brave",
            BrowserChannel::EgoLite => "ego",
        }
    }
}

/// Conventional install locations for one channel's executable.
///
/// Chromium browsers install every release channel side by side under a
/// channel-specific product directory, so these are exact paths, not search
/// hints. Canary builds live in the per-user directory on Windows.
fn channel_executable_candidates(channel: &BrowserChannel) -> Vec<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let program_files_x86 = r"C:\Program Files (x86)";
        let program_files = r"C:\Program Files";
        let local = env::var("LOCALAPPDATA").ok().map(PathBuf::from);
        let chrome = |dir: &str| {
            vec![
                PathBuf::from(format!(r"{program_files}\Google\{dir}\Application\chrome.exe")),
                PathBuf::from(format!(r"{program_files_x86}\Google\{dir}\Application\chrome.exe")),
            ]
        };
        let edge = |dir: &str| {
            vec![
                PathBuf::from(format!(r"{program_files_x86}\Microsoft\{dir}\Application\msedge.exe")),
                PathBuf::from(format!(r"{program_files}\Microsoft\{dir}\Application\msedge.exe")),
            ]
        };
        match channel {
            BrowserChannel::Chrome => chrome("Chrome"),
            BrowserChannel::ChromeBeta => chrome("Chrome Beta"),
            BrowserChannel::ChromeDev => chrome("Chrome Dev"),
            BrowserChannel::ChromeCanary => local
                .map(|base| vec![base.join(r"Google\Chrome SxS\Application\chrome.exe")])
                .unwrap_or_default(),
            BrowserChannel::MsEdge => edge("Edge"),
            BrowserChannel::MsEdgeBeta => edge("Edge Beta"),
            BrowserChannel::MsEdgeDev => edge("Edge Dev"),
            BrowserChannel::MsEdgeCanary => local
                .map(|base| vec![base.join(r"Microsoft\Edge SxS\Application\msedge.exe")])
                .unwrap_or_default(),
            // Brave — stable install lives in BraveSoftware\Brave-Browser
            // under both Program Files and Program Files (x86). Beta shares
            // the same directory on Windows (side-loaded release channel).
            BrowserChannel::Brave | BrowserChannel::BraveBeta => vec![
                PathBuf::from(format!(
                    r"{program_files}\BraveSoftware\Brave-Browser\Application\brave.exe"
                )),
                PathBuf::from(format!(
                    r"{program_files_x86}\BraveSoftware\Brave-Browser\Application\brave.exe"
                )),
            ],
            // ego (lite) ships a per-machine install only; the executable lives
            // one level above its versioned `Application\<version>` payload.
            BrowserChannel::EgoLite => vec![
                PathBuf::from(format!(
                    r"{program_files}\Citro Labs\ego lite\Application\ego.exe"
                )),
                PathBuf::from(format!(
                    r"{program_files_x86}\Citro Labs\ego lite\Application\ego.exe"
                )),
            ],
        }
    }
    #[cfg(target_os = "macos")]
    {
        let apps = "/Applications";
        match channel {
            BrowserChannel::Chrome => {
                vec![PathBuf::from(format!("{apps}/Google Chrome.app/Contents/MacOS/Google Chrome"))]
            }
            BrowserChannel::ChromeBeta => {
                vec![PathBuf::from(format!("{apps}/Google Chrome Beta.app/Contents/MacOS/Google Chrome Beta"))]
            }
            BrowserChannel::ChromeDev => {
                vec![PathBuf::from(format!("{apps}/Google Chrome Dev.app/Contents/MacOS/Google Chrome Dev"))]
            }
            BrowserChannel::ChromeCanary => {
                vec![PathBuf::from(format!("{apps}/Google Chrome Canary.app/Contents/MacOS/Google Chrome Canary"))]
            }
            BrowserChannel::MsEdge => {
                vec![PathBuf::from(format!("{apps}/Microsoft Edge.app/Contents/MacOS/Microsoft Edge"))]
            }
            BrowserChannel::MsEdgeBeta => {
                vec![PathBuf::from(format!("{apps}/Microsoft Edge Beta.app/Contents/MacOS/Microsoft Edge Beta"))]
            }
            BrowserChannel::MsEdgeDev => {
                vec![PathBuf::from(format!("{apps}/Microsoft Edge Dev.app/Contents/MacOS/Microsoft Edge Dev"))]
            }
            BrowserChannel::MsEdgeCanary => {
                vec![PathBuf::from(format!("{apps}/Microsoft Edge Canary.app/Contents/MacOS/Microsoft Edge Canary"))]
            }
            // Brave installs as "Brave Browser.app" on macOS; there is no
            // separate beta app bundle — Beta is a release channel.
            BrowserChannel::Brave | BrowserChannel::BraveBeta => {
                vec![PathBuf::from(format!("{apps}/Brave Browser.app/Contents/MacOS/Brave Browser"))]
            }
            // ego (lite) is distributed for Windows only.
            BrowserChannel::EgoLite => Vec::new(),
        }
    }
    #[cfg(all(target_os = "linux", not(target_os = "macos")))]
    {
        match channel {
            BrowserChannel::Chrome => vec![PathBuf::from("/opt/google/chrome/chrome")],
            BrowserChannel::ChromeBeta => vec![PathBuf::from("/opt/google/chrome-beta/chrome")],
            BrowserChannel::ChromeDev => vec![PathBuf::from("/opt/google/chrome-unstable/chrome")],
            BrowserChannel::ChromeCanary => vec![PathBuf::from("/opt/google/chrome-canary/chrome")],
            BrowserChannel::MsEdge => vec![PathBuf::from("/opt/microsoft/msedge/msedge")],
            BrowserChannel::MsEdgeBeta => vec![PathBuf::from("/opt/microsoft/msedge-beta/msedge")],
            BrowserChannel::MsEdgeDev => vec![PathBuf::from("/opt/microsoft/msedge-dev/msedge")],
            BrowserChannel::MsEdgeCanary => vec![PathBuf::from("/opt/microsoft/msedge-canary/msedge")],
            // Brave on Linux ships under /opt/brave.com/brave, plus snap/flatpak
            // fallbacks handled by the generic finder downstream.
            BrowserChannel::Brave | BrowserChannel::BraveBeta => {
                vec![PathBuf::from("/opt/brave.com/brave/brave-browser")]
            }
            // ego (lite) is distributed for Windows only.
            BrowserChannel::EgoLite => Vec::new(),
        }
    }
}

/// PATH names a non-stable channel may be installed under on Linux/macOS.
fn channel_path_names(channel: &BrowserChannel) -> &'static [&'static str] {
    match channel {
        BrowserChannel::ChromeBeta => &["google-chrome-beta"],
        BrowserChannel::ChromeDev => &["google-chrome-unstable"],
        BrowserChannel::ChromeCanary => &["google-chrome-canary"],
        BrowserChannel::MsEdgeBeta => &["microsoft-edge-beta"],
        BrowserChannel::MsEdgeDev => &["microsoft-edge-dev"],
        BrowserChannel::MsEdgeCanary => &["microsoft-edge-canary"],
        BrowserChannel::BraveBeta => &["brave-browser-beta"],
        // ego (lite) has no PATH entry; it resolves from its install directory.
        BrowserChannel::EgoLite => &[],
        // Stable channels have richer finders (Playwright, PATH, install roots).
        BrowserChannel::Chrome | BrowserChannel::MsEdge | BrowserChannel::Brave => &[],
    }
}

/// True when `path` names a file this platform can execute.
fn is_launchable_file(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        match std::fs::metadata(path) {
            Ok(meta) => meta.is_file() && meta.permissions().mode() & 0o111 != 0,
            Err(_) => false,
        }
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// The installed executable of one browser channel, **without crossing
/// families or channels**.
///
/// `attach --extension msedge` opens the connect page by launching Edge with
/// the `chrome-extension://` URL. Falling back to Chrome (or to the OS default
/// handler through `cmd /c start`) put that page in a browser the user never
/// asked for, and the extension there then connected the session to Chrome —
/// the "requested msedge, got Chrome" confusion. A channel whose own
/// executable cannot be found therefore resolves to `None` and the caller
/// prints the URL for a manual open in the right browser.
///
/// Stable channels additionally use [find_chrome_executable] /
/// [find_edge_executable] (Playwright downloads, PATH, custom install roots);
/// Beta/Dev/Canary only match their own install location.
pub fn find_browser_executable_for_channel(channel: &str) -> Option<PathBuf> {
    let ch = BrowserChannel::from_str(channel)?;
    for candidate in channel_executable_candidates(&ch) {
        if is_launchable_file(&candidate) {
            return Some(candidate);
        }
    }
    if ch.is_stable() {
        return if ch.family() == "edge" {
            find_edge_executable()
        } else {
            find_chrome_executable()
        };
    }
    for name in channel_path_names(&ch) {
        if let Some(path) = find_in_path(name) {
            return Some(path);
        }
    }
    None
}

/// Where a candidate CDP port was discovered (used in diagnostics).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CdpCandidateSource {
    /// `<user-data-dir>/DevToolsActivePort` — the file Chrome writes whenever
    /// remote debugging is active, including the built-in
    /// `chrome://inspect/#remote-debugging` mode.
    DevToolsActivePort,
    /// `--remote-debugging-port=N` (N != 0) on the browser's command line.
    ProcessFlag,
    /// Another port the browser process listens on — this is how a browser
    /// started with `--remote-debugging-port=0` is discovered.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    ProcessListener,
    /// The channel's conventional debug port.
    DefaultPort,
    /// The 9222–9333 fallback scan.
    PortScan,
}

/// One candidate CDP endpoint, with the source that produced it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CdpCandidate {
    port: u16,
    /// Browser-level WebSocket path (`/devtools/browser/<uuid>`) when the source
    /// published one — the second line of `DevToolsActivePort`. It is what makes
    /// a WebSocket-only endpoint (Chrome's built-in remote debugging) attachable.
    browser_ws_path: Option<String>,
    source: CdpCandidateSource,
}

impl CdpCandidate {
    fn new(port: u16, source: CdpCandidateSource) -> Self {
        Self {
            port,
            browser_ws_path: None,
            source,
        }
    }

    /// A candidate that carries the browser-level WebSocket path published next
    /// to the port.
    fn with_browser_ws_path(port: u16, browser_ws_path: Option<String>, source: CdpCandidateSource) -> Self {
        Self {
            port,
            browser_ws_path: browser_ws_path.filter(|path| !path.trim().is_empty()),
            source,
        }
    }
}

/// What a probe learned about one candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
struct CdpProbe {
    candidate: CdpCandidate,
    /// Any HTTP answer — even 404 — proves a listener; a refused connection does not.
    listening: bool,
    /// `GET /json/version` answered 2xx, i.e. legacy HTTP discovery is served.
    http_discovery: bool,
    /// Status of `GET /json/version` when an HTTP response was received.
    version_status: Option<u16>,
    /// `Browser` identity reported by `/json/version`.
    browser: Option<String>,
    /// `page` targets listed by `/json`; `None` when `/json` did not answer 2xx.
    page_targets: Option<usize>,
    /// URLs of the first few `page` targets listed by `/json`, query and fragment
    /// stripped ([page_targets_of]). Empty when `/json` did not answer 2xx.
    page_urls: Vec<String>,
    /// `ws://…/devtools/browser/<uuid>` when known: from `/json/version`'s
    /// `webSocketDebuggerUrl`, else from the `DevToolsActivePort` path.
    browser_ws_url: Option<String>,
}

impl CdpProbe {
    /// The all-negative probe a candidate starts from: nothing is known until
    /// the HTTP round trip answers, but a published socket path is already
    /// usable for a WebSocket-only endpoint.
    fn unprobed(candidate: CdpCandidate) -> Self {
        let browser_ws_url = candidate
            .browser_ws_path
            .as_deref()
            .map(|path| format!("ws://localhost:{}{path}", candidate.port));
        Self {
            candidate,
            listening: false,
            http_discovery: false,
            version_status: None,
            browser: None,
            page_targets: None,
            page_urls: Vec::new(),
            browser_ws_url,
        }
    }

    /// HTTP attachability: the endpoint lists at least one page target, which is
    /// what the `/json`-based driver needs.
    fn attachable(&self) -> bool {
        self.page_targets.unwrap_or(0) > 0
    }

    /// A listener that serves no HTTP discovery endpoint. Chrome ≥144's built-in
    /// "Allow remote debugging for this browser instance" mode keeps the
    /// browser-level WebSocket on that port but answers `/json*` with 404, so no
    /// page target can be resolved over HTTP.
    fn websocket_only(&self) -> bool {
        self.listening && !self.http_discovery
    }

    /// A WebSocket-only endpoint whose browser socket is known is attachable too:
    /// the driver discovers pages with `Target.getTargets` over that socket.
    fn websocket_attachable(&self) -> bool {
        self.websocket_only() && self.browser_ws_url.is_some()
    }

    /// Whether this probe is worth attaching to, over either transport.
    fn attachable_any(&self) -> bool {
        self.attachable() || self.websocket_attachable()
    }

    /// The endpoint URL to hand to the backend.
    fn endpoint(&self) -> Option<String> {
        if self.attachable() {
            Some(cdp_endpoint_url(self.candidate.port))
        } else {
            self.browser_ws_url.clone()
        }
    }

    /// Short human-readable description used in error messages.
    fn describe(&self) -> String {
        let pages = match self.page_targets {
            Some(count) => format!("pages={count}"),
            None if self.browser_ws_url.is_some() => "WebSocket-only".to_string(),
            None => "no /json".to_string(),
        };
        match self.browser.as_deref() {
            Some(browser) => format!("port {} ({browser} · {pages})", self.candidate.port),
            None => format!("port {} ({pages})", self.candidate.port),
        }
    }
}

fn cdp_endpoint_url(port: u16) -> String {
    format!("http://localhost:{port}")
}

/// Endpoint of the first attachable probe: an HTTP endpoint when one lists page
/// targets, else the browser-level WebSocket of a WebSocket-only endpoint.
fn first_attachable_endpoint(probes: &[CdpProbe]) -> Option<String> {
    probes
        .iter()
        .find(|probe| probe.attachable_any())
        .and_then(|probe| probe.endpoint())
}

/// Probe candidates in order, skipping ports that were already probed, and stop
/// at the first one that can be attached to — the later, more expensive stages
/// only run when no earlier candidate qualifies.
fn probe_candidates(candidates: &[CdpCandidate], seen: &mut Vec<u16>) -> Vec<CdpProbe> {
    let mut probes = Vec::new();
    for candidate in candidates {
        if seen.contains(&candidate.port) {
            continue;
        }
        seen.push(candidate.port);
        let probe = probe_cdp_candidate(candidate.clone());
        let attachable = probe.attachable_any();
        probes.push(probe);
        if attachable {
            break;
        }
    }
    probes
}

/// Resolve a channel name to a CDP endpoint URL.
///
/// Candidate endpoints are gathered from every source that can describe a
/// running browser, probed in order, and the first candidate that can host a
/// page wins:
///
/// 1. The channel's conventional port (9222/…) — a browser deliberately started
///    with `--remote-debugging-port=<default>` expresses the clearest intent and
///    must not lose to a leftover Browser4-managed browser on a random port.
/// 2. `<user-data-dir>/DevToolsActivePort` plus `--remote-debugging-port=N` —
///    the two places a browser itself publishes its debug endpoint.
/// 3. Other ports the browser process listens on (Windows) — this is what makes
///    a browser started with `--remote-debugging-port=0` discoverable.
/// 4. A 9222–9333 scan, as a last resort.
///
/// The result is an `http://localhost:<port>` endpoint when the candidate lists
/// page targets over `/json`, and otherwise the browser-level **WebSocket URL**
/// (`ws://…/devtools/browser/<uuid>`, published by `DevToolsActivePort`) for
/// WebSocket-only endpoints — Chrome's built-in remote debugging, which answers
/// every `/json*` request with 404. When nothing is attachable the error names
/// what was found instead of handing a doomed endpoint to the backend.
pub fn resolve_channel_to_endpoint(channel: &str) -> Result<String, String> {
    let ch = BrowserChannel::from_str(channel).ok_or_else(|| {
        format!(
            "Unknown browser channel: {channel}. \
             Supported channels: {SUPPORTED_BROWSER_CHANNELS}"
        )
    })?;

    let executable_name = ch.executable_name();
    let default_port = ch.default_debug_port();

    // Every probe is kept so a total failure can name what was actually found
    // instead of handing the backend an endpoint that cannot be attached to.
    let command_lines = browser_process_command_lines(executable_name);
    let mut seen: Vec<u16> = Vec::new();
    let mut probes: Vec<CdpProbe> = Vec::new();

    // Stage 0 — the channel's conventional port (9222/…). A browser the user
    // deliberately started with `--remote-debugging-port=<default>` expresses
    // the clearest intent, so it must win over a leftover Browser4-managed
    // browser on a RANDOM port that DevToolsActivePort discovery would
    // otherwise find first. When nothing answers on the conventional port we
    // fall through to the broader discovery below (the port is recorded in
    // `seen`, so it is not probed twice).
    //
    // Skipped for a channel whose browser cannot be told apart from the one
    // that owns that port (ego lite reports the same CDP product as Chrome):
    // probing it would answer "attachable" for a Chrome and bind it as ego lite.
    if ch.has_conventional_debug_port() {
        let conventional = [CdpCandidate::new(default_port, CdpCandidateSource::DefaultPort)];
        probes.extend(probe_candidates(&conventional, &mut seen));
        if let Some(endpoint) = first_attachable_endpoint(&probes) {
            return Ok(endpoint);
        }
    }

    // Stage 1 — what the browser itself publishes: DevToolsActivePort (written
    // in every remote-debugging mode, including Chrome's built-in
    // chrome://inspect toggle), then the --remote-debugging-port it was started
    // with.
    let mut published: Vec<CdpCandidate> = Vec::new();
    for dir in devtools_active_port_dirs(&ch, &command_lines) {
        if let Some(active_port) = read_devtools_active_port(&dir) {
            published.push(CdpCandidate::with_browser_ws_path(
                active_port.port,
                active_port.browser_path,
                CdpCandidateSource::DevToolsActivePort,
            ));
        }
    }
    if let Some(port) = parse_remote_debugging_port(&command_lines).filter(|port| *port != 0) {
        published.push(CdpCandidate::new(port, CdpCandidateSource::ProcessFlag));
    }
    probes.extend(probe_candidates(&published, &mut seen));
    if let Some(endpoint) = first_attachable_endpoint(&probes) {
        return Ok(endpoint);
    }

    // Stage 2 — other ports the browser process listens on. This is what makes
    // Browser4-managed browsers (random debug port) discoverable by channel name.
    let listeners = process_listener_candidates(executable_name);
    probes.extend(probe_candidates(&listeners, &mut seen));
    if let Some(endpoint) = first_attachable_endpoint(&probes) {
        return Ok(endpoint);
    }

    // Stage 3 — the channel's conventional port was already probed first
    // (Stage 0) and recorded in `seen`, so there is nothing to do here.

    // Stage 4 — scan a range of ports concurrently: a localhost
    // connection-refused is near-instant, but sequential scanning would still
    // pay the HTTP timeout for every open non-CDP port, so probe all at once.
    // A blind sweep cannot tell ego lite from Chrome either, so it is limited
    // to channels that own a conventional port.
    if ch.has_conventional_debug_port() {
        probes.extend(scan_for_attachable_cdp_endpoint(9222, 9333));
        if let Some(endpoint) = first_attachable_endpoint(&probes) {
            return Ok(endpoint);
        }
    }

    if matches!(ch, BrowserChannel::EgoLite) {
        return Err(describe_no_attachable_egolite_endpoint(
            &probes,
            executable_name,
            default_port,
        ));
    }

    Err(describe_no_attachable_endpoint(
        &probes,
        channel,
        executable_name,
        default_port,
    ))
}

/// Command lines of every running process whose executable matches
/// `executable_name`.
fn browser_process_command_lines(executable_name: &str) -> Vec<String> {
    browser_processes_command_lines(&[executable_name])
}

/// Command lines of running processes matching **any** of `names`.
///
/// One OS query for the whole set: callers that need several browser families
/// (e.g. extension-profile discovery, which considers Chrome and Edge) must not
/// pay for one PowerShell spawn per name.
pub(crate) fn browser_processes_command_lines(names: &[&str]) -> Vec<String> {
    if names.is_empty() {
        return Vec::new();
    }

    let output = if cfg!(target_os = "windows") {
        // Windows: try PowerShell (Get-CimInstance) first, fall back to
        // deprecated wmic for older Windows versions.
        match windows_process_list(names) {
            Some(output) => output,
            None => return Vec::new(),
        }
    } else {
        // macOS / Linux: use ps with `-o args=` for the full command line
        // (BSD `command=` may truncate long lines; `args=` is the portable
        // column for the complete argument vector).
        match std::process::Command::new("ps")
            .args(["-e", "-o", "args="])
            .output()
        {
            Ok(output) => output,
            Err(_) => return Vec::new(),
        }
    };

    String::from_utf8_lossy(&output.stdout)
        .lines()
        // Only consider lines that actually reference one of the executables.
        .filter(|line| {
            let lower = line.to_ascii_lowercase();
            names.iter().any(|name| lower.contains(name))
        })
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect()
}

/// Which browser family a running-browser command line belongs to.
///
/// The OS reports the executable path as the first token, so the token's file
/// stem settles the family: `msedge` / `Microsoft Edge` → Edge,
/// `chrome` / `chromium` / `google-chrome` → Chrome. Quoted paths break the
/// first token at the space (`"C:\Program`), which is why the whole line is
/// searched as a fallback — Edge is checked first there, because an Edge
/// profile directory may carry `chrome` in its path while an Edge binary is
/// called `msedge` (or `Microsoft Edge` on macOS).
pub fn browser_family_of_process_line(line: &str) -> Option<&'static str> {
    fn stem(token: &str) -> String {
        let name = token.rsplit(['/', '\\']).next().unwrap_or(token);
        let name = name.trim_matches('"').to_ascii_lowercase();
        name.strip_suffix(".exe").unwrap_or(&name).to_string()
    }

    if let Some(first) = line.split_whitespace().next() {
        let stem = stem(first);
        if stem.starts_with("msedge") {
            return Some("edge");
        }
        if stem.starts_with("ego") {
            return Some("ego-lite");
        }
        // Brave's binary is `brave.exe` / `Brave Browser`; its UA never says
        // "Brave", so the executable stem is the only identification.
        if stem.starts_with("brave") {
            return Some("brave");
        }
        if stem.starts_with("chrome") || stem.starts_with("chromium") || stem.starts_with("google-chrome") {
            return Some("chrome");
        }
    }

    // Fallback — the first token may be a quoted path with spaces, so do a
    // substring search on the whole line.  Order matters: ego-lite and Edge
    // command lines carry Chromium flags like `--top-chrome-webui` that would
    // misclassify them as Chrome if we checked "chrome" first.  Check the
    // non-Chrome families up front, then settle Chrome by the more specific
    // "chrome.exe" / "chromium" / "chrome" substrings.
    let lower = line.to_ascii_lowercase();
    if lower.contains("msedge") || lower.contains("microsoft edge") || lower.contains("microsoft-edge") {
        Some("edge")
    } else if lower.contains("ego.exe") || lower.contains("ego lite") || lower.contains("citro") {
        Some("ego-lite")
    } else if lower.contains("brave") {
        Some("brave")
    } else if lower.contains("chrome.exe") || lower.contains("chromium") || lower.contains("chrome") {
        Some("chrome")
    } else {
        None
    }
}

/// The `--remote-debugging-port=N` value a browser was started with, if any.
///
/// `Some(0)` means Chrome picked a free port at random (Browser4-launched
/// browsers use this). The value 0 is not a usable endpoint by itself, so
/// callers fall through to DevToolsActivePort and listening-port discovery.
fn parse_remote_debugging_port(command_lines: &[String]) -> Option<u16> {
    let mut requested: Option<u16> = None;
    for line in command_lines {
        for part in line.split_whitespace() {
            if let Some(port_str) = part.strip_prefix("--remote-debugging-port=") {
                if let Ok(port) = port_str.trim_matches('"').parse::<u16>() {
                    requested = Some(port);
                }
            }
        }
    }
    requested
}

/// `--user-data-dir=<path>` values on one command line.
///
/// Handles both forms the OS reports:
/// `--user-data-dir="C:\Users\me\App Data\profile"` (quoted) and the unquoted
/// variants `--user-data-dir=C:\profiles\one`, including Windows' habit of
/// appending a stray closing quote and a `/prefetch:N` token to child
/// processes.
pub(crate) fn parse_user_data_dirs_from_line(line: &str) -> Vec<PathBuf> {
    const MARKER: &str = "--user-data-dir=";
    let mut dirs = Vec::new();
    let mut rest = line;
    while let Some(idx) = rest.find(MARKER) {
        let after = &rest[idx + MARKER.len()..];
        // `consumed` walks past the opening quote and the value, so a second
        // occurrence later on the same line is still found.
        let (value, consumed) = if let Some(quoted) = after.strip_prefix('"') {
            let value = quoted.split('"').next().unwrap_or("");
            (value.to_string(), 1 + value.len() + 1)
        } else {
            // Unquoted: the value runs to a stray closing quote or to the next
            // `--flag`; within that window the path is reassembled over spaces
            // while it still names an existing directory, because a launcher may
            // pass a path containing spaces without quoting it.
            let end = [after.find('"'), after.find(" --")]
                .into_iter()
                .flatten()
                .min()
                .unwrap_or(after.len());
            (user_data_dir_value(&after[..end]), end)
        };
        let value = value.trim();
        if value.is_empty() {
            break;
        }
        dirs.push(PathBuf::from(value));
        rest = &after[consumed.min(after.len())..];
    }
    dirs
}

/// The directory named at the start of `window`.
///
/// Whitespace inside an unquoted `--user-data-dir` value is ambiguous — it can
/// separate the path from the next token, or be part of the path. The file
/// system settles it: score every token prefix and keep the **longest** that is
/// an existing directory, so
/// `C:\...\PULSAR_CHROME /prefetch:4` yields the profile (nothing longer
/// exists) while `C:\...\Edge\User Data` is not cut down to the shorter
/// `…\Edge\User` directory that happens to exist next to it. When no prefix
/// exists the whole window is returned — callers verify the directory exists
/// before scanning it.
fn user_data_dir_value(window: &str) -> String {
    let window = window.trim();
    if window.is_empty() {
        return String::new();
    }

    let mut candidate = String::new();
    let mut longest_existing: Option<String> = None;
    for token in window.split_whitespace() {
        if !candidate.is_empty() {
            candidate.push(' ');
        }
        candidate.push_str(token);
        if Path::new(&candidate).is_dir() {
            longest_existing = Some(candidate.clone());
        }
    }
    longest_existing.unwrap_or_else(|| window.to_string())
}

/// Contents of a `DevToolsActivePort` file: the debug port and the
/// browser-level WebSocket path Chrome publishes next to it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DevToolsActivePort {
    port: u16,
    /// `/devtools/browser/<uuid>` — `None` when the file holds only a port.
    browser_path: Option<String>,
}

/// Port and browser socket path from a `DevToolsActivePort` file, whose first
/// line is the port and whose second line is the browser-level WebSocket path:
///
/// ```text
/// 4887
/// /devtools/browser/8b91cacf-…
/// ```
///
/// The file is left behind when the browser exits, so a parsed port is only a
/// candidate — the probe decides whether anything still answers there.
fn parse_devtools_active_port(content: &str) -> Option<DevToolsActivePort> {
    let mut lines = content.lines();
    let port = lines
        .next()?
        .trim()
        .parse::<u16>()
        .ok()
        .filter(|port| *port != 0)?;
    let browser_path = lines
        .next()
        .map(|line| line.trim().to_string())
        .filter(|path| !path.is_empty());
    Some(DevToolsActivePort { port, browser_path })
}

/// Directories that may hold a `DevToolsActivePort` file, most specific first:
/// the `--user-data-dir` of every running browser process, then the channel's
/// conventional user-data directory — a browser running its default profile
/// carries no `--user-data-dir` on the command line.
fn devtools_active_port_dirs(channel: &BrowserChannel, command_lines: &[String]) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for line in command_lines {
        for dir in parse_user_data_dirs_from_line(line) {
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    }
    for root in browser_user_data_roots(channel) {
        if !dirs.contains(&root) {
            dirs.push(root);
        }
    }
    dirs
}

/// Read the debug port (and browser socket path) published in
/// `<dir>/DevToolsActivePort`.
fn read_devtools_active_port(dir: &Path) -> Option<DevToolsActivePort> {
    let files = [
        dir.join("DevToolsActivePort"),
        dir.join("Default").join("DevToolsActivePort"),
    ];
    files
        .iter()
        .find_map(|file| fs::read_to_string(file).ok())
        .and_then(|content| parse_devtools_active_port(&content))
}

/// Conventional user-data directories for a channel, the channel's own family
/// first.
fn browser_user_data_roots(channel: &BrowserChannel) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();

    // ego (lite) keeps its own profile tree and is never a Chrome/Edge
    // substitute, so only its directory is considered.
    if let BrowserChannel::EgoLite = channel {
        #[cfg(target_os = "windows")]
        if let Ok(local) = env::var("LOCALAPPDATA") {
            roots.push(
                PathBuf::from(local)
                    .join("Citro Labs")
                    .join("ego lite")
                    .join("User Data"),
            );
        }
        return roots;
    }

    let edge = is_edge_channel(channel);
    let brave = matches!(channel, BrowserChannel::Brave | BrowserChannel::BraveBeta);

    #[cfg(target_os = "windows")]
    {
        if let Ok(local) = env::var("LOCALAPPDATA") {
            let base = PathBuf::from(local);
            if brave {
                roots.push(
                    base.join("BraveSoftware")
                        .join("Brave-Browser")
                        .join("User Data"),
                );
            }
            let edge_root = base.join("Microsoft").join("Edge").join("User Data");
            let chrome_root = base.join("Google").join("Chrome").join("User Data");
            roots.push(if edge { edge_root.clone() } else { chrome_root.clone() });
            roots.push(if edge { chrome_root } else { edge_root });
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = env::var("HOME") {
            let base = PathBuf::from(home).join("Library").join("Application Support");
            if brave {
                roots.push(base.join("BraveSoftware").join("Brave-Browser"));
            }
            let edge_root = base.join("Microsoft Edge");
            let chrome_root = base.join("Google").join("Chrome");
            roots.push(if edge { edge_root.clone() } else { chrome_root.clone() });
            roots.push(if edge { chrome_root } else { edge_root });
        }
    }
    #[cfg(all(target_os = "linux", not(target_os = "macos")))]
    {
        if let Ok(home) = env::var("HOME") {
            let base = PathBuf::from(home).join(".config");
            if brave {
                roots.push(base.join("BraveSoftware").join("Brave-Browser"));
            }
            let edge_root = base.join("microsoft-edge");
            let chrome_root = base.join("google-chrome");
            roots.push(if edge { edge_root.clone() } else { chrome_root.clone() });
            roots.push(if edge { chrome_root } else { edge_root });
        }
    }

    roots
}

/// Whether this channel belongs to the Microsoft Edge family.
fn is_edge_channel(channel: &BrowserChannel) -> bool {
    matches!(
        channel,
        BrowserChannel::MsEdge
            | BrowserChannel::MsEdgeBeta
            | BrowserChannel::MsEdgeDev
            | BrowserChannel::MsEdgeCanary
    )
}

/// Whether this channel is Citro Labs "ego (lite)".
pub fn is_egolite_channel(channel: &str) -> bool {
    matches!(
        BrowserChannel::from_str(channel),
        Some(BrowserChannel::EgoLite)
    )
}

/// Every port the browser process is listening on, in the order PowerShell
/// reports them.
///
/// Windows-only: discovering the real port of a browser started with
/// `--remote-debugging-port=0` relies on `Get-NetTCPConnection` keyed to the
/// process id.
#[cfg(target_os = "windows")]
fn process_listener_candidates(executable_name: &str) -> Vec<CdpCandidate> {
    let Some(pid) = resolve_executable_pid(executable_name) else {
        return Vec::new();
    };
    let ps_cmd = format!(
        "Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue | Where-Object {{ $_.OwningProcess -eq {pid} }} | Select-Object -ExpandProperty LocalPort"
    );
    let Ok(out) = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", &ps_cmd])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.trim().parse::<u16>().ok())
        .map(|port| CdpCandidate::new(port, CdpCandidateSource::ProcessListener))
        .collect()
}

// Stub for non-Windows platforms — the listening-port tier is Windows-only.
#[cfg(not(target_os = "windows"))]
fn process_listener_candidates(_executable_name: &str) -> Vec<CdpCandidate> {
    Vec::new()
}

/// How long a CDP HTTP probe may take, per request.  Localhost answers in
/// milliseconds; the ceiling only bounds a wedged port.
const CDP_PROBE_TIMEOUT: Duration = Duration::from_secs(2);

/// The client every CDP probe uses.
///
/// One client per process (not per port) keeps the connection pool warm when
/// several ports are probed in parallel, which is what makes `discover` fast
/// enough to stay a preflight.
fn cdp_probe_client() -> Option<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .timeout(CDP_PROBE_TIMEOUT)
        .build()
        .ok()
}

/// Probe one candidate: is anything listening, does it serve HTTP discovery, how
/// many page targets does it list, and what browser-level WebSocket does it
/// publish?
fn probe_cdp_candidate(candidate: CdpCandidate) -> CdpProbe {
    match cdp_probe_client() {
        Some(client) => probe_cdp_candidate_with(&client, candidate),
        None => CdpProbe::unprobed(candidate),
    }
}

/// [probe_cdp_candidate] over a caller-provided client, so a batch of ports can
/// share one connection pool and be probed concurrently.
fn probe_cdp_candidate_with(client: &reqwest::blocking::Client, candidate: CdpCandidate) -> CdpProbe {
    let port = candidate.port;
    let mut probe = CdpProbe::unprobed(candidate);
    // Probe over IPv4 explicitly: `localhost` may resolve to `::1` first, and a
    // Chromium debug listener binds 127.0.0.1 only — the failed AAAA attempt
    // would cost a connect timeout on dual-stack machines.
    let version_url = format!("http://127.0.0.1:{port}/json/version");
    match client.get(&version_url).send() {
        Ok(response) => {
            // Any HTTP answer proves a listener, even when the path is unknown:
            // Chrome's built-in remote debugging answers 404 on every /json* path.
            probe.listening = true;
            probe.version_status = Some(response.status().as_u16());
            if response.status().is_success() {
                probe.http_discovery = true;
                if let Ok(body) = response.json::<serde_json::Value>() {
                    probe.browser = body
                        .get("Browser")
                        .and_then(|value| value.as_str())
                        .map(|browser| browser.to_string());
                    // Prefer the socket the browser itself advertises over one
                    // reconstructed from a port file.
                    if let Some(url) = body.get("webSocketDebuggerUrl").and_then(|value| value.as_str()) {
                        if url.contains("/devtools/browser") {
                            probe.browser_ws_url = Some(url.to_string());
                        }
                    }
                }
            }
        }
        Err(_) => {
            // A refused connection means nothing is listening; a timeout on a
            // port that does accept TCP still counts as a listener.
            probe.listening = is_localhost_port_listening(port);
        }
    }

    if probe.listening {
        let list_url = format!("http://127.0.0.1:{port}/json");
        if let Ok(response) = client.get(&list_url).send() {
            if response.status().is_success() {
                if let Ok(body) = response.json::<serde_json::Value>() {
                    let (page_targets, page_urls) = page_targets_of(&body);
                    probe.page_targets = Some(page_targets);
                    probe.page_urls = page_urls;
                }
            }
        }
    }

    probe
}

/// How many page URLs `discover` shows per CDP browser.
const DISCOVER_MAX_PAGE_URLS: usize = 5;

/// Longest page URL `discover` shows, in characters.
const DISCOVER_MAX_PAGE_URL_CHARS: usize = 120;

/// The pages in a `/json` listing: how many `page` targets it holds, and the
/// URLs of the first [DISCOVER_MAX_PAGE_URLS] of them.
///
/// Which browser already has the target site open is the only observable hint
/// of where a login lives, so `discover` shows these URLs next to each CDP
/// browser. They are the user's own tabs and the text ends up in an agent's
/// prompt, so the query (session tokens, search text) and the fragment are
/// dropped from every URL.
fn page_targets_of(listing: &serde_json::Value) -> (usize, Vec<String>) {
    let mut page_targets = 0;
    let mut page_urls = Vec::new();
    let Some(targets) = listing.as_array() else {
        return (page_targets, page_urls);
    };
    for target in targets {
        let is_page = target.get("type").and_then(|value| value.as_str()) == Some("page");
        if !is_page {
            continue;
        }
        page_targets += 1;
        if page_urls.len() < DISCOVER_MAX_PAGE_URLS {
            if let Some(url) = target.get("url").and_then(|value| value.as_str()) {
                if let Some(url) = page_url_without_query(url) {
                    page_urls.push(url);
                }
            }
        }
    }
    (page_targets, page_urls)
}

/// A page URL without its query, fragment or userinfo, cut to
/// [DISCOVER_MAX_PAGE_URL_CHARS] characters; `None` for a blank.
///
/// The URL ends up in an agent's prompt and in logs, so everything that carries a
/// credential is dropped: the query (session tokens, search text), the fragment, and
/// the userinfo of a URL a user opened with embedded credentials
/// (`http://admin:pw@router/`). The path itself is kept — it is what tells an agent
/// which site the browser already has open.
fn page_url_without_query(url: &str) -> Option<String> {
    let end = url.find(['?', '#']).unwrap_or(url.len());
    let url = strip_url_userinfo(url[..end].trim());
    if url.is_empty() {
        return None;
    }
    let cut = url
        .char_indices()
        .nth(DISCOVER_MAX_PAGE_URL_CHARS)
        .map(|(index, _)| index)
        .unwrap_or(url.len());
    Some(url[..cut].to_string())
}

/// `scheme://user:pass@host/path` → `scheme://host/path`; anything else unchanged.
///
/// Only the authority is touched, and only up to its first `/`: an `@` later in the
/// path is data, and a URL without `://` has no authority to rewrite.
fn strip_url_userinfo(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let (authority, path) = rest.split_at(authority_end);
    let Some((_, host)) = authority.rsplit_once('@') else {
        return url.to_string();
    };
    format!("{scheme}://{host}{path}")
}

/// Cheap localhost TCP probe, used when the HTTP request to a listening port did
/// not complete.
fn is_localhost_port_listening(port: u16) -> bool {
    let ipv4 = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    if TcpStream::connect_timeout(&ipv4, Duration::from_millis(250)).is_ok() {
        return true;
    }
    let ipv6 = SocketAddr::new(IpAddr::V6(std::net::Ipv6Addr::LOCALHOST), port);
    TcpStream::connect_timeout(&ipv6, Duration::from_millis(250)).is_ok()
}

/// One local browser that serves CDP because it was started with
/// `--remote-debugging-port`, as reported by `attach --list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredBrowser {
    /// Browser family from the process command line: `chrome`, `edge`,
    /// `ego-lite`, or `unknown` when only the CDP identity below names it.
    pub family: &'static str,
    /// The port `attach --cdp <port>` should use.
    pub port: u16,
    /// `--user-data-dir=…`, which identifies *which* profile is logged in.
    pub user_data_dir: Option<String>,
    /// True when the endpoint is attachable over *either* transport: legacy HTTP
    /// discovery, or a WebSocket-only endpoint whose browser socket is known.
    pub reachable: bool,
    /// Chrome's built-in remote debugging (`chrome://inspect/#remote-debugging`)
    /// keeps the browser socket but answers `/json*` with 404, so pages can only
    /// be listed over WebSocket.
    pub websocket_only: bool,
    /// Started with `--headless` / `--headless=new`.
    ///
    /// Detected from argv, never from the User-Agent: `--headless=new` reports a
    /// normal Chrome UA (`HeadlessChrome` only appears in the old headless
    /// mode), so UA sniffing would miss the common case.
    pub headless: bool,
    /// `ws://localhost:<port>/devtools/browser/<uuid>` when the endpoint
    /// published it — what a WebSocket-only endpoint must be attached by.
    pub browser_ws_url: Option<String>,
    /// Identity the endpoint reported (e.g. `Chrome/141.0.7390.55`).
    pub browser: Option<String>,
    /// Page targets the endpoint lists; `None` when it did not answer.
    pub page_targets: Option<usize>,
    /// URLs of up to 5 pages the endpoint lists, query and fragment stripped.
    /// Empty when it did not answer or lists no page.
    pub page_urls: Vec<String>,
}

impl DiscoveredBrowser {
    /// The `--cdp` value that attaches to this browser.
    pub fn cdp_endpoint(&self) -> String {
        cdp_endpoint_url(self.port)
    }
}

/// Browser family of a discovered command line, including ego lite.
///
/// [browser_family_of_process_line] classifies the Chrome and Edge families;
/// ego lite is Chromium-based but is not called Chrome, so its own executable
/// stem settles it.
fn discovered_browser_family(line: &str) -> &'static str {
    if let Some(family) = browser_family_of_process_line(line) {
        return family;
    }
    let first = line.split_whitespace().next().unwrap_or("");
    let name = first.rsplit(['/', '\\']).next().unwrap_or(first);
    let name = name.trim_matches('"').to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    if name.starts_with("ego") {
        return "ego-lite";
    }
    "unknown"
}

/// Enumerate local browsers started with a remote debugging port.
///
/// This is the discovery half of `attach --list`: a browser the user is already
/// logged in to is normally started with `--remote-debugging-port=9222`, and the
/// port is otherwise only findable by digging through process command lines.
/// One OS process query covers every supported browser family, then one CDP
/// probe per distinct port — a browser process can outlive its listener, so the
/// probe result is what makes an entry usable.
///
/// `--remote-debugging-port=0` asks the browser for a random port and publishes
/// the answer in `<user-data-dir>/DevToolsActivePort`; that file is read so a
/// Browser4-managed browser is listed too.
pub fn discover_debuggable_browsers() -> Vec<DiscoveredBrowser> {
    // Every family Browser4 can drive, including the macOS/Linux spellings of
    // Edge (`Microsoft Edge`, `microsoft-edge`) and Brave.  A hardcoded
    // `["chrome","chromium","msedge","ego"]` made `attach --list` blind to those
    // on every non-Windows machine.
    discover_debuggable_browsers_from(&browser_processes_command_lines(
        &system_browser_process_names(),
    ))
}

/// How many ports `discover` probes at once.
///
/// The ports are independent localhost round trips, so the batch is bound by the
/// slowest one instead of their sum — five automation browsers used to cost five
/// sequential probe budgets. Eight keeps the thread count modest while still
/// collapsing a typical machine (2–6 ports) into one round.
const DISCOVER_PROBE_THREADS: usize = 8;

/// The `--cdp` channel that drives a discovered family.
fn channel_for_family(family: &str) -> Option<BrowserChannel> {
    match family {
        "chrome" => Some(BrowserChannel::Chrome),
        "edge" => Some(BrowserChannel::MsEdge),
        "brave" => Some(BrowserChannel::Brave),
        "ego-lite" => Some(BrowserChannel::EgoLite),
        _ => None,
    }
}

/// The `--cdp` value a user types for a discovered family, when it has one.
pub fn channel_name_for_family(family: &str) -> Option<&'static str> {
    match family {
        "chrome" => Some("chrome"),
        "edge" => Some("msedge"),
        "brave" => Some("brave"),
        "ego-lite" => Some("ego-lite"),
        _ => None,
    }
}

/// The primary profile root of a family — the directory a browser uses when it
/// was started without `--user-data-dir`.
pub fn conventional_profile_root(family: &str) -> Option<PathBuf> {
    channel_for_family(family)
        .and_then(|channel| browser_user_data_roots(&channel).into_iter().next())
}

/// `ws://localhost:<port><path>` for a port published in any known profile's
/// `DevToolsActivePort` file.
///
/// Chrome's built-in remote debugging writes the browser socket here and serves
/// no `/json`, so this is the only way to reach it from a bare port.
fn published_browser_ws_url_for_port(port: u16) -> Option<String> {
    for family in system_browser_families() {
        let Some(channel) = channel_for_family(family.label) else {
            continue;
        };
        for root in browser_user_data_roots(&channel) {
            let Some(active) = read_devtools_active_port(&root) else {
                continue;
            };
            if active.port == port {
                if let Some(path) = active.browser_path {
                    return Some(format!("ws://localhost:{port}{path}"));
                }
            }
        }
    }
    None
}

/// Upgrade a bare `--cdp <port>` whose endpoint only speaks WebSocket.
///
/// A browser started with `--remote-debugging-port=N` serves `/json`, and the
/// HTTP endpoint is what sessions record, so it is kept. Chrome's built-in
/// mode serves `/json` as 404 — attaching to the constructed HTTP endpoint
/// would fail every request — but it publishes a browser-level socket, which is
/// a first-class CDP endpoint. Blocking: called from `spawn_blocking`.
pub fn upgrade_explicit_port_endpoint(port: u16, http_endpoint: String) -> String {
    let Some(websocket) = published_browser_ws_url_for_port(port) else {
        return http_endpoint;
    };
    let probe = probe_cdp_candidate(CdpCandidate::new(port, CdpCandidateSource::DevToolsActivePort));
    if probe.http_discovery {
        http_endpoint
    } else {
        websocket
    }
}

/// A browser that may expose a CDP port, before it is probed.
struct PendingBrowser {
    family: &'static str,
    port: u16,
    /// `/devtools/browser/<uuid>` published next to the port; the only way into
    /// a WebSocket-only endpoint.
    browser_ws_path: Option<String>,
    user_data_dir: Option<String>,
    /// `--headless` / `--headless=new` on the command line.
    headless: bool,
    /// `true` when `--remote-debugging-port=N` named the port: the flag proves a
    /// CDP endpoint was requested, so a dead port is still reported as
    /// unreachable rather than silently dropped.
    ///
    /// `false` when the port came from a `DevToolsActivePort` file that has no
    /// flag behind it (Chrome's built-in `chrome://inspect/#remote-debugging`
    /// toggle). That file survives an unclean exit, so such a candidate must
    /// prove a listener or it is not listed at all.
    from_flag: bool,
}

/// [discover_debuggable_browsers] over an already-collected process scan, with
/// the per-port probes running concurrently.
///
/// The process scan is the caller's because other sections (`discover`'s
/// inventory, `list --browsers`) need the very same lines: running it again is
/// what made the preflight pay for two OS queries.
pub fn discover_debuggable_browsers_from(process_lines: &[String]) -> Vec<DiscoveredBrowser> {
    let pending = pending_browsers(process_lines);
    let candidates: Vec<CdpCandidate> = pending
        .iter()
        .map(|browser| {
            CdpCandidate::with_browser_ws_path(
                browser.port,
                browser.browser_ws_path.clone(),
                if browser.from_flag {
                    CdpCandidateSource::ProcessFlag
                } else {
                    CdpCandidateSource::DevToolsActivePort
                },
            )
        })
        .collect();
    let probed = probe_cdp_ports_parallel(&candidates);

    let mut discovered: Vec<DiscoveredBrowser> = pending
        .into_iter()
        .zip(probed)
        .filter(|(browser, probe)| {
            browser.from_flag
                || probe.listening
                || probe.http_discovery
                || probe.websocket_attachable()
        })
        .map(|(browser, probe)| {
            let reachable = probe.attachable_any();
            let websocket_only = probe.websocket_only();
            DiscoveredBrowser {
                family: browser.family,
                port: browser.port,
                user_data_dir: browser.user_data_dir,
                reachable,
                websocket_only,
                headless: browser.headless,
                browser_ws_url: probe.browser_ws_url,
                browser: probe.browser,
                page_targets: probe.page_targets,
                page_urls: probe.page_urls,
            }
        })
        .collect();

    discovered.sort_by_key(|browser| browser.port);
    discovered
}

/// Whether the command line opted into headless mode.
///
/// Only argv is reliable: `--headless=new` reports a normal Chrome User-Agent,
/// so the `HeadlessChrome` UA marker that older headless builds produced is no
/// longer evidence.
fn is_headless_command_line(line: &str) -> bool {
    line.split_whitespace().any(|token| {
        let token = token.trim_matches('"');
        token == "--headless" || token.starts_with("--headless=")
    })
}

/// Turn process command lines into CDP candidates.
///
/// A browser started with `--remote-debugging-port` is found from the flag. A
/// browser where the user enabled the built-in
/// `chrome://inspect/#remote-debugging` toggle carries **no flag at all** — it
/// only writes `DevToolsActivePort` next to its profile, which is why this mode
/// used to be invisible to `discover` while `attach --cdp <channel>` already
/// supported it.
fn pending_browsers(process_lines: &[String]) -> Vec<PendingBrowser> {
    pending_browsers_with_roots(process_lines, |family| {
        channel_for_family(family)
            .map(|channel| browser_user_data_roots(&channel).into_iter().take(1).collect())
            .unwrap_or_default()
    })
}

/// [pending_browsers] with the conventional profile roots injected, so the
/// no-flag (built-in debugging) path can be tested without touching the real
/// browser profiles.
fn pending_browsers_with_roots(
    process_lines: &[String],
    roots_for: impl Fn(&str) -> Vec<PathBuf>,
) -> Vec<PendingBrowser> {
    let mut seen_ports: Vec<u16> = Vec::new();
    let mut pending: Vec<PendingBrowser> = Vec::new();

    for line in process_lines {
        let family = discovered_browser_family(line);
        let user_data_dirs = parse_user_data_dirs_from_line(line);

        let found = match parse_remote_debugging_port(std::slice::from_ref(line)) {
            // An explicit random port: the browser publishes the answer.
            Some(0) => user_data_dirs
                .iter()
                .find_map(|dir| read_devtools_active_port(dir))
                .map(|active| (active.port, active.browser_path, false)),
            Some(port) => Some((port, None, true)),
            None => {
                // No flag — only the built-in toggle publishes a socket. Consult
                // the family's own profile root (never another family's: that
                // would attribute one browser's endpoint to another).
                let roots = roots_for(family);
                user_data_dirs
                    .iter()
                    .chain(roots.iter())
                    .find_map(|dir| read_devtools_active_port(dir))
                    .map(|active| (active.port, active.browser_path, false))
            }
        };
        let Some((port, browser_ws_path, from_flag)) = found else {
            continue;
        };
        if seen_ports.contains(&port) {
            continue;
        }
        seen_ports.push(port);
        pending.push(PendingBrowser {
            family,
            port,
            browser_ws_path,
            user_data_dir: user_data_dirs.first().map(|dir| dir.display().to_string()),
            headless: is_headless_command_line(line),
            from_flag,
        });
    }

    pending
}

/// Probe every candidate concurrently, returning one probe per input, in input
/// order.
///
/// Results are stored by index rather than by completion order: the caller's
/// listing must stay deterministic (sorted by port) even though the slowest port
/// decides when the batch finishes.
fn probe_cdp_ports_parallel(candidates: &[CdpCandidate]) -> Vec<CdpProbe> {
    if candidates.is_empty() {
        return Vec::new();
    }
    let Some(client) = cdp_probe_client() else {
        return candidates
            .iter()
            .cloned()
            .map(CdpProbe::unprobed)
            .collect();
    };

    let workers = candidates.len().min(DISCOVER_PROBE_THREADS);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::scope(|scope| {
        for _ in 0..workers {
            let sender = sender.clone();
            let next = &next;
            let client = &client;
            scope.spawn(move || loop {
                let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(candidate) = candidates.get(index) else {
                    break;
                };
                let probe = probe_cdp_candidate_with(client, candidate.clone());
                if sender.send((index, probe)).is_err() {
                    break;
                }
            });
        }
    });
    // The scope only ends once every worker finished, so dropping the original
    // sender here ends `receiver` deterministically.
    drop(sender);

    let mut ordered: Vec<Option<CdpProbe>> = (0..candidates.len()).map(|_| None).collect();
    for (index, probe) in receiver {
        if let Some(slot) = ordered.get_mut(index) {
            *slot = Some(probe);
        }
    }
    ordered.into_iter().flatten().collect()
}

/// The client-side half of `discover`: one process scan plus one probe batch,
/// optionally reused from a short-lived cache.
#[derive(Debug, Clone)]
pub struct DiscoverySnapshot {
    /// Command lines of every browser family Browser4 knows, as returned by
    /// [browser_processes_command_lines].
    pub process_lines: Vec<String>,
    /// Browsers exposing a remote debugging port, in port order.
    pub debuggable: Vec<DiscoveredBrowser>,
    /// How old the reused scan is; `None` when this call performed the scan.
    pub cache_age: Option<Duration>,
}

/// Environment variable that tunes the client-side discovery cache.
///
/// A value of `0` disables both reading and writing the cache. The default is
/// deliberately short: a browser listed as running must not survive long enough
/// to send an agent to a process the user has since closed.
const DISCOVER_CACHE_TTL_ENV: &str = "BROWSER4_CLI_DISCOVER_CACHE_TTL_SECS";

/// Default lifetime of a cached client-side scan, in seconds.
const DISCOVER_CACHE_TTL_SECS: u64 = 15;

/// Cache file name inside the CLI state directory.
const DISCOVER_CACHE_FILE: &str = "discover-cache.json";

/// Cache schema version; a mismatch is treated as a miss.
const DISCOVER_CACHE_VERSION: u32 = 3;

/// Parse [DISCOVER_CACHE_TTL_ENV]; `None` means the cache is disabled.
fn discover_cache_ttl_from(raw: Option<&str>) -> Option<Duration> {
    let secs = match raw {
        Some(value) => match value.trim().parse::<u64>() {
            Ok(secs) => secs,
            Err(_) => DISCOVER_CACHE_TTL_SECS,
        },
        None => DISCOVER_CACHE_TTL_SECS,
    };
    (secs > 0).then(|| Duration::from_secs(secs))
}

/// Whether a cached snapshot written at `created_ms` is still usable at
/// `now_ms`.
fn discover_cache_is_fresh(created_ms: u64, now_ms: u64, ttl: Duration) -> bool {
    let age = now_ms.saturating_sub(created_ms);
    age <= ttl.as_millis() as u64
}

/// The serialized cache shape. Kept separate from [DiscoveredBrowser] because
/// `family` is a `&'static str` there and a borrowed string cannot be decoded.
#[derive(Debug, Serialize, Deserialize)]
struct CachedDiscovery {
    version: u32,
    created_ms: u64,
    process_lines: Vec<String>,
    browsers: Vec<CachedDiscoveredBrowser>,
}

#[derive(Debug, Serialize, Deserialize)]
struct CachedDiscoveredBrowser {
    family: String,
    port: u16,
    user_data_dir: Option<String>,
    reachable: bool,
    websocket_only: bool,
    headless: bool,
    browser_ws_url: Option<String>,
    browser: Option<String>,
    page_targets: Option<usize>,
    page_urls: Vec<String>,
}

/// Map a cached family label back to the closed set of static labels
/// [discovered_browser_family] produces.
fn cached_family_static(family: &str) -> &'static str {
    match family {
        "chrome" => "chrome",
        "edge" => "edge",
        "ego-lite" => "ego-lite",
        _ => "unknown",
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

/// Where the discovery cache lives, or `None` when the state directory cannot be
/// resolved.
fn discovery_cache_path() -> Option<PathBuf> {
    Some(crate::state::effective_state_dir().0.join(DISCOVER_CACHE_FILE))
}

fn read_discovery_cache_from(
    path: &Path,
    ttl: Duration,
) -> Option<(Vec<String>, Vec<DiscoveredBrowser>, Duration)> {
    let text = fs::read_to_string(path).ok()?;
    let cached: CachedDiscovery = serde_json::from_str(&text).ok()?;
    if cached.version != DISCOVER_CACHE_VERSION {
        return None;
    }
    let now = now_ms();
    if !discover_cache_is_fresh(cached.created_ms, now, ttl) {
        return None;
    }
    let browsers = cached
        .browsers
        .into_iter()
        .map(|browser| DiscoveredBrowser {
            family: cached_family_static(&browser.family),
            port: browser.port,
            user_data_dir: browser.user_data_dir,
            reachable: browser.reachable,
            websocket_only: browser.websocket_only,
            headless: browser.headless,
            browser_ws_url: browser.browser_ws_url,
            browser: browser.browser,
            page_targets: browser.page_targets,
            page_urls: browser.page_urls,
        })
        .collect();
    Some((
        cached.process_lines,
        browsers,
        Duration::from_millis(now.saturating_sub(cached.created_ms)),
    ))
}

fn write_discovery_cache_to(
    path: &Path,
    process_lines: &[String],
    debuggable: &[DiscoveredBrowser],
) -> std::io::Result<()> {
    let cached = CachedDiscovery {
        version: DISCOVER_CACHE_VERSION,
        created_ms: now_ms(),
        process_lines: process_lines.to_vec(),
        browsers: debuggable
            .iter()
            .map(|browser| CachedDiscoveredBrowser {
                family: browser.family.to_string(),
                port: browser.port,
                user_data_dir: browser.user_data_dir.clone(),
                reachable: browser.reachable,
                websocket_only: browser.websocket_only,
                headless: browser.headless,
                browser_ws_url: browser.browser_ws_url.clone(),
                browser: browser.browser.clone(),
                page_targets: browser.page_targets,
                page_urls: browser.page_urls.clone(),
            })
            .collect(),
    };
    let json = serde_json::to_string(&cached)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    // A pid-suffixed temp name: two CLIs started in the same second must not
    // write to the same temp file and then rename each other's partial content
    // into place.
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    fs::write(&tmp, json)?;
    fs::rename(tmp, path)
}

/// Collect the client-side discovery inputs once, reusing a recent scan when it
/// is still fresh.
///
/// The cache covers the expensive, slow-moving part only (process command lines
/// and per-port probe results). Session bindings (`SESSION` column) are read
/// live by the caller, so a reused scan never claims a session the CLI has since
/// dropped. `refresh` forces a fresh scan and rewrites the cache.
pub fn collect_discovery_snapshot(refresh: bool) -> DiscoverySnapshot {
    let ttl = discover_cache_ttl_from(std::env::var(DISCOVER_CACHE_TTL_ENV).ok().as_deref());
    let path = ttl.and_then(|_| {
        if refresh {
            None
        } else {
            discovery_cache_path()
        }
    });
    if let (Some(path), Some(ttl)) = (path.as_deref(), ttl) {
        if let Some((process_lines, debuggable, cache_age)) = read_discovery_cache_from(path, ttl) {
            return DiscoverySnapshot {
                process_lines,
                debuggable,
                cache_age: Some(cache_age),
            };
        }
    }

    let process_lines = browser_processes_command_lines(&system_browser_process_names());
    let debuggable = discover_debuggable_browsers_from(&process_lines);
    if let (Some(ttl), Some(path)) = (ttl, discovery_cache_path()) {
        if ttl.as_secs() > 0 {
            // Best effort: a read-only state directory must not fail discovery.
            let _ = write_discovery_cache_to(&path, &process_lines, &debuggable);
        }
    }
    DiscoverySnapshot {
        process_lines,
        debuggable,
        cache_age: None,
    }
}

/// One row in the system browser inventory produced by
/// [system_browser_inventory_from].
#[derive(Debug, Clone)]
pub struct SystemBrowserRow {
    /// Family label used everywhere in Browser4 — `chrome`, `edge`, `firefox`,
    /// `ego-lite`.  The list is closed: browsers outside the inventory are
    /// irrelevant to Browser4's launch / attach flows.
    pub family: &'static str,
    /// True when a usable binary was found on disk; `path` then carries the
    /// location.
    pub installed: bool,
    /// Absolute path to the discovered binary, or `None` when the family is
    /// not installed.
    pub path: Option<String>,
    /// Number of running processes for this family right now.  Zero means the
    /// browser is installed but not open — common for Edge on Windows, where
    /// it ships pre-installed but is rarely the user's default.
    pub running_processes: usize,
    /// Ports on which a `--remote-debugging-port` listener was found for this
    /// family.  Empty when no running instance exposes CDP.
    pub debug_ports: Vec<u16>,
    /// `GET /json/version` answered on at least one of `debug_ports`.  `false`
    /// when ports are listed but no HTTP probe succeeded — that happens when a
    /// process outlives its debug listener (it crashed during startup or the
    /// flag was stripped).
    pub cdp_reachable: bool,
    /// Identity the reachable CDP endpoint reports, e.g. `Chrome/158.0.8127.37`.
    pub cdp_identity: Option<String>,
    /// Page targets reported by the reachable endpoint.  `None` when no port
    /// answered — could also be `Some(0)` when the browser has no open tabs.
    pub page_targets: Option<usize>,
    /// `--user-data-dir` directories this family's running processes report,
    /// deduplicated.  The Browser4 Extension probe scans these first: a
    /// portable build keeps its profile next to the program, which no
    /// conventional location covers.  Empty when the family is not running.
    pub user_data_dirs: Vec<String>,
}

/// One browser family the system inventory reports: how to recognize its
/// processes and where to look for its binary.
pub struct SystemBrowserFamily {
    label: &'static str,
    process_names: &'static [&'static str],
    find_installed: fn() -> Option<PathBuf>,
}

/// Families Browser4 actually cares about.  `browser_processes_command_lines`
/// keys off process names, which are consistent across Windows/Unix for the
/// Chrome/Edge/Ego families.
pub fn system_browser_families() -> &'static [SystemBrowserFamily] {
    &[
        SystemBrowserFamily {
            label: "chrome",
            process_names: &["chrome", "chromium", "google-chrome", "google chrome"],
            find_installed: find_chrome_executable,
        },
        SystemBrowserFamily {
            label: "edge",
            process_names: &["msedge", "Microsoft Edge", "microsoft-edge"],
            find_installed: find_edge_executable,
        },
        SystemBrowserFamily {
            label: "firefox",
            process_names: &["firefox"],
            find_installed: || -> Option<PathBuf> {
                let candidates: &[&str] = if cfg!(target_os = "windows") {
                    &[r"C:\Program Files\Mozilla Firefox\firefox.exe"]
                } else if cfg!(target_os = "macos") {
                    &["/Applications/Firefox.app/Contents/MacOS/firefox"]
                } else {
                    &["/usr/bin/firefox", "/snap/bin/firefox"]
                };
                for path in candidates {
                    if std::path::Path::new(path).exists() {
                        return Some(PathBuf::from(path));
                    }
                }
                find_in_path("firefox")
            },
        },
        SystemBrowserFamily {
            // Brave is Chromium-based and speaks the same CDP, but it never
            // announces itself in the UA (`/json/version` reports Chrome), so the
            // process name is the only reliable signal.
            label: "brave",
            process_names: &["brave", "brave-browser", "Brave Browser"],
            find_installed: || -> Option<PathBuf> {
                let candidates: &[&str] = if cfg!(target_os = "windows") {
                    &[
                        r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe",
                        r"C:\Program Files (x86)\BraveSoftware\Brave-Browser\Application\brave.exe",
                    ]
                } else if cfg!(target_os = "macos") {
                    &["/Applications/Brave Browser.app/Contents/MacOS/Brave Browser"]
                } else {
                    &["/usr/bin/brave-browser", "/usr/bin/brave", "/snap/bin/brave"]
                };
                for path in candidates {
                    if std::path::Path::new(path).exists() {
                        return Some(PathBuf::from(path));
                    }
                }
                find_in_path("brave").or_else(|| find_in_path("brave-browser"))
            },
        },
        SystemBrowserFamily {
            label: "ego-lite",
            process_names: &["ego"],
            find_installed: || -> Option<PathBuf> {
                let candidates: &[&str] = if cfg!(target_os = "windows") {
                    &[
                        r"C:\Program Files\Citro Labs\ego lite\Application\ego.exe",
                        r"C:\Program Files\Ego Lite\ego.exe",
                        r"C:\Program Files (x86)\Ego Lite\ego.exe",
                        r"C:\Users\ego\AppData\Local\Ego Lite\ego.exe",
                    ]
                } else if cfg!(target_os = "macos") {
                    &["/Applications/Ego Lite.app/Contents/MacOS/ego"]
                } else {
                    &["/opt/ego-lite/ego", "/usr/local/bin/ego"]
                };
                for path in candidates {
                    if std::path::Path::new(path).exists() {
                        return Some(PathBuf::from(path));
                    }
                }
                find_in_path("ego")
            },
        },
    ]
}

/// Process names every family in [system_browser_families] runs under — what
/// [browser_processes_command_lines] has to be asked for.
pub fn system_browser_process_names() -> Vec<&'static str> {
    system_browser_families()
        .iter()
        .flat_map(|family| family.process_names.iter().copied())
        .collect()
}

/// The family rows of the system browser inventory: installed or not, running
/// or not, debug port(s), reachability, CDP identity, and page target count —
/// the inventory behind `list --browsers` and the second section of `discover`.
///
/// Both inputs come from the caller because callers share them: `process_lines`
/// is what [browser_processes_command_lines] returned for
/// [system_browser_process_names], and `debuggable` is what
/// [discover_debuggable_browsers_from] returned.  Collecting either one here
/// again is what made `discover` pay for three OS process queries.
pub fn system_browser_inventory_from(
    process_lines: &[String],
    debuggable: &[DiscoveredBrowser],
) -> Vec<SystemBrowserRow> {
    let families = system_browser_families();

    let mut rows: Vec<SystemBrowserRow> = families
        .iter()
        .map(|spec| {
            let path = (spec.find_installed)();
            // Attribute a line to exactly one family.  Substring matching used
            // to count an Edge command line as Chrome whenever its path
            // mentioned "chrome", which then fed Edge's profile into Chrome's
            // extension scan — the same class of misattribution as #669.
            let family_lines: Vec<&String> = process_lines
                .iter()
                .filter(|line| {
                    // Firefox has no CDP family in the classifier (it cannot be
                    // driven), but the inventory still reports whether it runs.
                    if spec.label == "firefox" {
                        return line.to_ascii_lowercase().contains("firefox");
                    }
                    browser_family_of_process_line(line.as_str()) == Some(spec.label)
                })
                .collect();
            let running = family_lines.len();
            let mut user_data_dirs: Vec<String> = family_lines
                .iter()
                .flat_map(|line| parse_user_data_dirs_from_line(line.as_str()))
                .map(|dir| dir.display().to_string())
                .collect();
            user_data_dirs.sort();
            user_data_dirs.dedup();
            // Only match debug browsers whose family is positively classified
            // as this one — unknown families go to the `unknown` catch-all row
            // at the end, not to every known family.
            let mut matching_debug = debuggable
                .iter()
                .filter(|d| d.family == spec.label)
                .peekable();
            let first = matching_debug.next();
            let mut ports: Vec<u16> = first.iter().map(|d| d.port).collect();
            ports.extend(matching_debug.map(|d| d.port));
            ports.sort();
            ports.dedup();
            let cdp_reachable = debuggable
                .iter()
                .any(|d| d.family == spec.label && d.reachable);
            let first_reachable = debuggable.iter().find(|d| {
                d.family == spec.label && d.reachable
            });
            SystemBrowserRow {
                family: spec.label,
                installed: path.is_some(),
                path: path.map(|p| p.display().to_string()),
                running_processes: running,
                debug_ports: ports,
                cdp_reachable,
                cdp_identity: first_reachable.and_then(|d| d.browser.clone()),
                page_targets: first_reachable.and_then(|d| d.page_targets),
                user_data_dirs,
            }
        })
        .collect();

    // Unknown browser on a debug port that did not match any known family —
    // usually a fresh install we have not updated the inventory for.  Show it
    // as "unknown" at the bottom so the user is aware.
    let known_ports: std::collections::HashSet<u16> = rows
        .iter()
        .flat_map(|r| r.debug_ports.iter().copied())
        .collect();
    let unknown: Vec<&DiscoveredBrowser> = debuggable
        .iter()
        .filter(|d| d.family == "unknown" && !known_ports.contains(&d.port))
        .collect();
    if !unknown.is_empty() {
        let ports: Vec<u16> = unknown.iter().map(|d| d.port).collect();
        let first = unknown.first().unwrap();
        rows.push(SystemBrowserRow {
            family: "unknown",
            installed: false,
            path: None,
            running_processes: 0,
            debug_ports: ports,
            cdp_reachable: first.reachable,
            cdp_identity: first.browser.clone(),
            page_targets: first.page_targets,
            user_data_dirs: Vec::new(),
        });
    }

    rows
}

/// App data root this checkout's backend writes to: the workspace-scoped one in
/// development mode, the user-global `~/.browser4` otherwise.
///
/// Pure path computation — [workspace_app_data_path] only reports the dev-mode
/// root, so it never creates it.
pub fn effective_app_data_root() -> PathBuf {
    workspace_app_data_path().unwrap_or_else(production_app_data_dir)
}

/// The on-disk directories behind the two profile modes `list --browsers`
/// compares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileModeDirs {
    /// `DEFAULT` mode: one shared context dir, kept across runs, so logins
    /// survive.  The path is reported even before it exists — it is created on
    /// the first DEFAULT launch.
    pub default_context_dir: PathBuf,
    /// `SEQUENTIAL` mode: the rotation-pool root holding one `cx.<n>` context
    /// per launch.  `None` before the first SEQUENTIAL launch.
    pub sequential_pool_dir: Option<PathBuf>,
}

/// Resolve the `DEFAULT` and `SEQUENTIAL` profile directories without asking
/// the backend.
///
/// The two live in different trees and both move with `-Dapp.data.dir` /
/// `-Dapp.tmp.base.dir`, so neither path is hardcoded:
///
/// - `DEFAULT` is `<app data>/browser/chrome/default` (`AppPaths.CONTEXT_DEFAULT_DIR`).
/// - `SEQUENTIAL` is `<app name>-<user>/context/groups/default/PULSAR_CHROME`
///   under the SDK temp root — `<app data>/tmp` in development mode, the OS
///   temp dir for an installed backend.
///
/// The pool is found by scanning for `<tmp root>/*/context/groups/default/PULSAR_CHROME`
/// rather than by rebuilding the SDK's naming rule, so a legacy `pulsar-<user>`
/// tree and a renamed app directory are both reported, and the most recently
/// used one wins.
pub fn profile_mode_dirs() -> ProfileModeDirs {
    let app_data = effective_app_data_root();
    let default_context_dir = app_data.join("browser").join("chrome").join("default");

    // Development mode scopes the SDK temp tree under the app data root, so a
    // pool found there is the one this checkout's backend writes.  Only an
    // installed backend (no `-Dapp.tmp.base.dir`) keeps its pool in the OS temp
    // dir — and that tree is shared by every install, which is why it is the
    // fallback rather than the first choice.
    let mut candidates = sequential_pool_candidates(&[app_data.join("tmp")]);
    if candidates.is_empty() {
        candidates = sequential_pool_candidates(&[std::env::temp_dir()]);
    }
    let sequential_pool_dir = candidates
        .into_iter()
        .max_by_key(|pool| newest_entry_mtime(pool));

    ProfileModeDirs {
        default_context_dir,
        sequential_pool_dir,
    }
}

/// Rotation-pool roots (`…/context/groups/default/PULSAR_CHROME`) directly
/// under each SDK temp base.
///
/// The base's per-user child (`browser4-<user>`, legacy `pulsar-<user>`) is
/// matched by name prefix only, so a rename or a second app name still gets
/// reported; a child without a pool is skipped, which filters out the SDK's
/// non-context temp trees (`cache`, `report`, `scripts`, `test`).
pub(crate) fn sequential_pool_candidates(bases: &[PathBuf]) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    for base in bases {
        let Ok(entries) = std::fs::read_dir(base) else {
            continue;
        };
        for entry in entries.flatten() {
            if !entry.path().is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if !(name.starts_with("browser4") || name.starts_with("pulsar")) {
                continue;
            }
            let pool = entry
                .path()
                .join("context")
                .join("groups")
                .join("default")
                .join("PULSAR_CHROME");
            if pool.is_dir() {
                candidates.push(pool);
            }
        }
    }
    candidates.sort();
    candidates.dedup();
    candidates
}

/// Most recent modification time of the entries directly under `dir` — the
/// "last used" signal for a rotation pool, where every `cx.<n>` is touched on
/// the launch that consumed it.
fn newest_entry_mtime(dir: &std::path::Path) -> Option<std::time::SystemTime> {
    let entries = std::fs::read_dir(dir).ok()?;
    entries
        .flatten()
        .filter_map(|entry| entry.metadata().ok()?.modified().ok())
        .max()
}

/// Concurrent scan of `start..=end` for the first endpoint that lists a page
/// target.
fn scan_for_attachable_cdp_endpoint(start: u16, end: u16) -> Option<CdpProbe> {
    let winner: std::sync::Mutex<Option<CdpProbe>> = std::sync::Mutex::new(None);
    let winner_ref = &winner;
    std::thread::scope(|scope| {
        for port in start..=end {
            let winner_ref = winner_ref;
            scope.spawn(move || {
                if winner_ref.lock().map(|slot| slot.is_some()).unwrap_or(true) {
                    return;
                }
                let probe =
                    probe_cdp_candidate(CdpCandidate::new(port, CdpCandidateSource::PortScan));
                if probe.attachable_any() {
                    if let Ok(mut slot) = winner_ref.lock() {
                        if slot.is_none() {
                            *slot = Some(probe);
                        }
                    }
                }
            });
        }
    });
    winner.into_inner().ok().flatten()
}

/// Explain why no candidate could be attached to, naming what was found.
fn describe_no_attachable_endpoint(
    probes: &[CdpProbe],
    channel: &str,
    executable_name: &str,
    default_port: u16,
) -> String {
    let websocket_only: Vec<&CdpProbe> = probes
        .iter()
        .filter(|probe| probe.websocket_only())
        .collect();
    if !websocket_only.is_empty() {
        let mut found = websocket_only
            .iter()
            .map(|probe| probe.describe())
            .collect::<Vec<_>>()
            .join(", ");
        let others = probes
            .iter()
            .filter(|probe| probe.listening && !probe.websocket_only())
            .map(|probe| probe.describe())
            .collect::<Vec<_>>();
        if !others.is_empty() {
            found.push_str(&format!(
                "; other CDP endpoints without page targets: {}",
                others.join(", ")
            ));
        }
        let status = websocket_only[0]
            .version_status
            .map(|code| code.to_string())
            .unwrap_or_else(|| "no response".to_string());
        return format!(
            "Found a running {executable_name} browser, but it serves no CDP HTTP discovery endpoint \
             (GET /json/version → HTTP {status}): {found}.\n\
             This is the built-in remote debugging enabled from chrome://inspect/#remote-debugging: it keeps the \
             browser-level WebSocket while exposing no /json page targets, and the socket URL could not be \
             discovered automatically.\n\
             Pass it explicitly: browser4-cli attach --cdp ws://127.0.0.1:<port>/devtools/browser/<uuid>\n\
             (the path is the second line of the profile's DevToolsActivePort file)\n\
             Or start a browser for CDP: {executable_name} --remote-debugging-port={default_port} --user-data-dir=<separate profile>\n\
             Attaching through the extension also works: browser4-cli attach --extension"
        );
    }

    let reachable: Vec<&CdpProbe> = probes.iter().filter(|probe| probe.listening).collect();
    if !reachable.is_empty() {
        let found = reachable
            .iter()
            .map(|probe| probe.describe())
            .collect::<Vec<_>>()
            .join(", ");
        return format!(
            "Found a CDP endpoint for the '{channel}' channel, but it lists no page target: {found}.\n\
             Open a tab in that browser, then retry attach — or attach through the extension: \
             browser4-cli attach --extension"
        );
    }

    let dead_flag = probes
        .iter()
        .find(|probe| probe.candidate.source == CdpCandidateSource::ProcessFlag)
        .map(|probe| {
            format!(
                "\nA {executable_name} process runs with --remote-debugging-port={}, but nothing is listening on that port.",
                probe.candidate.port
            )
        })
        .unwrap_or_default();
    let platform_note = platform_discovery_note(cfg!(target_os = "windows"));
    format!(
        "Could not find a running {executable_name} browser with remote debugging enabled.{dead_flag}\n\
         To attach to a {channel} browser:\n\
         1. Start one with a debug port: {executable_name} --remote-debugging-port={default_port} --user-data-dir=<separate profile>\n\
         2. Or attach through the extension (this is the supported path when remote debugging was enabled from \
         chrome://inspect/#remote-debugging): browser4-cli attach --extension\n\
         Then run: browser4-cli attach --cdp http://localhost:{default_port}{platform_note}"
    )
}

/// Explain why no ego (lite) endpoint could be attached to.
///
/// ego lite needs its own message: it publishes no `DevToolsActivePort` file,
/// its `/json/version` product string is indistinguishable from Chrome, and
/// the extension transport is not offered for it — so the generic advice
/// ("read DevToolsActivePort", "attach --extension") would send the user down
/// paths that cannot work.
fn describe_no_attachable_egolite_endpoint(
    probes: &[CdpProbe],
    executable_name: &str,
    default_port: u16,
) -> String {
    let found = probes
        .iter()
        .filter(|probe| probe.listening)
        .map(|probe| probe.describe())
        .collect::<Vec<_>>();
    let found_note = if found.is_empty() {
        String::new()
    } else {
        format!("\nEndpoints that did not work: {}", found.join(", "))
    };

    let dead_flag = probes
        .iter()
        .find(|probe| probe.candidate.source == CdpCandidateSource::ProcessFlag)
        .map(|probe| {
            format!(
                "\nAn ego lite process carries --remote-debugging-port={}, but nothing is listening on that port.",
                probe.candidate.port
            )
        })
        .unwrap_or_default();

    let platform_note = platform_discovery_note(cfg!(target_os = "windows"));
    format!(
        "Could not find a running ego lite browser with remote debugging enabled.{dead_flag}{found_note}\n\
         ego lite reports itself as `Chrome/<version>` over CDP and writes no DevToolsActivePort file, so it is \
         found only through its own processes.\n\
         1. Start it with a debug port (its normal profile works): {executable_name} --remote-debugging-port={default_port}\n\
         2. Then run: browser4-cli attach --cdp ego-lite\n\
         (or pin the endpoint: browser4-cli attach --cdp http://localhost:{default_port}){platform_note}"
    )
}

/// Platform note appended to the terminal "nothing was found" error.
///
/// On Windows the resolver can also enumerate the ports a browser process is
/// listening on, so a browser started with `--remote-debugging-port=0` is found
/// even when its `DevToolsActivePort` is out of reach. Elsewhere that tier does
/// not exist: enumerating another process's listening sockets is not portable
/// across Linux and macOS (it needs `/proc` walking, or `lsof`/`ss` with the
/// right privileges), so the message hands the user the recipe instead of
/// implying the resolver missed something it could have seen.
fn platform_discovery_note(is_windows: bool) -> &'static str {
    if is_windows {
        return "";
    }
    "\nOn this platform the resolver cannot enumerate a browser's listening ports (that tier is \
     Windows-only). If the browser was started with --remote-debugging-port=0, read the port from \
     the first line of <user-data-dir>/DevToolsActivePort — its second line is the browser-level \
     WebSocket path — and pass it explicitly: browser4-cli attach --cdp http://localhost:<port>, \
     or browser4-cli attach --cdp ws://localhost:<port><path> for a browser in built-in \
     remote-debugging mode."
}

/// Resolve the PID of a process whose name matches `executable_name` AND whose
/// command line requests remote debugging. Filtering on `--remote-debugging-port`
/// matters: without it, the first matching process is usually the user's own
/// everyday browser (no debug port), which has no listening ports to discover.
///
/// In development mode several workspaces may each run a debugging-enabled
/// browser, so the query prefers one this checkout launched (workspace slug in
/// its `--user-data-dir`) and only then falls back to any match — attaching to
/// the user's own Chrome keeps working.
#[cfg(target_os = "windows")]
fn resolve_executable_pid(executable_name: &str) -> Option<String> {
    let mut filters: Vec<String> = Vec::new();
    if let Some(token) = workspace_match_token() {
        filters.push(format!(" -and $_.CommandLine -match '{token}'"));
    }
    filters.push(String::new());

    for filter in filters {
        let ps_cmd = format!(
            "Get-CimInstance Win32_Process | Where-Object {{ $_.Name -like '*{0}*' -and $_.CommandLine -match '--remote-debugging-port'{1} }} | Select-Object -First 1 -ExpandProperty ProcessId",
            executable_name, filter
        );
        let Ok(out) = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &ps_cmd])
            .output()
        else {
            continue;
        };
        if !out.status.success() {
            continue;
        }
        let pid = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !pid.is_empty() && pid.chars().all(|c| c.is_ascii_digit()) {
            return Some(pid);
        }
    }
    None
}

/// On Windows, enumerate running processes via PowerShell (preferred) or
/// the deprecated `wmic` as a fallback for older systems.
///
/// The PowerShell filter matches the executable **name** (`chrome.exe`,
/// `msedge.exe`), not a substring of the command line: WebView2 hosts
/// (`msedgewebview2.exe`) and drivers carry their own `--user-data-dir` values
/// and must not be mistaken for a browser the user runs.
#[cfg(target_os = "windows")]
fn windows_process_list(names: &[&str]) -> Option<std::process::Output> {
    // Filter inside WMI.  `Get-CimInstance Win32_Process | Where-Object …`
    // materialises every process first, which costs ~2 s on a busy machine —
    // and `discover`/attach run this query on every uncached call.
    let name_filter = names
        .iter()
        .map(|name| format!("Name='{}'", format!("{name}.exe").replace('\'', "''")))
        .collect::<Vec<_>>()
        .join(" OR ");
    let ps_cmd = format!(
        "Get-CimInstance Win32_Process -Filter \"{name_filter}\" | Select-Object -ExpandProperty CommandLine"
    );
    if let Ok(out) = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", &ps_cmd])
        .output()
    {
        if out.status.success() && !out.stdout.is_empty() {
            return Some(out);
        }
    }

    // Fallback: wmic (deprecated since Windows 10 21H1, but still present
    // on most systems). Best effort: it only takes one name.
    let executable = format!("{}.exe", names.first().copied().unwrap_or(""));
    std::process::Command::new("wmic")
        .args([
            "process",
            "where",
            &format!("name='{executable}'"),
            "get",
            "commandline",
        ])
        .output()
        .ok()
}

// Stub for non-Windows platforms — never called, but its signature must match
// the Windows implementation: the call site sits in an `if cfg!(...)` branch,
// which is type-checked on every platform even though it never runs.
#[cfg(not(target_os = "windows"))]
fn windows_process_list(_names: &[&str]) -> Option<std::process::Output> {
    None
}

/// Probe whether a CDP endpoint serves HTTP discovery on `localhost:<port>`.
///
/// Sends a quick GET to `/json/version` — the standard Chrome DevTools Protocol
/// health-check endpoint. Production code goes through [probe_cdp_candidate],
/// which also counts page targets; this stays as the narrow check the port
/// probes were originally written for.
#[cfg(test)]
fn probe_cdp_port(port: u16) -> bool {
    probe_cdp_candidate(CdpCandidate::new(port, CdpCandidateSource::DefaultPort)).http_discovery
}

/// Search for an executable in the system PATH.
fn find_in_path(name: &str) -> Option<std::path::PathBuf> {
    let path_var = env::var_os("PATH")?;
    let exe_extensions = if cfg!(target_os = "windows") {
        vec![".exe", ".cmd", ".bat"]
    } else {
        vec![""]
    };
    for dir in env::split_paths(&path_var) {
        for ext in &exe_extensions {
            let candidate = dir.join(format!("{name}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Run a command via sudo, returning a user-friendly error when sudo is
/// unavailable or passwordless sudo is not configured.
fn run_sudo_command(program: &str, args: &[&str], description: &str) -> Result<(), String> {
    let status = std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .status()
        .map_err(|e| {
            format!(
                "Failed to run '{program}': {e}. \
                 Ensure 'sudo' is installed and passwordless sudo is configured \
                 for unattended Chrome installation, or install Chrome manually: \
                 https://www.google.com/chrome/"
            )
        })?;

    if !status.success() {
        return Err(format!(
            "{description} failed (sudo exit code: {}). \
             Configure passwordless sudo for unattended Chrome installation, \
             or install Chrome manually: https://www.google.com/chrome/",
            status
                .code()
                .map_or_else(|| "signal".to_string(), |c| c.to_string())
        ));
    }
    Ok(())
}

/// Check whether a supported browser (Chrome, Chromium, or Edge) is available.
/// If not, attempt to install Google Chrome automatically (Debian/Ubuntu only).
/// Other platforms receive a warning with manual instructions.
pub fn ensure_chrome_available() -> Result<(), String> {
    if find_browser_executable().is_some() {
        eprintln!("✅ A supported browser (Chrome / Chromium / Edge) is available.");
        return Ok(());
    }

    eprintln!("⚠  No supported browser found (Chrome, Chromium, or Edge).");

    if cfg!(target_os = "linux") {
        // Detect Debian-based / RHEL-based
        let is_debian = std::path::Path::new("/etc/debian_version").exists();
        let is_rhel = std::path::Path::new("/etc/redhat-release").exists();

        if is_debian {
            eprintln!("   Attempting auto-install on Debian/Ubuntu ...");
            return install_chrome_debian();
        }
        if is_rhel {
            eprintln!("   Attempting auto-install on RHEL/Fedora ...");
            return install_chrome_rhel();
        }

        eprintln!("   Unsupported Linux distribution.");
        eprintln!("   Install Chrome: https://www.google.com/chrome/");
        eprintln!("   Or Edge:        https://www.microsoft.com/edge");
        return Err("Cannot auto-install Chrome on this Linux distribution. \
             Install it manually from https://www.google.com/chrome/"
            .to_string());
    }

    if cfg!(target_os = "macos") {
        eprintln!("   Install a browser manually:");
        eprintln!("     brew install --cask google-chrome");
        eprintln!("     brew install --cask microsoft-edge");
        eprintln!("   Or download from: https://www.google.com/chrome/");
        return Err(
            "No supported browser found. Install Chrome: brew install --cask google-chrome, \
             or Edge: brew install --cask microsoft-edge"
                .to_string(),
        );
    }

    if cfg!(target_os = "windows") {
        return install_chrome_windows();
    }

    Ok(())
}

fn install_chrome_windows() -> Result<(), String> {
    // 1. Try winget first (built into Windows 10 1709+ / Windows 11).
    if let Ok(output) = std::process::Command::new("winget")
        .args(["--version"])
        .output()
    {
        if output.status.success() {
            eprintln!("   Installing Google Chrome via winget ...");
            let status = std::process::Command::new("winget")
                .args([
                    "install",
                    "--id",
                    "Google.Chrome",
                    "--silent",
                    "--accept-package-agreements",
                    "--accept-source-agreements",
                ])
                .status()
                .map_err(|e| format!("Failed to run winget: {e}"))?;

            if status.success() {
                if find_chrome_executable().is_some() {
                    eprintln!("✅ Google Chrome installed successfully via winget.");
                    return Ok(());
                }
            }
            eprintln!("   winget install failed or Chrome not found after install.");
            eprintln!("   Hint: winget requires Administrator privileges. Run as Administrator and try again.");
        }
    }

    // 2. Fallback: download and run the standalone installer.
    eprintln!("   Downloading Google Chrome installer ...");
    let temp_installer = std::env::temp_dir().join("chrome_installer.exe");
    let url = "https://dl.google.com/chrome/install/latest/chrome_installer.exe";

    // Use PowerShell to download (more reliable on Windows than relying on
    // curl/wget being available).
    let ps_script = format!(
        "$ProgressPreference = 'SilentlyContinue'; \
         Invoke-WebRequest -Uri '{url}' -OutFile '{}'; \
         Start-Process -FilePath '{}' -ArgumentList '/silent /install' -Wait; \
         Remove-Item '{}' -Force; \
         if ((Test-Path '{}') -or (Test-Path '{}')) {{ exit 0 }} else {{ exit 1 }}",
        temp_installer.display(),
        temp_installer.display(),
        temp_installer.display(),
        "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
        "C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe",
    );

    let status = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &ps_script])
        .status()
        .map_err(|e| format!("Failed to run PowerShell installer: {e}"))?;

    if !status.success() {
        let _ = fs::remove_file(&temp_installer);
        return Err("Google Chrome installation via PowerShell failed. \
             This may be due to insufficient privileges — try running as Administrator, \
             or install Chrome manually from https://www.google.com/chrome/"
            .to_string());
    }

    if find_chrome_executable().is_some() {
        eprintln!("✅ Google Chrome installed successfully.");
        Ok(())
    } else {
        Err("Google Chrome installation did not produce a usable binary.".to_string())
    }
}

fn install_chrome_debian() -> Result<(), String> {
    let tmp_deb = std::env::temp_dir().join("google-chrome-stable.deb");
    let url = "https://dl.google.com/linux/direct/google-chrome-stable_current_amd64.deb";

    eprintln!("   Downloading {} ...", url);
    let status = std::process::Command::new("wget")
        .args(["-q", "--show-progress", "-O"])
        .arg(&tmp_deb)
        .arg(url)
        .status()
        .map_err(|e| format!("Failed to run wget: {e}"))?;

    if !status.success() {
        // Try curl as fallback
        eprintln!("   wget failed, trying curl ...");
        let status = std::process::Command::new("curl")
            .args(["-fsSL", "-o"])
            .arg(&tmp_deb)
            .arg(url)
            .status()
            .map_err(|e| format!("Failed to run curl: {e}"))?;
        if !status.success() {
            let _ = fs::remove_file(&tmp_deb);
            return Err("Failed to download Google Chrome. Install it manually.".to_string());
        }
    }

    eprintln!("   Installing Google Chrome ...");
    let tmp_deb_str = tmp_deb.to_string_lossy().to_string();
    let dpkg_result = run_sudo_command(
        "sudo",
        &["-n", "dpkg", "-i", &tmp_deb_str],
        "Chrome dpkg install",
    );

    if dpkg_result.is_err() {
        // Fix broken dependencies (best-effort).
        eprintln!("   Fixing dependencies ...");
        let _ = run_sudo_command(
            "sudo",
            &["-n", "apt-get", "install", "-f", "-y"],
            "apt-get fix dependencies",
        );
        // Retry the dpkg install after fixing deps.
        run_sudo_command(
            "sudo",
            &["-n", "dpkg", "-i", &tmp_deb_str],
            "Chrome dpkg install (retry after dependency fix)",
        )?;
    }

    let _ = fs::remove_file(&tmp_deb);

    if find_chrome_executable().is_some() {
        eprintln!("✅ Google Chrome installed successfully.");
        Ok(())
    } else {
        Err("Google Chrome installation did not produce a usable binary.".to_string())
    }
}

fn install_chrome_rhel() -> Result<(), String> {
    let tmp_rpm = std::env::temp_dir().join("google-chrome-stable.rpm");
    let url = "https://dl.google.com/linux/direct/google-chrome-stable_current_x86_64.rpm";

    eprintln!("   Downloading {} ...", url);
    let status = std::process::Command::new("curl")
        .args(["-fsSL", "-o"])
        .arg(&tmp_rpm)
        .arg(url)
        .status()
        .map_err(|e| format!("Failed to run curl: {e}"))?;

    if !status.success() {
        let _ = fs::remove_file(&tmp_rpm);
        return Err("Failed to download Google Chrome. Install it manually.".to_string());
    }

    eprintln!("   Installing Google Chrome ...");
    let tmp_rpm_str = tmp_rpm.to_string_lossy().to_string();
    let dnf_result = run_sudo_command(
        "sudo",
        &["-n", "dnf", "install", "-y", &tmp_rpm_str],
        "Chrome dnf install",
    );

    if dnf_result.is_err() {
        // Try yum as fallback.
        run_sudo_command(
            "sudo",
            &["-n", "yum", "install", "-y", &tmp_rpm_str],
            "Chrome yum install",
        )?;
    }

    let _ = fs::remove_file(&tmp_rpm);

    if find_chrome_executable().is_some() {
        eprintln!("✅ Google Chrome installed successfully.");
        Ok(())
    } else {
        Err("Google Chrome installation did not produce a usable binary.".to_string())
    }
}

async fn resolve_server_launch_spec(port: u16) -> Result<ServerLaunchSpec, String> {
    let runtime = find_or_install_runtime().await?;
    ensure_aot_cache_trained(&runtime);
    Ok(build_jar_launch_spec(&runtime, port))
}

/// Returns `true` when `token` is a JVM-level flag that must appear before
/// the main class on the `java` command line.
fn is_jvm_option(token: &str) -> bool {
    token.starts_with("-D") || token.starts_with("-X") || token.starts_with("--add-")
}

/// Collect the core JVM options and program arguments shared by both the
/// training run and the production run.  Keeping this set identical between
/// the two is what makes the AOT cache valid (the JVM requires the same
/// classpath and JVM flag set when the cache is produced and consumed).
fn collect_jvm_opts_and_program_args() -> (Vec<String>, Vec<String>) {
    let mut jvm_opts: Vec<String> = Vec::new();
    let mut program_args: Vec<String> = Vec::new();

    // Inject the detected browser path as -Dchrome.path so the server's
    // Browsers.searchChromeBinary() picks it up via System.getProperty as
    // its first-priority check.  Placed before BROWSER4_SERVER_OPTS so a
    // user-supplied -Dchrome.path=... in that env var overrides (Java uses
    // the last -D value for a given key).
    if let Some(browser_path) = find_browser_executable() {
        jvm_opts.push(format!("-Dchrome.path={}", browser_path.to_string_lossy()));
    }

    // Pin the backend's coding workspace to the repository root the CLI was
    // invoked from. The server is launched with working_dir = install_dir
    // (the bundled runtime), so a user.dir-based fallback in CodingWorkspace
    // can drift onto a sibling worktree and make every code tool read/write
    // the wrong checkout. `-Dbrowser4.agent.workspace` wins over that
    // fallback. Placed before BROWSER4_SERVER_OPTS so a user-supplied
    // -Dbrowser4.agent.workspace=... in that env var overrides (Java uses the
    // last -D value for a given key).
    if let Some(root) = find_browser4_root() {
        // Forward slashes (JVM-accepted on Windows) and no verbatim \\?\ prefix —
        // the argfile path would otherwise escape/mangle the embedded backslashes.
        jvm_opts.push(format!(
            "-Dbrowser4.agent.workspace={}",
            normalize_jvm_windows_path_text(&root.to_string_lossy())
        ));
    }

    // The Pulsar SDK's AppContext.APP_DATA_DIR defaults to $HOME/.pulsar.
    // Since this is the Browser4 application, override to $HOME/.browser4
    // so that LocalResourceProperties.load() finds config files in
    // ~/.browser4/config/conf-enabled/ (e.g. application-private.properties
    // with LLM API keys).
    jvm_opts.push("-Dapp.name=browser4".to_string());

    // Unify the data root under one property so CrawlService, StatefulAgentRunner,
    // SwarmService, SandboxDefaults and ProfileImportService (all of which used to
    // resolve their path separately with subtlely different fallback chains) read
    // the same root.  `DataDirResolver` honours this first, then falls back to
    // app.data.dir, then the legacy browser4.data.dir scheme, then ~/.browser4.
    // Placed before BROWSER4_SERVER_OPTS so an explicit -Dbrowser4.data.root from
    // the user still wins and moves the *entire* data tree (WebDB, Chrome profiles,
    // checkpoints, agent logs, knowledge store) onto another disk.
    let workspace_app_data = workspace_app_data_dir();
    let app_data_root = workspace_app_data
        .clone()
        .unwrap_or_else(production_app_data_dir);
    jvm_opts.push(format!(
        "-Dbrowser4.data.root={}",
        normalize_jvm_windows_path_text(&app_data_root.to_string_lossy())
    ));

    // Development mode: give this checkout's backend its own app data root
    // (`AppContext` checks `app.data.dir` before falling back to `app.name`),
    // so parallel workspaces stop sharing Chrome profiles, H2/WebDB files,
    // logs and agent memory.  The config tree is linked back to the
    // user-global one by `workspace_app_data_dir`; when that preparation
    // fails it returns None and the shared root is used (pre-existing
    // behaviour).  Placed before BROWSER4_SERVER_OPTS so an explicit
    // -Dapp.data.dir from the user still wins.
    if let Some(app_data) = &workspace_app_data {
        jvm_opts.push(format!(
            "-Dapp.data.dir={}",
            normalize_jvm_windows_path_text(&app_data.to_string_lossy())
        ));
    }

    // Development mode: scope the SDK temp tree — and with it the browser
    // context directories — to the same per-checkout root.  `AppPaths.CONTEXT_
    // BASE_DIR` is `PROC_TMP_DIR/context`, and both temp dirs are derived from
    // `AppContext.APP_TMP_DIR`, which reads `app.tmp.base.dir` before falling
    // back to `java.io.tmpdir`.  Without this, every checkout shares
    // `%TEMP%\browser4-<user>\context`, which carried two real defects: a second
    // backend discovered the first one's Chrome on that user-data-dir, reused
    // it, added tabs to it and resolved DEFAULT to the same session UUID
    // (cross-checkout profile/logins sharing is a hazard, not a feature), and a
    // leaked browser could never be attributed to the checkout that launched
    // it.  Placed before BROWSER4_SERVER_OPTS so an explicit
    // -Dapp.tmp.base.dir from the user still wins.
    if let Some(app_data) = &workspace_app_data {
        jvm_opts.push(format!(
            "-Dapp.tmp.base.dir={}",
            normalize_jvm_windows_path_text(&app_data.join("tmp").to_string_lossy())
        ));
    }

    // The agent's progressive experience memory (`knowledge.dir`) defaults to a
    // *cwd-relative* `./knowledge`, and the backend's cwd is the runtime bundle.
    // Two consequences, both observed: in development mode a `-Rebuild`
    // assembled a fresh bundle over the store and silently deleted everything
    // the agent had learned, and an installed backend wrote user data inside the
    // installed bundle (gone on the next upgrade).  Pin the store under the app
    // data root instead — the same root that holds `memory/`, `logs/` and the
    // browser profiles, and that no rebuild touches.  Workspace-scoped in
    // development (one store per checkout, so two backends never write the same
    // domain file), user-global otherwise.  Placed before BROWSER4_SERVER_OPTS
    // so an explicit -Dknowledge.dir from the user still wins.
    let knowledge_parent = workspace_app_data
        .clone()
        .unwrap_or_else(production_app_data_dir);
    jvm_opts.push(format!(
        "-Dknowledge.dir={}",
        normalize_jvm_windows_path_text(&knowledge_parent.join("knowledge").to_string_lossy())
    ));

    // Limit JIT compilation to C1 (client) tier for faster startup.
    // Placed before BROWSER4_SERVER_OPTS so users can override with
    // -XX:TieredStopAtLevel=4 in the env var for peak throughput.
    jvm_opts.push("-XX:TieredStopAtLevel=1".to_string());

    // Extra options from BROWSER4_SERVER_OPTS (space-separated).  Tokens
    // starting with -D, -X, -XX:, or --add- are JVM flags and go before -cp;
    // everything else is a program argument.
    if let Ok(raw) = std::env::var(BROWSER4_SERVER_OPTS_ENV) {
        for token in raw
            .split_whitespace()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        {
            if is_jvm_option(token) {
                jvm_opts.push(token.to_string());
            } else {
                program_args.push(token.to_string());
            }
        }
    }

    (jvm_opts, program_args)
}

/// Enumerate the dependency JARs under `lib_dir` and join them, sorted, into
/// a classpath.  CDS and the AOT cache both require a stable, ordered JAR
/// list; the previous `lib/*` directory wildcard does not guarantee one.
///
/// On Windows each entry is stripped of the verbatim `\\?\` prefix inherited
/// from the canonicalized runtime data dir and normalized to forward slashes,
/// so the classpath is valid both as a plain command-line argument and inside
/// a Java `@argfile` (where a leading-only strip would leave `//?/` on every
/// entry after the first).
fn enumerate_classpath(lib_dir: &Path) -> Result<String, String> {
    let mut jars: Vec<String> = Vec::new();
    let entries = fs::read_dir(lib_dir)
        .map_err(|e| format!("cannot read lib dir {}: {e}", lib_dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("jar") {
            let raw = path.to_string_lossy().to_string();
            let normalized = if cfg!(windows) {
                normalize_jvm_windows_path_text(&raw)
            } else {
                raw
            };
            jars.push(normalized);
        }
    }
    if jars.is_empty() {
        return Err(format!("no jar files found in {}", lib_dir.display()));
    }
    jars.sort();
    Ok(jars.join(if cfg!(windows) { ";" } else { ":" }))
}

/// Detect the major JDK version of the bundled runtime by parsing
/// `java -version` (which prints to stderr, e.g. `openjdk version "25.0.4"`).
fn detect_java_major_version(java_path: &Path) -> Result<u32, String> {
    let output = Command::new(java_path)
        .arg("-version")
        .output()
        .map_err(|e| format!("cannot run {} -version: {e}", java_path.display()))?;
    let mut text = String::from_utf8_lossy(&output.stderr).to_string();
    if text.trim().is_empty() {
        text = String::from_utf8_lossy(&output.stdout).to_string();
    }
    let version = text
        .lines()
        .find_map(|line| line.split('"').nth(1))
        .ok_or_else(|| format!("cannot parse java version from: {}", text.trim()))?;
    let major = match version.strip_prefix("1.") {
        // Legacy `1.8.0_xxx` scheme → major 8.
        Some(rest) => rest.split('.').next().unwrap_or("0"),
        None => version.split('.').next().unwrap_or("0"),
    };
    major
        .parse::<u32>()
        .map_err(|_| format!("cannot parse java major version from: {version}"))
}

/// Root of the AOT cache: one subdirectory per invalidation key.
fn aot_cache_root() -> PathBuf {
    // State dir (preserved across uninstall/reinstall), not runtime data dir,
    // so reinstalling the same version never retrains.
    resolve_default_state_dir().join(AOT_CACHE_DIR_NAME)
}

/// Cache directory owned by one invalidation key.
fn aot_cache_dir(key: &str) -> PathBuf {
    aot_cache_root().join(key)
}

fn aot_cache_file(key: &str) -> PathBuf {
    aot_cache_dir(key).join(AOT_CACHE_FILE_NAME)
}

fn aot_training_marker_file(key: &str) -> PathBuf {
    aot_cache_dir(key).join(AOT_TRAINING_MARKER_FILE_NAME)
}

fn aot_training_log_file(key: &str) -> PathBuf {
    aot_cache_dir(key).join(AOT_TRAINING_LOG_FILE_NAME)
}

fn aot_training_argfile(key: &str) -> PathBuf {
    aot_cache_dir(key).join(AOT_TRAINING_ARGFILE_FILE_NAME)
}

fn aot_training_pid_file(key: &str) -> PathBuf {
    aot_cache_dir(key).join(AOT_TRAINING_PID_FILE_NAME)
}

/// Where the training JVM writes the cache before the wrapper commits it.
fn aot_training_output_file(key: &str) -> PathBuf {
    aot_cache_dir(key).join(AOT_TRAINING_OUTPUT_FILE_NAME)
}

/// The wrapper script that gates the `app.aot.tmp` → `app.aot` rename on the
/// training JVM's exit code (see [`spawn_aot_training`]).
fn aot_training_script_file(key: &str) -> PathBuf {
    aot_cache_dir(key).join(AOT_TRAINING_SCRIPT_FILE_NAME)
}

/// Read the PID of the background training wrapper (the first line of
/// `training.pid`), if one was recorded.
fn read_aot_training_pid(key: &str) -> Option<u32> {
    fs::read_to_string(aot_training_pid_file(key))
        .ok()?
        .lines()
        .next()?
        .trim()
        .parse::<u32>()
        .ok()
}

/// Read the recorded start time (epoch seconds) of the training wrapper.
///
/// `None` for a `training.pid` written before start-time recording existed;
/// callers then fall back to the PID-only check.
#[cfg_attr(not(windows), allow(dead_code))] // only consulted by the Windows alive check
fn read_aot_training_started_secs(key: &str) -> Option<u64> {
    fs::read_to_string(aot_training_pid_file(key))
        .ok()?
        .lines()
        .nth(1)?
        .trim()
        .parse::<u64>()
        .ok()
}

fn epoch_secs_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

/// Record the PID and start time of the background training wrapper.
fn write_aot_training_pid(key: &str, pid: u32) {
    // The cache dir must exist for the write to succeed.
    let _ = fs::create_dir_all(aot_cache_dir(key));
    let _ = fs::write(
        aot_training_pid_file(key),
        format!("{pid}\n{}\n", epoch_secs_now()),
    );
}

/// Start time of the process with `pid`, in epoch seconds (Windows only).
#[cfg(windows)]
fn process_started_epoch_secs(pid: u32) -> Option<u64> {
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    /// 100-ns ticks between 1601-01-01 (FILETIME epoch) and the Unix epoch.
    const FILETIME_UNIX_EPOCH_TICKS: u64 = 11_644_473_600 * 10_000_000;

    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    extern "system" {
        fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32) -> isize;
        fn CloseHandle(h_object: isize) -> i32;
        fn GetProcessTimes(
            h_process: isize,
            lp_creation_time: *mut FileTime,
            lp_exit_time: *mut FileTime,
            lp_kernel_time: *mut FileTime,
            lp_user_time: *mut FileTime,
        ) -> i32;
    }

    // SAFETY: the handle is opened for this PID and closed on every path;
    // the four out-parameters are owned, initialized locals.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle == 0 {
            return None;
        }
        let mut creation = FileTime { low: 0, high: 0 };
        let mut exit_time = FileTime { low: 0, high: 0 };
        let mut kernel = FileTime { low: 0, high: 0 };
        let mut user = FileTime { low: 0, high: 0 };
        let ok = GetProcessTimes(
            handle,
            &mut creation,
            &mut exit_time,
            &mut kernel,
            &mut user,
        );
        CloseHandle(handle);
        if ok == 0 {
            return None;
        }
        let ticks = ((creation.high as u64) << 32) | creation.low as u64;
        ticks
            .checked_sub(FILETIME_UNIX_EPOCH_TICKS)
            .map(|t| t / 10_000_000)
    }
}

/// Whether the observed start time belongs to the run that recorded `expected`.
///
/// Unknown values (legacy `training.pid`, unable to query) count as a match:
/// the caller then falls back to the stale-marker window instead of risking a
/// concurrent training run for the same key.
#[cfg_attr(not(windows), allow(dead_code))] // only consulted by the Windows alive check
fn start_time_matches(expected: Option<u64>, actual: Option<u64>) -> bool {
    match (expected, actual) {
        (Some(expected), Some(actual)) => {
            actual.abs_diff(expected) <= AOT_TRAINING_START_TIME_TOLERANCE_SECS
        }
        _ => true,
    }
}

/// Whether the recorded training wrapper is still running.
///
/// A recycled Windows PID can point at an unrelated process, so the check is
/// two-level: the PID must exist *and* its start time must match the recorded
/// one.  A live process whose start time cannot be read is treated as the
/// training run (conservative).
fn aot_training_process_alive(key: &str, pid: u32) -> bool {
    if !is_pid_alive(pid) {
        return false;
    }
    #[cfg(windows)]
    {
        start_time_matches(
            read_aot_training_started_secs(key),
            process_started_epoch_secs(pid),
        )
    }
    #[cfg(not(windows))]
    {
        let _ = key;
        true
    }
}

/// Whether the training run recorded for `key` is still in flight.
///
/// A marker alone is not evidence: a crashed run leaves it behind until the
/// next launch of the same key reclaims it, and a directory belonging to an
/// older invalidation key may never be launched again.  Used by the `status`
/// report so a dead run is not advertised as progress.
fn aot_training_run_is_live(key: &str) -> bool {
    if let Some(pid) = read_aot_training_pid(key) {
        return aot_training_process_alive(key, pid);
    }
    // No PID recorded yet (the wrapper is being spawned, or it died before the
    // write): fall back to the stale-marker window.
    fs::metadata(aot_training_marker_file(key))
        .and_then(|metadata| metadata.modified())
        .ok()
        .map(|modified| modified.elapsed().unwrap_or_default() < AOT_TRAINING_MARKER_STALE_AFTER)
        .unwrap_or(false)
}

/// Reclaim the training marker when the recorded training wrapper is dead —
/// the training run crashed, was killed, or otherwise failed without
/// completing.
///
/// Returns `true` when the marker was reclaimed (the caller should retrain
/// immediately); `false` when the training run is still alive or no PID was
/// recorded (the caller should wait — either for the run or the stale-marker
/// window).
fn reclaim_dead_aot_training(key: &str) -> bool {
    let pid = match read_aot_training_pid(key) {
        Some(pid) => pid,
        None => return false,
    };
    if aot_training_process_alive(key, pid) {
        return false;
    }
    eprintln!(
        "AOT cache: previous training run (pid {pid}) is no longer running — retraining now"
    );
    release_aot_training_marker(key);
    let _ = fs::remove_file(aot_training_pid_file(key));
    let _ = fs::remove_file(aot_training_argfile(key));
    true
}

/// Atomically acquire the background-training marker for `key`.
///
/// Uses `create_new` so concurrent CLI invocations cannot both start a
/// training run.  A marker older than [`AOT_TRAINING_MARKER_STALE_AFTER`] is
/// treated as stale (the training JVM crashed or was killed) and reclaimed.
/// Returns `true` when the caller now owns the training run.
fn acquire_aot_training_marker(key: &str) -> bool {
    // The marker file's parent (the cache dir) must exist for `create_new`
    // to succeed; on a fresh install it does not yet.
    let _ = fs::create_dir_all(aot_cache_dir(key));
    let marker = aot_training_marker_file(key);
    let write_marker = || -> bool {
        match fs::OpenOptions::new().write(true).create_new(true).open(&marker) {
            Ok(mut f) => {
                let _ = writeln!(f, "{}", std::process::id());
                true
            }
            Err(_) => false,
        }
    };
    if write_marker() {
        return true;
    }
    // Already exists — reclaim only when stale.
    let stale = fs::metadata(&marker)
        .and_then(|m| m.modified())
        .ok()
        .map(|modified| modified.elapsed().unwrap_or_default() > AOT_TRAINING_MARKER_STALE_AFTER)
        .unwrap_or(false);
    if stale {
        let _ = fs::remove_file(&marker);
        write_marker()
    } else {
        false
    }
}

fn release_aot_training_marker(key: &str) {
    let _ = fs::remove_file(aot_training_marker_file(key));
}

/// Compute the AOT cache invalidation key: version tag + sorted jar list
/// (name + size) + the core JVM flag set.  This is a fast "should we
/// retrain?" heuristic — the JVM additionally validates the actual classpath
/// when loading the cache and silently falls back on any mismatch, so a
/// false-negative here is harmless.
fn aot_cache_invalidation_key(
    runtime: &InstalledBrowser4Runtime,
    jvm_opts: &[String],
) -> Result<String, String> {
    let mut hasher = Sha256::new();
    hasher.update(runtime.tag.as_bytes());
    hasher.update(b"\0");

    let mut entries: Vec<(String, u64)> = Vec::new();
    let dir = fs::read_dir(&runtime.lib_dir).map_err(|e| e.to_string())?;
    for entry in dir.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) == Some("jar") {
            if let Ok(meta) = entry.metadata() {
                entries.push((entry.file_name().to_string_lossy().to_string(), meta.len()));
            }
        }
    }
    entries.sort();
    for (name, size) in entries {
        hasher.update(name.as_bytes());
        hasher.update(b"\x1f");
        hasher.update(size.to_string().as_bytes());
        hasher.update(b"\0");
    }

    hasher.update(b"jvm-opts\0");
    for opt in jvm_opts {
        hasher.update(opt.as_bytes());
        hasher.update(b"\0");
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Train the JVM AOT cache (JEP 483 class loading & linking, plus JEP 515
/// method profiles on JDK 25) on first launch, and reuse it on subsequent
/// launches.
///
/// Training runs **in the background**: the server the user is waiting for
/// starts immediately without AOT acceleration (the pre-4.14 behavior), and
/// the training JVM writes `app.aot` while the server is already up.  Every
/// later launch attaches the trained cache (see `build_jar_launch_spec`) so
/// restarts complete in seconds.
///
/// Called from three places: every server launch (`resolve_server_launch_spec`),
/// and right after `browser4-cli install` / `browser4-cli upgrade` commit a
/// runtime, so a first `open` shortly after an install already hits the cache.
///
/// This is deliberately non-fatal and **self-healing**: on any failure (JDK <
/// 24, unparseable version, missing jars, training crash) we log a warning and
/// proceed with a normal JVM start.  A failed background training run leaves a
/// marker that is reclaimed after [`AOT_TRAINING_MARKER_STALE_AFTER`], so the
/// next launch simply trains again — the failure never blocks the server and
/// never disables AOT permanently.  The runtime plugin loader
/// (`PluginClasspathEnhancer`, a URLClassLoader for `plugins/*.jar`) is
/// unaffected — the AOT cache only pre-loads classes seen on the main
/// classpath, so plugin classes simply load normally and are not cached.
pub(crate) fn ensure_aot_cache_trained(runtime: &InstalledBrowser4Runtime) {
    // Explicit opt-out (e.g. CI / e2e harness): start without AOT acceleration
    // instead of paying the one-time training cost on a fresh runtime bundle.
    if aot_cache_disabled() {
        return;
    }

    // Respect an explicit user-provided AOT configuration.
    if let Ok(raw) = std::env::var(BROWSER4_SERVER_OPTS_ENV) {
        if raw.contains("-XX:AOTCache") {
            return;
        }
    }

    let major = match detect_java_major_version(&runtime.java_path) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("AOT cache: {e}; skipping");
            return;
        }
    };
    if major < AOT_CACHE_MIN_JDK {
        return; // JEP 483 requires JDK 24+; older JVMs fall back to normal start.
    }

    let (jvm_opts, program_args) = collect_jvm_opts_and_program_args();
    let classpath = match enumerate_classpath(&runtime.lib_dir) {
        Ok(cp) => cp,
        Err(e) => {
            eprintln!("AOT cache: {e}; skipping");
            return;
        }
    };
    let key = match aot_cache_invalidation_key(runtime, &jvm_opts) {
        Ok(k) => k,
        Err(e) => {
            eprintln!("AOT cache: {e}; skipping");
            return;
        }
    };

    let cache_file = aot_cache_file(&key);
    if cache_file.is_file() {
        // Trained for this exact key.  `app.aot` inside a key directory only
        // comes from the wrapper's commit after a zero exit code, so its
        // presence *is* the completion record — no key sidecar is needed, and
        // an older runtime's cache is never mistaken for this one.
        let _ = fs::remove_file(aot_training_pid_file(&key));
        let _ = fs::remove_file(aot_training_argfile(&key));
        let _ = fs::remove_file(aot_training_output_file(&key));
        release_aot_training_marker(&key);
        prune_stale_aot_cache_dirs(&key);
        return;
    }

    // No committed cache for this key: drop leftovers (an uncommitted
    // `app.aot.tmp` from a run that died before the rename) and (re)train in
    // the background.  Only this key's directory is touched; a cache trained
    // by a CLI that predates per-key directories stays at the root and is left
    // alone, since that older CLI may still be using it.
    let _ = fs::remove_file(&cache_file);
    let _ = fs::remove_file(aot_training_output_file(&key));

    if let Err(e) = fs::create_dir_all(aot_cache_dir(&key)) {
        eprintln!("AOT cache: cannot create cache dir: {e}; skipping");
        return;
    }

    if !acquire_aot_training_marker(&key) {
        // A training run is marked as in flight.  If its wrapper is already
        // dead (crash, kill, OOM — the common failure mode), reclaim the
        // marker and retrain immediately instead of waiting for the
        // stale-marker window: the failure-recovery fast path.
        if !reclaim_dead_aot_training(&key) {
            eprintln!(
                "JVM AOT cache training already in progress in the background — \
                the server starts without AOT acceleration until it completes"
            );
            return;
        }
        if !acquire_aot_training_marker(&key) {
            eprintln!(
                "JVM AOT cache training already in progress in the background — \
                the server starts without AOT acceleration until it completes"
            );
            return;
        }
    }

    prune_stale_aot_cache_dirs(&key);
    spawn_aot_training(&runtime, &classpath, &jvm_opts, &program_args, &key);
}

/// Remove the least recently used per-key cache directories beyond
/// [`AOT_CACHE_KEEP_DIRS`].
///
/// Only subdirectories are touched, never files at the root: a cache trained
/// by a CLI that predates per-key directories lives at the root and may still
/// be in use by that (older) CLI.  A directory holding a training marker or
/// PID file is skipped — a run may still be in flight in it.
fn prune_stale_aot_cache_dirs(current_key: &str) {
    let root = aot_cache_root();
    let Ok(entries) = fs::read_dir(&root) else {
        return;
    };
    let mut dirs: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter(|entry| entry.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .filter_map(|entry| {
            entry
                .metadata()
                .ok()
                .and_then(|meta| meta.modified().ok())
                .map(|modified| (modified, entry.path()))
        })
        .filter(|(_, path)| {
            path.file_name().and_then(|name| name.to_str()) != Some(current_key)
        })
        .collect();
    if dirs.len() <= AOT_CACHE_KEEP_DIRS {
        return;
    }
    dirs.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, path) in dirs.into_iter().skip(AOT_CACHE_KEEP_DIRS) {
        if path.join(AOT_TRAINING_MARKER_FILE_NAME).is_file()
            || path.join(AOT_TRAINING_PID_FILE_NAME).is_file()
        {
            continue;
        }
        let _ = fs::remove_dir_all(&path);
    }
}

/// One-line AOT cache state for `browser4-cli status`.
///
/// The cache is keyed by runtime, so this reports what is on disk (trained
/// caches, a run in flight) instead of claiming the current runtime is covered.
/// Two facts make that necessary: a trained cache is only attached when the
/// server (re)starts, and a runtime whose key has no cache yet trains on its
/// next start — both invisible from `/actuator/health`.
pub fn aot_cache_status_line() -> String {
    if aot_cache_disabled() {
        return "disabled (BROWSER4_CLI_DISABLE_AOT_CACHE)".to_string();
    }
    let user_configured = std::env::var(BROWSER4_SERVER_OPTS_ENV)
        .map(|raw| raw.contains("-XX:AOTCache"))
        .unwrap_or(false);
    if user_configured {
        return "user-configured via BROWSER4_SERVER_OPTS (-XX:AOTCache)".to_string();
    }
    let root = aot_cache_root();
    let mut trained = 0usize;
    let mut training: Option<PathBuf> = None;
    // Marker without a live wrapper: the run crashed or was killed.  It stays
    // on disk (and is reclaimed/retrained on the next launch of that key), but
    // reporting it as "training in progress" made a dead run look busy forever.
    let mut interrupted: Option<PathBuf> = None;
    if let Ok(entries) = fs::read_dir(&root) {
        for entry in entries.flatten() {
            let dir = entry.path();
            if dir.join(AOT_CACHE_FILE_NAME).is_file() {
                trained += 1;
                continue;
            }
            if !dir.join(AOT_TRAINING_MARKER_FILE_NAME).is_file() {
                continue;
            }
            let Some(key) = dir.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if aot_training_run_is_live(key) {
                training.get_or_insert(dir);
            } else {
                interrupted.get_or_insert(dir);
            }
        }
    }
    if let Some(dir) = training {
        return format!(
            "training in progress (log: {})",
            plain_windows_path_text(&dir.join(AOT_TRAINING_LOG_FILE_NAME).display().to_string())
        );
    }
    if trained == 0 {
        if let Some(dir) = interrupted {
            return format!(
                "last training run did not complete — it retries on the next server start (log: {})",
                plain_windows_path_text(&dir.join(AOT_TRAINING_LOG_FILE_NAME).display().to_string())
            );
        }
    }
    if trained > 0 {
        format!(
            "{trained} trained cache(s) under {} — attached when the server starts",
            plain_windows_path_text(&root.display().to_string())
        )
    } else {
        format!(
            "none yet under {} — the next server start trains it in the background",
            plain_windows_path_text(&root.display().to_string())
        )
    }
}

/// Build the wrapper script that gates the cache commit on the training JVM's
/// exit code and on the output not being obviously truncated.
///
/// The script `cd`s into the cache dir so argfile and cache names stay
/// unquoted relative names; the java path is quoted because it can contain
/// spaces.
fn aot_training_script_contents(java: &Path, cache_dir: &Path) -> String {
    #[cfg(windows)]
    {
        // `%` only expands variables in cmd; no path here contains one.
        format!(
            "@echo off\r\n\
             cd /d \"{}\" || exit /b 1\r\n\
             \"{}\" @{}\r\n\
             if errorlevel 1 exit /b 1\r\n\
             if not exist \"{}\" exit /b 1\r\n\
             for %%A in (\"{}\") do set AOT_OUTPUT_BYTES=%%~zA\r\n\
             if %AOT_OUTPUT_BYTES% LSS {} exit /b 1\r\n\
             move /y \"{}\" \"{}\" >nul 2>&1\r\n\
             exit /b %errorlevel%\r\n",
            plain_windows_path_text(&cache_dir.display().to_string()),
            plain_windows_path_text(&java.display().to_string()),
            AOT_TRAINING_ARGFILE_FILE_NAME,
            AOT_TRAINING_OUTPUT_FILE_NAME,
            AOT_TRAINING_OUTPUT_FILE_NAME,
            AOT_CACHE_MIN_COMMIT_BYTES,
            AOT_TRAINING_OUTPUT_FILE_NAME,
            AOT_CACHE_FILE_NAME
        )
    }
    #[cfg(not(windows))]
    {
        format!(
            "#!/bin/sh\n\
             cd {} || exit 1\n\
             {} @{}\n\
             status=$?\n\
             if [ \"$status\" -ne 0 ]; then exit \"$status\"; fi\n\
             [ -f {} ] || exit 1\n\
             output_bytes=$(wc -c < {} | tr -d ' ')\n\
             [ \"$output_bytes\" -ge {} ] || exit 1\n\
             mv -f {} {}\n",
            posix_single_quote(&cache_dir.display().to_string()),
            posix_single_quote(&java.display().to_string()),
            AOT_TRAINING_ARGFILE_FILE_NAME,
            posix_single_quote(AOT_TRAINING_OUTPUT_FILE_NAME),
            posix_single_quote(AOT_TRAINING_OUTPUT_FILE_NAME),
            AOT_CACHE_MIN_COMMIT_BYTES,
            posix_single_quote(AOT_TRAINING_OUTPUT_FILE_NAME),
            posix_single_quote(AOT_CACHE_FILE_NAME)
        )
    }
}

/// Quote a value for a POSIX shell script, using single quotes only.
#[cfg(not(windows))]
fn posix_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\"'\"'"))
}

/// Spawn the background JVM that trains the AOT cache, without waiting for it.
///
/// The training run reuses the same JVM flags and classpath as production
/// (required for cache validity), but binds a random port, runs in AOT
/// training mode (skipping the MCP session / browser launch via
/// [`AOT_TRAINING_JVM_FLAG`]) and exits after Spring context refresh
/// (`spring.context.exit=onRefresh`).  A 1G heap keeps the single-step
/// `-XX:AOTCacheOutput` peak (2× heap) bounded; heap size is not part of the
/// AOT cache validity check.
///
/// The run is started through [`spawn_outside_host_tree`], the one supported
/// entry point for children that must outlive the command: hosts that reap
/// descendants by ParentProcessId (Trae/agent shells) kill a plain `spawn()`
/// child with the CLI, which used to kill the training JVM mid-write so
/// `app.aot` never appeared and every launch retrained forever (issue #666).
/// On the plain fallback path the run still gets its own windowless console
/// (`CREATE_NO_WINDOW` via [`AOT_TRAINING_CREATION_FLAGS`]); the console flags
/// only detach the console, not the parent chain, which is why they alone were
/// not enough.
///
/// The JVM writes [`AOT_TRAINING_OUTPUT_FILE_NAME`], not the cache itself;
/// [`aot_training_script_file`] renames it to `app.aot` only when the JVM
/// exits 0 **and** the output is at least [`AOT_CACHE_MIN_COMMIT_BYTES`].  The
/// exit code alone is not a success signal — the JVM returns 0 even when it
/// fails to write the cache.  Without both gates a killed or failed run leaves
/// a truncated `app.aot` that the launch path attaches blindly (it only checks
/// `is_file`).
///
/// On Windows the run also uses below-normal priority so it never competes with
/// the server the user is waiting on.
fn spawn_aot_training(
    runtime: &InstalledBrowser4Runtime,
    classpath: &str,
    jvm_opts: &[String],
    program_args: &[String],
    key: &str,
) {
    eprintln!("Training JVM AOT cache in the background (one-time, only on first launch) ...");

    // The JVM writes here; only the wrapper's commit turns it into `app.aot`.
    let output_file = aot_training_output_file(key);
    let _ = fs::remove_file(&output_file);

    let mut training_args: Vec<String> =
        Vec::with_capacity(jvm_opts.len() + program_args.len() + 7);
    training_args.extend(jvm_opts.iter().cloned());
    // Training-mode flag must sit among the JVM flags (before `-cp`).
    training_args.push(AOT_TRAINING_JVM_FLAG.to_string());
    training_args.push("-Xmx1G".to_string());
    training_args.push(format!("-XX:AOTCacheOutput={}", output_file.display()));
    training_args.push("-Dspring.context.exit=onRefresh".to_string());
    training_args.push("-cp".to_string());
    training_args.push(classpath.to_string());
    training_args.push(BROWSER4_MAIN_CLASS.to_string());
    training_args.extend(program_args.iter().cloned());
    training_args.push("--server.port=0".to_string());

    // AOT training only runs on JDK 24+, so `@argfile` is always available.
    // On Windows it is mandatory: the classpath alone exceeds the 8191
    // character command-line limit.  The fixed name means any leftover is
    // removed on the next cache check — deleting it right after `spawn()`
    // would race the JVM's read.
    let argfile = aot_training_argfile(key);
    let _ = fs::remove_file(&argfile);
    let contents = training_args
        .iter()
        .map(|a| java_argfile_token(a))
        .collect::<Vec<_>>()
        .join("\n");
    if let Err(e) = fs::write(&argfile, contents) {
        eprintln!("AOT cache: cannot write training argfile: {e}; skipping training");
        release_aot_training_marker(key);
        return;
    }

    // The wrapper is the only place that can see the training JVM's exit code:
    // the CLI does not wait for the run, so the commit has to happen in a shell.
    let script_file = aot_training_script_file(key);
    let script = aot_training_script_contents(&runtime.java_path, &aot_cache_dir(key));
    if let Err(e) = fs::write(&script_file, script) {
        eprintln!(
            "AOT cache: cannot write training wrapper {}: {e}; skipping training",
            plain_windows_path_text(&script_file.display().to_string())
        );
        release_aot_training_marker(key);
        return;
    }

    let mut cmd = if cfg!(windows) {
        let mut c = Command::new("cmd.exe");
        // `cmd.exe` cannot open a verbatim `\\?\` script path ("The system
        // cannot find the path specified"), so the canonicalized state dir must
        // be stripped here as well as inside the script (`cd /d`).
        c.arg("/d")
            .arg("/c")
            .arg(plain_windows_path_text(&script_file.display().to_string()));
        c
    } else {
        let mut c = Command::new("sh");
        c.arg(&script_file);
        c
    };
    cmd.current_dir(&runtime.install_dir).stdin(Stdio::null());

    // Append so a failed run's evidence survives the retry that follows it.
    // The spawn entry point below attaches/rebuilds the redirect itself; the
    // header is written here so the log exists before the child starts.
    let log_file = aot_training_log_file(key);
    match fs::OpenOptions::new().append(true).create(true).open(&log_file) {
        Ok(mut log) => {
            let _ = writeln!(log, "--- AOT training run started ---");
        }
        Err(e) => {
            eprintln!(
                "AOT cache: cannot open training log {}: {e}",
                plain_windows_path_text(&log_file.display().to_string())
            );
        }
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(AOT_TRAINING_CREATION_FLAGS);
    }

    // The training JVM must outlive this CLI invocation, which makes it a
    // `spawn_outside_host_tree` child, not a plain `spawn()`: on hosts that
    // reap descendants by ParentProcessId (Trae/agent shells) a plain child is
    // killed when the command ends, which killed the training JVM mid-write —
    // `app.aot` never appeared and every later launch retrained forever
    // (issue #666).  The helper picks `Win32_Process.Create` there and a plain
    // spawn elsewhere.  Its WMI branch also cannot inherit this process's std
    // handles, so `StdHandleInheritanceGuard` is still needed to keep the
    // caller's pipe from being held open.
    let _guard = StdHandleInheritanceGuard::drop_inheritance();
    match spawn_outside_host_tree(&mut cmd, &runtime.install_dir, Some(&log_file)) {
        Ok(pid) => {
            // Record the wrapper's PID and start time: it lives exactly as
            // long as the training JVM it waits on, so a later launch can
            // detect a dead (or PID-recycled) run and retrain immediately.
            write_aot_training_pid(key, pid);
            eprintln!(
                "AOT cache training started in the background (log: {}) — \
                the server starts without AOT acceleration until training completes",
                plain_windows_path_text(&log_file.display().to_string())
            );
        }
        Err(e) => {
            release_aot_training_marker(key);
            let _ = fs::remove_file(aot_training_pid_file(key));
            let _ = fs::remove_file(aot_training_argfile(key));
            let _ = fs::remove_file(aot_training_script_file(key));
            let _ = fs::remove_file(aot_training_output_file(key));
            eprintln!("AOT cache: background training could not start: {e}");
        }
    }
}

fn build_jar_launch_spec(runtime: &InstalledBrowser4Runtime, port: u16) -> ServerLaunchSpec {
    let program = runtime.java_path.clone();
    let program_display = program.display().to_string();

    // Enumerate the classpath explicitly; fall back to the directory wildcard
    // if enumeration fails so startup is never blocked by this change.
    let classpath_arg = enumerate_classpath(&runtime.lib_dir).unwrap_or_else(|_| {
        if cfg!(windows) {
            format!("{}\\*", runtime.lib_dir.display())
        } else {
            format!("{}/*", runtime.lib_dir.display())
        }
    });

    let (mut jvm_opts, program_args) = collect_jvm_opts_and_program_args();

    // Attach the trained AOT cache when present.  The JVM silently falls back
    // to a normal start if the cache is stale or incompatible.  An explicit
    // user-provided `-XX:AOTCache` wins: `ensure_aot_cache_trained` already
    // skips training for it, and appending ours would silently override it
    // (the JVM uses the last occurrence).
    //
    // The cache lives in `<root>/<invalidation key>/`, so the same key the
    // training path computes is needed here to find it; an unreadable lib_dir
    // just means "no cache to attach".
    let user_configured_aot = jvm_opts
        .iter()
        .any(|opt| opt.starts_with("-XX:AOTCache="));
    if !aot_cache_disabled() && !user_configured_aot {
        if let Ok(key) = aot_cache_invalidation_key(runtime, &jvm_opts) {
            let cache_file = aot_cache_file(&key);
            if cache_file.is_file() {
                // The path is a JVM argument, so it takes the same verbatim-
                // prefix strip and separator normalization as the classpath:
                // a `\\?\` state dir must not reach the JVM command line.
                jvm_opts.push(format!(
                    "-XX:AOTCache={}",
                    normalize_jvm_windows_path_text(&cache_file.display().to_string())
                ));
            }
        }
    }

    let mut args: Vec<String> = Vec::with_capacity(4 + jvm_opts.len() + program_args.len());
    args.extend(jvm_opts);
    args.push("-cp".to_string());
    args.push(classpath_arg);
    args.push(BROWSER4_MAIN_CLASS.to_string());
    args.extend(program_args);
    args.push(format!("--server.port={port}"));

    ServerLaunchSpec {
        kind: ServerLaunchKind::Jar,
        program,
        args,
        working_dir: runtime.install_dir.clone(),
        registry_target: runtime.lib_dir.clone(),
        description: format!(
            "Starting server from Browser4 runtime at {} using {} on port {}...",
            runtime.install_dir.display(),
            program_display,
            port
        ),
        version: Some(runtime.tag.clone()),
    }
}

/// Windows `CreateProcess` caps the entire command line (program + arguments)
/// at 32,767 characters.  The explicitly-enumerated classpath (required for a
/// stable CDS / AOT-cache order) spans ~230 JARs and blows past that cap on
/// long install paths, so switch to a Java `@argfile` (JDK 9+ launcher
/// feature) well before the limit.  See `write_java_argfile`.
///
/// The threshold sits safely below the 32,767-char cap: per-argument quoting
/// and encoding overhead vary, so an argfile is used early rather than at the
/// exact limit.
const WINDOWS_ARGFILE_THRESHOLD: usize = 30_000;

/// Rough length of the single-string command line Windows would build for
/// `program args...` (each argument separated by one space, plus two quote
/// characters as pessimistic quoting overhead).
fn estimated_windows_command_line_len(program: &Path, args: &[String]) -> usize {
    program.to_string_lossy().len() + args.iter().map(|a| a.len() + 3).sum::<usize>()
}

/// Normalize Windows path text embedded in JVM arguments: drop verbatim
/// `\\?\` prefixes **anywhere** they appear and convert backslashes to
/// forward slashes, which the JVM accepts on Windows.
///
/// A single argument can embed several verbatim prefixes: the `-cp`
/// classpath is one `;`-joined token whose *every* entry carries its own
/// `\\?\` (the runtime data dir is canonicalized — see
/// `resolve_runtime_data_dir`), and `-XX:AOTCache=\\?\C:\...` embeds the
/// prefix after `=`.  Stripping only a leading prefix leaves `//?/` once
/// backslashes are converted, which the JVM cannot open — that corrupted
/// both the AOT training run and the main server launch on Windows.
fn normalize_jvm_windows_path_text(text: &str) -> String {
    text.replace(r"\\?\UNC\", "//")
        .replace(r"\\?\", "")
        .replace('\\', "/")
}

/// Strip a Windows verbatim (`\\?\`) prefix while keeping native separators.
///
/// `cmd.exe` rejects a verbatim path as its current directory ("CMD does not
/// support UNC paths as current directories"), so every path interpolated into
/// the training wrapper must be plain.  A state dir taken from
/// `BROWSER4_CLI_STATE_DIR` is canonicalized (see `user_state_dir_override`),
/// which is exactly how a `\\?\` path reaches the wrapper — and silently killed
/// every training run before its JVM started.
fn plain_windows_path_text(text: &str) -> String {
    if cfg!(windows) {
        text.replace(r"\\?\UNC\", r"\\").replace(r"\\?\", "")
    } else {
        text.to_string()
    }
}

/// Normalize one JVM argument for embedding in a Java `@argfile`.
///
/// The java launcher parses `@argfile` tokens itself and interprets
/// backslash escape sequences (`\t`, `\n`, `\r`, ...) inside tokens, which
/// would corrupt Windows paths (`C:\tools\...` → tab/newline).  All
/// backslashes are therefore normalized to forward slashes, and tokens
/// containing whitespace are double-quoted.
fn java_argfile_token(token: &str) -> String {
    let normalized = normalize_jvm_windows_path_text(token);
    if normalized.chars().any(char::is_whitespace) {
        format!("\"{normalized}\"")
    } else {
        normalized
    }
}

/// Write `args` into a fresh Java `@argfile` and return the file path.
///
/// The file lives in its own uniquely-named directory so callers can pass that
/// directory as `cleanup_dir` and remove everything with one
/// `fs::remove_dir_all`.
fn write_java_argfile(args: &[String]) -> Result<PathBuf, String> {
    let unique = format!(
        "browser4-argfile-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
    );
    let dir = std::env::temp_dir().join(unique);
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create argfile dir: {e}"))?;
    let file = dir.join("java-args.txt");
    let content = args
        .iter()
        .map(|a| java_argfile_token(a))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&file, content).map_err(|e| format!("cannot write argfile: {e}"))?;
    Ok(file)
}

/// Decide whether the java command line should be moved into an `@argfile`.
/// Only relevant on Windows; other platforms have multi-megabyte exec limits.
fn should_use_java_argfile(program: &Path, args: &[String]) -> bool {
    cfg!(windows) && estimated_windows_command_line_len(program, args) > WINDOWS_ARGFILE_THRESHOLD
}

fn command_for_launch_spec(
    launch_spec: &ServerLaunchSpec,
) -> Result<PreparedLaunchCommand, String> {
    let mut command = Command::new(&launch_spec.program);
    let mut cleanup_dir = None;
    let mut argfile = None;
    if should_use_java_argfile(&launch_spec.program, &launch_spec.args) {
        // The fully-enumerated classpath exceeds the Windows command-line
        // limit; pass it through a Java @argfile instead.  Falls back to the
        // plain argument list when the argfile cannot be written (the spawn
        // will then surface the underlying OS error).
        match write_java_argfile(&launch_spec.args) {
            Ok(file) => {
                cleanup_dir = file.parent().map(Path::to_path_buf);
                command.arg(format!("@{}", file.display()));
                argfile = Some(file);
            }
            Err(e) => {
                eprintln!("Failed to write java argfile: {e}; using plain arguments");
                command.args(&launch_spec.args);
            }
        }
    } else {
        command.args(&launch_spec.args);
    }
    command
        .current_dir(&launch_spec.working_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Pin the backend's `b4.run` subprocess to THIS binary: the bundled copy can
    // be older than the checkout (see [CLI_BIN_ENV]), and a version-skewed CLI
    // drives the wrong browser / fails to parse its own options.  Failure to
    // resolve our own path is not fatal — the backend then falls back to its
    // bundle / PATH resolution as before.
    match std::env::current_exe() {
        Ok(cli) => {
            command.env(CLI_BIN_ENV, cli);
        }
        Err(e) => eprintln!("Could not resolve the browser4-cli path for the backend: {e}"),
    }
    Ok(PreparedLaunchCommand {
        command,
        cleanup_dir,
        argfile,
    })
}

fn launch_ready_timeout(_launch_spec: &ServerLaunchSpec) -> Duration {
    JAR_SERVER_READY_TIMEOUT
}

pub fn find_browser4_root() -> Option<PathBuf> {
    if let Some(invocation_dir) = browser4_root_search_start_dir_from_env() {
        if let Some(root) = find_browser4_root_from(&invocation_dir, false) {
            return Some(root);
        }
    }

    let current_dir = env::current_dir().ok()?;
    find_browser4_root_from(&current_dir, false)
}

fn browser4_root_search_start_dir_from_env() -> Option<PathBuf> {
    let value = env::var(ROOT_SEARCH_START_DIR_ENV).ok()?;
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(PathBuf::from(trimmed))
}

fn find_browser4_root_from(start: &Path, deep_search: bool) -> Option<PathBuf> {
    let start_dir = if start.is_dir() {
        start
    } else {
        start.parent()?
    };
    let mut current = Some(start_dir);
    while let Some(path) = current {
        if is_browser4_root(path) {
            return Some(path.to_path_buf());
        }
        current = path.parent();
    }

    if deep_search {
        if let Some(module_dir) = find_browser4_cli_module_dir(start_dir) {
            return find_browser4_root_from(&module_dir, false);
        }
    }

    None
}

fn is_browser4_root(path: &Path) -> bool {
    path.join("ROOT.md").is_file() && path.join("pom.xml").is_file()
}

fn find_browser4_cli_module_dir(start: &Path) -> Option<PathBuf> {
    let mut stack = vec![start.to_path_buf()];

    while let Some(dir) = stack.pop() {
        if is_browser4_cli_module_dir(&dir) {
            return Some(dir);
        }

        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(_) => continue,
        };

        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && !should_skip_browser4_root_search(&path) {
                stack.push(path);
            }
        }
    }

    None
}

fn is_browser4_cli_module_dir(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()) == Some("browser4-cli")
        && path.join("Cargo.toml").is_file()
}

fn should_skip_browser4_root_search(path: &Path) -> bool {
    matches!(
        path.file_name().and_then(|name| name.to_str()),
        Some(".git" | ".idea" | "node_modules" | "target")
    )
}

/// Check whether a valid runtime bundle already exists at the given paths.
///
/// A valid bundle must have a populated `lib/` directory (at least one jar) and
/// a `runtime/bin/java` launcher produced by jlink.  The runtime image must
/// also contain `runtime/lib/jvm.cfg` — a partially-deleted runtime (e.g. a
/// rebuild interrupted while the previous bundle was locked) can leave
/// `java.exe` behind while removing `jvm.cfg`, making the launcher report
/// "could not open jvm.cfg".  Such a broken bundle is NOT reused; the caller
/// falls through to a rebuild.
fn existing_runtime_bundle(
    lib_dir: &Path,
    java_path: &Path,
    work_dir: &Path,
) -> Option<InstalledBrowser4Runtime> {
    let has_jars = lib_dir.is_dir()
        && std::fs::read_dir(lib_dir)
            .map(|mut entries| {
                entries.any(|entry| {
                    entry
                        .ok()
                        .map(|e| {
                            e.path()
                                .extension()
                                .map(|ext| ext == "jar")
                                .unwrap_or(false)
                        })
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false);

    // jvm.cfg sits at <runtime>/lib/jvm.cfg next to the bin/ launcher.
    let jvm_cfg = java_path
        .parent()
        .and_then(|bin_dir| bin_dir.parent())
        .map(|runtime_dir| runtime_dir.join("lib").join("jvm.cfg"));

    let runtime_healthy = match &jvm_cfg {
        Some(cfg) => cfg.is_file(),
        None => false,
    };

    if has_jars && runtime_healthy && java_path.is_file() {
        Some(InstalledBrowser4Runtime {
            tag: "local".to_string(),
            asset_name: String::new(),
            download_url: String::new(),
            install_dir: work_dir.to_path_buf(),
            lib_dir: lib_dir.to_path_buf(),
            jar_path: PathBuf::new(),
            java_path: java_path.to_path_buf(),
            reused_existing: true,
        })
    } else {
        None
    }
}

/// Why an existing local runtime bundle does not match the checked-out sources.
#[derive(Debug, PartialEq, Eq)]
enum LocalBundleStaleness {
    /// The checked-out project version (root pom.xml) differs from the
    /// version embedded in the bundled jar names.
    VersionMismatch { checked_out: String, bundled: String },
    /// Versions match, but some source file under the checked-out modules is
    /// newer than the newest bundled project jar — sources were edited after
    /// the bundle was assembled.
    SourcesNewerThanBundle,
}

/// Filesystem layout of the locally assembled dev-mode runtime bundle.
///
/// Kept in one place so the launcher, the staleness check and the
/// `status` / `doctor` provenance report can never disagree about which bundle
/// is being served.
struct LocalBundlePaths {
    /// `browser4-apps/browser4-bundle` — the module owning the build script.
    module_dir: PathBuf,
    /// `.../browser4-bundle/target/runtime-bundle` — holds the archive.
    runtime_bundle_dir: PathBuf,
    /// `.../runtime-bundle/_work/<platform>/<platform>` — the assembled runtime.
    work_dir: PathBuf,
}

impl LocalBundlePaths {
    /// Backend jars (`browser4-rest-*.jar` plus third-party jars).
    fn lib_dir(&self) -> PathBuf {
        self.work_dir.join("lib")
    }

    /// The jlink JRE launcher the bundle starts the server with.
    fn java_path(&self) -> PathBuf {
        self.work_dir
            .join("runtime")
            .join("bin")
            .join(browser4_java_executable_name())
    }
}

/// Resolve the local runtime bundle layout for this checkout and platform.
///
/// Fails only for a platform with no bundle build script at all.
fn local_bundle_paths(root: &Path) -> Result<LocalBundlePaths, String> {
    let platform = detect_current_runtime_bundle_platform()?;
    let bundle_dir_name = platform.bundle_dir_name();
    let module_dir = root.join("browser4-apps").join("browser4-bundle");
    let runtime_bundle_dir = module_dir.join("target").join("runtime-bundle");
    let work_dir = runtime_bundle_dir
        .join("_work")
        .join(&bundle_dir_name)
        .join(&bundle_dir_name);
    Ok(LocalBundlePaths {
        module_dir,
        runtime_bundle_dir,
        work_dir,
    })
}

/// Read the checked-out project version from the root `pom.xml` of a Browser4
/// repository checkout.  Returns the `<version>` that belongs to the root
/// artifact itself (`<artifactId>browser4</artifactId>`), NOT the parent POM
/// version declared above it.
fn checked_out_project_version(root: &Path) -> Option<String> {
    let pom = std::fs::read_to_string(root.join("pom.xml")).ok()?;
    let marker = "<artifactId>browser4</artifactId>";
    let marker_end = pom.find(marker)? + marker.len();
    let rest = &pom[marker_end..];
    let head = if rest.len() > 512 { &rest[..512] } else { rest };
    let version_open = "<version>";
    let start = head.find(version_open)? + version_open.len();
    let tail = &head[start..];
    let end = tail.find("</version>")?;
    let version = tail[..end].trim();
    if version.is_empty() { None } else { Some(version.to_string()) }
}

/// Compare two project version strings such as `4.13.13-SNAPSHOT` numerically,
/// segment by segment (`4.13.9-SNAPSHOT` < `4.13.10-SNAPSHOT`).  Trailing
/// qualifiers after `-` are ignored.  Returns true when `a` is a later version.
fn project_version_newer(a: &str, b: &str) -> bool {
    fn leading_number(s: &str) -> u64 {
        s.split('-')
            .next()
            .unwrap_or("")
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect::<String>()
            .parse()
            .unwrap_or(0)
    }
    let av: Vec<u64> = a.split('.').map(leading_number).collect();
    let bv: Vec<u64> = b.split('.').map(leading_number).collect();
    for i in 0..av.len().max(bv.len()) {
        let x = av.get(i).copied().unwrap_or(0);
        let y = bv.get(i).copied().unwrap_or(0);
        if x != y {
            return x > y;
        }
    }
    false
}

/// Extract the project version embedded in the assembled bundle's jar names
/// (e.g. `browser4-rest-4.13.13-SNAPSHOT.jar`) together with the newest such
/// jar's modified time.  Returns `None` when the bundle contains no project
/// jars (not a locally built bundle).
fn bundled_project_version(lib_dir: &Path) -> Option<(String, std::time::SystemTime)> {
    let mut newest: Option<(String, std::time::SystemTime)> = None;
    let entries = std::fs::read_dir(lib_dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        // browser4-rest is the backend module every locally built bundle
        // contains; its version suffix marks the build's project version.
        let version = name
            .strip_prefix("browser4-rest-")
            .and_then(|rest| rest.strip_suffix(".jar"));
        let Some(version) = version else { continue };
        if version.is_empty() || !version.contains('.') {
            continue;
        }
        let Ok(metadata) = path.metadata() else { continue };
        let Ok(mtime) = metadata.modified() else { continue };
        // Newest jar wins; when a stale jar was copied at the same clock tick
        // (filesystem timestamp granularity) and mtimes tie, prefer the later
        // version so a leftover older build is never mistaken for the bundle's
        // real version.
        let replace = match &newest {
            None => true,
            Some((v, t)) => {
                mtime > *t || (mtime == *t && project_version_newer(version, v))
            }
        };
        if replace {
            newest = Some((version.to_string(), mtime));
        }
    }
    newest
}

/// Top-level project modules whose code ships in the runtime bundle's `lib/`.
///
/// Only a module whose jar the bundle actually carries may be listed: one
/// without a jar is read as "the bundle cannot contain it" and reported stale
/// forever ([`local_sources_newer_than`]), which would rebuild on every start.
///
/// `browser4-plugins` is deliberately absent.  Its jars are assembled into the
/// bundle's `plugins/` directory — never `lib/` — and plugins are optional,
/// installed on demand, so editing a plugin must not invalidate the backend.
/// `browser4-common` is absent too: it lives under `browser4-core/` and is
/// picked up by the sub-module scan below.
const BUNDLED_TOP_LEVEL_MODULES: [&str; 5] = [
    "browser4-rest",
    "browser4-agentic",
    "browser4-agent-tools",
    "browser4-boot",
    "browser4-coding",
];

/// Source roots of the modules whose code ships in the runtime bundle, as
/// `(module name, src/main)` pairs.
///
/// The module name is the artifact id prefix the bundle's `lib/` uses, so each
/// root can be compared against its own jar.
///
/// Two sources: the declared list above, and the `browser4-core/` sub-modules,
/// which are *discovered* — so a sub-directory the bundle does not carry (a
/// test-support or tooling module) is skipped instead of being reported stale
/// forever: code that never reaches the bundle cannot make it stale.  A module
/// from the declared list is not filtered: it is supposed to be in the bundle,
/// so a missing jar really does mean an incomplete build.
fn bundled_module_source_roots(root: &Path, lib_dir: &Path) -> Vec<(String, PathBuf)> {
    let mut modules: Vec<(String, PathBuf)> = BUNDLED_TOP_LEVEL_MODULES
        .into_iter()
        .map(|name| (name.to_string(), root.join(name).join("src").join("main")))
        .collect();

    // browser4-core ships multiple modules (skeleton, browser, parse, ...).
    if let Ok(entries) = std::fs::read_dir(root.join("browser4-core")) {
        for entry in entries.flatten() {
            let path = entry.path();
            let main_src = path.join("src").join("main");
            if !path.is_dir() || !main_src.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if module_jar_mtime(lib_dir, name).is_none() {
                continue;
            }
            modules.push((name.to_string(), main_src));
        }
    }

    modules
}

/// Newest modified time of the bundle jar built from `module`, or `None` when the
/// bundle carries no jar for it.
fn module_jar_mtime(lib_dir: &Path, module: &str) -> Option<std::time::SystemTime> {
    let prefix = format!("{module}-");
    let mut newest: Option<std::time::SystemTime> = None;
    for entry in std::fs::read_dir(lib_dir).ok()?.flatten() {
        let path = entry.path();
        let name = path.file_name().and_then(|name| name.to_str()).unwrap_or("");
        if !name.starts_with(&prefix) || !name.ends_with(".jar") {
            continue;
        }
        let Ok(mtime) = path.metadata().and_then(|metadata| metadata.modified()) else { continue };
        if newest.is_none_or(|current| mtime > current) {
            newest = Some(mtime);
        }
    }
    newest
}

/// Marker written into the assembled bundle after a local rebuild that refreshed
/// the backend jars from the checked-out sources.
///
/// It exists because a module jar's mtime cannot answer "was this module rebuilt
/// from the current sources?" on its own: this project builds reproducibly
/// (`project.build.outputTimestamp`), so a repackage whose compiled content is
/// byte-identical leaves the file's timestamp untouched, and a "sources look
/// newer" reading would never clear no matter how often the user rebuilds.  The
/// stamp records the one fact the mtimes cannot: *at this time every module was
/// repackaged from this tree*.
const BUNDLE_BUILD_STAMP_FILE: &str = ".browser4-bundle-build-stamp";

/// Path of the build stamp inside the assembled bundle's `lib/`.
fn bundle_build_stamp_path(lib_dir: &Path) -> PathBuf {
    lib_dir.join(BUNDLE_BUILD_STAMP_FILE)
}

/// When the bundle was last rebuilt from the checked-out sources, if it ever was.
fn read_bundle_build_stamp(lib_dir: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(bundle_build_stamp_path(lib_dir))
        .and_then(|metadata| metadata.modified())
        .ok()
}

/// Record that the backend jars in `lib_dir` were just refreshed from this tree.
///
/// Best effort: a read-only bundle directory must not fail a build that
/// otherwise succeeded — the staleness check then simply keeps using the jar
/// mtimes.
///
/// The stamp also records the git HEAD (and whether the tree was dirty) the bundle
/// was assembled from. Two worktrees of the same version share the Maven local
/// repository, so a bundle can end up holding a *sibling's* jars while every mtime
/// looks current (observed 2026-10-28); the build-time jar-provenance guard rejects
/// that, and the recorded commit lets the launcher reject a bundle from a different
/// branch/commit even when the mtimes are fine.
fn write_bundle_build_stamp(root: &Path, lib_dir: &Path) {
    let path = bundle_build_stamp_path(lib_dir);
    let commit = current_git_head(root).unwrap_or_else(|| "unknown".to_string());
    let dirty = git_tree_is_dirty(root).unwrap_or(false);
    let content = format!(
        "rebuilt from the checked-out sources\ncommit={commit}\ndirty={dirty}\n"
    );
    if let Err(error) = std::fs::write(&path, content.as_bytes()) {
        eprintln!(
            "Could not write the bundle build stamp at {} ({error}); \
             dev mode will keep re-checking the bundle against the source timestamps.",
            path.display()
        );
    }
}

/// The git HEAD recorded in the bundle build stamp, when present.
fn read_bundle_build_stamp_commit(lib_dir: &Path) -> Option<String> {
    let content = std::fs::read_to_string(bundle_build_stamp_path(lib_dir)).ok()?;
    content
        .lines()
        .find_map(|line| line.strip_prefix("commit=").map(|value| value.trim().to_string()))
        .filter(|value| !value.is_empty() && value != "unknown")
}

/// The checkout's current git HEAD, when it can be read.
fn current_git_head(root: &Path) -> Option<String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--verify", "HEAD"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let sha = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if sha.is_empty() { None } else { Some(sha) }
}

/// Whether the checkout has uncommitted changes (best effort).
fn git_tree_is_dirty(root: &Path) -> Option<bool> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["status", "--porcelain"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(!output.stdout.iter().all(|byte| byte.is_ascii_whitespace()))
}

/// Whether a bundle stamped with `stamped` was built from a different commit than
/// `current`. Unknown values never make a bundle stale on their own.
fn bundle_commit_mismatch(stamped: Option<&str>, current: Option<&str>) -> bool {
    match (stamped, current) {
        (Some(stamped), Some(current)) => !stamped.is_empty() && !current.is_empty() && stamped != current,
        _ => false,
    }
}

/// Whether any source file that ships in the runtime bundle is newer than the jar
/// built from it.
///
/// Each module is compared against **its own** jar, taking the newer of that jar
/// and the bundle build stamp (see [BUNDLE_BUILD_STAMP_FILE]).  A single global
/// baseline cannot work: Maven rewrites only the jar whose contents changed, so
/// after an incremental build one module's jar is minutes old while another's is
/// days old, and comparing every source against one of them would report a
/// permanent, unfixable staleness.
///
/// Only `src/main` is walked: test sources are not compiled into the bundle, so
/// treating a test edit as "the backend is stale" would refuse startup for a
/// change that cannot affect the served backend — and clearing that refusal costs
/// a full Maven + jlink rebuild.
///
/// The bundle module's `pom.xml` is a build input too (a dependency or plugin
/// change alters the assembled bundle without touching a `.kt` file), so it is
/// compared against the newest project jar in the bundle.
fn local_sources_newer_than(root: &Path, lib_dir: &Path, newest_jar_mtime: std::time::SystemTime) -> bool {
    // A bundle assembled from a different commit is stale even when every mtime looks
    // fine — switching branches without rebuilding used to keep serving the old code.
    // The build-time jar-provenance guard covers the other direction (a sibling
    // worktree's jars winning the shared Maven repository).
    if bundle_commit_mismatch(
        read_bundle_build_stamp_commit(lib_dir).as_deref(),
        current_git_head(root).as_deref(),
    ) {
        return true;
    }

    let stamp = read_bundle_build_stamp(lib_dir);
    let floor = |mtime: std::time::SystemTime| match stamp {
        Some(stamp) if stamp > mtime => stamp,
        _ => mtime,
    };

    for (module, source_root) in bundled_module_source_roots(root, lib_dir) {
        // A module whose jar is missing from the bundle is either new or was
        // never assembled — either way the bundle cannot be trusted to contain it.
        let Some(jar_mtime) = module_jar_mtime(lib_dir, &module) else {
            if source_root.is_dir() {
                return true;
            }
            continue;
        };
        if newest_source_after(&source_root, floor(jar_mtime)).is_some() {
            return true;
        }
    }

    let bundle_pom = root
        .join("browser4-apps")
        .join("browser4-bundle")
        .join("pom.xml");
    if let Ok(mtime) = bundle_pom.metadata().and_then(|metadata| metadata.modified()) {
        if mtime > floor(newest_jar_mtime) {
            return true;
        }
    }

    false
}

/// The newest `.kt`/`.java` file under `path` that is newer than `baseline`,
/// if any.  `path` may itself be a file.
fn newest_source_after(path: &Path, baseline: std::time::SystemTime) -> Option<PathBuf> {
    if path.is_file() {
        let is_source = matches!(
            path.extension().and_then(|extension| extension.to_str()),
            Some("kt" | "java")
        );
        if !is_source {
            return None;
        }
        return path
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .filter(|mtime| *mtime > baseline)
            .map(|_| path.to_path_buf());
    }

    let entries = std::fs::read_dir(path).ok()?;
    for entry in entries.flatten() {
        if let Some(found) = newest_source_after(&entry.path(), baseline) {
            return Some(found);
        }
    }
    None
}

/// Detect whether an existing local runtime bundle at `lib_dir` was built from
/// sources that differ from the current checkout at `root`.
fn detect_local_bundle_staleness(root: &Path, lib_dir: &Path) -> Option<LocalBundleStaleness> {
    let checked_out = checked_out_project_version(root)?;
    let (bundled, newest_jar_mtime) = bundled_project_version(lib_dir)?;

    if bundled != checked_out {
        return Some(LocalBundleStaleness::VersionMismatch {
            checked_out,
            bundled,
        });
    }
    if local_sources_newer_than(root, lib_dir, newest_jar_mtime) {
        return Some(LocalBundleStaleness::SourcesNewerThanBundle);
    }
    None
}

/// What dev mode should do with an existing local runtime bundle.
#[derive(Debug, PartialEq, Eq)]
enum LocalBundleAction {
    /// Serve the bundle on disk.  `staleness` carries the deviation the user
    /// accepted through `BROWSER4_CLI_ALLOW_STALE_BUNDLE` (warned about loudly,
    /// never silently).
    ServeExisting { staleness: Option<LocalBundleStaleness> },
    /// Rebuild from source before serving.  Used for the mtime-based deviation,
    /// which cannot be told apart from a tree whose files were merely touched
    /// (a `git checkout`, an editor re-save): the rebuild is then a no-op
    /// repackage, while a genuine source change is picked up instead of being
    /// silently served.
    RebuildAndServe { staleness: LocalBundleStaleness },
    /// Refuse to start: the bundle names a different project version, so it is
    /// unambiguously not the checked-out code and cannot be repaired by looking
    /// at timestamps.
    RefuseStale(LocalBundleStaleness),
}

/// Map the detected staleness plus the opt-out state onto an action.
///
/// Pure on purpose: the policy — dev mode runs the checked-out code, and
/// serving an outdated backend requires an explicit opt-out — is the part worth
/// testing, and testing it must not need a Maven build or a real bundle.
fn decide_local_bundle_action(
    staleness: Option<LocalBundleStaleness>,
    allow_stale: bool,
) -> LocalBundleAction {
    match staleness {
        // The explicit opt-out wins over every deviation; the caller warns.
        staleness if allow_stale => LocalBundleAction::ServeExisting { staleness },
        Some(staleness @ LocalBundleStaleness::VersionMismatch { .. }) => {
            LocalBundleAction::RefuseStale(staleness)
        }
        // A newer source file only *suggests* the jar is behind it: the jar
        // plugin skips a repackage whose result would be byte-identical, so a
        // tree that was checked out or re-saved without a content change also
        // trips this.  Rebuilding resolves both readings — and a rebuild that
        // changes nothing is cheap compared with testing the wrong backend.
        Some(staleness @ LocalBundleStaleness::SourcesNewerThanBundle) => {
            LocalBundleAction::RebuildAndServe { staleness }
        }
        None => LocalBundleAction::ServeExisting { staleness: None },
    }
}

/// The reason phrase shared by the staleness warning and the startup refusal.
fn describe_staleness(staleness: &LocalBundleStaleness) -> String {
    match staleness {
        LocalBundleStaleness::VersionMismatch {
            checked_out,
            bundled,
        } => format!(
            "the existing local Browser4 runtime bundle was built from \
             {bundled} sources, but the checked-out sources are {checked_out}"
        ),
        LocalBundleStaleness::SourcesNewerThanBundle => {
            "the checked-out sources are newer than the existing local \
             Browser4 runtime bundle"
                .to_string()
        }
    }
}

/// Machine-readable staleness labels, used by the `status` / `doctor` report.
///
/// The JSON report exposes these labels and tests key on them, so the spelling
/// is part of the contract.
const VERSION_MISMATCH_KIND: &str = "version_mismatch";
const SOURCES_NEWER_THAN_BUNDLE_KIND: &str = "sources_newer_than_bundle";

/// Label for a staleness kind, as exposed by `status` / `doctor`.
fn staleness_kind(staleness: &LocalBundleStaleness) -> &'static str {
    match staleness {
        LocalBundleStaleness::VersionMismatch { .. } => VERSION_MISMATCH_KIND,
        LocalBundleStaleness::SourcesNewerThanBundle => SOURCES_NEWER_THAN_BUNDLE_KIND,
    }
}

/// What dev mode actually does about a bundle that does not match the checkout,
/// per staleness kind.
///
/// Only a version mismatch is refused; newer sources are rebuilt and served
/// (see [`decide_local_bundle_action`]).  Rendering the refusal wording for
/// both kinds told users to rebuild by hand when the next browser command
/// would have done it anyway — see
/// `coworker/tasks/issues/draft/20261016-180650-bulk-scale-routing.issues.md` (issue 2).
fn mismatch_action(kind: &str) -> &'static str {
    if kind == SOURCES_NEWER_THAN_BUNDLE_KIND {
        "the next browser command rebuilds and starts it automatically"
    } else {
        "dev mode refuses to start"
    }
}

/// Render a bundle build time in local time, e.g. `2026-08-25 09:12:03 +08:00`.
fn format_bundle_build_time(time: std::time::SystemTime) -> String {
    let local: chrono::DateTime<chrono::Local> = time.into();
    local.format("%Y-%m-%d %H:%M:%S %:z").to_string()
}

/// Name the rebuild command for the platform we are running on:
/// powershell.exe on Windows (also runnable from cmd/Git Bash), pwsh elsewhere.
fn runtime_bundle_rebuild_command(root: &Path) -> String {
    if cfg!(windows) {
        format!(
            "powershell -ExecutionPolicy Bypass -File {}\\browser4-apps\\browser4-bundle\\build-runtime-bundle.ps1",
            root.display()
        )
    } else {
        format!(
            "pwsh -File {}/browser4-apps/browser4-bundle/build-runtime-bundle.ps1",
            root.display()
        )
    }
}

/// Provenance of the locally assembled dev-mode runtime bundle.
///
/// Dev mode never serves a bundle that does not match the checkout silently: a
/// version mismatch is a hard refusal, newer sources are rebuilt before the
/// server starts.  `status` / `doctor` report the same facts so a test run can
/// be audited after the fact: which backend version actually served it, when
/// that backend was built, and whether the staleness check was opted out of.
pub struct LocalBundleProvenance {
    /// Assembled runtime directory (`.../_work/<platform>/<platform>`).
    pub work_dir: PathBuf,
    /// Where the backend jars live (`work_dir/lib`).
    pub lib_dir: PathBuf,
    /// Project version embedded in the bundled backend jar names.
    pub bundled_version: Option<String>,
    /// Project version declared by the checked-out root `pom.xml`.
    pub checked_out_version: Option<String>,
    /// When the newest bundled backend jar was written, i.e. when the bundle
    /// was assembled (local time).
    pub built_at: Option<String>,
    /// Why the bundle does not match the checkout, or `None` when it does.
    pub staleness: Option<&'static str>,
    /// True when `BROWSER4_CLI_ALLOW_STALE_BUNDLE` is set for this run.
    pub allow_stale: bool,
}

impl LocalBundleProvenance {
    /// Human-readable `(label, value)` rows for the `status` / `doctor` report.
    pub fn report_rows(&self) -> Vec<(&'static str, String)> {
        let matches = match self.staleness {
            None => "yes".to_string(),
            Some(kind) if self.allow_stale => {
                format!("no ({kind}) — allowed by {ALLOW_STALE_BUNDLE_ENV}=1")
            }
            Some(kind) => format!("no ({kind}) — {}", mismatch_action(kind)),
        };
        vec![
            ("Bundle", self.work_dir.display().to_string()),
            (
                "Bundled backend version",
                self.bundled_version
                    .clone()
                    .unwrap_or_else(|| "(unknown)".to_string()),
            ),
            (
                "Bundle built at",
                self.built_at
                    .clone()
                    .unwrap_or_else(|| "(unknown)".to_string()),
            ),
            (
                "Checked-out version",
                self.checked_out_version
                    .clone()
                    .unwrap_or_else(|| "(unknown)".to_string()),
            ),
            ("Matches checkout", matches),
        ]
    }

    /// Structured form of the same facts, for `--json` output modes.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "path": self.work_dir.display().to_string(),
            "lib_dir": self.lib_dir.display().to_string(),
            "bundled_version": self.bundled_version.clone(),
            "checked_out_version": self.checked_out_version.clone(),
            "built_at": self.built_at.clone(),
            "staleness": self.staleness,
            "allow_stale": self.allow_stale,
        })
    }
}

/// Describe the local runtime bundle dev-mode auto-start would serve.
///
/// Returns `None` when there is nothing to describe: not a repository checkout,
/// an unsupported platform, or no bundle assembled yet.
pub fn local_bundle_provenance() -> Option<LocalBundleProvenance> {
    let root = find_browser4_root()?;
    let paths = local_bundle_paths(&root).ok()?;
    let staleness = detect_local_bundle_staleness(&root, &paths.lib_dir());
    Some(local_bundle_provenance_at(&root, &paths, staleness.as_ref()))
}

/// Core of `local_bundle_provenance` with the layout and staleness injected, so
/// the report can be built from values the caller already computed.
fn local_bundle_provenance_at(
    root: &Path,
    paths: &LocalBundlePaths,
    staleness: Option<&LocalBundleStaleness>,
) -> LocalBundleProvenance {
    let lib_dir = paths.lib_dir();
    let (bundled_version, built_at) = match bundled_project_version(&lib_dir) {
        Some((version, mtime)) => (Some(version), Some(format_bundle_build_time(mtime))),
        None => (None, None),
    };
    LocalBundleProvenance {
        work_dir: paths.work_dir.clone(),
        lib_dir,
        bundled_version,
        checked_out_version: checked_out_project_version(root),
        built_at,
        staleness: staleness.map(staleness_kind),
        allow_stale: should_allow_stale_bundle(),
    }
}

/// Print a loud, actionable warning when dev mode serves a bundle the user
/// explicitly allowed to be stale.
///
/// Only `BROWSER4_CLI_ALLOW_STALE_BUNDLE` gets here — by default a stale bundle
/// is a startup refusal (`stale_bundle_refusal_message`), never a warning.
fn warn_bundle_staleness(
    root: &Path,
    provenance: &LocalBundleProvenance,
    staleness: &LocalBundleStaleness,
) {
    eprintln!(
        "\n\u{26A0}  {reason}.\n\
         \u{26A0}  Bundled backend version: {bundled} (jars built {built_at}); checked-out version: {checked_out}.\n\
         \u{26A0}  Serving the OLD backend build — behaviour may not match the checked-out code.\n\
         \u{26A0}  Allowed by {ALLOW_STALE_BUNDLE_ENV}=1; unset it and re-run to make dev mode use the checked-out sources instead.\n\
         \u{26A0}  To rebuild from source, run:\n\
         \u{26A0}    {rebuild_command}\n\
         \u{26A0}  (or set {FORCE_REBUILD_BUNDLE_ENV}=1 to rebuild on the next start)",
        reason = describe_staleness(staleness),
        bundled = provenance.bundled_version.as_deref().unwrap_or("(unknown)"),
        built_at = provenance.built_at.as_deref().unwrap_or("(unknown)"),
        checked_out = provenance
            .checked_out_version
            .as_deref()
            .unwrap_or("(unknown)"),
        rebuild_command = runtime_bundle_rebuild_command(root),
    );
}

/// Build the fail-fast message for a bundle that does not match the checkout.
///
/// It has to carry everything needed to act without reading the source: what
/// was detected, the bundle's versions and build time, the exact rebuild
/// command, and the single documented opt-out.  It also states plainly that
/// nothing was started, because "did it start the stale backend anyway?" is
/// exactly the ambiguity this failure mode exists to remove.
fn stale_bundle_refusal_message(
    root: &Path,
    provenance: &LocalBundleProvenance,
    staleness: &LocalBundleStaleness,
) -> String {
    format!(
        "\n\u{2716}  Refusing to start the Browser4 server: {reason}.\n\
         \u{2716}  Nothing was started — dev mode does not serve a backend that predates the checked-out sources.\n\
         \u{2716}  Bundle: {bundle}\n\
         \u{2716}  Bundled backend version: {bundled} (jars built {built_at}); checked-out version: {checked_out}.\n\
         \u{2716}  Rebuild it from source, then re-run this command:\n\
         \u{2716}    {rebuild_command}\n\
         \u{2716}  (or set {FORCE_REBUILD_BUNDLE_ENV}=1 to rebuild on the next start)\n\
         \u{2716}  To start against the stale bundle anyway — its OLD behaviour only — set:\n\
         \u{2716}    {ALLOW_STALE_BUNDLE_ENV}=1",
        reason = describe_staleness(staleness),
        bundle = provenance.work_dir.display(),
        bundled = provenance.bundled_version.as_deref().unwrap_or("(unknown)"),
        built_at = provenance.built_at.as_deref().unwrap_or("(unknown)"),
        checked_out = provenance
            .checked_out_version
            .as_deref()
            .unwrap_or("(unknown)"),
        rebuild_command = runtime_bundle_rebuild_command(root),
    )
}

/// Check whether the Maven-built fat JAR is present and has valid content.
fn maven_jar_exists(bundle_module_dir: &Path) -> bool {
    let jar = bundle_module_dir.join("target").join("Browser4Bundle.jar");
    // The bundle JAR is a Spring Boot thin launcher (~8 KB); anything
    // above 4 KB is a credible build artifact.  Stale / corrupt files
    // are typically zero-length or a few hundred bytes.
    jar.is_file() && jar.metadata().map(|m| m.len() > 4_096).unwrap_or(false)
}

/// Last [max_lines] lines of [bytes], trimmed, for a bounded Maven failure report.
fn output_tail(bytes: &[u8], max_lines: usize) -> String {
    let text = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n").trim().to_string()
}

/// A Maven step failure that names the step and shows the real diagnostic.
fn maven_failure_message(step: &str, output: &std::process::Output) -> String {
    let code = output
        .status
        .code()
        .map_or_else(|| "signal".to_string(), |c| c.to_string());
    let mut message = format!("Maven {step} for browser4-bundle exited with {code}");
    let stdout = output_tail(&output.stdout, 20);
    let stderr = output_tail(&output.stderr, 20);
    if !stderr.is_empty() {
        message.push_str("\n--- stderr (tail) ---\n");
        message.push_str(&stderr);
    }
    if !stdout.is_empty() {
        message.push_str("\n--- stdout (tail) ---\n");
        message.push_str(&stdout);
    }
    if stdout.is_empty() && stderr.is_empty() {
        message.push_str(" (no output)");
    }
    message
}

/// Why dev-mode resolution of the local runtime bundle failed.
enum LocalBundleFailure {
    /// The on-disk bundle does not match the checkout and the user did not opt
    /// out.  Carries the ready-to-print refusal (see
    /// `stale_bundle_refusal_message`); nothing was started.
    StaleBundle(String),
    /// A rebuild could not be run or failed.
    Build(String),
}

/// Plugin modules the runtime bundle never ships, so the bundle build neither
/// compiles nor shades them.
///
/// Keep in sync with `$optionalPlugins` in `build-runtime-bundle.ps1`, which
/// reports them as "install on demand".  They are the expensive tail of the
/// reactor: `browser4-document` shades POI/Tika (39.6 MB) and `browser4-pptx`
/// shades POI (15.9 MB) on every build, while `browser4-captcha` needs an
/// external service and the remaining two are a demo and a profile importer
/// with a dependency the bundle does not carry.
const UNBUNDLED_PLUGIN_MODULES: [&str; 5] = [
    "browser4-plugins/browser4-captcha",
    "browser4-plugins/browser4-document",
    "browser4-plugins/browser4-pptx",
    "browser4-plugins/browser4-profile-import",
    "browser4-plugins/browser4-summary-demo",
];

/// The `-pl` value that drops [`UNBUNDLED_PLUGIN_MODULES`] from the reactor.
fn unbundled_plugin_exclusions() -> String {
    UNBUNDLED_PLUGIN_MODULES
        .iter()
        .map(|module| format!("!{module}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// Whether the checkout needs a full `mvn clean` before installing the bundle.
///
/// A plain `install` keeps an orphaned `.class` file in `target/classes` when a
/// source is deleted or moved, and that stale class is packaged and can shadow
/// a plugin bean at startup (a stale `SwarmToolMountConfiguration` once made
/// every swarm call answer 503).  Any other tree — including ordinary
/// uncommitted edits — is safe to build incrementally, and that is what makes
/// the difference between ~90 s (clean, full recompile) and ~25 s.
///
/// Conservative by construction: no git, not a repository, or a failed status
/// all ask for the clean.
fn bundle_build_needs_clean(root: &Path) -> bool {
    let output = match std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["status", "--porcelain"])
        .output()
    {
        Ok(output) if output.status.success() => output,
        _ => return true,
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .any(status_line_removes_code)
}

/// True when a `git status --porcelain` entry deletes or renames a file.
///
/// The first two columns are the index and work-tree status; `D` (either
/// column) and `R` (index only) are the entries that leave an orphaned class
/// file behind.  `C` (copy) and `A` (add) keep the original file and are safe.
fn status_line_removes_code(line: &str) -> bool {
    let mut columns = line.chars();
    let index = columns.next();
    let work_tree = columns.next();
    matches!(index, Some('D' | 'R')) || matches!(work_tree, Some('D'))
}

/// Attempt to auto-build the local runtime bundle from source when running in a
/// Browser4 repository checkout.  Returns `Ok(None)` when auto-build is not
/// applicable (no bundle module, build script missing, or build failed) so the
/// caller can fall back to the download path.
///
/// # Local runtime bundle lifecycle (dev mode)
///
/// - **Where the bundle lives:** `browser4-apps/browser4-bundle/target/runtime-bundle/`.
///   The assembled runtime sits under `_work/<platform>/<platform>/` — `runtime/` is
///   the jlink JRE image, `lib/` holds the backend jars.  The distributable
///   archive (`browser4-bundle-runtime-<platform>.zip` / `.tar.gz`) next to
///   `_work/` is only produced for release/CI: dev mode passes `-SkipArchive`
///   because it serves the directory, not the archive.
/// - **When it is rebuilt:** dev-mode auto-start from a checkout reuses an existing
///   bundle WITHOUT rebuilding (fast path below) when it matches the checked-out
///   sources.  A bundle that is missing or broken, `BROWSER4_CLI_FORCE_REBUILD_BUNDLE`
///   being set, or sources that look newer than the bundle jars all trigger a rebuild
///   (Maven `install` + the platform build script); the Maven step only runs `clean`
///   when the tree deleted or moved a source file (see [`bundle_build_needs_clean`]).
/// - **When it is refused:** when the on-disk bundle names a **different project
///   version** the launcher fails fast instead of serving it — dev mode exists to run
///   the checked-out code, and a silently stale backend invalidates everything tested
///   against it.  The refusal names the detected reason, the bundle's versions and
///   build time, the rebuild command and the single opt-out
///   (`BROWSER4_CLI_ALLOW_STALE_BUNDLE=1`), and states that nothing was started.
///   A "sources are newer" deviation is *not* refused but rebuilt (see
///   [`decide_local_bundle_action`]): jar mtimes cannot distinguish a real source
///   change from a touched-but-unchanged tree, and refusing on that signal would block
///   startup on a false positive.
/// - **How to force a rebuild:** set `BROWSER4_CLI_FORCE_REBUILD_BUNDLE=1` and re-run
///   the command, or run `build-runtime-bundle.ps1` manually (optionally after
///   deleting `browser4-apps/browser4-bundle/target/runtime-bundle/_work`).
///
/// Each build step is independently skippable when its output already exists:
/// 1. Maven `package` is skipped when `target/Browser4Bundle.jar` is valid.
/// 2. The platform build script is skipped when the runtime bundle already
///    contains `lib/*.jar` and `runtime/bin/java`.
async fn try_build_local_runtime_bundle(
    root: &Path,
) -> Result<Option<InstalledBrowser4Runtime>, LocalBundleFailure> {
    let paths = local_bundle_paths(root).map_err(LocalBundleFailure::Build)?;
    if !paths.module_dir.is_dir() {
        return Ok(None);
    }

    let platform = detect_current_runtime_bundle_platform().map_err(LocalBundleFailure::Build)?;
    let lib_dir = paths.lib_dir();
    let java_path = paths.java_path();

    // Fast path: runtime bundle already assembled — nothing to do
    // (unless --force-rebuild-bundle is active).  Reusing the bundle is the
    // whole point of the fast path (no Maven, no jlink), so it stays a pure
    // filesystem check: it is only taken when the bundle matches the checkout,
    // or when the user explicitly accepted a stale one.  A stale bundle is
    // otherwise a hard failure — a silently stale backend costs hours of
    // misdiagnosis, and dev mode promises the checked-out code.
    // `RebuildAndServe` below has to run Maven even though a bundle JAR exists,
    // otherwise "the sources look newer" would be answered with an assembly-only
    // rebuild that repackages nothing and reports success.
    let mut rebuild_maven = should_force_rebuild_bundle();
    if !should_force_rebuild_bundle() {
        if let Some(runtime) = existing_runtime_bundle(&lib_dir, &java_path, &paths.work_dir) {
            let staleness = detect_local_bundle_staleness(root, &lib_dir);
            let mut reuse_existing = true;
            match decide_local_bundle_action(staleness, should_allow_stale_bundle()) {
                LocalBundleAction::RefuseStale(staleness) => {
                    let provenance = local_bundle_provenance_at(root, &paths, Some(&staleness));
                    return Err(LocalBundleFailure::StaleBundle(
                        stale_bundle_refusal_message(root, &provenance, &staleness),
                    ));
                }
                LocalBundleAction::RebuildAndServe { staleness } => {
                    // Fall through to the rebuild below instead of serving the
                    // existing bundle.
                    let provenance = local_bundle_provenance_at(root, &paths, Some(&staleness));
                    eprintln!(
                        "\n\u{26A0}  {}.\n\
                         \u{26A0}  Rebuilding from source before starting, so dev mode cannot serve a \
                         backend older than the checked-out code.\n\
                         \u{26A0}  Bundled backend version: {} (jars built {}); checked-out version: {}.",
                        describe_staleness(&staleness),
                        provenance.bundled_version.as_deref().unwrap_or("(unknown)"),
                        provenance.built_at.as_deref().unwrap_or("(unknown)"),
                        provenance
                            .checked_out_version
                            .as_deref()
                            .unwrap_or("(unknown)")
                    );
                    reuse_existing = false;
                    rebuild_maven = true;
                }
                LocalBundleAction::ServeExisting {
                    staleness: Some(staleness),
                } => {
                    let provenance = local_bundle_provenance_at(root, &paths, Some(&staleness));
                    warn_bundle_staleness(root, &provenance, &staleness);
                }
                LocalBundleAction::ServeExisting { staleness: None } => {}
            }
            if reuse_existing {
                eprintln!(
                    "Using existing local Browser4 runtime bundle at {}.",
                    paths.work_dir.display()
                );
                return Ok(Some(runtime));
            }
        }
    }

    let build_script = paths.module_dir.join(platform.build_script_name());
    if !build_script.is_file() {
        eprintln!(
            "Build script not found at {}; skipping local bundle build.",
            build_script.display()
        );
        return Ok(None);
    }

    // Step 1 – ensure the fat JAR exists.  Skip Maven when the JAR from a
    // previous build is still present; this saves 10–30 s on every invocation
    // when only the runtime assembly step needs to be re-run.  When
    // --force-rebuild-bundle is active, always rebuild regardless.
    // Whether the Maven step ran to completion in this call, i.e. whether the
    // installed jars were refreshed from this tree (see the build stamp below).
    let mut maven_ran = false;
    if !rebuild_maven && maven_jar_exists(&paths.module_dir) {
        eprintln!(
            "Using existing Browser4 bundle JAR at {}; skipping Maven package.",
            paths
                .module_dir
                .join("target")
                .join("Browser4Bundle.jar")
                .display()
        );
    } else {
        if should_force_rebuild_bundle() {
            eprintln!(
                "[daemon] --force-rebuild-bundle is active; \
                 forcing Maven rebuild of Browser4Bundle.jar ..."
            );
        } else {
            eprintln!(
                "Building local Browser4 runtime bundle from {} ...",
                paths.module_dir.display()
            );
        }
        let mvn_program = resolve_maven_program(root);
        // The root pom's Maven enforcer requires JDK 25+, but the ambient
        // `java` on PATH is often an older JRE (e.g. 17).  Resolve a suitable
        // JDK explicitly instead of inheriting it, or the rebuild dies with an
        // enforcer error that reads like a broken checkout.
        let build_jdk = match crate::java::find_build_jdk() {
            Ok(home) => home,
            Err(message) => return Err(LocalBundleFailure::Build(message)),
        };
        eprintln!(
            "Building the Browser4 runtime bundle with JDK {}.",
            build_jdk.display()
        );
        let mvn_result = tokio::task::spawn_blocking({
            let mvn_program = mvn_program.clone();
            let build_jdk = build_jdk.clone();
            let root = root.to_path_buf();
            move || -> Result<(), String> {
                let run = |args: &[&str]| -> std::io::Result<std::process::Output> {
                    let mut command = std::process::Command::new(&mvn_program);
                    command
                        .args(args)
                        .current_dir(&root)
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::piped())
                        .stderr(std::process::Stdio::piped());
                    crate::java::set_java_home(&mut command, &build_jdk);
                    command.output()
                };

                // A full clean is only needed when the tree deleted or moved a
                // source file: `install` alone keeps orphaned .class files in
                // target/classes, and a stale class can win a bean race at
                // startup — that is how a stale SwarmToolMountConfiguration made
                // every swarm call answer "503 Swarm not installed".  Any other
                // tree is safe to build incrementally, which is what turns a
                // ~90 s clean reactor rebuild into ~25 s.
                if bundle_build_needs_clean(&root) {
                    // The clean deliberately runs without the bundle profiles so
                    // the bundle's own work directory (its jlink image) survives.
                    let clean = run(&["clean", "-q", "-DskipTests"])
                        .map_err(|e| format!("Failed to run Maven clean for browser4-bundle: {e}"))?;
                    if !clean.status.success() {
                        return Err(maven_failure_message("clean", &clean));
                    }
                } else {
                    eprintln!(
                        "[daemon] no source deletions or renames detected; skipping `mvn clean` \
                         and building incrementally."
                    );
                }

                let install_args: Vec<String> = vec![
                    "install".into(),
                    // `asset-bundle` adds only the bundle module.  The reactor
                    // does not need `browser4-standalone`, whose 107 MB Spring
                    // Boot repackage the bundle never uses.
                    "-Passet-bundle".into(),
                    "-DskipTests".into(),
                    // The jar plugin skips repackaging when it thinks nothing
                    // changed, and it compares the jar against the classes
                    // *directory* mtime — which does not move when only the
                    // contents of existing class files change.  Force it, or a
                    // rebuild can leave a module jar older than the sources it
                    // was compiled from, and the staleness refusal below would
                    // never clear no matter how often the user rebuilds.
                    "-Dmaven.jar.forceCreation=true".into(),
                    // Kotlin Maven compilation is not incremental by default, so
                    // without this every module recompiles all of its sources.
                    "-Dkotlin.compiler.incremental=true".into(),
                    // Build independent modules in parallel: the reactor is wide
                    // (30+ modules) and a serial build spends most of its time
                    // on per-module plugin overhead.
                    "-T".into(),
                    "1C".into(),
                    // Skip the plugins this bundle never ships, so their Kotlin
                    // compilation and (for document/pptx) the 55 MB of POI/Tika
                    // shading do not run on every build.
                    "-pl".into(),
                    unbundled_plugin_exclusions(),
                    "-q".into(),
                    // `-e` keeps the real stack trace in the failure tail; with
                    // `-q` alone an internal Kotlin/GraalVM error arrives as a
                    // bare "[ERROR] BUILD FAILURE" with no cause.
                    "-e".into(),
                ];
                let install_arg_refs: Vec<&str> =
                    install_args.iter().map(String::as_str).collect();
                let install = run(&install_arg_refs)
                .map_err(|e| format!("Failed to run Maven install for browser4-bundle: {e}"))?;
                let install = if install.status.success() {
                    install
                } else {
                    // GraalVM (JDK 25) defaults `UseJVMCICompiler=true`, which
                    // breaks the Kotlin compile/kapt daemon's RMI handshake
                    // ("Failed connecting to the daemon in 4 retries") even
                    // though the sources are fine — the same tree compiles
                    // seconds later.  `build-runtime-bundle.ps1` disables the
                    // daemon when the build JDK is GraalVM; mirror that here and
                    // retry the failed install once in-process, so `-Rebuild`
                    // recovers instead of aborting on the flake.
                    let graalvm = crate::java::is_graalvm(
                        &build_jdk.join("bin").join(crate::java::executable_name()),
                    );
                    eprintln!(
                        "Maven install failed{}; retrying once with the Kotlin compiler daemon \
                         disabled (-Dkotlin.compiler.daemon=false).",
                        if graalvm {
                            " on GraalVM (UseJVMCICompiler breaks the Kotlin daemon handshake)"
                        } else {
                            ""
                        }
                    );
                    let mut retry_args = install_args.clone();
                    retry_args.push("-Dkotlin.compiler.daemon=false".into());
                    let retry_arg_refs: Vec<&str> =
                        retry_args.iter().map(String::as_str).collect();
                    run(&retry_arg_refs).map_err(|e| {
                        format!("Failed to run Maven install retry for browser4-bundle: {e}")
                    })?
                };
                if !install.status.success() {
                    return Err(maven_failure_message("package", &install));
                }

                Ok(())
            }
        })
        .await
        .map_err(|e| LocalBundleFailure::Build(format!("Maven package task panicked: {e}")))?;

        match mvn_result {
            Ok(()) => {
                maven_ran = true;
            }
            Err(message) => {
                // No download fallback exists in dev mode: the caller
                // (`find_or_install_runtime`) refuses to start a checkout
                // without a locally built bundle, because a downloaded runtime
                // would not match the checked-out code.  The old
                // "falling back to download" line contradicted the hard error
                // printed a moment later.
                eprintln!("{message}");
                eprintln!(
                    "Local runtime bundle build aborted. Fix the Maven error above and re-run, \
                     or set BROWSER4_CLI_FORCE_REMOTE_BUNDLE=1 to use the installed runtime \
                     instead of this checkout."
                );
                return Ok(None);
            }
        }
    }

    // Step 2 – run the platform build script (jlink + assembly).
    eprintln!(
        "Assembling Browser4 runtime bundle from {} ...",
        paths.module_dir.display()
    );
    let build_result = if cfg!(windows) {
        run_bundle_build_script("powershell.exe", &build_script, &paths.module_dir).await
    } else {
        // PowerShell Core may be installed as `pwsh` on Linux / macOS.
        run_bundle_build_script("pwsh", &build_script, &paths.module_dir).await
    };

    match build_result {
        Ok(()) => {}
        Err(error) => {
            eprintln!("Runtime bundle build script failed: {error}");
            eprintln!("Local runtime bundle build aborted (a source checkout has no download fallback).");
            return Ok(None);
        }
    }

    // Verify the expected output was produced.
    if let Some(runtime) = existing_runtime_bundle(&lib_dir, &java_path, &paths.work_dir) {
        // Record when the bundle was last assembled from these sources.  Needed
        // because a jar whose fresh content is byte-identical keeps its old mtime
        // (Maven's reproducible-build configuration pins the archive entries and
        // the plugin leaves such a file alone), so jar mtimes alone can never
        // clear a "sources look newer" reading.  Only stamped when Maven actually
        // ran, i.e. when the installed jars were refreshed from this tree.
        if maven_ran {
            write_bundle_build_stamp(&root, &lib_dir);
        }
        eprintln!(
            "Local Browser4 runtime bundle built successfully at {}.",
            paths.runtime_bundle_dir.display()
        );
        if let Some(warning) = local_bundle_plugin_warning(root, &paths.work_dir) {
            eprintln!("{warning}");
        }
        return Ok(Some(runtime));
    }

    eprintln!(
        "Runtime bundle build completed but expected layout under {} was not found \
         (a source checkout has no download fallback).",
        paths.work_dir.display()
    );
    Ok(None)
}

/// Resolve the Maven launcher (`mvnw` / `mvnw.cmd` / `mvn`) relative to the
/// Browser4 repository root.  Prefers the checked-in wrapper when available.
fn resolve_maven_program(root: &Path) -> PathBuf {
    let wrapper_name = if cfg!(windows) { "mvnw.cmd" } else { "mvnw" };
    let wrapper = root.join(wrapper_name);
    if wrapper.exists() {
        return wrapper;
    }
    if cfg!(windows) {
        PathBuf::from("mvn.cmd")
    } else {
        PathBuf::from("mvn")
    }
}

/// Plugins the bundle build ships by default (`$defaultBundledPlugins` in
/// `build-runtime-bundle.ps1`).  The optional ones (captcha, pptx,
/// profile-import, summary-demo) are deliberately absent and must not be
/// reported as missing.
const DEFAULT_BUNDLED_PLUGIN_MODULES: &[&str] = &[
    "browser4-swarm",
    "browser4-images",
    "browser4-markdown",
    "browser4-media",
    "browser4-seo",
];

/// Parse the bundle's `runtime-bundle.json`, or `None` when it is absent or
/// unreadable (an installed release bundle carries no build manifest).
fn read_bundle_manifest_json(work_dir: &Path) -> Option<serde_json::Value> {
    let manifest = work_dir.join(BROWSER4_BUNDLE_MANIFEST_FILE_NAME);
    let raw = fs::read_to_string(manifest).ok()?;
    serde_json::from_str(&raw).ok()
}

/// JAR file names the bundle ships: the manifest's `plugins` array when the
/// manifest has one, otherwise whatever sits in the bundle's `plugins/`
/// directory (pre-manifest bundles).
fn bundle_plugin_jar_names(
    manifest: Option<&serde_json::Value>,
    plugins_dir: &Path,
) -> Vec<String> {
    if let Some(names) = manifest
        .and_then(|m| m.get("plugins"))
        .and_then(|value| value.as_array())
    {
        let listed: Vec<String> = names
            .iter()
            .filter_map(|value| value.as_str())
            .map(String::from)
            .collect();
        if !listed.is_empty() {
            return listed;
        }
    }
    let mut scanned: Vec<String> = fs::read_dir(plugins_dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().to_string())
                .filter(|name| name.ends_with(".jar"))
                .collect()
        })
        .unwrap_or_default();
    scanned.sort();
    scanned
}

/// True when the JAR file name [jar] belongs to the plugin module [module].
fn jar_belongs_to_plugin_module(jar: &str, module: &str) -> bool {
    jar == format!("{module}.jar") || jar.starts_with(&format!("{module}-"))
}

/// Describe a freshly built local runtime bundle whose default plugin set is
/// incomplete or version-skewed, or `None` when the bundle matches the checkout.
///
/// The bundle build script resolves Maven's *real* local repository and selects
/// each plugin JAR by project version, but its own output is discarded on a
/// successful build ([`run_bundle_build_script`] prints stdout/stderr only when
/// the build fails).  Without this re-check a plugin-less bundle stayed silent
/// until the first swarm command answered `503 Swarm backend is not installed`,
/// and a bundle that shipped only swarm said nothing at all about images,
/// markdown, media and seo — whose tools simply did not exist.
///
/// The bundle manifest (`runtime-bundle.json`) is the source of truth:
/// `plugins` lists the JARs the bundle ships, `availablePlugins` the in-repo
/// plugins it does not (with the exact install command for each).  A
/// manifest-less bundle falls back to scanning `plugins/`.
fn local_bundle_plugin_warning(root: &Path, work_dir: &Path) -> Option<String> {
    let plugins_dir = work_dir.join(BROWSER4_PLUGINS_DIR_NAME);
    let manifest = read_bundle_manifest_json(work_dir);
    let bundled = bundle_plugin_jar_names(manifest.as_ref(), &plugins_dir);

    let checked_out = checked_out_project_version(root);
    let expected = checked_out.clone().unwrap_or_else(|| "(unknown)".to_string());

    let missing: Vec<&str> = DEFAULT_BUNDLED_PLUGIN_MODULES
        .iter()
        .copied()
        .filter(|module| !bundled.iter().any(|jar| jar_belongs_to_plugin_module(jar, module)))
        .collect();

    let swarm_versions: Vec<String> = bundled
        .iter()
        .filter_map(|jar| {
            jar.strip_prefix("browser4-swarm-")
                .and_then(|rest| rest.strip_suffix(".jar"))
                .map(String::from)
        })
        .collect();
    let swarm_matches_checkout = match checked_out.as_deref() {
        Some(version) => swarm_versions
            .iter()
            .any(|bundled| bundled.eq_ignore_ascii_case(version)),
        None => !swarm_versions.is_empty(),
    };

    if missing.is_empty() && swarm_matches_checkout {
        return None;
    }

    let rebuild = runtime_bundle_rebuild_command(root);
    let mut sections: Vec<String> = Vec::new();

    if !missing.is_empty() {
        let example = missing[0];
        sections.push(format!(
            "\n\u{26A0}  The runtime bundle does not ship every default plugin: {} missing from {}.\n\
             \x20  Their tools answer \"unknown tool\" until the plugin is installed and the backend restarted.\n\
             \x20  Build and install one for the checked-out version ({expected}):\n\
             \x20    mvn install -pl browser4-plugins/{example} -DskipTests\n\
             \x20    {rebuild}\n\
             \x20    browser4-cli plugin install \"browser4-plugins/{example}/target/{example}-{expected}.jar\"\n\
             \x20  Or install an already built JAR: browser4-cli plugin install \"<path-to-plugin.jar>\", \
             then browser4-cli stop.\n\
             \x20  The in-repo plugins this bundle never ships (captcha, pptx, …) are listed in the bundle's \
             runtime-bundle.json (availablePlugins), each with its install command.",
            missing.join(", "),
            plugins_dir.display()
        ));
    }

    if !swarm_matches_checkout && !missing.contains(&"browser4-swarm") {
        let reason = if swarm_versions.is_empty() {
            format!(
                "it ships no browser4-swarm plugin at all ({})",
                plugins_dir.display()
            )
        } else {
            format!(
                "it ships browser4-swarm-{}.jar, a different release train than the checkout's {}",
                swarm_versions.join(".jar, browser4-swarm-"),
                expected
            )
        };
        sections.push(format!(
            "\n\u{26A0}  The runtime bundle will not serve swarm requests: {reason}.\n\
             \x20  Every /api/swarm/** endpoint will answer 503 \"Swarm backend is not installed\".\n\
             \x20  Install the plugin for the checked-out version ({expected}) and rebuild the bundle:\n\
             \x20    mvn install -pl browser4-plugins/browser4-swarm -DskipTests\n\
             \x20    {rebuild}\n\
             \x20  The bundle build also records this in the bundle's runtime-bundle.json (pluginWarnings)."
        ));
    }

    Some(sections.join(""))
}

/// Run the bundle build script and wait for it to finish.
///
/// Uses `-Command` instead of `-File` so we can force UTF-8 output encoding
/// before the script runs.  Without this, PowerShell writes stderr in the
/// system's OEM code page (e.g. GBK on Chinese Windows) and Rust's
/// `String::from_utf8_lossy` produces garbled diagnostics.
///
/// Windows PowerShell 5.1 reads a BOM-less `.ps1` with the *ANSI* code page,
/// so `build-runtime-bundle.ps1` (and any script this function runs) must stay
/// ASCII-only, or be saved as UTF-8 *with* a BOM.  Non-ASCII text there is not
/// a cosmetic problem: a UTF-8 em dash decodes to `â€”`, whose `”` the 5.1
/// tokenizer accepts as a string delimiter, and the script stops parsing
/// ("Missing ')' in method call").  `pwsh` decodes UTF-8 correctly, which is
/// why pwsh-only runs never see it.
/// `browser4-apps/browser4-bundle/build-runtime-bundle.tests.ps1` guards the
/// encoding contract; see AGENTS.md "Common Issues".
async fn run_bundle_build_script(
    shell: &str,
    script: &Path,
    working_dir: &Path,
) -> Result<(), String> {
    let script_path = script.to_path_buf();
    let working_dir = working_dir.to_path_buf();
    let shell_owned = shell.to_string();
    let shell_for_error = shell_owned.clone();
    // Build a -Command line that forces UTF-8 encoding on the console output
    // stream, then dot-sources the build script.  We shell-escape the script
    // path so that paths with spaces or special characters work correctly.
    // The ErrorEncoding property only exists on PowerShell 7+ — on Windows
    // PowerShell 5.1 (powershell.exe) it raises a PropertyAssignmentException,
    // so the assignment is guarded with try/catch.
    let script_path_escaped = script_path.to_string_lossy().replace('\'', "''");
    // `-SkipArchive`: dev mode serves the assembled directory, not the
    // distributable .zip/.tar.gz, so compressing ~143 MB of it wastes ~13 s on
    // every rebuild.  Release and CI keep the archive.
    //
    // `-SkipCli`: the bundle's `bin/browser4-cli` is a distribution shim --
    // the launcher starts the backend through `runtime/bin/java`, and the CLI
    // running this build is the current one.  Copying it also drags in
    // `cargo build --release` whenever any CLI source is newer than the last
    // release binary (~90 s), which is exactly the common case while working
    // on the CLI.  Release and CI keep the default.
    let command = format!(
        "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
         try {{ [Console]::ErrorEncoding = [System.Text.Encoding]::UTF8 }} catch {{}}; \
         & '{}' -SkipMavenInstall -SkipArchive -SkipCli",
        script_path_escaped
    );

    let output = tokio::task::spawn_blocking(move || {
        std::process::Command::new(&shell_owned)
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                &command,
            ])
            .current_dir(&working_dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .output()
    })
    .await
    .map_err(|e| format!("build script task panicked: {e}"))?;

    match output {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let mut message = format!(
                "build script exited with {}",
                output
                    .status
                    .code()
                    .map_or_else(|| "signal".to_string(), |c| c.to_string()),
            );
            if !stdout.trim().is_empty() {
                message.push_str("\n--- stdout ---\n");
                message.push_str(stdout.trim());
            }
            if !stderr.trim().is_empty() {
                message.push_str("\n--- stderr ---\n");
                message.push_str(stderr.trim());
            }
            if stdout.trim().is_empty() && stderr.trim().is_empty() {
                message.push_str(" (no output)");
            }
            Err(message)
        }
        Err(error) => Err(format!(
            "failed to spawn build script ({shell_for_error}): {error}"
        )),
    }
}

async fn find_or_install_runtime() -> Result<InstalledBrowser4Runtime, String> {
    let force_remote = should_force_remote_bundle();

    // When running from a Browser4 repository checkout, prefer the local
    // project build over any globally installed runtime.  The local build
    // reflects the current source tree, which is what developers expect
    // when they run `cargo run -- <command>`.
    //
    // BROWSER4_CLI_FORCE_REMOTE_BUNDLE skips the local build entirely —
    // useful in CI / corporate environments where Maven or jlink are
    // unreliable (e.g. behind a proxy that only allows HTTPS to GitHub).
    if !force_remote {
        let project_root = find_browser4_root();
        if let Some(root) = &project_root {
            match try_build_local_runtime_bundle(root).await {
                Ok(Some(runtime)) => return Ok(runtime),
                Ok(None) => {
                    return Err(format!(
                        "Local Browser4 runtime bundle is not available.\n\
                         When running from a repository checkout, the local runtime bundle must \
                         be built from source so that the server matches the CLI at HEAD.\n\
                         \n\
                         Build it manually:\n  \
                         cd browser4-apps/browser4-bundle\n  \
                         powershell -File build-runtime-bundle.ps1\n\
                         \n\
                         Or switch to the globally installed runtime (production mode):\n  \
                         set BROWSER4_CLI_FORCE_REMOTE_BUNDLE=1\n  \
                         browser4-cli <command>"
                    ));
                }
                // A stale bundle is a policy refusal, not a build failure: its
                // message is already complete and actionable, so it is surfaced
                // verbatim.  Wrapping it in build-failure advice would bury the
                // rebuild command and the opt-out it already names.
                Err(LocalBundleFailure::StaleBundle(message)) => return Err(message),
                Err(LocalBundleFailure::Build(error)) => {
                    return Err(format!(
                        "Local Browser4 runtime bundle build failed: {error}\n\
                         \n\
                         When running from a repository checkout, the local runtime bundle must \
                         be built from source so that the server matches the CLI at HEAD.\n\
                         Fix the build issue above, or switch to the globally installed runtime \
                         (production mode):\n  \
                         set BROWSER4_CLI_FORCE_REMOTE_BUNDLE=1"
                    ));
                }
            }
        }
    }

    // Not running from a repository checkout — use a globally installed runtime
    // (from a prior `install` command) or download one.
    //
    // Activate a runtime the background auto-updater finished downloading
    // (BROWSER4_AUTO_UPGRADE=runtime|full).  No-op when nothing is pending.
    crate::update_check::commit_pending_tag_if_ready();
    if install_dir_contains_runtime(&browser4_install_dir()) {
        if let Some(metadata) = read_installed_browser4_runtime_metadata() {
            eprintln!(
                "Using installed Browser4 runtime {} from {}.",
                metadata.tag,
                browser4_install_dir().display()
            );
            return Ok(materialize_installed_runtime(metadata, true));
        }
    }

    // Download and install the runtime bundle.
    // This is a one-time setup — subsequent launches use the cached runtime
    // and start in under 5 seconds.
    eprintln!(
        "Browser4 runtime is not installed yet — downloading now (one-time setup, ~130 MB)..."
    );
    eprintln!("Tip: run 'browser4-cli install' beforehand to avoid this download on first use.");
    install_browser4_runtime(None, false).await
}

/// How the backend process was created.
#[allow(dead_code)]
enum LaunchedBackend {
    /// A child process spawned from this CLI, with a handle to wait on.
    Child(std::process::Child),
    /// A process created outside this CLI's Windows job object, identified only
    /// by the pid the launcher reported — there is no handle to wait on.
    Detached { pid: u32 },
}

impl LaunchedBackend {
    /// The launcher process id.
    fn pid(&self) -> u32 {
        match self {
            Self::Child(child) => child.id(),
            Self::Detached { pid } => *pid,
        }
    }

    /// Exit status, when this CLI holds a handle for the process.
    fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        match self {
            Self::Child(child) => child.try_wait(),
            // Nothing to wait on: another process created this one.
            Self::Detached { .. } => Ok(None),
        }
    }
}

/// Quote one argument for a Windows command line as `CommandLineToArgvW` parses
/// it — the convention every `CreateProcess` child sees.
///
/// `Win32_Process.Create` takes a single command line instead of an argument
/// vector, so every argument has to be re-quoted exactly as the OS will
/// un-quote it: backslashes are literal unless they precede a double quote (or
/// the closing quote), where they must be doubled.
#[cfg(any(windows, test))]
fn windows_quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.chars().any(|ch| ch.is_whitespace() || ch == '"') {
        return arg.to_string();
    }

    let mut quoted = String::with_capacity(arg.len() + 2);
    quoted.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => {
                backslashes += 1;
                quoted.push('\\');
            }
            '"' => {
                // Double the run of backslashes that precede the quote, then
                // escape the quote itself.
                for _ in 0..backslashes {
                    quoted.push('\\');
                }
                backslashes = 0;
                quoted.push('\\');
                quoted.push('"');
            }
            other => {
                backslashes = 0;
                quoted.push(other);
            }
        }
    }
    // Trailing backslashes must not escape the closing quote.
    for _ in 0..backslashes {
        quoted.push('\\');
    }
    quoted.push('"');
    quoted
}

/// Rebuild the prepared command as one Windows command line.
#[cfg(windows)]
fn windows_command_line(command: &Command) -> String {
    let mut parts = vec![windows_quote_arg(&command.get_program().to_string_lossy())];
    parts.extend(
        command
            .get_args()
            .map(|arg| windows_quote_arg(&arg.to_string_lossy())),
    );
    parts.join(" ")
}

/// Escape a value for a PowerShell single-quoted literal (`'` → `''`).
#[cfg(windows)]
fn powershell_single_quote(value: &str) -> String {
    value.replace('\'', "''")
}

/// Spawn the prepared backend command.
///
/// On Windows, some host shells (the Trae IDE shell tool, detected by
/// `windows_host_tree_kills_shell_descendants`) kill children by walking the
/// `ParentProcessId` chain when the command ends — `IsProcessInJob` returns 0
/// under them, so a plain detached `spawn()` succeeds and then dies with the
/// host. For those hosts we ask the WMI provider (`Win32_Process.Create`) to
/// make the backend: it runs under `WmiPrvSE.exe`, outside the caller's
/// process tree, and survives the host regardless of what that host does to
/// its descendants. Everywhere else (terminals, CI runners) the plain
/// `CreateProcess` path runs with the console-detaching creation flags, falling
/// back to WMI only when a job object refuses the breakaway.
///
/// Linux and other platforms use a plain `Command::spawn`.
fn spawn_backend_command(
    command: &mut Command,
    #[allow(unused_variables)] in_windows_job: bool,
    #[allow(unused_variables)] launch_working_dir: &Path,
    #[allow(unused_variables)] startup_log_path: &Path,
) -> io::Result<LaunchedBackend> {
    #[cfg(windows)]
    {
        if windows_host_tree_kills_shell_descendants() {
            return spawn_outside_windows_job(command, launch_working_dir, startup_log_path);
        }
        match command.spawn() {
            Ok(child) => Ok(LaunchedBackend::Child(child)),
            Err(error) if spawn_should_escape_job(in_windows_job, &error) => {
                spawn_outside_windows_job(command, launch_working_dir, startup_log_path)
            }
            Err(error) => Err(error),
        }
    }
    #[cfg(not(windows))]
    {
        match command.spawn() {
            Ok(child) => Ok(LaunchedBackend::Child(child)),
            Err(error) => Err(error),
        }
    }
}

/// True when the current Windows shell belongs to a host that terminates the
/// whole ParentProcessId chain of a command once it finishes (the Trae IDE
/// shell tool and similar agent hosts). In that case a backend spawned as a
/// plain child dies together with the shell, so it must be created through the
/// WMI provider (`Win32_Process.Create`, parented under WmiPrvSE.exe) instead.
///
/// Detection is by environment markers the Trae toolhost injects into every
/// shell it spawns. `BROWSER4_WINDOWS_BACKEND_SPAWN=wmi|spawn` overrides the
/// detection for other hosts with the same behaviour.
#[cfg(windows)]
fn windows_host_tree_kills_shell_descendants() -> bool {
    if let Ok(value) = std::env::var("BROWSER4_WINDOWS_BACKEND_SPAWN") {
        match value.trim().to_ascii_lowercase().as_str() {
            "wmi" => return true,
            "spawn" => return false,
            _ => {}
        }
    }
    std::env::var_os("TOOLHOST_IPC_NAME").is_some()
        || std::env::var_os("TOOLHOST_RUNTIME_MODE").is_some()
}

/// True when a failed spawn is the job object refusing a breakaway: the direct
/// answer is to have a process outside the job (the WMI provider) create the
/// backend instead.
#[cfg(windows)]
fn spawn_should_escape_job(in_windows_job: bool, error: &io::Error) -> bool {
    in_windows_job && error.raw_os_error() == Some(ERROR_ACCESS_DENIED)
}

/// Windows: create the backend through the WMI provider.
///
/// `Win32_Process.Create` runs the child under `WmiPrvSE.exe`, which is outside
/// the caller's job object, so the backend survives the job's teardown. The
/// method accepts only a command line and a working directory: the console
/// redirect the normal path gets from `Stdio` is not available, so the backend's
/// own logs (`browser4-cli doctor log`) are the place to look, and the startup
/// log records that this path ran. The console `Win32_Process.Create` allocates
/// is created hidden (see `windows_wmi_create_script`) so no terminal window
/// stays on the user's desktop for the backend's lifetime; if the provider
/// rejects the startup info, the create is retried without it so the backend
/// still starts (see `run_wmi_create_with_fallback`). The child also inherits
/// the WMI provider's environment rather than this CLI's — notably
/// `BROWSER4_CLI_BIN` is lost and the backend falls back to its bundled CLI.
#[cfg(windows)]
fn spawn_outside_windows_job(
    command: &mut Command,
    launch_working_dir: &Path,
    startup_log_path: &Path,
) -> io::Result<LaunchedBackend> {
    let command_line = windows_command_line(command);
    append_startup_log_message(
        startup_log_path,
        "Windows host shells terminate descendants by ParentProcessId tree when a \
         command ends; creating the backend through Win32_Process.Create so it \
         runs under WmiPrvSE.exe and outlives the CLI."
            .to_string(),
    );

    let hidden_script = windows_wmi_create_script(&command_line, launch_working_dir, true);
    let plain_script = windows_wmi_create_script(&command_line, launch_working_dir, false);
    let pid = run_wmi_create_with_fallback(&hidden_script, &plain_script, Some(startup_log_path))?;
    append_startup_log_message(
        startup_log_path,
        format!("Win32_Process.Create created the backend with pid {pid}."),
    );
    Ok(LaunchedBackend::Detached { pid })
}

/// Create a fire-and-forget child outside this shell's process tree.
///
/// The Windows escape used by [`spawn_backend_command`] is not backend-specific:
/// a host that reaps descendants by walking `ParentProcessId` also kills the
/// background auto-update agent (its prefetch never completed, #638) and the
/// `loop` workers. Long-lived children spawned by this CLI therefore go through
/// the same decision:
///
/// - Windows host that tree-kills shell descendants → `Win32_Process.Create`
///   (parent = `WmiPrvSE.exe`, hidden console, retried without the startup info
///   when the provider rejects it);
/// - every other host and platform → plain `spawn()`.
///
/// `command` keeps its creation flags and any explicitly-piped Stdio: the WMI
/// path uses only its command line, the plain path uses the prepared `Command`
/// as-is. Since `Win32_Process.Create` takes no handles, `log_path` — when
/// given — is redirected inside the created command line (`>> log 2>&1`) so a
/// WMI-created child still writes the log the plain path would get from
/// `Stdio`.
///
/// **Callers must not open `log_path` themselves and attach it to `command`'s
/// Stdio.** On the WMI path the child opens the log via `cmd /c` redirection,
/// and a handle held open by this process conflicts with the share mode
/// `cmd.exe` requests when it opens the file — the child then exits
/// immediately with an empty log. This is exactly what stranded `loop --resume`
/// workers (and any other caller passing a log) on tree-killing hosts, part of
/// the #638 family. The plain path opens and attaches the log here, so callers
/// only ever pass the path; nothing is held open across the WMI branch.
///
/// Returns the pid; the child is never waited on.
///
/// WMI-created children inherit the **provider's** environment, not this
/// process's — a caller that depends on environment settings must forward them
/// explicitly (see `spawn_update_agent`).
pub fn spawn_outside_host_tree(
    command: &mut Command,
    #[allow(unused_variables)] working_dir: &Path,
    log_path: Option<&Path>,
) -> io::Result<u32> {
    #[cfg(windows)]
    if windows_host_tree_kills_shell_descendants() {
        // WMI path: the log is redirected on the command line (`>> log`). The
        // log file is deliberately *not* opened here — see the doc comment.
        let command_line = wmi_command_line(command, log_path)?;
        let hidden_script = windows_wmi_create_script(&command_line, working_dir, true);
        let plain_script = windows_wmi_create_script(&command_line, working_dir, false);
        return run_wmi_create_with_fallback(&hidden_script, &plain_script, None);
    }
    // Plain path (non-Windows, or Windows hosts that don't reap by tree):
    // attach the log to Stdio directly. Opened here rather than by the caller
    // so the WMI branch above can never inherit a held-open handle.
    if let Some(path) = log_path {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)?;
        command.stdout(file.try_clone()?);
        command.stderr(file);
    }
    Ok(command.spawn()?.id())
}

/// The command line handed to `Win32_Process.Create`, with the caller's log
/// redirect rebuilt as an explicit `cmd /c` one.
///
/// `Win32_Process.Create` accepts no std handles, so a WMI-created child cannot
/// inherit the log file the plain path gets from `Stdio`. `cmd /c` owns the
/// redirection instead; the outer quoted form keeps `cmd` from re-parsing the
/// already quoted program path.
#[cfg(windows)]
fn wmi_command_line(command: &Command, log_path: Option<&Path>) -> io::Result<String> {
    let command_line = windows_command_line(command);
    let Some(log_path) = log_path else {
        return Ok(command_line);
    };
    let log = log_path.to_string_lossy();
    if log.contains('"') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("a log path cannot be redirected for Win32_Process.Create: {log}"),
        ));
    }
    Ok(format!("cmd /c \"{command_line} >> \"{log}\" 2>&1\""))
}

/// The parent pid of a live process, via WMI; `0` when it cannot be read.
///
/// Windows-only support for the spawn regression tests: proving that a child
/// created through [`spawn_outside_host_tree`] is **not** parented by this
/// process is the observable form of "it left the caller's process tree".
#[cfg(windows)]
#[allow(dead_code)] // only referenced from `#[cfg(test)]` regression tests; silence the non-test build
pub fn windows_parent_process_id(pid: u32) -> u32 {
    let script =
        format!("(Get-CimInstance Win32_Process -Filter 'ProcessId={pid}').ParentProcessId");
    let output = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .expect("powershell must be available on Windows");
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .unwrap_or(0)
}

/// Create the backend with a hidden console, falling back to a visible one.
///
/// `ProcessStartupInformation` is a convenience, not a requirement: if the WMI
/// provider rejects it (an older or restricted build), the backend must still
/// start — a terminal window the user can see is a smaller problem than no
/// backend at all. The fallback is safe to retry because a failed attempt never
/// reports a pid: `ReturnValue != 0` means nothing was created, and a script
/// error aborts before `Win32_Process.Create` runs.
#[cfg(windows)]
fn run_wmi_create_with_fallback(
    hidden_script: &str,
    plain_script: &str,
    startup_log_path: Option<&Path>,
) -> io::Result<u32> {
    match run_wmi_create_script(hidden_script) {
        Ok(pid) => Ok(pid),
        Err(error) => {
            let warning = format!(
                "Creating the backend with a hidden console failed ({error}); retrying \
                 without Win32_ProcessStartup — a terminal window may stay visible while \
                 the backend runs."
            );
            if let Some(path) = startup_log_path {
                append_startup_log_message(path, warning.clone());
            }
            eprintln!("{warning}");
            run_wmi_create_script(plain_script).map_err(|fallback_error| {
                io::Error::new(
                    io::ErrorKind::Other,
                    format!("{fallback_error} (hidden-console attempt failed first: {error})"),
                )
            })
        }
    }
}

/// Run one `Win32_Process.Create` PowerShell script and return the created pid.
#[cfg(windows)]
fn run_wmi_create_script(script: &str) -> io::Result<u32> {
    let output = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .stdin(Stdio::null())
        .output()?;
    if !output.status.success() {
        return Err(io::Error::new(
            io::ErrorKind::Other,
            format!(
                "Win32_Process.Create failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        ));
    }

    let pid_text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    pid_text.parse::<u32>().map_err(|error| {
        io::Error::new(
            io::ErrorKind::Other,
            format!("Win32_Process.Create returned no process id ({error}): '{pid_text}'"),
        )
    })
}

/// PowerShell script that asks `Win32_Process.Create` to make the backend.
///
/// With `hide_console`, the script passes `Win32_ProcessStartup` with
/// `ShowWindow = SW_HIDE` (0). `Win32_Process.Create` allocates a console for a
/// console application, and the default terminal host (Windows Terminal on
/// current Windows) displays it — which left a visible terminal tab titled with
/// the backend's `java.exe` path for as long as the backend lived. `SW_HIDE`
/// keeps the console, so the backend's std handles stay valid, but never shows
/// it: the same "out of the user's way" outcome the plain spawn path gets from
/// `DETACHED_PROCESS`. `DETACHED_PROCESS` is not used here because it would drop
/// the console the backend's stdout/stderr still point at.
///
/// The script is passed as one `-Command` argument, so PowerShell's own parser
/// (not a shell) reads it: single-quoted literals carry the command line and the
/// working directory verbatim.
#[cfg(windows)]
fn windows_wmi_create_script(
    command_line: &str,
    launch_working_dir: &Path,
    hide_console: bool,
) -> String {
    let startup_info = if hide_console {
        "ProcessStartupInformation = $startup"
    } else {
        ""
    };
    let setup = if hide_console {
        "$startup = New-CimInstance -ClassName Win32_ProcessStartup -ClientOnly \
         -Property @{ ShowWindow = [uint16]0 }; "
    } else {
        ""
    };
    format!(
        "$ErrorActionPreference = 'Stop'; {setup}\
         $created = Invoke-CimMethod -ClassName Win32_Process -MethodName Create -Arguments @{{ \
         CommandLine = '{command_line}'; CurrentDirectory = '{working_dir}'; \
         {startup_info} }}; \
         if ($created.ReturnValue -ne 0) {{ \
         [Console]::Error.Write('Win32_Process.Create returned ' + $created.ReturnValue); exit 1 }}; \
         [Console]::Out.Write($created.ProcessId)",
        command_line = powershell_single_quote(command_line),
        working_dir = powershell_single_quote(&launch_working_dir.to_string_lossy()),
    )
}

#[cfg(not(windows))]
fn spawn_outside_windows_job(
    _command: &mut Command,
    _launch_working_dir: &Path,
    _startup_log_path: &Path,
) -> io::Result<LaunchedBackend> {
    Err(io::Error::new(
        io::ErrorKind::Other,
        "escaping a job object is a Windows-only operation",
    ))
}

async fn start_server(
    launch_spec: &ServerLaunchSpec,
    base_url: &str,
    port: u16,
) -> Result<(), String> {
    let server_start = Instant::now();
    let startup_log = create_server_startup_log(launch_spec, port).map_err(|error| {
        eprintln!("Failed to initialize Browser4 startup log: {error}");
        error
    })?;
    // Suppress the startup log path during normal operation — it's useful
    // for debugging but clutters the output for first-time users. The path
    // is always shown on failure (via format_server_startup_failure_message).

    let PreparedLaunchCommand {
        mut command,
        mut cleanup_dir,
        argfile,
    } = command_for_launch_spec(launch_spec)?;
    append_startup_log_message(
        &startup_log.path,
        format!("Prepared command launch for {base_url}"),
    );

    let launch_working_dir = command
        .get_current_dir()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| launch_spec.working_dir.clone());
    append_startup_log_message(
        &startup_log.path,
        format!("Launch working directory: {}", launch_working_dir.display()),
    );
    append_startup_log_message(
        &startup_log.path,
        format!("Launch command: {}", format_command_for_log(&command)),
    );
    if let Some(app_data) = workspace_app_data_path() {
        append_startup_log_message(
            &startup_log.path,
            format!("Backend app data dir (workspace-isolated): {}", app_data.display()),
        );
    }
    if let Some(argfile) = &argfile {
        let contents = fs::read_to_string(argfile).unwrap_or_else(|e| format!("<unreadable: {e}>"));
        append_startup_log_message(
            &startup_log.path,
            format!(
                "Launch argfile {} contents (classpath moved out of the command line):\n{}",
                argfile.display(),
                contents
            ),
        );
    }

    command
        .stdin(Stdio::null())
        .stdout(startup_log.stdout)
        .stderr(startup_log.stderr);

    // Windows hosts differ in how they reap a command's process tree: agent
    // shells (e.g. the Trae IDE shell tool) kill every descendant by
    // ParentProcessId chain when a command ends, which would take the backend
    // down with the CLI; normal terminals and CI runners leave children alone.
    // The plain spawn path therefore still needs its console-detaching flags,
    // and `spawn_backend_command` picks the WMI provider only for tree-killing
    // hosts (see `windows_host_tree_kills_shell_descendants`).
    #[cfg(windows)]
    let in_windows_job = {
        use std::os::windows::process::CommandExt;
        let in_windows_job = windows_job_membership() == WindowsJobMembership::InJob;
        let mut flags = BACKEND_CREATION_FLAGS;
        if in_windows_job {
            flags |= CREATE_BREAKAWAY_FROM_JOB;
        }
        command.creation_flags(flags);
        in_windows_job
    };
    #[cfg(not(windows))]
    let in_windows_job = false;

    let mut launched = {
        // The backend outlives this CLI process: make sure it cannot hold the
        // caller's stdout/stderr pipe open (see StdHandleInheritanceGuard).
        let _guard = StdHandleInheritanceGuard::drop_inheritance();
        spawn_backend_command(
            &mut command,
            in_windows_job,
            &launch_working_dir,
            &startup_log.path,
        )
        .map_err(|e| {
            let error = format_server_startup_failure_message(
                base_url,
                Some("Browser4 could not be launched."),
                &format!("Failed to start server: {e}"),
                None,
                Some(startup_log.path.as_path()),
            );
            append_startup_log_message(&startup_log.path, &error);
            error
        })?
    };
    append_startup_log_message(
        &startup_log.path,
        format!("Spawned launcher process with pid {}", launched.pid()),
    );

    // Claim the port *before* waiting for readiness.  The backend is already a
    // detached process at this point, so if the user interrupts this CLI with
    // Ctrl+C while Spring Boot is still booting, the server survives — and the
    // next command must recognise the port as this workspace's own instead of
    // treating the listener as a neighbour and escalating to the next port.
    let provisional_pid = resolve_managed_server_pid(launched.pid(), port);
    register_managed_server_process(
        managed_server_entry(launch_spec, base_url, port, provisional_pid, None),
        None,
    );
    append_startup_log_message(
        &startup_log.path,
        format!("Registered provisional backend pid {provisional_pid} on port {port}"),
    );

    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        // Disable the proxy for the readiness probe.  reqwest reads the
        // HTTP_PROXY / HTTPS_PROXY environment variables but does NOT honour
        // NO_PROXY, so probing `localhost` goes through the configured proxy
        // (e.g. http://127.0.0.1:10808).  During backend startup the proxy
        // can stall on the just-bound port, hanging every probe for the full
        // 5s timeout and adding ~10s to a cold `open`.  `no_proxy()` makes the
        // probe connect to localhost directly.
        .no_proxy()
        .build()
        .map_err(|e| e.to_string())?;

    let ready_timeout = launch_ready_timeout(launch_spec);
    append_startup_log_message(
        &startup_log.path,
        format!(
            "Waiting up to {} seconds for Browser4 readiness at {base_url}",
            ready_timeout.as_secs()
        ),
    );

    if let Err(error) = wait_for_server_ready(
        &client,
        base_url,
        ready_timeout,
        Some(startup_log.path.as_path()),
    )
    .await
    {
        // The launch failed — do not leave the provisional claim behind, or a
        // later command would mistake a foreign listener on this port for its
        // own backend.
        remove_managed_server_process(provisional_pid, None);
        let (preserve_cleanup_dir, exit_context, cleanup_context) =
            readiness_failure_context(launched.try_wait(), cleanup_dir.as_deref());
        if !preserve_cleanup_dir {
            cleanup_prepared_launch_dir(cleanup_dir.take());
        }
        let error_message = format!("{error}{exit_context}{cleanup_context}");
        append_startup_log_message(&startup_log.path, &error_message);
        return Err(error_message);
    }

    cleanup_prepared_launch_dir(cleanup_dir.take());

    let managed_pid = resolve_managed_server_pid(launched.pid(), port);
    if managed_pid != provisional_pid {
        // The launcher handed off to the real JVM: replace the claim so the
        // registry points at the process that actually owns the port.
        remove_managed_server_process(provisional_pid, None);
    }
    register_managed_server_process(
        managed_server_entry(
            launch_spec,
            base_url,
            port,
            managed_pid,
            launch_spec.version.clone(),
        ),
        None,
    );

    // Remember the port this checkout's backend landed on, so the next command
    // resolves straight back to it instead of re-running the allocation scan.
    record_dev_workspace_base_url(base_url);

    // Record the plugins fingerprint so later commands can detect plugin
    // changes and trigger a warm restart.  The plugins directory is resolved
    // relative to the server's working directory (the server's PluginService
    // defaults to `plugins/` under its cwd).
    record_plugins_fingerprint(port, &launch_working_dir.join("plugins"));

    // Detach: we drop the handle here. The spawned process continues running
    // independently because we set all stdio to null and call drop(). A backend
    // created through Win32_Process.Create has no handle to begin with.
    drop(launched);

    append_startup_log_message(
        &startup_log.path,
        format!("Browser4 reported ready at {base_url}; managed pid {managed_pid}"),
    );
    let elapsed = server_start.elapsed().as_secs_f64();
    // Clear the spinner line and print a clean ready message.  The erase
    // sequence only makes sense on a terminal — a pipe would receive the raw
    // escape bytes.
    // Log path is only shown on failure (via format_server_startup_failure_message).
    if io::stderr().is_terminal() {
        eprint!("\r\x1b[K");
    }
    eprintln!("Server ready in {:.1}s", elapsed);
    // The backend that used an older runtime is gone now, so versions that
    // were locked during the install can finally be reclaimed.
    prune_old_runtime_versions(RETAINED_RUNTIME_VERSIONS);
    Ok(())
}

/// Build a managed-process registry entry for a backend this CLI launched.
///
/// Used twice per launch: once right after `spawn` (provisional claim on the
/// port, version unknown) and once after readiness (real server pid + runtime
/// version).
fn managed_server_entry(
    launch_spec: &ServerLaunchSpec,
    base_url: &str,
    port: u16,
    pid: u32,
    version: Option<String>,
) -> ManagedServerProcess {
    ManagedServerProcess {
        pid,
        base_url: base_url.to_string(),
        port,
        // Keep the legacy registry field populated for backward compatibility.
        jar_path: launch_spec.registry_target.to_string_lossy().to_string(),
        started_at: chrono::Utc::now().to_rfc3339(),
        version,
        // Records which checkout this backend belongs to, so a later command
        // can tell "my own dev server is on that port" from "some other
        // workspace took the port over".
        workspace_root: dev_workspace_root()
            .map(|root| normalize_jvm_windows_path_text(&root.to_string_lossy())),
    }
}

fn format_command_for_log(command: &Command) -> String {
    let mut parts = vec![shell_quote_for_log(
        &command.get_program().to_string_lossy(),
    )];
    parts.extend(
        command
            .get_args()
            .map(|arg| shell_quote_for_log(&arg.to_string_lossy())),
    );
    parts.join(" ")
}

fn shell_quote_for_log(value: &str) -> String {
    if value.is_empty()
        || value
            .chars()
            .any(|ch| ch.is_whitespace() || ch == '"' || ch == '\'')
    {
        format!("{value:?}")
    } else {
        value.to_string()
    }
}

fn cleanup_prepared_launch_dir(path: Option<PathBuf>) {
    if let Some(path) = path {
        let _ = fs::remove_dir_all(path);
    }
}

fn readiness_failure_context(
    launch_process_state: Result<Option<ExitStatus>, io::Error>,
    cleanup_dir: Option<&Path>,
) -> (bool, String, String) {
    match launch_process_state {
        Ok(Some(status)) => (
            false,
            format!(" Process exited early with status {status}."),
            String::new(),
        ),
        Ok(None) => (
            true,
            String::new(),
            cleanup_dir
                .map(|path| {
                    format!(
                        " Preserving staged Browser4 launcher files at {} because the startup process is still running.",
                        path.display()
                    )
                })
                .unwrap_or_default(),
        ),
        Err(wait_error) => (
            true,
            format!(" Failed to inspect launcher process: {wait_error}."),
            cleanup_dir
                .map(|path| {
                    format!(
                        " Preserving staged Browser4 launcher files at {} because the startup process is still running.",
                        path.display()
                    )
                })
                .unwrap_or_default(),
        ),
    }
}

struct ServerStartupLog {
    path: PathBuf,
    stdout: Stdio,
    stderr: Stdio,
}

fn create_server_startup_log(
    launch_spec: &ServerLaunchSpec,
    port: u16,
) -> Result<ServerStartupLog, String> {
    create_server_startup_log_in(None, launch_spec, port)
}

fn create_server_startup_log_in(
    log_dir: Option<&Path>,
    launch_spec: &ServerLaunchSpec,
    port: u16,
) -> Result<ServerStartupLog, String> {
    let path = server_startup_log_path(log_dir, launch_spec, port);
    let parent = path.parent().ok_or_else(|| {
        format!(
            "Startup log path does not have a parent directory: {}",
            path.display()
        )
    })?;
    fs::create_dir_all(parent).map_err(|e| {
        format!(
            "Failed to create Browser4 startup log directory {}: {e}",
            parent.display()
        )
    })?;

    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| {
            format!(
                "Failed to open Browser4 startup log {}: {e}",
                path.display()
            )
        })?;
    writeln!(
        file,
        "[{}] Launching Browser4 {:?} on port {} from {}",
        chrono::Utc::now().to_rfc3339(),
        launch_spec.kind,
        port,
        launch_spec.working_dir.display()
    )
    .map_err(|e| {
        format!(
            "Failed to write Browser4 startup log header {}: {e}",
            path.display()
        )
    })?;
    writeln!(file, "program: {}", launch_spec.program.display()).map_err(|e| {
        format!(
            "Failed to write Browser4 startup log header {}: {e}",
            path.display()
        )
    })?;
    writeln!(file, "args: {}", launch_spec.args.join(" ")).map_err(|e| {
        format!(
            "Failed to write Browser4 startup log header {}: {e}",
            path.display()
        )
    })?;
    writeln!(file).map_err(|e| {
        format!(
            "Failed to write Browser4 startup log header {}: {e}",
            path.display()
        )
    })?;
    file.sync_all().map_err(|e| {
        format!(
            "Failed to sync Browser4 startup log header {}: {e}",
            path.display()
        )
    })?;

    let stderr_file = file.try_clone().map_err(|e| {
        format!(
            "Failed to clone Browser4 startup log handle {}: {e}",
            path.display()
        )
    })?;

    Ok(ServerStartupLog {
        path,
        stdout: Stdio::from(file),
        stderr: Stdio::from(stderr_file),
    })
}

fn append_startup_log_message(path: &Path, message: impl AsRef<str>) {
    if let Err(error) = append_startup_log_message_impl(path, message.as_ref()) {
        eprintln!(
            "Failed to write Browser4 startup log {}: {}",
            path.display(),
            error
        );
    }
}

fn append_startup_log_message_impl(path: &Path, message: &str) -> std::io::Result<()> {
    let mut file = fs::OpenOptions::new().append(true).open(path)?;
    writeln!(file, "[{}] {}", chrono::Utc::now().to_rfc3339(), message)?;
    file.sync_all()
}

fn server_startup_log_dir(log_dir: Option<&Path>) -> PathBuf {
    if let Some(dir) = log_dir {
        return dir.to_path_buf();
    }
    if let Ok(dir) = std::env::var("BROWSER4_SERVER_LOG_DIR") {
        let trimmed = dir.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            // Create the directory early so callers don't have to.
            let _ = fs::create_dir_all(&p);
            return p;
        }
    }
    default_cli_temp_dir()
}

fn server_startup_log_path(
    log_dir: Option<&Path>,
    launch_spec: &ServerLaunchSpec,
    port: u16,
) -> PathBuf {
    let kind = match launch_spec.kind {
        ServerLaunchKind::Jar => "jar",
    };
    let timestamp = chrono::Utc::now().format("%Y%m%dT%H%M%S%.3fZ");
    server_startup_log_dir(log_dir)
        .join(format!("browser4-server-{kind}-port{port}-{timestamp}.log"))
}

/// Directory holding this CLI's backend launcher logs (`browser4-server-*.log`).
///
/// The launcher writes the log even when the JVM never reaches its web server,
/// so it is the only record of a start that failed — which is exactly when
/// `doctor log` has no backend to ask.  Honours `BROWSER4_SERVER_LOG_DIR`, then
/// falls back to the per-user CLI temp dir used by development checkouts.
pub fn backend_log_dir() -> PathBuf {
    server_startup_log_dir(None)
}

fn browser4_cli_temp_root_dir() -> PathBuf {
    env::temp_dir().join("browser4").join("browser4-cli")
}

fn default_cli_temp_dir() -> PathBuf {
    let mut path = browser4_cli_temp_root_dir();
    for component in CLI_TEMP_DIR_COMPONENTS {
        path.push(component);
    }
    path
}

fn resolve_managed_server_pid(launcher_pid: u32, port: u16) -> u32 {
    #[cfg(windows)]
    {
        // The process that OWNS the listening port is the only authoritative
        // answer. The descendant heuristic can walk into the JVM's own children
        // (headless Chrome, helpers), whose pids die while the server keeps
        // running: the registry then pointed at a dead pid, the port stopped
        // looking "managed", and the next command allocated the NEXT port —
        // starting a second backend with its own browser.
        let port_owner = windows_listening_pid(port);
        // `port_owner` is authoritative and the descendant walk is only its
        // fallback (`pick_managed_server_pid` = port_owner.or(last_descendant)),
        // but that walk is a WMI round-trip through PowerShell (~1 s).  Running
        // it unconditionally made every successful start pay for an answer it
        // never used.
        let last_descendant = match port_owner {
            Some(_) => None,
            None => resolve_windows_managed_server_pid(launcher_pid),
        };
        pick_managed_server_pid(launcher_pid, port_owner, last_descendant)
    }

    #[cfg(not(windows))]
    {
        let _ = port;
        launcher_pid
    }
}

/// Choose the pid the managed-process registry should remember.
///
/// Precedence: the port owner (authoritative once the server is up), then the
/// launcher's last descendant (used for the provisional claim, before the port is
/// bound), then the launcher itself.
fn pick_managed_server_pid(
    launcher_pid: u32,
    port_owner: Option<u32>,
    last_descendant: Option<u32>,
) -> u32 {
    port_owner.or(last_descendant).unwrap_or(launcher_pid)
}

/// PID of the process listening on [port], or `None` when nothing listens there.
#[cfg(windows)]
fn windows_listening_pid(port: u16) -> Option<u32> {
    // `Get-NetTCPConnection` measured 1248 ms on a dev host (the NetTCPIP module
    // load dominates) and this runs twice per start — once before the readiness
    // wait and once after it — so the lookup alone cost ~2.5 s of every cold
    // start.  `netstat -ano` answers the same question in 33 ms.
    let output = Command::new("netstat")
        .args(["-ano", "-p", "TCP"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    parse_netstat_listen_pid(&String::from_utf8_lossy(&output.stdout), port)
}

/// Parse `netstat -ano -p TCP` output for the pid listening on `port`.
///
/// Rows look like (protocol, local, remote, state, pid):
///
/// ```text
///   TCP    0.0.0.0:8282      0.0.0.0:0       LISTENING       12345
///   TCP    [::]:8282         [::]:0          LISTENING       12345
/// ```
///
/// The state column is localized on some Windows installs, so it is not matched;
/// a listening row is identified by a zero peer port instead.
#[cfg(any(windows, test))]
fn parse_netstat_listen_pid(output: &str, port: u16) -> Option<u32> {
    let suffix = format!(":{port}");
    output.lines().find_map(|line| {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() < 5 || !fields[0].eq_ignore_ascii_case("TCP") {
            return None;
        }
        if !fields[1].ends_with(&suffix) {
            return None;
        }
        let peer = fields[2];
        if !(peer.ends_with(":0") || peer == "*:*") {
            return None;
        }
        fields.last()?.parse::<u32>().ok()
    })
}

#[cfg(windows)]
fn resolve_windows_managed_server_pid(launcher_pid: u32) -> Option<u32> {
    // Build the parent->children map in a single WMI round-trip, then walk the
    // tree in memory.  The previous implementation queried `Get-CimInstance
    // -Filter "ParentProcessId = ..."` once per recursion level, which under a
    // launcher that fans out into many descendants (JVM + Chrome + helpers)
    // cost ~10s.  One unfiltered query plus an in-memory walk is ~1s.
    let ps_command = format!(
        r#"
$byParent = @{{}}
Get-CimInstance Win32_Process -ErrorAction SilentlyContinue |
    ForEach-Object {{ $byParent[[string]$_.ParentProcessId] = @($byParent[[string]$_.ParentProcessId]) + $_.ProcessId }}
$visited = New-Object 'System.Collections.Generic.HashSet[string]'
function Get-DescendantIds([UInt32] $ProcessId) {{
    $key = [string]$ProcessId
    if ($visited.Contains($key)) {{ return }}
    [void]$visited.Add($key)
    foreach ($childId in $byParent[$key]) {{
        $childId
        Get-DescendantIds $childId
    }}
}}
$ids = @(Get-DescendantIds {launcher_pid})
if ($ids.Count -gt 0) {{ $ids[-1] }}
"#
    );

    let output = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &ps_command])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }

    String::from_utf8_lossy(&output.stdout)
        .lines()
        .rev()
        .find_map(|line| line.trim().parse::<u32>().ok())
}

/// Where a resolved backend URL came from.
///
/// Exposed by `status` so a surprising value (a stale port, a leftover
/// `--server`) is diagnosable from the CLI instead of requiring source reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BaseUrlSource {
    /// `--server <url>` on the command line.
    ServerFlag,
    /// `config set server <url>`.
    Config,
    /// Allocated (or re-allocated) from this checkout's development port range.
    DevAllocation,
    /// The URL recorded in CLI state, reused untouched.
    RecordedState,
    /// Development allocation was impossible; the recorded URL is a last resort.
    DevFallback,
}

impl BaseUrlSource {
    /// Short machine-readable label (also used in `status --json`).
    pub fn label(self) -> &'static str {
        match self {
            BaseUrlSource::ServerFlag => "--server flag",
            BaseUrlSource::Config => "config (config set server)",
            BaseUrlSource::DevAllocation => "development port allocation",
            BaseUrlSource::RecordedState => "recorded CLI state",
            BaseUrlSource::DevFallback => "recorded CLI state (no free development port)",
        }
    }
}

/// A resolved backend URL together with its provenance.
#[derive(Debug, Clone)]
pub struct ResolvedBaseUrl {
    /// The URL the CLI will talk to.
    pub url: String,
    /// Where [url] came from.
    pub source: BaseUrlSource,
    /// The recorded URL the resolver rejected as stale — a persisted value on a
    /// port this checkout cannot use (e.g. a corrupt privileged port), so
    /// `status` can name the value that was discarded instead of leaving the
    /// re-allocation unexplained.  `None` when nothing recorded was rejected.
    pub rejected_recorded: Option<String>,
}

/// Resolve the backend URL *and* report where it came from.
///
/// Same precedence as [`resolve_base_url`]: `--server` → `config set server` →
/// the checkout's own development port (source checkouts only) → the URL
/// recorded in CLI state.
pub fn resolve_base_url_with_origin(
    override_url: Option<&str>,
    session_name: Option<&str>,
) -> ResolvedBaseUrl {
    let state = read_state(None, session_name);
    crate::timing::mark("state");
    let recorded = state.base_url.trim_end_matches('/').to_string();
    // "A state file recorded a choice" is different from "the state struct has
    // a default": only a persisted record can be rejected as stale.
    let has_state = crate::state::has_persisted_state(session_name);
    crate::timing::mark("persisted-state");

    let (url, source) = if let Some(flag_url) = override_url.filter(|u| !u.trim().is_empty()) {
        (flag_url.trim_end_matches('/').to_string(), BaseUrlSource::ServerFlag)
    } else if let Some(configured) = crate::config::read_config()
        .server
        .as_deref()
        .filter(|u| !u.trim().is_empty())
    {
        (configured.trim_end_matches('/').to_string(), BaseUrlSource::Config)
    } else if is_dev_mode() {
        crate::timing::mark("dev-mode");
        let (url, decision) = decide_dev_base_url(
            &recorded,
            has_state,
            &dev_port_is_usable,
            &first_available_dev_port,
        );
        crate::timing::mark("dev-port");
        let source = match decision {
            DevBaseUrlDecision::Allocated => BaseUrlSource::DevAllocation,
            DevBaseUrlDecision::ReusedRecorded => BaseUrlSource::RecordedState,
            DevBaseUrlDecision::FellBackToRecorded => BaseUrlSource::DevFallback,
        };
        (url, source)
    } else {
        (recorded.clone(), BaseUrlSource::RecordedState)
    };

    let rejected_recorded = (has_state
        && source == BaseUrlSource::DevAllocation
        && recorded != url
        && !recorded.is_empty())
    .then_some(recorded);

    ResolvedBaseUrl {
        url: url.trim_end_matches('/').to_string(),
        source,
        rejected_recorded,
    }
}

/// Resolve the base URL from CLI state + optional server override arg.
///
/// Precedence: `--server` → `config set server` → the checkout's own
/// development port (source checkouts only, see [`decide_dev_base_url`]) → the
/// URL recorded in CLI state.
pub fn resolve_base_url(override_url: Option<&str>, session_name: Option<&str>) -> String {
    resolve_base_url_with_origin(override_url, session_name).url
}

enum ServerState {
    Ready,
    Starting(String),
    Unreachable(String),
}

async fn probe_server_state(client: &Client, base_url: &str) -> ServerState {
    let trimmed = base_url.trim_end_matches('/');
    let health_url = format!("{trimmed}/actuator/health");
    let ready_url = format!("{trimmed}/mcp/ready");
    let tools_url = format!("{trimmed}/mcp/tools");

    // Explicit short per-probe timeouts: the readiness loop must stay
    // responsive and finish within its overall budget even when the global
    // client timeout is large (--timeout 600) or a probe stalls.
    const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

    let health_response = match client.get(&health_url).timeout(PROBE_TIMEOUT).send().await {
        Ok(response) => response,
        Err(error) => return ServerState::Unreachable(error.to_string()),
    };
    let health_body = match health_response.text().await {
        Ok(body) => body,
        Err(error) => return ServerState::Starting(error.to_string()),
    };
    if !health_body.contains("\"status\":\"UP\"") {
        return ServerState::Starting(health_body);
    }

    // Cheap readiness endpoint first: it reports whether the MCP dispatch
    // chain is wired without building the tool catalog, whose first call costs
    // ~1.3 s on a cold JVM and used to sit inside every cold start.  Older
    // backends answer 404 here, so fall through to the tool-list probe.
    match client.get(&ready_url).timeout(PROBE_TIMEOUT).send().await {
        Ok(response) if response.status().is_success() => return ServerState::Ready,
        Ok(response) if response.status() == reqwest::StatusCode::NOT_FOUND => {}
        Ok(_) => return ServerState::Starting("MCP dispatch chain not wired yet".to_string()),
        Err(error) => return ServerState::Starting(error.to_string()),
    }

    let tools_response = match client.get(&tools_url).timeout(PROBE_TIMEOUT).send().await {
        Ok(response) => response,
        Err(error) => return ServerState::Starting(error.to_string()),
    };
    let tools_body = match tools_response.text().await {
        Ok(body) => body,
        Err(error) => return ServerState::Starting(error.to_string()),
    };
    if tools_body.contains("open_session") && tools_body.contains("browser_navigate") {
        ServerState::Ready
    } else {
        ServerState::Starting(format!("MCP tools endpoint not ready: {tools_body}"))
    }
}

async fn wait_for_server_ready(
    client: &Client,
    base_url: &str,
    timeout: Duration,
    startup_log_path: Option<&Path>,
) -> Result<(), String> {
    let start = Instant::now();
    let mut last_error = String::from("unknown");
    let mut last_progress_log_at = Instant::now() - Duration::from_secs(10);
    let first_probe_delay = first_readiness_probe_delay(timeout);

    // Spinner frames for cold-start progress indication.
    const SPINNER: &[char] = &['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
    let is_cold_start = startup_log_path.is_some();
    // Non-interactive stderr (a pipe, a redirected file, a CI log, an agent
    // harness capturing the CLI) must not receive animation frames: the `\r`
    // and `\x1b[K` escape sequences plus dozens of "Starting server..." lines
    // bury the real messages and pollute captured output.  Degrade to a single
    // start line here plus the caller's final "Server ready in Ns" line.
    let progress_mode = startup_progress_mode(io::stderr().is_terminal(), is_cold_start);
    let animate_progress = progress_mode == StartupProgressMode::Animated;

    if !first_probe_delay.is_zero() {
        if animate_progress {
            let mut frame = 0usize;
            let start_sleep = Instant::now();
            while start_sleep.elapsed() < first_probe_delay {
                let elapsed = Instant::now().duration_since(start).as_secs();
                // Show the initial startup phase — at this point the JVM and
                // Spring Boot are loading; the TCP port isn't open yet.
                // \r returns to column 0; \x1b[K clears to end of line so that
                // the previous (longer) frame doesn't leave trailing characters.
                eprint!(
                    "\r\x1b[K  {} Starting server... ({}s) — JVM loading, waiting for TCP port...",
                    SPINNER[frame % SPINNER.len()],
                    elapsed
                );
                frame += 1;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        } else {
            if progress_mode == StartupProgressMode::SingleLine {
                eprintln!(
                    "  Starting server... (JVM loading, waiting for the TCP port; \
                     progress is not animated on non-interactive output)"
                );
            }
            tokio::time::sleep(first_probe_delay).await;
        }
        if start.elapsed() >= timeout {
            last_error = "readiness checks were deferred during the initial startup window".to_string();
        }
    }

    let mut spinner_frame = 0usize;
    // Cold-start logs reveal fatal backend errors (denied writes, port
    // conflicts, missing deps) seconds before the readiness timeout elapses.
    // Poll the log periodically so the CLI fails fast with a real diagnosis
    // instead of spinning for the full `timeout`.
    let mut last_fatal_log_check_at = Instant::now() - Duration::from_secs(2);
    while start.elapsed() <= timeout {
        if is_cold_start && last_fatal_log_check_at.elapsed() >= Duration::from_secs(2) {
            last_fatal_log_check_at = Instant::now();
            if let Some(log_path) = startup_log_path {
                let tail = read_startup_log_tail(log_path);
                if log_mentions_fatal_startup_error(&tail) {
                    return Err(format_server_startup_failure_message(
                        base_url,
                        Some("the Browser4 backend reported a fatal error during startup."),
                        &format!("Last readiness probe result: {last_error}"),
                        None,
                        startup_log_path,
                    ));
                }
            }
        }

        let progress_status = match probe_server_state(client, base_url).await {
            ServerState::Ready => return Ok(()),
            ServerState::Starting(error) => {
                last_error = error;
                format_server_wait_progress(&ServerState::Starting(last_error.clone()))
            }
            ServerState::Unreachable(error) => {
                last_error = error;
                format_server_wait_progress(&ServerState::Unreachable(last_error.clone()))
            }
        };

        if progress_mode == StartupProgressMode::Animated {
            let elapsed = start.elapsed().as_secs();
            let remaining = timeout.as_secs().saturating_sub(elapsed);
            // Include the stage-level progress so users can see what phase
            // the server is in (JVM, Spring Boot, MCP tools, browser init).
            // \r returns to column 0; \x1b[K clears to end of line.
            eprint!(
                "\r\x1b[K  {} Starting server... ({}s elapsed, ~{}s remaining) — {}",
                SPINNER[spinner_frame % SPINNER.len()],
                elapsed,
                remaining,
                progress_status
            );
            spinner_frame += 1;
        } else if progress_mode == StartupProgressMode::SingleLine {
            // Non-interactive cold start: no frames, and no per-second lines
            // either — the earlier single "Starting server..." line plus the
            // caller's final "Server ready in Ns" line are the whole story.
        } else if last_progress_log_at.elapsed() >= Duration::from_secs(10) {
            let elapsed = start.elapsed().as_secs();
            let remaining = timeout.as_secs().saturating_sub(elapsed);
            eprintln!(
                "Waiting for Browser4 server at {} ({}s elapsed, ~{}s remaining): {}",
                base_url, elapsed, remaining, progress_status
            );
            last_progress_log_at = Instant::now();
        }

        tokio::time::sleep(readiness_poll_interval(start.elapsed(), timeout)).await;
    }

    Err(format_server_startup_failure_message(
        base_url,
        Some("Browser4 did not become MCP-ready before the startup timeout elapsed."),
        &format!("Last readiness probe result: {last_error}"),
        Some(timeout),
        startup_log_path,
    ))
}

/// How long the first readiness probe waits after the backend was spawned.
///
/// Short by design: the probe is a localhost `GET /actuator/health`, so asking
/// early costs nothing, while a fixed multi-second grace period hides an
/// already-ready backend behind a blind wait (an AOT-accelerated start answers
/// in ~2.2 s).  Capped by the caller's timeout so a tiny budget still works.
fn first_readiness_probe_delay(timeout: Duration) -> Duration {
    SERVER_READY_FIRST_PROBE_DELAY.min(timeout)
}

/// Poll cadence for the readiness loop: fast while the JVM is expected to be
/// binding the port, slower afterwards so a long startup does not spin.
fn readiness_poll_interval(elapsed: Duration, timeout: Duration) -> Duration {
    let cadence = if elapsed < SERVER_READY_FAST_POLL_WINDOW {
        SERVER_READY_FAST_POLL
    } else {
        SERVER_READY_SLOW_POLL
    };
    cadence.min(timeout.saturating_sub(elapsed))
}

/// How the readiness wait renders its progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StartupProgressMode {
    /// Interactive terminal on a cold start: animate the spinner in place.
    Animated,
    /// Non-interactive output (a pipe, a redirect, a CI log, an agent harness
    /// capturing stdout/stderr) on a cold start: print one static
    /// "Starting server..." line and stay quiet until the ready line.  Writing
    /// `\r` / `\x1b[K` frames into a pipe buried the real messages in noise.
    SingleLine,
    /// Warm start: a backend is expected to be up, so no progress line at all.
    Silent,
}

/// Pick the startup-progress rendering mode for one readiness wait.
fn startup_progress_mode(interactive: bool, is_cold_start: bool) -> StartupProgressMode {
    match (interactive, is_cold_start) {
        (true, true) => StartupProgressMode::Animated,
        (false, true) => StartupProgressMode::SingleLine,
        (_, false) => StartupProgressMode::Silent,
    }
}

fn format_server_wait_progress(state: &ServerState) -> String {
    match state {
        ServerState::Ready => "ready".to_string(),
        ServerState::Starting(status) => match truncate_status_for_log(status) {
            message if message.is_empty() => {
                "JVM is starting, waiting for Spring Boot...".to_string()
            }
            message => format!("Spring Boot is UP, waiting for MCP tools ({message})"),
        },
        ServerState::Unreachable(_) => {
            "TCP port not open yet, JVM may still be loading...".to_string()
        }
    }
}

fn truncate_status_for_log(message: &str) -> String {
    const MAX_CHARS: usize = 240;

    let single_line = message.replace(['\r', '\n'], " ").trim().to_string();
    if single_line.chars().count() <= MAX_CHARS {
        return single_line;
    }

    let mut truncated = single_line
        .chars()
        .take(MAX_CHARS.saturating_sub(1))
        .collect::<String>();
    truncated.push('…');
    truncated
}

fn format_server_startup_failure_message(
    base_url: &str,
    summary: Option<&str>,
    details: &str,
    timeout: Option<Duration>,
    startup_log_path: Option<&Path>,
) -> String {
    let mut message = vec!["🛑 Browser4 server startup failed".to_string()];
    message.push(format!("  Server: {base_url}"));

    if let Some(timeout) = timeout {
        message.push(format!("  Timeout: {}s", timeout.as_secs()));
    }

    if let Some(summary) = summary {
        message.push(format!("  Summary: {summary}"));
    }

    let log_tail = startup_log_path.map(read_startup_log_tail);
    let permission_denied = log_tail
        .as_deref()
        .is_some_and(log_mentions_permission_denied);

    let mut suggestions = vec!["inspect the Browser4 startup log for the underlying server error."];
    if timeout.is_some() {
        suggestions.push("retry the command after Browser4 finishes starting.");
    } else {
        suggestions.push("confirm Java/Browser4 dependencies are available, then retry.");
    }
    suggestions.push("common causes: insufficient JVM heap memory, missing native dependencies, port conflicts, an unwritable logs/runtime directory, or a corrupt Browser4 runtime installation.");
    if permission_denied {
        suggestions.push("the startup log shows a denied write to the backend's logs/ directory — set BROWSER4_RUNTIME_DIR (and BROWSER4_CLI_STATE_DIR) to a writable directory, then retry.");
    }

    message.push(String::new());
    message.push("💡 What to try".to_string());
    message.extend(suggestions.into_iter().map(|line| format!("  - {line}")));

    message.push(String::new());
    message.push("🧾 Details".to_string());
    message.push(format!("  {details}"));

    let startup_log_details = format_startup_log_timeout_details(startup_log_path);
    if !startup_log_details.is_empty() {
        message.push(String::new());
        message.push(startup_log_details);
    }

    message.join("\n")
}

fn format_startup_log_timeout_details(startup_log_path: Option<&Path>) -> String {
    let Some(startup_log_path) = startup_log_path else {
        return String::new();
    };

    format!(
        "📄 Browser4 startup log\n  Path: {}\n  Tail:\n{}",
        startup_log_path.display(),
        read_startup_log_tail(startup_log_path)
    )
}

fn read_startup_log_tail(path: &Path) -> String {
    const MAX_LINES: usize = 40;
    const MAX_CHARS: usize = 8_000;

    // Lossy read: backend logs can contain non-UTF-8 bytes (e.g. GBK-encoded
    // OS error messages like `拒绝访问` on Windows). `read_to_string` fails on
    // those, which hid the tail entirely; lossy decoding keeps it visible.
    let contents = match fs::read(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) => return format!("(failed to read startup log: {error})"),
    };
    let lines: Vec<&str> = contents.lines().collect();
    if lines.is_empty() {
        return "(startup log is empty)".to_string();
    }

    let start = lines.len().saturating_sub(MAX_LINES);
    let mut tail = lines[start..].join("\n");
    let tail_char_count = tail.chars().count();
    if tail_char_count > MAX_CHARS {
        tail = format!(
            "...{}",
            tail.chars()
                .skip(tail_char_count - MAX_CHARS)
                .collect::<String>()
        );
    }

    tail
}

/// True when the startup log tail shows the backend could not create its
/// `logs/*.log` files — the signature of a denied write in sandboxes that only
/// allow writes to the workspace. Matching `FileNotFoundException` against a
/// `logs` path (rather than any exception) keeps this specific and avoids
/// flagging unrelated missing-file errors. Both tokens are ASCII in the JVM's
/// log even when the OS message that follows is GBK-encoded (`拒绝访问`).
fn log_mentions_permission_denied(log: &str) -> bool {
    let haystack = log.to_lowercase();
    haystack.contains("filenotfoundexception") && haystack.contains("logs")
}

/// True when the startup log tail shows a fatal error that no amount of
/// waiting will resolve, so the readiness loop should fail fast instead of
/// spinning until its timeout.  Each signature is a specific, common backend
/// failure:
///
/// - a denied write to `logs/*.log` (`log_mentions_permission_denied`);
/// - `APPLICATION FAILED TO START` — Spring Boot's banner for any fatal
///   context-load failure (bad config, unresolvable bean, missing dep);
/// - "Web server failed to start" with `Port .* was already in use` — the
///   classic port-conflict signature Spring Boot logs at startup.
fn log_mentions_fatal_startup_error(log: &str) -> bool {
    let haystack = log.to_lowercase();
    log_mentions_permission_denied(log)
        || haystack.contains("application failed to start")
        || (haystack.contains("web server failed to start")
            && haystack.contains("already in use"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{create_dir_all, write};
    use tempfile::TempDir;

    /// `windows_listening_pid` parses `netstat -ano` instead of paying ~1.2 s
    /// for `Get-NetTCPConnection` twice per start; these cases pin the shapes
    /// netstat actually prints (IPv4, IPv6, established rows, other ports).
    #[test]
    fn parse_netstat_listen_pid_reads_listening_rows() {
        let output = "\
  TCP    0.0.0.0:135            0.0.0.0:0              LISTENING       1020
  TCP    0.0.0.0:8282           0.0.0.0:0              LISTENING       12345
  TCP    127.0.0.1:8282         127.0.0.1:52000        ESTABLISHED     999
  TCP    [::]:8282              [::]:0                 LISTENING       12345
";
        assert_eq!(Some(12345), parse_netstat_listen_pid(output, 8282));
        assert_eq!(None, parse_netstat_listen_pid(output, 9999));
    }

    #[test]
    fn parse_netstat_listen_pid_ignores_established_connections() {
        // A client connection whose *peer* port happens to match must not be
        // mistaken for the listener that owns the port.
        let output = "  TCP    127.0.0.1:52000        127.0.0.1:8282         ESTABLISHED     999\n";
        assert_eq!(None, parse_netstat_listen_pid(output, 8282));
    }

    #[test]
    fn parse_netstat_listen_pid_handles_unbound_ports_and_noise() {
        assert_eq!(None, parse_netstat_listen_pid("", 8282));
        assert_eq!(None, parse_netstat_listen_pid("  UDP    0.0.0.0:8282    *:*    4321\n", 8282));
        assert_eq!(None, parse_netstat_listen_pid("  TCP    0.0.0.0:8282   0.0.0.0:0\n", 8282));
    }

    /// The bundle build drops the plugin modules it never ships; a wrong entry
    /// is a Maven error on every dev rebuild, so the list and its `-pl` shape
    /// are pinned here.
    #[test]
    fn unbundled_plugin_exclusions_are_maven_style_module_paths() {
        let exclusions = unbundled_plugin_exclusions();
        let entries: Vec<&str> = exclusions.split(',').collect();
        assert_eq!(UNBUNDLED_PLUGIN_MODULES.len(), entries.len());
        for (module, entry) in UNBUNDLED_PLUGIN_MODULES.iter().zip(entries) {
            assert_eq!(format!("!{module}"), entry);
            assert!(module.starts_with("browser4-plugins/"), "{module}");
        }
    }

    /// `mvn clean` is only required when a deletion or rename could leave an
    /// orphaned class file behind; ordinary edits must stay incremental.
    #[test]
    fn status_line_removes_code_only_for_deletions_and_renames() {
        assert!(status_line_removes_code(" D browser4-rest/src/main/kotlin/Gone.kt"));
        assert!(status_line_removes_code("D  browser4-rest/src/main/kotlin/Gone.kt"));
        assert!(status_line_removes_code("R  old.kt -> new.kt"));
        assert!(!status_line_removes_code(" M browser4-rest/src/main/kotlin/Edited.kt"));
        assert!(!status_line_removes_code("M  browser4-rest/src/main/kotlin/Edited.kt"));
        assert!(!status_line_removes_code("A  browser4-rest/src/main/kotlin/Added.kt"));
        assert!(!status_line_removes_code("?? browser4-rest/src/main/kotlin/Untracked.kt"));
        assert!(!status_line_removes_code(""));
    }

    /// An unreadable tree (no git, not a repository) must ask for the clean
    /// build rather than trust a status it could not read.
    #[test]
    fn bundle_build_needs_clean_is_conservative_outside_a_repository() {
        let dir = TempDir::new().expect("temp dir");
        assert!(bundle_build_needs_clean(dir.path()));
    }

    /// The backend outlives the CLI invocation, so Windows must not leave it
    /// attached to the console the CLI ran in: closing that console
    /// force-terminates every attached process, which surfaces as
    /// `Process exited early with status exit code: 0xffffffff` and leaves no
    /// trace in the startup log.
    #[cfg(windows)]
    #[test]
    fn backend_launch_detaches_from_the_callers_console() {
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        assert_eq!(
            BACKEND_CREATION_FLAGS & DETACHED_PROCESS,
            DETACHED_PROCESS,
            "the backend must run without the caller's console"
        );
        assert_eq!(
            BACKEND_CREATION_FLAGS & CREATE_NEW_PROCESS_GROUP,
            CREATE_NEW_PROCESS_GROUP,
            "Ctrl+C aimed at the CLI must not reach the backend"
        );
    }

    /// A Windows job object tears down its whole tree when it closes, so a
    /// "detached" backend that stays in the job still dies with the command
    /// that started it. The flag that escapes it must be requested only for a
    /// verified job membership, and a refused breakaway must route to the WMI
    /// fallback.
    #[cfg(windows)]
    #[test]
    fn backend_launch_requests_a_job_breakaway_when_the_cli_is_in_a_job() {
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        // The flag is a Windows constant, not a guess: 0x01000000 is what
        // winbase.h defines and what `CreateProcess` documents.
        assert_eq!(CREATE_BREAKAWAY_FROM_JOB, 0x0100_0000);
        // Membership detection must answer without panicking in either case.
        let membership = windows_job_membership();
        assert!(matches!(
            membership,
            WindowsJobMembership::InJob | WindowsJobMembership::NotInJob
        ));
        // ERROR_ACCESS_DENIED is the only error that means "the job refused".
        let denied = io::Error::from_raw_os_error(ERROR_ACCESS_DENIED);
        assert!(spawn_should_escape_job(true, &denied));
        assert!(!spawn_should_escape_job(false, &denied));
        let other = io::Error::from_raw_os_error(2);
        assert!(!spawn_should_escape_job(true, &other));
    }

    #[test]
    fn windows_quote_arg_matches_the_command_line_convention() {
        // No whitespace or quotes: passed through untouched.
        assert_eq!(windows_quote_arg("-DskipTests"), "-DskipTests");
        // Empty argument must be a pair of quotes, not nothing.
        assert_eq!(windows_quote_arg(""), "\"\"");
        // A path with a space is quoted as a whole.
        assert_eq!(
            windows_quote_arg(r"C:\Program Files\Java\bin\java.exe"),
            "\"C:\\Program Files\\Java\\bin\\java.exe\""
        );
        // A trailing backslash must be doubled so it cannot escape the closing
        // quote (the classic `"C:\dir\"` mistake).
        assert_eq!(windows_quote_arg("C:\\a b\\"), "\"C:\\a b\\\\\"");
        // A literal quote is escaped with a backslash.
        assert_eq!(windows_quote_arg(r#"say "hi""#), "\"say \\\"hi\\\"\"");
    }

    /// The training run must never put a console window on the user's desktop,
    /// and it must still outlive the terminal the CLI ran in.
    ///
    /// It is a *grandchild* (`cmd.exe /d /c training.cmd` → `java.exe`), which
    /// is why `DETACHED_PROCESS` is the wrong flag here: it only strips the
    /// console from `cmd.exe`, and Windows gives a console-subsystem program
    /// started by a console-less parent a fresh console — displayed as a
    /// visible terminal tab for the whole training run. `CREATE_NO_WINDOW`
    /// gives `cmd.exe` a hidden console that the JVM inherits; the two are not
    /// additive (measured: `DETACHED_PROCESS` wins and the window returns), so
    /// this test pins both halves of the decision and then re-checks the real
    /// process tree's console.
    #[cfg(windows)]
    #[test]
    fn aot_training_launch_shows_no_console_window() {
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        assert_eq!(
            AOT_TRAINING_CREATION_FLAGS & CREATE_NO_WINDOW,
            CREATE_NO_WINDOW,
            "the training run must own a console that has no window"
        );
        assert_eq!(
            AOT_TRAINING_CREATION_FLAGS & DETACHED_PROCESS,
            0,
            "DETACHED_PROCESS overrides CREATE_NO_WINDOW and brings the console window back"
        );
        assert_eq!(
            AOT_TRAINING_CREATION_FLAGS & CREATE_NEW_PROCESS_GROUP,
            CREATE_NEW_PROCESS_GROUP,
            "Ctrl+C aimed at the CLI must not reach the training run"
        );
        assert_eq!(
            AOT_TRAINING_CREATION_FLAGS & CREATE_BELOW_NORMAL_PRIORITY_CLASS,
            CREATE_BELOW_NORMAL_PRIORITY_CLASS,
            "training must not compete with the server launch"
        );

        let report = run_aot_console_probe();
        assert!(
            report.contains("hwnd=0") && report.contains("visible=0"),
            "the training process tree must not own a visible console, got: {report}"
        );
    }

    /// Env var that turns the test binary into the console probe of
    /// [`run_aot_console_probe`]; unset during a normal suite run.
    #[cfg(windows)]
    const AOT_CONSOLE_PROBE_ENV: &str = "BROWSER4_AOT_CONSOLE_PROBE_OUT";

    /// Grandchild half of [`aot_training_launch_shows_no_console_window`]:
    /// report the console this process was given. It is re-invoked through the
    /// same `cmd.exe` wrapper shape [`spawn_aot_training`] uses, so the console
    /// Windows hands it is the one the training JVM would get.
    #[cfg(windows)]
    #[test]
    fn aot_training_console_probe_child() {
        let Ok(report_path) = std::env::var(AOT_CONSOLE_PROBE_ENV) else {
            // Normal suite run: this only exists to be re-invoked as a probe.
            return;
        };
        let (hwnd, visible) = current_console_window();
        write(
            &report_path,
            format!("hwnd={hwnd}\nvisible={}\n", u8::from(visible)),
        )
        .expect("write console probe report");
    }

    /// Console window handle of this process and whether Windows shows it.
    /// `(0, false)` means "attached to a console that has no window", which is
    /// what `CREATE_NO_WINDOW` creates and what the training run must use.
    #[cfg(windows)]
    fn current_console_window() -> (isize, bool) {
        extern "system" {
            fn GetConsoleWindow() -> *mut core::ffi::c_void;
        }
        #[link(name = "user32")]
        extern "system" {
            fn IsWindowVisible(hwnd: *mut core::ffi::c_void) -> i32;
        }

        // SAFETY: both calls only take or return handles; no pointer is
        // dereferenced.
        unsafe {
            let hwnd = GetConsoleWindow();
            let visible = !hwnd.is_null() && IsWindowVisible(hwnd) != 0;
            (hwnd as isize, visible)
        }
    }

    /// Run the real training process tree — `cmd.exe /d /c wrapper.cmd` with
    /// [`AOT_TRAINING_CREATION_FLAGS`], wrapper → console probe — and return
    /// the probe's report.
    #[cfg(windows)]
    fn run_aot_console_probe() -> String {
        let exe = std::env::current_exe().expect("path of the test binary");
        let dir = TempDir::new().expect("probe temp dir");
        let report_path = dir.path().join("console.txt");
        let wrapper = dir.path().join("probe.cmd");
        write(
            &wrapper,
            format!(
                "@echo off\r\nset \"{env}={report}\"\r\n\"{exe}\" --exact daemon::tests::aot_training_console_probe_child\r\n",
                env = AOT_CONSOLE_PROBE_ENV,
                report = report_path.display(),
                exe = exe.display()
            ),
        )
        .expect("write probe wrapper");

        let mut cmd = Command::new("cmd.exe");
        cmd.arg("/d").arg("/c").arg(&wrapper).stdin(Stdio::null());
        // Same stdio shape as `spawn_aot_training`: both streams go to a log
        // file, so a regression cannot hide behind a different redirect.
        let log_path = dir.path().join("probe.log");
        match fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&log_path)
        {
            Ok(log) => {
                let stderr = log.try_clone().expect("clone the probe log handle");
                cmd.stdout(Stdio::from(log));
                cmd.stderr(Stdio::from(stderr));
            }
            Err(_) => {
                cmd.stdout(Stdio::null());
                cmd.stderr(Stdio::null());
            }
        }
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(AOT_TRAINING_CREATION_FLAGS);
        }
        let mut child = cmd.spawn().expect("spawn the training-shaped tree");

        let mut report = String::new();
        for _ in 0..600 {
            if let Ok(text) = fs::read_to_string(&report_path) {
                report = text;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
        // The reported failure used to be only "the probe did not run", which said nothing about
        // *why* (a spawn failure, a panicking probe child and a slow machine looked alike). The
        // probe's own log is the evidence; it is small and lives in the temp dir.
        let probe_log = fs::read_to_string(&log_path).unwrap_or_default();
        assert!(
            !report.is_empty(),
            "the console probe did not run; probe log:\n{probe_log}"
        );
        report
    }

    /// The wrapper is the only place that sees the training exit code, so the
    /// commit has to be conditional — on both the exit code and the output
    /// size (the JVM exits 0 even when it cannot write the cache) — and has to
    /// target the final cache name.
    #[cfg(windows)]
    #[test]
    fn aot_training_wrapper_commits_only_on_success() {
        let script = aot_training_script_contents(
            std::path::Path::new(r"C:\Program Files\Java\jdk\bin\java.exe"),
            std::path::Path::new(r"C:\Users\me\.browser4\aot-cache"),
        );
        assert!(script.contains("if errorlevel 1 exit /b 1"));
        assert!(
            script.contains(&format!(
                "if %AOT_OUTPUT_BYTES% LSS {} exit /b 1",
                AOT_CACHE_MIN_COMMIT_BYTES
            )),
            "a zero-length or failed write must not be promoted to app.aot"
        );
        assert!(script.contains("move /y \"app.aot.tmp\" \"app.aot\""));
        assert!(script.contains("@training-args.txt"));
    }

    /// A state dir taken from `BROWSER4_CLI_STATE_DIR` is canonicalized to a
    /// verbatim `\\?\` path, and `cmd.exe` refuses that as its current
    /// directory ("CMD does not support UNC paths as current directories"): the
    /// wrapper then exits at the `cd` line and the JVM never starts, so the
    /// cache is silently never trained.  The wrapper must embed plain paths.
    #[cfg(windows)]
    #[test]
    fn aot_training_wrapper_strips_the_verbatim_state_dir_prefix() {
        let script = aot_training_script_contents(
            std::path::Path::new(r"\\?\C:\Program Files\Java\jdk\bin\java.exe"),
            std::path::Path::new(r"\\?\C:\Users\me\.browser4\aot-cache"),
        );
        assert!(
            !script.contains(r"\\?\"),
            "cmd.exe cannot cd into a verbatim path, got: {script}"
        );
        assert!(
            script.contains("cd /d \"C:\\Users\\me\\.browser4\\aot-cache\""),
            "the cache dir must stay a plain, quoted Windows path, got: {script}"
        );
        assert!(
            script.contains("\"C:\\Program Files\\Java\\jdk\\bin\\java.exe\" @training-args.txt"),
            "the java path must stay quoted and plain, got: {script}"
        );
    }

    /// The prefix strip has to keep native separators (the wrapper is a batch
    /// file) and restore a UNC path instead of leaving a half-stripped `//`.
    #[cfg(windows)]
    #[test]
    fn plain_windows_path_text_strips_verbatim_prefixes() {
        assert_eq!(
            plain_windows_path_text(r"\\?\C:\Users\me\.browser4"),
            r"C:\Users\me\.browser4"
        );
        assert_eq!(
            plain_windows_path_text(r"\\?\UNC\server\share\dir"),
            r"\\server\share\dir"
        );
        assert_eq!(
            plain_windows_path_text(r"C:\Users\me\.browser4"),
            r"C:\Users\me\.browser4"
        );
    }

    /// The WMI path must not leave a terminal window on the user's desktop.
    /// `Win32_Process.Create` allocates a console for the console-application
    /// backend and the default terminal host displays it, so the script has to
    /// pass `Win32_ProcessStartup` with `ShowWindow = SW_HIDE`.
    #[cfg(windows)]
    #[test]
    fn wmi_create_script_hides_the_backend_console_window() {
        let script = windows_wmi_create_script(
            r#""C:\Program Files\Java\bin\java.exe" -cp app.jar Main"#,
            Path::new(r"C:\work"),
            true,
        );
        assert!(
            script.contains("ProcessStartupInformation = $startup"),
            "the backend must be created with a startup-info block, got: {script}"
        );
        assert!(
            script.contains("Win32_ProcessStartup") && script.contains("ShowWindow = [uint16]0"),
            "the startup info must request a hidden window (SW_HIDE), got: {script}"
        );
        assert!(
            script.contains(r#"CommandLine = '"C:\Program Files\Java\bin\java.exe" -cp app.jar Main'"#),
            "the command line must still be carried verbatim, got: {script}"
        );
    }

    /// The fallback script must be the pre-hiding behaviour: no startup info at
    /// all, so a provider that rejects `ProcessStartupInformation` still creates
    /// the backend.
    #[cfg(windows)]
    #[test]
    fn wmi_create_script_fallback_omits_the_startup_info() {
        let script = windows_wmi_create_script(
            r#""C:\Program Files\Java\bin\java.exe" -cp app.jar Main"#,
            Path::new(r"C:\work"),
            false,
        );
        assert!(
            !script.contains("ProcessStartupInformation") && !script.contains("Win32_ProcessStartup"),
            "the fallback must not mention startup info, got: {script}"
        );
        assert!(
            script.contains(r#"CommandLine = '"C:\Program Files\Java\bin\java.exe" -cp app.jar Main'"#),
            "the fallback must create the same command line, got: {script}"
        );
        assert!(
            script.contains("CurrentDirectory = 'C:\\work'"),
            "the fallback must keep the working directory, got: {script}"
        );
    }

    /// The fallback must actually run when the hidden attempt fails: a script
    /// that always fails plays the hidden attempt, a live console-free process
    /// plays the backend created by the plain attempt (see
    /// `console_free_sleeper` — a console-app payload here pops a real terminal
    /// window on every test run, because the plain script carries no
    /// `Win32_ProcessStartup`).
    #[cfg(windows)]
    #[test]
    fn wmi_create_fallback_creates_the_backend_after_a_hidden_attempt_failure() {
        let temp = tempfile::TempDir::new().expect("temp dir");
        let startup_log_path = temp.path().join("startup.log");
        std::fs::write(&startup_log_path, "").expect("startup log");

        let failing_script =
            "$ErrorActionPreference = 'Stop'; [Console]::Error.Write('simulated rejection'); exit 1";
        let plain_script = windows_wmi_create_script(
            &console_free_sleeper(temp.path()),
            temp.path(),
            false,
        );
        let pid = run_wmi_create_with_fallback(failing_script, &plain_script, Some(&startup_log_path))
            .expect("the plain attempt must create the backend after the hidden one fails");

        assert!(
            windows_pid_is_alive(pid),
            "the fallback-created backend surrogate (pid {pid}) must be running"
        );
        let log = std::fs::read_to_string(&startup_log_path).expect("read startup log");
        assert!(
            log.contains("retrying") && log.contains("simulated rejection"),
            "the startup log must explain the fallback and its cause, got: {log}"
        );

        let _ = Command::new("taskkill")
            .args(["/F", "/PID", &pid.to_string()])
            .output();
    }

    /// When both attempts fail, the error must surface the fallback's cause and
    /// keep the hidden attempt's cause for diagnosis.
    #[cfg(windows)]
    #[test]
    fn wmi_create_fallback_reports_both_causes_when_every_attempt_fails() {
        let temp = tempfile::TempDir::new().expect("temp dir");
        let startup_log_path = temp.path().join("startup.log");
        std::fs::write(&startup_log_path, "").expect("startup log");

        let hidden_script =
            "$ErrorActionPreference = 'Stop'; [Console]::Error.Write('hidden rejected'); exit 1";
        let plain_script =
            "$ErrorActionPreference = 'Stop'; [Console]::Error.Write('plain rejected'); exit 1";
        let error = run_wmi_create_with_fallback(hidden_script, plain_script, Some(&startup_log_path))
            .expect_err("both attempts failing must be an error");
        let message = error.to_string();
        assert!(
            message.contains("plain rejected") && message.contains("hidden rejected"),
            "the error must carry both causes, got: {message}"
        );
    }

    /// Sets `BROWSER4_WINDOWS_BACKEND_SPAWN` for one test and restores the
    /// previous value on drop (including panic unwinding), so the
    /// process-global override cannot leak into a later test.  Hold
    /// `lock_env_mutex` for as long as the guard lives.
    #[cfg(windows)]
    struct BackendSpawnOverride {
        previous: Option<String>,
    }

    #[cfg(windows)]
    impl BackendSpawnOverride {
        /// Force the host class: `"wmi"` = tree-killing host, `"spawn"` = normal.
        fn set(value: &str) -> Self {
            let previous = env::var("BROWSER4_WINDOWS_BACKEND_SPAWN").ok();
            unsafe { env::set_var("BROWSER4_WINDOWS_BACKEND_SPAWN", value) };
            Self { previous }
        }
    }

    #[cfg(windows)]
    impl Drop for BackendSpawnOverride {
        fn drop(&mut self) {
            match &self.previous {
                Some(value) => unsafe { env::set_var("BROWSER4_WINDOWS_BACKEND_SPAWN", value) },
                None => unsafe { env::remove_var("BROWSER4_WINDOWS_BACKEND_SPAWN") },
            }
        }
    }

    /// Snapshots every environment input of
    /// `windows_host_tree_kills_shell_descendants` and restores it on drop.
    /// Hold `lock_env_mutex` for as long as it lives.
    #[cfg(windows)]
    struct SpawnDetectionEnv {
        override_value: Option<String>,
        toolhost_ipc: Option<std::ffi::OsString>,
        toolhost_runtime: Option<std::ffi::OsString>,
    }

    #[cfg(windows)]
    impl SpawnDetectionEnv {
        fn capture() -> Self {
            Self {
                override_value: env::var("BROWSER4_WINDOWS_BACKEND_SPAWN").ok(),
                toolhost_ipc: env::var_os("TOOLHOST_IPC_NAME"),
                toolhost_runtime: env::var_os("TOOLHOST_RUNTIME_MODE"),
            }
        }

        /// Start the test from a normal host: no override, no markers.
        fn clear(&self) {
            for key in [
                "BROWSER4_WINDOWS_BACKEND_SPAWN",
                "TOOLHOST_IPC_NAME",
                "TOOLHOST_RUNTIME_MODE",
            ] {
                unsafe { env::remove_var(key) };
            }
        }
    }

    #[cfg(windows)]
    impl Drop for SpawnDetectionEnv {
        fn drop(&mut self) {
            match &self.override_value {
                Some(value) => unsafe { env::set_var("BROWSER4_WINDOWS_BACKEND_SPAWN", value) },
                None => unsafe { env::remove_var("BROWSER4_WINDOWS_BACKEND_SPAWN") },
            }
            match &self.toolhost_ipc {
                Some(value) => unsafe { env::set_var("TOOLHOST_IPC_NAME", value) },
                None => unsafe { env::remove_var("TOOLHOST_IPC_NAME") },
            }
            match &self.toolhost_runtime {
                Some(value) => unsafe { env::set_var("TOOLHOST_RUNTIME_MODE", value) },
                None => unsafe { env::remove_var("TOOLHOST_RUNTIME_MODE") },
            }
        }
    }

    /// The WMI decision gate: `BROWSER4_WINDOWS_BACKEND_SPAWN` wins over the
    /// Trae toolhost markers, and a host with neither is a normal one.
    ///
    /// A GitHub runner is that normal host, which is why the process-level test
    /// below pins the host class instead of trusting the ambient environment:
    /// plain hosts keep the `CreateProcess` path (`LaunchedBackend::Child`) and
    /// only tree-killing shells get the WMI provider.
    #[cfg(windows)]
    #[test]
    fn windows_backend_spawn_override_selects_the_host_class() {
        let _env_guard = lock_env_mutex();
        let saved = SpawnDetectionEnv::capture();
        saved.clear();

        assert!(
            !windows_host_tree_kills_shell_descendants(),
            "a host with no override and no toolhost marker must keep the plain spawn path"
        );

        // The documented override forces a class whatever the markers say; the
        // value is trimmed and matched case-insensitively.
        let forced = BackendSpawnOverride::set(" WMI ");
        assert!(windows_host_tree_kills_shell_descendants());
        drop(forced);

        // A Trae toolhost shell is detected from its markers...
        unsafe { env::set_var("TOOLHOST_IPC_NAME", "toolhost-pipe") };
        assert!(
            windows_host_tree_kills_shell_descendants(),
            "TOOLHOST_IPC_NAME marks a host that reaps its descendants"
        );
        // ...while `spawn` still beats them, for a user whose host does not.
        let plain = BackendSpawnOverride::set("spawn");
        assert!(
            !windows_host_tree_kills_shell_descendants(),
            "BROWSER4_WINDOWS_BACKEND_SPAWN=spawn must beat the toolhost marker"
        );
        drop(plain);

        // An unrecognised override value is not a decision: the markers decide.
        unsafe { env::remove_var("TOOLHOST_IPC_NAME") };
        let unknown = BackendSpawnOverride::set("maybe");
        assert!(!windows_host_tree_kills_shell_descendants());
        unsafe { env::set_var("TOOLHOST_RUNTIME_MODE", "local") };
        assert!(
            windows_host_tree_kills_shell_descendants(),
            "TOOLHOST_RUNTIME_MODE marks a host that reaps its descendants"
        );
        drop(unknown);
    }

    /// Hostile hosts (AI-agent shell tools) reap the whole descendant tree by
    /// walking `ParentProcessId` when the command ends — no job object involved,
    /// so `IsProcessInJob` reports 0 and the old breakaway escape never fired.
    /// `spawn_backend_command` therefore creates the backend through
    /// `Win32_Process.Create` (parent = WmiPrvSE.exe, outside the caller's
    /// tree) for exactly those hosts and takes the plain `Command::spawn` path
    /// everywhere else — see `windows_host_tree_kills_shell_descendants`.
    ///
    /// The host class is pinned with the documented override rather than read
    /// from the ambient environment: a GitHub Windows runner carries no toolhost
    /// marker, so the gate correctly picks the plain path there — which is why
    /// asserting an unconditional `Detached` used to fail on CI while the
    /// production behaviour was right.
    ///
    /// Real processes, no Java needed: a `ping` plays the backend, another
    /// `ping` plays a plainly-spawned tree member, and `taskkill /T /F` plays
    /// the hostile host. The plain member must die; the WMI-created surrogate
    /// must survive it.
    #[cfg(windows)]
    #[test]
    fn wmi_spawned_backend_survives_a_hostile_process_tree_kill() {
        let _env_guard = lock_env_mutex();
        let _spawn_override = BackendSpawnOverride::set("wmi");
        let temp = tempfile::TempDir::new().expect("temp dir");
        let startup_log_path = temp.path().join("startup.log");
        std::fs::write(&startup_log_path, "").expect("startup log");

        // 1. The production entry point must take the WMI path for a
        //    tree-killing host.
        let mut backend_command = Command::new("ping");
        backend_command.args(["-n", "30", "127.0.0.1"]);
        let launched = spawn_backend_command(
            &mut backend_command,
            /* in_windows_job = */ false,
            temp.path(),
            &startup_log_path,
        )
        .expect("WMI spawn must succeed");
        let backend_pid = match launched {
            LaunchedBackend::Detached { pid } => pid,
            LaunchedBackend::Child(_) => panic!(
                "spawn_backend_command must create the backend through \
                 Win32_Process.Create on Windows (LaunchedBackend::Detached); \
                 a plain Command::spawn dies with the host's process tree"
            ),
        };
        assert!(
            windows_pid_is_alive(backend_pid),
            "the WMI-spawned backend surrogate (pid {backend_pid}) must be running"
        );
        let log = std::fs::read_to_string(&startup_log_path).expect("read startup log");
        assert!(
            log.contains(&format!(
                "Win32_Process.Create created the backend with pid {backend_pid}"
            )),
            "the startup log must record the WMI creation, got: {log}"
        );

        // 2. The WMI-created process must sit outside this process tree: its
        //    parent is WmiPrvSE.exe, not this test process.
        assert_ne!(
            windows_parent_pid(backend_pid),
            std::process::id(),
            "the backend surrogate's parent must be WmiPrvSE (outside the caller's tree)"
        );

        // 3. A plainly spawned process shares the caller's tree.
        let mut tree_member = Command::new("ping")
            .args(["-n", "30", "127.0.0.2"])
            .spawn()
            .expect("plain spawn");
        let tree_member_pid = tree_member.id();

        // 4. The hostile host reaps the caller's tree (taskkill /T walks the
        //    same ParentProcessId chain it walks).
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &tree_member_pid.to_string()])
            .output();
        let _ = tree_member.wait();
        assert!(
            !windows_pid_is_alive(tree_member_pid),
            "the plainly spawned tree member (pid {tree_member_pid}) must die with the tree kill"
        );
        assert!(
            windows_pid_is_alive(backend_pid),
            "the WMI-spawned backend surrogate (pid {backend_pid}) must survive \
             the tree kill that claimed the plainly spawned process"
        );

        // 5. Cleanup. If an assert above panicked this never runs — every
        //    surrogate is a 30-second ping that terminates itself.
        let _ = Command::new("taskkill")
            .args(["/F", "/PID", &backend_pid.to_string()])
            .output();
    }

    /// #638: the background auto-update agent is a long-lived child too, and it
    /// used a plain `spawn()` — so the prefetch download was killed with the
    /// command's descendant tree in exactly the hosts above. Asserting the
    /// shared escape (`spawn_outside_host_tree`) keeps the updater out of that
    /// tree, and that the process outlives a tree kill that claims a plainly
    /// spawned sibling.
    ///
    /// `ping` plays the agent; the host class is pinned with the documented
    /// override because a GitHub runner carries no toolhost marker.
    #[cfg(windows)]
    #[test]
    fn wmi_spawned_child_outside_host_tree_survives_a_process_tree_kill() {
        let _env_guard = lock_env_mutex();
        let _spawn_override = BackendSpawnOverride::set("wmi");
        let temp = tempfile::TempDir::new().expect("temp dir");

        let mut agent_command = Command::new("ping");
        agent_command
            .args(["-n", "30", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let agent_pid = spawn_outside_host_tree(&mut agent_command, temp.path(), None)
            .expect("WMI spawn must succeed");
        assert!(
            windows_pid_is_alive(agent_pid),
            "the WMI-created child (pid {agent_pid}) must be running"
        );
        assert_ne!(
            windows_parent_pid(agent_pid),
            std::process::id(),
            "the child's parent must be WmiPrvSE (outside the caller's tree)"
        );

        // A plainly spawned sibling shares this process's tree and dies with it.
        let mut tree_member = Command::new("ping")
            .args(["-n", "30", "127.0.0.2"])
            .spawn()
            .expect("plain spawn");
        let tree_member_pid = tree_member.id();
        let _ = Command::new("taskkill")
            .args(["/T", "/F", "/PID", &tree_member_pid.to_string()])
            .output();
        let _ = tree_member.wait();
        assert!(
            !windows_pid_is_alive(tree_member_pid),
            "the plainly spawned tree member (pid {tree_member_pid}) must die with the tree kill"
        );
        assert!(
            windows_pid_is_alive(agent_pid),
            "the WMI-created child (pid {agent_pid}) must survive the tree kill that \
             claimed the plainly spawned process"
        );

        // Cleanup; a panicking assert above leaves only a 30-second ping behind.
        let _ = Command::new("taskkill")
            .args(["/F", "/PID", &agent_pid.to_string()])
            .output();
    }

    /// `Win32_Process.Create` inherits no std handles, so a WMI-created child
    /// with a log file must get an explicit `cmd /c ... >> log 2>&1` redirect.
    /// The `loop` workers rely on that per-loop log (`#638` follow-up).
    #[cfg(windows)]
    #[test]
    fn wmi_spawned_child_redirects_its_output_to_the_requested_log() {
        let _env_guard = lock_env_mutex();
        let _spawn_override = BackendSpawnOverride::set("wmi");
        let temp = tempfile::TempDir::new().expect("temp dir");
        let log_path = temp.path().join("child.log");
        std::fs::write(&log_path, "").expect("create the log file");

        let mut child = Command::new("cmd");
        child
            .args(["/c", "echo", "wmi-log-line"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        spawn_outside_host_tree(&mut child, temp.path(), Some(&log_path))
            .expect("WMI spawn must succeed");

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        loop {
            let logged = std::fs::read_to_string(&log_path).unwrap_or_default();
            if logged.contains("wmi-log-line") {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the WMI-created child wrote nothing to {}: {logged:?}",
                log_path.display()
            );
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }

    /// `true` while the pid is a live process, via `tasklist` (fast, no WMI).
    #[cfg(windows)]
    fn windows_pid_is_alive(pid: u32) -> bool {
        let output = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
            .output()
            .expect("tasklist must be available on Windows");
        String::from_utf8_lossy(&output.stdout).contains(&format!("\"{pid}\""))
    }

    /// Command line for a surrogate process that owns **no console**.
    ///
    /// `Win32_Process.Create` allocates a console for a console-subsystem child
    /// and the default terminal host (Windows Terminal on current Windows) hands
    /// that console a window. A surrogate therefore has to be GUI-subsystem,
    /// otherwise every `cargo test` run of a test that creates a process
    /// *without* `Win32_ProcessStartup` pops a terminal tab on the developer's
    /// desktop for the surrogate's whole lifetime — the exact noise
    /// `windows_wmi_create_script(.., hide_console = true)` exists to avoid in
    /// production. What such a test needs to prove is that
    /// `Win32_Process.Create` still creates a live process when the startup
    /// info is absent, not that a console app can be started.
    ///
    /// `wscript.exe` is GUI-subsystem and `//B` runs the script in batch mode
    /// without dialogs, so a `WScript.Sleep` gives the surrogate the lifetime
    /// the liveness assertion needs and never puts a window on the desktop. The
    /// script lives in the caller's temp dir, so it disappears with it.
    ///
    /// A host without a script engine (`wscript.exe` missing) fails this loudly
    /// through `Win32_Process.Create`'s non-zero return value rather than
    /// silently skipping the assertion.
    #[cfg(windows)]
    fn console_free_sleeper(dir: &Path) -> String {
        let script_path = dir.join("wmi-sleeper.vbs");
        std::fs::write(&script_path, "WScript.Sleep 20000\n")
            .expect("write the console-free sleeper script");
        format!("wscript //B \"{}\"", script_path.display())
    }

    /// The parent pid of a live process via WMI; `0` when it cannot be read.
    #[cfg(windows)]
    fn windows_parent_pid(pid: u32) -> u32 {
        windows_parent_process_id(pid)
    }

    /// Acquire the shared environment lock, tolerating a poisoned lock from a
    /// previous test panic.  This prevents a single assertion failure from
    /// cascading into 18 `PoisonError` failures across other tests.
    ///
    /// The lock is shared with the rest of the crate's tests (`crate::test_env`), so a
    /// key touched by two different modules cannot be raced either.
    fn lock_env_mutex() -> crate::test_env::EnvLock {
        crate::test_env::lock()
    }

    /// Drop-based guard that isolates `BROWSER4_RUNTIME_DIR` and
    /// `BROWSER4_CLI_STATE_DIR` for a single test.  On drop (including
    /// panic unwinding) the original env-var values are restored, so a
    /// panicked test can never leak its temp-directory paths into
    /// subsequent tests.
    struct TestEnvGuard {
        prev_runtime: Option<String>,
        prev_state: Option<String>,
    }

    impl TestEnvGuard {
        fn lock(tmp: &Path) -> Self {
            let prev_runtime = env::var("BROWSER4_RUNTIME_DIR").ok();
            let prev_state = env::var("BROWSER4_CLI_STATE_DIR").ok();
            // Pre-create the directories so that `resolve_runtime_data_dir`
            // and `resolve_default_state_dir` can canonicalize the paths
            // consistently across calls (canonicalize fails on nonexistent
            // paths and falls back to the raw string, which may differ in
            // format from the canonicalised form on Windows).
            let runtime_dir = tmp.join("runtime-data");
            let state_dir = tmp.join("state");
            let _ = fs::create_dir_all(&runtime_dir);
            let _ = fs::create_dir_all(&state_dir);
            unsafe {
                env::set_var("BROWSER4_RUNTIME_DIR", runtime_dir.as_os_str());
                env::set_var("BROWSER4_CLI_STATE_DIR", state_dir.as_os_str());
            }
            Self {
                prev_runtime,
                prev_state,
            }
        }
    }

    impl Drop for TestEnvGuard {
        fn drop(&mut self) {
            match &self.prev_runtime {
                Some(v) => unsafe { env::set_var("BROWSER4_RUNTIME_DIR", v) },
                None => unsafe { env::remove_var("BROWSER4_RUNTIME_DIR") },
            }
            match &self.prev_state {
                Some(v) => unsafe { env::set_var("BROWSER4_CLI_STATE_DIR", v) },
                None => unsafe { env::remove_var("BROWSER4_CLI_STATE_DIR") },
            }
        }
    }

    fn test_temp_dir() -> TempDir {
        let root = std::env::temp_dir()
            .join("browser4")
            .join("browser4-cli")
            .join("daemon-tests");
        create_dir_all(&root).unwrap();
        tempfile::Builder::new()
            .prefix("daemon-")
            .tempdir_in(&root)
            .unwrap()
    }

    fn sample_launch_spec() -> ServerLaunchSpec {
        ServerLaunchSpec {
            kind: ServerLaunchKind::Jar,
            program: PathBuf::from("program"),
            args: vec!["arg1".to_string(), "arg2".to_string()],
            working_dir: PathBuf::from("."),
            registry_target: PathBuf::from("registry-target"),
            description: String::from("desc"),
            version: Some("local".to_string()),
        }
    }

    fn create_browser4_root(tmp: &TempDir) -> PathBuf {
        let root = tmp.path().join("Browser4");
        create_dir_all(root.join("cli").join("browser4-cli")).unwrap();
        write(root.join("ROOT.md"), "# Browser4\n").unwrap();
        write(root.join("VERSION"), "0.1.0\n").unwrap();
        write(root.join("pom.xml"), "<project />").unwrap();
        write(
            root.join("cli").join("browser4-cli").join("Cargo.toml"),
            "[package]\nname = \"browser4-cli\"\n",
        )
        .unwrap();
        root
    }

    #[test]
    fn test_find_browser4_root() {
        let root = find_browser4_root().unwrap();
        // println!("{:?}", root);
        assert!(root.join("ROOT.md").exists());
    }

    /// `b4.run` must execute the CLI that launched this backend, not whatever
    /// older binary the runtime bundle happens to ship.
    #[test]
    fn test_launch_command_pins_the_cli_binary_for_b4_run() {
        let spec = sample_launch_spec();
        let prepared = command_for_launch_spec(&spec).unwrap();

        let pinned = prepared
            .command
            .get_envs()
            .find(|(key, _)| *key == std::ffi::OsStr::new(CLI_BIN_ENV))
            .and_then(|(_, value)| value)
            .map(std::path::PathBuf::from)
            .expect("BROWSER4_CLI_BIN must be set on the backend launch command");

        let current = std::env::current_exe().expect("current exe");
        let normalize = |p: &std::path::Path| {
            p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
        };
        assert_eq!(
            normalize(&pinned),
            normalize(&current),
            "b4.run's CLI must be the binary that launched the backend"
        );
    }

    /// The managed-process registry must point at the process that OWNS the
    /// listening port, not at the launcher's last descendant: once the JVM has
    /// spawned children (headless Chrome, helpers), that descendant dies, the port
    /// stops looking "managed", and the next command allocates the NEXT dev port,
    /// starting a second backend with its own browser.
    #[test]
    fn test_managed_server_pid_prefers_the_port_owner() {
        assert_eq!(
            pick_managed_server_pid(100, Some(200), Some(300)),
            200,
            "the port owner is authoritative"
        );
        assert_eq!(
            pick_managed_server_pid(100, None, Some(300)),
            300,
            "before the port is bound the descendant heuristic still applies"
        );
        assert_eq!(
            pick_managed_server_pid(100, None, None),
            100,
            "no probe resolves: fall back to the launcher itself"
        );
    }

    #[test]
    fn test_find_browser4_root_prefers_invocation_env_dir() {
        let _env_guard = lock_env_mutex(); // serialize ROOT_SEARCH_START_DIR_ENV manipulation
        let tmp = test_temp_dir();
        let root = create_browser4_root(&tmp);
        let nested = root.join("cli").join("browser4-cli");

        unsafe {
            env::set_var(ROOT_SEARCH_START_DIR_ENV, nested.as_os_str());
        }
        let detected = find_browser4_root();
        unsafe {
            env::remove_var(ROOT_SEARCH_START_DIR_ENV);
        }

        assert_eq!(detected, Some(root));
    }

    #[test]
    fn test_collect_jvm_opts_injects_agent_workspace_from_repo_root() {
        let _env_guard = lock_env_mutex(); // serialize BROWSER4_SERVER_OPTS / ROOT_SEARCH_START_DIR_ENV manipulation
        let tmp = test_temp_dir();
        let root = create_browser4_root(&tmp);

        // Isolate the env vars this function reads so parallel tests cannot
        // pollute the result.
        let prev_server_opts = env::var(BROWSER4_SERVER_OPTS_ENV).ok();
        let prev_search_start = env::var(ROOT_SEARCH_START_DIR_ENV).ok();
        unsafe {
            env::set_var(ROOT_SEARCH_START_DIR_ENV, root.join("cli").join("browser4-cli").as_os_str());
            env::remove_var(BROWSER4_SERVER_OPTS_ENV);
        }
        let (jvm_opts, _) = collect_jvm_opts_and_program_args();
        unsafe {
            match prev_server_opts {
                Some(v) => env::set_var(BROWSER4_SERVER_OPTS_ENV, v),
                None => env::remove_var(BROWSER4_SERVER_OPTS_ENV),
            }
            match prev_search_start {
                Some(v) => env::set_var(ROOT_SEARCH_START_DIR_ENV, v),
                None => env::remove_var(ROOT_SEARCH_START_DIR_ENV),
            }
        }

        // P1.4: the server must be pinned to the repo root the CLI was invoked
        // from, so its coding workspace cannot drift onto a sibling worktree.
        let expected = format!(
            "-Dbrowser4.agent.workspace={}",
            normalize_jvm_windows_path_text(&root.to_string_lossy())
        );
        assert!(
            jvm_opts.iter().any(|o| *o == expected),
            "expected {expected} in jvm opts: {jvm_opts:?}"
        );
    }

    #[test]
    fn test_collect_jvm_opts_scopes_the_sdk_temp_tree_to_the_workspace() {
        let _env_guard = lock_env_mutex();
        let prev_server_opts = env::var(BROWSER4_SERVER_OPTS_ENV).ok();
        unsafe {
            env::set_var(BROWSER4_SERVER_OPTS_ENV, "-Dapp.tmp.base.dir=/custom/tmp");
        }
        let (jvm_opts, _) = collect_jvm_opts_and_program_args();
        unsafe {
            match prev_server_opts {
                Some(v) => env::set_var(BROWSER4_SERVER_OPTS_ENV, v),
                None => env::remove_var(BROWSER4_SERVER_OPTS_ENV),
            }
        }

        // Development mode off (or preparation failed) — nothing to scope.
        let Some(app_data) = workspace_app_data_dir() else {
            return;
        };
        let expected = format!(
            "-Dapp.tmp.base.dir={}",
            normalize_jvm_windows_path_text(&app_data.join("tmp").to_string_lossy())
        );
        let auto = jvm_opts
            .iter()
            .position(|o| *o == expected)
            .unwrap_or_else(|| {
                panic!("expected {expected} in jvm opts: {jvm_opts:?}");
            });

        // `AppPaths.CONTEXT_BASE_DIR` derives from this property, so scoping it
        // is what keeps two checkouts from sharing `%TEMP%/browser4-<user>` —
        // and therefore from reusing each other's Chrome and session UUID.
        // The user's BROWSER4_SERVER_OPTS value comes last: Java keeps the last
        // -D for a key, so an explicit override still wins.
        let user_override = jvm_opts
            .iter()
            .position(|o| o == "-Dapp.tmp.base.dir=/custom/tmp")
            .expect("user -Dapp.tmp.base.dir must be present");
        assert!(
            auto < user_override,
            "injected app.tmp.base.dir must precede the user override: {jvm_opts:?}"
        );
    }

    #[test]
    fn test_collect_jvm_opts_pins_the_knowledge_store_outside_the_runtime_bundle() {
        let _env_guard = lock_env_mutex();
        let prev_server_opts = env::var(BROWSER4_SERVER_OPTS_ENV).ok();
        unsafe {
            env::set_var(BROWSER4_SERVER_OPTS_ENV, "-Dknowledge.dir=/custom/knowledge");
        }
        let (jvm_opts, _) = collect_jvm_opts_and_program_args();
        unsafe {
            match prev_server_opts {
                Some(v) => env::set_var(BROWSER4_SERVER_OPTS_ENV, v),
                None => env::remove_var(BROWSER4_SERVER_OPTS_ENV),
            }
        }

        // Development mode scopes the store to the workspace app data root; a
        // production backend keeps the user-global `~/.browser4` one.
        let app_data = workspace_app_data_dir().unwrap_or_else(production_app_data_dir);
        let expected = format!(
            "-Dknowledge.dir={}",
            normalize_jvm_windows_path_text(&app_data.join("knowledge").to_string_lossy())
        );
        let injected = jvm_opts
            .iter()
            .position(|o| *o == expected)
            .unwrap_or_else(|| {
                panic!("expected {expected} in jvm opts: {jvm_opts:?}");
            });

        // The value must be absolute and outside the bundle. A relative default
        // resolves against the server's cwd — the runtime bundle — which is the
        // directory a rebuild replaces, taking the accumulated experience with it.
        let value = expected.trim_start_matches("-Dknowledge.dir=");
        assert!(
            Path::new(value).is_absolute(),
            "knowledge.dir must be absolute: {value}"
        );
        assert!(
            !value.contains("runtime-bundle"),
            "the store must not live inside the rebuildable runtime bundle: {value}"
        );

        // Java keeps the last -D for a key, so the user's override must come last.
        let user_override = jvm_opts
            .iter()
            .position(|o| o == "-Dknowledge.dir=/custom/knowledge")
            .expect("user -Dknowledge.dir must be present");
        assert!(
            injected < user_override,
            "injected knowledge.dir must precede the user override: {jvm_opts:?}"
        );
    }

    #[test]
    fn test_user_server_opts_override_injected_agent_workspace() {
        let _env_guard = lock_env_mutex(); // serialize BROWSER4_SERVER_OPTS / ROOT_SEARCH_START_DIR_ENV manipulation
        let tmp = test_temp_dir();
        let root = create_browser4_root(&tmp);

        let prev_server_opts = env::var(BROWSER4_SERVER_OPTS_ENV).ok();
        let prev_search_start = env::var(ROOT_SEARCH_START_DIR_ENV).ok();
        unsafe {
            env::set_var(ROOT_SEARCH_START_DIR_ENV, root.join("cli").join("browser4-cli").as_os_str());
            env::set_var(BROWSER4_SERVER_OPTS_ENV, "-Dbrowser4.agent.workspace=/custom/workspace");
        }
        let (jvm_opts, _) = collect_jvm_opts_and_program_args();
        unsafe {
            match prev_server_opts {
                Some(v) => env::set_var(BROWSER4_SERVER_OPTS_ENV, v),
                None => env::remove_var(BROWSER4_SERVER_OPTS_ENV),
            }
            match prev_search_start {
                Some(v) => env::set_var(ROOT_SEARCH_START_DIR_ENV, v),
                None => env::remove_var(ROOT_SEARCH_START_DIR_ENV),
            }
        }

        // The injected value comes first, the user's value last — the JVM uses
        // the last -D for a given key, so the user override wins.
        let injected = jvm_opts
            .iter()
            .position(|o| o == "-Dbrowser4.agent.workspace=/custom/workspace")
            .expect("user -Dbrowser4.agent.workspace must be present");
        let auto = jvm_opts
            .iter()
            .position(|o| o.starts_with("-Dbrowser4.agent.workspace="))
            .expect("injected -Dbrowser4.agent.workspace must be present");
        assert!(auto < injected, "injected value must precede the user override: {jvm_opts:?}");
    }

    #[test]
    fn test_find_browser4_root_from_nested_cli_dir() {
        let tmp = test_temp_dir();
        let root = create_browser4_root(&tmp);
        let nested = root.join("cli").join("browser4-cli").join("src");
        create_dir_all(&nested).unwrap();

        assert_eq!(find_browser4_root_from(&nested, false), Some(root));
    }

    #[test]
    fn test_find_browser4_root_from_workspace_parent_with_deep_search() {
        let tmp = test_temp_dir();
        let workspace = tmp.path().join("Browser4Team");
        let submodules = workspace.join("submodules");
        create_dir_all(&submodules).unwrap();

        let root = create_browser4_root_in(&submodules);

        assert_eq!(find_browser4_root_from(&workspace, true), Some(root));
    }

    #[test]
    fn test_find_browser4_root_from_workspace_parent_without_deep_search() {
        let tmp = test_temp_dir();
        let workspace = tmp.path().join("Browser4Team");
        create_dir_all(workspace.join("submodules")).unwrap();
        let root = create_browser4_root_in(&workspace.join("submodules"));

        assert_eq!(find_browser4_root_from(&workspace, false), None);
        assert_eq!(find_browser4_root_from(&workspace, true), Some(root));
    }

    #[test]
    fn test_find_browser4_root_from_non_repo_path() {
        let tmp = test_temp_dir();
        let outside = tmp.path().join("not-browser4");
        create_dir_all(&outside).unwrap();

        assert_eq!(find_browser4_root_from(&outside, false), None);
    }

    #[test]
    fn test_is_local_port_open_detects_listener() {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();

        assert!(is_local_port_open(&format!("http://127.0.0.1:{port}")));
        assert!(is_local_port_open(&format!("http://localhost:{port}")));
    }

    #[test]
    fn test_is_local_port_open_returns_false_for_unbound_port() {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);

        // The port is released on the line above, and anything can claim it in the same
        // instant — another process, or a sibling test in this very suite binding the
        // ephemeral port the OS just handed back.  Poll briefly instead of asserting on
        // a single reading, and treat a port that stays claimed as an environment
        // condition rather than a defect in `is_local_port_open` (that is what the
        // deterministic `..._for_invalid_port` case below is for).
        let url = format!("http://127.0.0.1:{port}");
        for _ in 0..10 {
            if !is_local_port_open(&url) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }

        eprintln!("note: port {port} was claimed after release — skipping the unbound assertion");
    }

    #[test]
    fn test_is_local_port_open_returns_false_for_invalid_port() {
        // Port 0 can never be listened on, so this reading cannot be raced.
        assert!(!is_local_port_open("http://127.0.0.1:0"));
        assert!(!is_local_port_open("http://localhost:0"));
    }

    #[test]
    fn test_canonical_runtime_version_normalizes_tags() {
        assert_eq!(canonical_runtime_version("v4.13.5"), "4.13.5");
        assert_eq!(canonical_runtime_version("4.13.5"), "4.13.5");
        assert_eq!(canonical_runtime_version("local"), "local");
        assert_eq!(canonical_runtime_version("LOCAL"), "local");
        assert_eq!(canonical_runtime_version("4.13.6-SNAPSHOT"), "local");
        assert_eq!(canonical_runtime_version("4.13.7-rc.1"), "local");
        assert_eq!(canonical_runtime_version("4.12.0-rc.3-SNAPSHOT"), "local");
        assert_eq!(canonical_runtime_version(""), "local");
        assert_eq!(canonical_runtime_version("  v4.13.5  "), "4.13.5");
    }

    #[test]
    fn test_server_version_mismatch_detects_stale_backend() {
        // The trap that started this: CLI prefers the source build while an
        // installed release is still running.
        assert!(server_version_mismatch("v4.13.5", "local"));
        // Release vs release: exact version matters.
        assert!(server_version_mismatch("v4.13.5", "v4.13.6"));
        assert!(!server_version_mismatch("v4.13.5", "4.13.5"));
        // Any source-built marker (SNAPSHOT, rc, "local") compares equal to "local".
        assert!(!server_version_mismatch("4.13.6-SNAPSHOT", "local"));
        assert!(!server_version_mismatch("local", "4.14.0-SNAPSHOT"));
        assert!(!server_version_mismatch("local", "4.13.7-rc.1"));
        assert!(!server_version_mismatch("4.13.7-rc.1", "local"));
        // Same version is never a mismatch.
        assert!(!server_version_mismatch("v4.13.5", "v4.13.5"));
    }

    #[test]
    fn test_expected_runtime_tag_prefers_local_bundle_in_checkout() {
        // Mirrors expected_runtime_tag(): inside a checkout with a bundle
        // module the expected tag is "local", otherwise the installed tag.
        //
        // `find_browser4_root()` reads the process-wide root-search env first and
        // the process-wide CWD second, and sibling tests move both: a temp root
        // without a bundle module (a `create_browser4_root` fixture) can be the
        // answer for the first read while the real checkout answers the second,
        // which failed this test with `local` != `v4.x.y` for no product reason.
        // Pin the search to this crate's directory — inside the checkout — while
        // holding the env lock, and restore the previous value before asserting
        // so an early return cannot leak the pin into another test.
        let _env_guard = lock_env_mutex();
        let prev_search_start = env::var(ROOT_SEARCH_START_DIR_ENV).ok();
        unsafe {
            env::set_var(ROOT_SEARCH_START_DIR_ENV, env!("CARGO_MANIFEST_DIR"));
        }

        let has_bundle_module = find_browser4_root().is_some_and(|root| {
            root.join("browser4-apps").join("browser4-bundle").is_dir()
        });
        let expected = expected_runtime_tag();
        let installed = read_current_tag();

        unsafe {
            match prev_search_start {
                Some(value) => env::set_var(ROOT_SEARCH_START_DIR_ENV, value),
                None => env::remove_var(ROOT_SEARCH_START_DIR_ENV),
            }
        }

        if std::env::var("BROWSER4_CLI_FORCE_REMOTE_BUNDLE").as_deref() == Ok("1") {
            assert_eq!(expected, installed);
        } else if has_bundle_module {
            assert_eq!(expected.as_deref(), Some("local"));
        } else {
            assert_eq!(expected, installed);
        }
    }

    #[test]
    fn test_launch_ready_timeout_uses_jar_timeout() {
        let spec = sample_launch_spec();
        assert_eq!(launch_ready_timeout(&spec), JAR_SERVER_READY_TIMEOUT);
    }

    #[test]
    fn test_enumerate_classpath_sorts_and_ignores_non_jars() {
        let tmp = test_temp_dir();
        let lib = tmp.path().join("lib");
        create_dir_all(&lib).unwrap();
        write(lib.join("z.jar"), "z").unwrap();
        write(lib.join("a.jar"), "a").unwrap();
        write(lib.join("m.jar"), "m").unwrap();
        write(lib.join("readme.txt"), "not a jar").unwrap();

        let cp = enumerate_classpath(&lib).unwrap();
        let sep = if cfg!(windows) { ";" } else { ":" };
        let names: Vec<&str> = cp
            .split(sep)
            .map(|p| Path::new(p).file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(names, vec!["a.jar", "m.jar", "z.jar"]);
    }

    #[test]
    fn test_enumerate_classpath_empty_dir_errors() {
        let tmp = test_temp_dir();
        let lib = tmp.path().join("lib");
        create_dir_all(&lib).unwrap();
        assert!(enumerate_classpath(&lib).is_err());
    }

    #[test]
    fn test_aot_cache_invalidation_key_stable_and_sensitive() {
        let tmp = test_temp_dir();
        let lib = tmp.path().join("lib");
        create_dir_all(&lib).unwrap();
        write(lib.join("a.jar"), "content-a").unwrap();
        write(lib.join("b.jar"), "content-b").unwrap();

        let runtime = InstalledBrowser4Runtime {
            tag: "v4.13.4".to_string(),
            asset_name: "asset".to_string(),
            download_url: "url".to_string(),
            install_dir: tmp.path().to_path_buf(),
            lib_dir: lib.clone(),
            jar_path: lib.join("a.jar"),
            java_path: tmp.path().join("runtime/bin/java"),
            reused_existing: false,
        };
        let opts = vec!["-XX:TieredStopAtLevel=1".to_string()];

        let k1 = aot_cache_invalidation_key(&runtime, &opts).unwrap();
        let k2 = aot_cache_invalidation_key(&runtime, &opts).unwrap();
        assert_eq!(k1, k2, "same inputs must produce the same key");

        write(lib.join("c.jar"), "content-c").unwrap();
        let k3 = aot_cache_invalidation_key(&runtime, &opts).unwrap();
        assert_ne!(k1, k3, "adding a jar must change the key");

        let mut runtime2 = runtime.clone();
        runtime2.tag = "v4.14.0".to_string();
        let k4 = aot_cache_invalidation_key(&runtime2, &opts).unwrap();
        assert_ne!(k1, k4, "a version bump must change the key");
    }

    #[test]
    fn test_aot_cache_disabled_flag() {
        let _guard = lock_env_mutex();
        let saved = env::var(DISABLE_AOT_CACHE_ENV).ok();
        for value in ["1", "true", "yes", "on", "TRUE", "On"] {
            unsafe { env::set_var(DISABLE_AOT_CACHE_ENV, value) };
            assert!(aot_cache_disabled(), "flag value {value:?} should disable AOT cache");
        }
        for value in ["", "0", "false", "off", "no"] {
            unsafe { env::set_var(DISABLE_AOT_CACHE_ENV, value) };
            assert!(!aot_cache_disabled(), "flag value {value:?} should not disable AOT cache");
        }
        match saved {
            Some(v) => unsafe { env::set_var(DISABLE_AOT_CACHE_ENV, v) },
            None => unsafe { env::remove_var(DISABLE_AOT_CACHE_ENV) },
        }
    }

    #[test]
    fn test_aot_cache_dir_lives_under_state_dir() {
        let _guard = lock_env_mutex();
        let tmp = test_temp_dir();
        let env_guard = TestEnvGuard::lock(tmp.path());

        // The cache must live under the CLI state dir (preserved across
        // uninstall/reinstall), NOT under the runtime data dir.  Compare by
        // components — on Windows the canonicalized state dir carries a
        // `\\?\` verbatim prefix that would break a raw string comparison.
        let cache_root = aot_cache_root();
        assert_eq!(
            cache_root.file_name().and_then(|n| n.to_str()),
            Some("aot-cache")
        );
        assert_eq!(
            cache_root
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str()),
            Some("state"),
            "aot cache must live under the CLI state dir"
        );
        // Each invalidation key gets its own directory under that root.
        let key_dir = aot_cache_dir("0123456789abcdef");
        assert_eq!(key_dir.parent(), Some(cache_root.as_path()));

        drop(env_guard);
    }

    #[test]
    fn test_aot_training_marker_blocks_fresh_and_reclaims_stale() {
        const KEY: &str = "test-key";
        let _guard = lock_env_mutex();
        let tmp = test_temp_dir();
        let env_guard = TestEnvGuard::lock(tmp.path());

        // First acquisition wins.
        assert!(acquire_aot_training_marker(KEY));
        // A fresh marker blocks a concurrent training run.
        assert!(!acquire_aot_training_marker(KEY));

        // Age the marker past the staleness threshold; it is then reclaimed.
        // Open with write access: on Windows a read-only handle lacks the
        // FILE_WRITE_ATTRIBUTES right that `set_modified` needs.
        let marker = aot_training_marker_file(KEY);
        let file = fs::OpenOptions::new().write(true).open(&marker).unwrap();
        let old = std::time::SystemTime::now()
            - (AOT_TRAINING_MARKER_STALE_AFTER + Duration::from_secs(60));
        file.set_modified(old).unwrap();
        drop(file);
        assert!(
            acquire_aot_training_marker(KEY),
            "stale marker should be reclaimed"
        );

        release_aot_training_marker(KEY);
        assert!(!marker.exists(), "marker should be removed by release");

        drop(env_guard);
    }

    #[test]
    fn test_aot_cache_status_does_not_report_a_dead_run_as_training() {
        // A marker left behind by a crashed run used to be reported as
        // "training in progress" forever, so a user could not tell that the
        // acceleration they were waiting for had already failed.
        const KEY: &str = "dead-run-key";
        let _guard = lock_env_mutex();
        let tmp = test_temp_dir();
        let env_guard = TestEnvGuard::lock(tmp.path());

        assert!(acquire_aot_training_marker(KEY));
        let unused_pid = if cfg!(windows) { u32::MAX } else { 4_000_000_000 - 1 };
        write_aot_training_pid(KEY, unused_pid);

        let status = aot_cache_status_line();
        assert!(
            status.contains("did not complete"),
            "a dead training run must be reported as interrupted, got: {status}"
        );
        assert!(
            !status.contains("training in progress"),
            "a dead training run must not be advertised as progress, got: {status}"
        );

        release_aot_training_marker(KEY);
        drop(env_guard);
    }

    #[test]
    fn test_aot_training_marker_is_scoped_to_one_key() {
        // Two runtimes with different keys never contend: a training run for
        // one key must not block training for another (the pre-per-key layout
        // shared a single marker).
        const KEY_A: &str = "key-a";
        const KEY_B: &str = "key-b";
        let _guard = lock_env_mutex();
        let tmp = test_temp_dir();
        let env_guard = TestEnvGuard::lock(tmp.path());

        assert!(acquire_aot_training_marker(KEY_A));
        assert!(
            acquire_aot_training_marker(KEY_B),
            "a different key must not be blocked by another key's marker"
        );

        release_aot_training_marker(KEY_A);
        release_aot_training_marker(KEY_B);

        drop(env_guard);
    }

    #[test]
    fn test_is_pid_alive_tracks_a_child_process() {
        let mut child = if cfg!(windows) {
            Command::new("cmd")
                .args(["/C", "ping -n 6 127.0.0.1 >NUL"])
                .spawn()
        } else {
            Command::new("sh").args(["-c", "sleep 5"]).spawn()
        }
        .expect("spawn helper child");

        let pid = child.id();
        assert!(is_pid_alive(pid), "a running child must be alive");
        let _ = child.kill();
        let _ = child.wait();
        // Deliberately no `!is_pid_alive(pid)` assertion: the suite runs tests
        // in parallel and the freed PID can be taken by another test's child.
    }

    #[test]
    fn test_is_pid_alive_rejects_an_unused_pid() {
        // A PID no process can own (on Unix the raw value must not convert to
        // -1, which `kill(-1, 0)` treats as "any process").
        let unused_pid = if cfg!(windows) {
            u32::MAX
        } else {
            4_000_000_000 - 1
        };
        assert!(!is_pid_alive(unused_pid), "an unused PID must be dead");
    }

    #[test]
    fn test_aot_training_start_time_guard_rejects_recycled_pid() {
        // A PID recycled by an unrelated process has a different start time.
        assert!(!start_time_matches(Some(1000), Some(5000)));
        // Same run, a few seconds apart (the PID is written after the spawn).
        assert!(start_time_matches(Some(1000), Some(1005)));
        // Unknown values fall back to the conservative PID-only check.
        assert!(start_time_matches(None, Some(5000)));
        assert!(start_time_matches(Some(1000), None));
    }

    #[test]
    fn test_aot_training_pid_file_roundtrip() {
        const KEY: &str = "test-key";
        let _guard = lock_env_mutex();
        let tmp = test_temp_dir();
        let env_guard = TestEnvGuard::lock(tmp.path());

        assert_eq!(read_aot_training_pid(KEY), None, "no pid file yet");
        write_aot_training_pid(KEY, 12345);
        assert_eq!(read_aot_training_pid(KEY), Some(12345));
        let started = read_aot_training_started_secs(KEY).expect("start time is recorded");
        assert!(started <= epoch_secs_now(), "start time is a past epoch");

        drop(env_guard);
    }

    #[test]
    fn test_readiness_failure_context_preserves_cleanup_for_running_process() {
        let cleanup_dir = Path::new("/tmp/browser4-launcher");

        let (preserve_cleanup_dir, exit_context, cleanup_context) =
            readiness_failure_context(Ok(None), Some(cleanup_dir));

        assert!(preserve_cleanup_dir);
        assert!(exit_context.is_empty());
        assert!(cleanup_context.contains(cleanup_dir.to_string_lossy().as_ref()));
    }

    #[test]
    fn test_readiness_failure_context_cleans_up_after_exited_process() {
        let exited_status = if cfg!(windows) {
            Command::new("cmd")
                .args(["/C", "exit 7"])
                .status()
                .expect("cmd exit status should be available")
        } else {
            Command::new("sh")
                .args(["-c", "exit 7"])
                .status()
                .expect("sh exit status should be available")
        };

        let (preserve_cleanup_dir, exit_context, cleanup_context) = readiness_failure_context(
            Ok(Some(exited_status)),
            Some(Path::new("/tmp/browser4-launcher")),
        );

        assert!(!preserve_cleanup_dir);
        assert!(exit_context.contains("Process exited early with status"));
        assert!(cleanup_context.is_empty());
    }

    #[test]
    fn test_readiness_failure_context_preserves_cleanup_when_inspection_fails() {
        let cleanup_dir = Path::new("/tmp/browser4-launcher");

        let (preserve_cleanup_dir, exit_context, cleanup_context) = readiness_failure_context(
            Err(io::Error::other("permission denied")),
            Some(cleanup_dir),
        );

        assert!(preserve_cleanup_dir);
        assert!(exit_context.contains("Failed to inspect launcher process"));
        assert!(cleanup_context.contains(cleanup_dir.to_string_lossy().as_ref()));
    }

    #[test]
    fn test_mirror_download_url_defaults_to_latest() {
        let mirror = DownloadMirror {
            name: "test".to_string(),
            base_url: "https://github.com/platonai/Browser4/releases".to_string(),
            ..Default::default()
        };
        let url = mirror_download_url(&mirror, None, "browser4-runtime-windows-x64.zip");
        assert_eq!(
            url,
            "https://github.com/platonai/Browser4/releases/latest/download/browser4-runtime-windows-x64.zip"
        );
    }

    #[test]
    fn test_mirror_download_url_normalizes_explicit_tags() {
        let mirror = DownloadMirror {
            name: "test".to_string(),
            base_url: "https://github.com/platonai/Browser4/releases".to_string(),
            ..Default::default()
        };
        let url_without_v =
            mirror_download_url(&mirror, Some("4.9.3"), "browser4-runtime-linux-x64.tar.gz");
        let url_with_v =
            mirror_download_url(&mirror, Some("v4.9.3"), "browser4-runtime-linux-x64.tar.gz");
        assert_eq!(
            url_without_v,
            "https://github.com/platonai/Browser4/releases/download/v4.9.3/browser4-runtime-linux-x64.tar.gz"
        );
        assert_eq!(
            url_with_v,
            "https://github.com/platonai/Browser4/releases/download/v4.9.3/browser4-runtime-linux-x64.tar.gz"
        );
    }

    #[test]
    fn test_mirror_download_url_strips_trailing_slash_in_base_url() {
        let mirror = DownloadMirror {
            name: "test".to_string(),
            base_url: "https://example.com/releases/".to_string(),
            ..Default::default()
        };
        let url = mirror_download_url(&mirror, Some("v1.0.0"), "asset.zip");
        assert_eq!(
            url,
            "https://example.com/releases/download/v1.0.0/asset.zip"
        );
    }

    #[test]
    fn test_mirror_download_url_oss_latest_path() {
        let mirror = DownloadMirror {
            name: "aliyun-oss".to_string(),
            base_url: "https://browser4.oss-cn-beijing.aliyuncs.com/releases".to_string(),
            supports_latest_resolution: true,
            latest_path: Some("download/latest".to_string()),
        };
        // Without tag → uses mirror's latest_path
        let url = mirror_download_url(&mirror, None, "browser4-cli-win32-x64.exe");
        assert_eq!(
            url,
            "https://browser4.oss-cn-beijing.aliyuncs.com/releases/download/latest/browser4-cli-win32-x64.exe"
        );
        // With tag → still uses standard /download/<tag>/ pattern
        let url = mirror_download_url(&mirror, Some("v4.11.13"), "browser4-cli-win32-x64.exe");
        assert_eq!(
            url,
            "https://browser4.oss-cn-beijing.aliyuncs.com/releases/download/v4.11.13/browser4-cli-win32-x64.exe"
        );
    }

    #[test]
    fn test_builtin_mirrors_has_github_first() {
        let mirrors = builtin_mirrors_for_locale(false);
        assert_eq!(mirrors[0].name, "github");
        assert!(mirrors[0].base_url.contains("github.com"));
    }

    #[test]
    fn test_builtin_mirrors_china_oss_first() {
        let mirrors = builtin_mirrors_for_locale(true);
        assert_eq!(mirrors[0].name, "aliyun-oss");
        assert!(mirrors[0].base_url.contains("aliyuncs.com"));
    }

    #[test]
    fn test_builtin_mirrors_china_retains_all() {
        let mirrors = builtin_mirrors_for_locale(true);
        assert_eq!(mirrors.len(), 2);
        let names: Vec<&str> = mirrors.iter().map(|m| m.name.as_str()).collect();
        assert!(names.contains(&"github"));
        assert!(names.contains(&"aliyun-oss"));
    }

    #[test]
    fn test_builtin_mirrors_non_china_retains_all() {
        let mirrors = builtin_mirrors_for_locale(false);
        assert_eq!(mirrors.len(), 2);
        let names: Vec<&str> = mirrors.iter().map(|m| m.name.as_str()).collect();
        assert!(names.contains(&"github"));
        assert!(names.contains(&"aliyun-oss"));
    }

    // --- Helpers for locale-env tests ---

    /// Snapshot of the five environment variables that `is_china_locale()` reads.
    type LocaleEnv = (
        Option<String>, // LC_ALL
        Option<String>, // LANG
        Option<String>, // LC_CTYPE
        Option<String>, // LC_MESSAGES
        Option<String>, // TZ
    );

    fn isolate_locale_env() -> LocaleEnv {
        let saved = (
            env::var("LC_ALL").ok(),
            env::var("LANG").ok(),
            env::var("LC_CTYPE").ok(),
            env::var("LC_MESSAGES").ok(),
            env::var("TZ").ok(),
        );
        unsafe {
            env::remove_var("LC_ALL");
            env::remove_var("LANG");
            env::remove_var("LC_CTYPE");
            env::remove_var("LC_MESSAGES");
            env::set_var("TZ", "UTC");
        }
        saved
    }

    fn restore_locale_env(saved: LocaleEnv) {
        let (lc_all, lang, lc_ctype, lc_messages, tz) = saved;
        for (var, val) in &[
            ("LC_ALL", lc_all),
            ("LANG", lang),
            ("LC_CTYPE", lc_ctype),
            ("LC_MESSAGES", lc_messages),
            ("TZ", tz),
        ] {
            match val {
                Some(v) => unsafe { env::set_var(var, v) },
                None => unsafe { env::remove_var(var) },
            }
        }
    }

    // --- Locale detection tests ---

    #[test]
    fn test_is_china_locale_zh_cn_lang() {
        let _guard = lock_env_mutex();
        let saved = isolate_locale_env();
        unsafe { env::set_var("LANG", "zh_CN.UTF-8") };
        let result = is_china_locale();
        restore_locale_env(saved);
        assert!(result);
    }

    #[test]
    fn test_is_china_locale_zh_cn_dash() {
        let _guard = lock_env_mutex();
        let saved = isolate_locale_env();
        unsafe { env::set_var("LANG", "zh-CN.UTF-8") };
        let result = is_china_locale();
        restore_locale_env(saved);
        assert!(result);
    }

    #[test]
    fn test_is_china_locale_lc_all_overrides_lang() {
        let _guard = lock_env_mutex();
        let saved = isolate_locale_env();
        unsafe { env::set_var("LC_ALL", "zh_CN.UTF-8") };
        unsafe { env::set_var("LANG", "en_US.UTF-8") };
        let result = is_china_locale();
        restore_locale_env(saved);
        assert!(result);
    }

    #[test]
    fn test_is_china_locale_asia_shanghai_tz() {
        let _guard = lock_env_mutex();
        let saved = isolate_locale_env();
        unsafe { env::set_var("TZ", "Asia/Shanghai") };
        let result = is_china_locale();
        restore_locale_env(saved);
        assert!(result);
    }

    #[test]
    fn test_is_china_locale_false_for_en_us() {
        let _guard = lock_env_mutex();
        let saved = isolate_locale_env();
        unsafe { env::set_var("LANG", "en_US.UTF-8") };
        let result = is_china_locale();
        restore_locale_env(saved);
        assert!(!result);
    }

    #[test]
    fn test_is_china_locale_false_for_empty() {
        let _guard = lock_env_mutex();
        let saved = isolate_locale_env();
        let result = is_china_locale();
        restore_locale_env(saved);
        assert!(!result);
    }

    #[test]
    fn test_is_china_timezone_matches_mainland() {
        assert!(is_china_timezone("Asia/Shanghai"));
        assert!(is_china_timezone("Asia/Chongqing"));
        assert!(is_china_timezone("Asia/Urumqi"));
        assert!(is_china_timezone("Asia/Harbin"));
    }

    #[test]
    fn test_is_china_timezone_excludes_hk_macau() {
        assert!(!is_china_timezone("Asia/Hong_Kong"));
        assert!(!is_china_timezone("Asia/Macau"));
        assert!(!is_china_timezone("Asia/Tokyo"));
    }

    #[test]
    fn test_load_mirrors_falls_back_to_builtins_when_no_config() {
        // The mirror environment is process-global: without the lock a sibling test can
        // set BROWSER4_RELEASES_BASE_URL next to us and this assertion reads its value.
        let _lock = lock_env_mutex();
        let previous_config = env::var(MIRRORS_CONFIG_FILE_ENV).ok();
        let previous_releases = env::var(BROWSER4_RELEASES_BASE_URL_ENV).ok();
        unsafe {
            // Point to a non-existent config file and clear the single-source override.
            env::set_var(MIRRORS_CONFIG_FILE_ENV, "/nonexistent/mirrors.json");
            env::remove_var(BROWSER4_RELEASES_BASE_URL_ENV);
        }
        let mirrors = load_mirrors();
        match previous_config {
            Some(value) => unsafe { env::set_var(MIRRORS_CONFIG_FILE_ENV, value) },
            None => unsafe { env::remove_var(MIRRORS_CONFIG_FILE_ENV) },
        }
        match previous_releases {
            Some(value) => unsafe { env::set_var(BROWSER4_RELEASES_BASE_URL_ENV, value) },
            None => unsafe { env::remove_var(BROWSER4_RELEASES_BASE_URL_ENV) },
        }
        assert_eq!(mirrors.len(), 2);
        // Order depends on locale detection; verify the set is correct.
        let names: Vec<&str> = mirrors.iter().map(|m| m.name.as_str()).collect();
        assert!(names.contains(&"github"));
        assert!(names.contains(&"aliyun-oss"));
    }

    #[test]
    fn test_load_mirrors_uses_single_source_override() {
        let _lock = lock_env_mutex();
        let previous = env::var(BROWSER4_RELEASES_BASE_URL_ENV).ok();
        unsafe {
            env::set_var(
                BROWSER4_RELEASES_BASE_URL_ENV,
                "https://custom.example.com/releases",
            );
        }
        let mirrors = load_mirrors();
        match previous {
            Some(value) => unsafe { env::set_var(BROWSER4_RELEASES_BASE_URL_ENV, value) },
            None => unsafe { env::remove_var(BROWSER4_RELEASES_BASE_URL_ENV) },
        }
        assert_eq!(mirrors.len(), 1);
        assert_eq!(mirrors[0].name, "custom");
        assert_eq!(mirrors[0].base_url, "https://custom.example.com/releases");
    }

    // -------------------------------------------------------------------
    // mirror_is_reachable / select_reachable_mirror
    // -------------------------------------------------------------------

    #[test]
    fn test_mirror_is_reachable_detects_listening_port() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind test listener");
        let port = listener.local_addr().unwrap().port();
        let mirror = DownloadMirror {
            name: "test".to_string(),
            base_url: format!("https://127.0.0.1:{port}"),
            ..Default::default()
        };
        assert!(
            mirror_is_reachable(&mirror),
            "mirror should be reachable when a TCP listener is bound to its port"
        );
        drop(listener);
    }

    #[test]
    fn test_mirror_is_reachable_returns_false_for_unbound_port() {
        // Bind and immediately drop to find a free port, then verify
        // nothing is listening on it.
        let free_port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind for free port");
            listener.local_addr().unwrap().port()
        };
        let mirror = DownloadMirror {
            name: "test".to_string(),
            base_url: format!("https://127.0.0.1:{free_port}"),
            ..Default::default()
        };
        assert!(
            !mirror_is_reachable(&mirror),
            "mirror should not be reachable when nothing listens on its port"
        );
    }

    #[test]
    fn test_mirror_is_reachable_returns_false_for_invalid_url() {
        let mirror = DownloadMirror {
            name: "test".to_string(),
            base_url: "not-a-valid-url".to_string(),
            ..Default::default()
        };
        assert!(
            !mirror_is_reachable(&mirror),
            "mirror should not be reachable when the base_url is not a valid URL"
        );
    }

    #[test]
    fn test_select_reachable_mirror_returns_first_reachable() {
        // First mirror points to a free port (nothing listening) — unreachable.
        // Second mirror has a live TcpListener — reachable.
        let dead_port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind for dead port");
            listener.local_addr().unwrap().port()
        };
        let live_listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind live listener");
        let live_port = live_listener.local_addr().unwrap().port();

        let mirrors = vec![
            DownloadMirror {
                name: "dead".to_string(),
                base_url: format!("https://127.0.0.1:{dead_port}"),
                ..Default::default()
            },
            DownloadMirror {
                name: "live".to_string(),
                base_url: format!("https://127.0.0.1:{live_port}"),
                ..Default::default()
            },
        ];

        let (selected, reachable) = select_reachable_mirror(&mirrors);
        assert!(reachable, "should have found a reachable mirror");
        assert_eq!(selected.name, "live");
        drop(live_listener);
    }

    #[test]
    fn test_select_reachable_mirror_falls_back_to_first_when_none_reachable() {
        // Both mirrors point to free ports — neither is reachable.
        let dead1 = {
            let listener =
                std::net::TcpListener::bind("127.0.0.1:0").expect("bind for dead port 1");
            listener.local_addr().unwrap().port()
        };
        let dead2 = {
            let listener =
                std::net::TcpListener::bind("127.0.0.1:0").expect("bind for dead port 2");
            listener.local_addr().unwrap().port()
        };

        let mirrors = vec![
            DownloadMirror {
                name: "first".to_string(),
                base_url: format!("https://127.0.0.1:{dead1}"),
                ..Default::default()
            },
            DownloadMirror {
                name: "second".to_string(),
                base_url: format!("https://127.0.0.1:{dead2}"),
                ..Default::default()
            },
        ];

        let (selected, reachable) = select_reachable_mirror(&mirrors);
        assert!(!reachable, "should not have found a reachable mirror");
        assert_eq!(
            selected.name, "first",
            "should fall back to the first mirror when none are reachable"
        );
    }

    #[test]
    fn test_mirror_is_reachable_returns_false_for_empty_host() {
        // A URL with a scheme but no host should not panic — it should return false.
        let mirror = DownloadMirror {
            name: "empty-host".to_string(),
            base_url: "https:///path".to_string(),
            ..Default::default()
        };
        assert!(
            !mirror_is_reachable(&mirror),
            "mirror with empty host should not be reachable"
        );
    }

    #[test]
    fn test_mirror_is_reachable_resolves_ipv6_without_brackets() {
        // When reqwest parses "https://[::1]:443", host_str() returns "::1"
        // (without brackets).  The (host, port) tuple form of ToSocketAddrs
        // must correctly pair the bare IPv6 address with the port rather than
        // mis-parsing "::1:443" as a raw IPv6 address (where the port becomes
        // the last hextet).  This test verifies the resolution directly —
        // no TCP connection is needed, so it works even in Docker/CI
        // environments where IPv6 may be unavailable.
        use std::net::ToSocketAddrs;
        let addr = ("::1", 443)
            .to_socket_addrs()
            .expect("must resolve ::1")
            .next()
            .expect("must produce at least one address");
        assert_eq!(
            addr.port(),
            443,
            "port must be the TCP port, not part of the IPv6 address"
        );
        assert!(addr.is_ipv6(), "must be an IPv6 address");
        assert_eq!(addr.ip().to_string(), "::1");
    }

    #[test]
    #[ignore] // temporarily disabled — IPv6 not available in current environment
    fn test_mirror_is_reachable_handles_ipv6_localhost() {
        // IPv6 loopback connectivity test — exercises the full
        // mirror_is_reachable path with an IPv6 bracket-notation URL.
        //
        // Gracefully skip if IPv6 is unavailable (e.g. Docker containers
        // disable IPv6 by default, and some CI runners restrict it).
        let listener = match std::net::TcpListener::bind("[::1]:0") {
            Ok(l) => l,
            Err(e) => {
                eprintln!(
                    "SKIP test_mirror_is_reachable_handles_ipv6_localhost: \
                     cannot bind [::1] — IPv6 disabled? ({e})"
                );
                return;
            }
        };
        let addr = listener.local_addr().unwrap();

        // Some environments (notably Docker with default settings) allow
        // binding to IPv6 loopback but block outbound IPv6 connections.
        // Probe with a raw connect before asserting mirror_is_reachable.
        match std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(2)) {
            Err(e) => {
                eprintln!(
                    "SKIP test_mirror_is_reachable_handles_ipv6_localhost: \
                     cannot connect to bound IPv6 address {addr} — environment \
                     may block IPv6 loopback connections ({e})"
                );
                return;
            }
            Ok(_) => { /* raw connect succeeded — mirror_is_reachable should too */ }
        }

        let mirror = DownloadMirror {
            name: "ipv6".to_string(),
            base_url: format!("https://[::1]:{}", addr.port()),
            ..Default::default()
        };
        assert!(
            mirror_is_reachable(&mirror),
            "mirror should be reachable when a TCP listener is bound to its IPv6 port"
        );
        drop(listener);
    }

    #[test]
    fn test_mirror_is_reachable_does_not_panic_on_hostname() {
        // Hostname-based URLs were the original panic trigger:
        // SocketAddr::FromStr rejects hostnames, only accepting IP literals.
        // This test ensures hostnames are handled gracefully (return false
        // when DNS fails, without panicking).  "invalid.invalid" is a
        // reserved TLD that is guaranteed not to resolve.
        let mirror = DownloadMirror {
            name: "hostname".to_string(),
            base_url: "https://invalid.invalid/releases".to_string(),
            ..Default::default()
        };
        let result = mirror_is_reachable(&mirror);
        // Must not panic — may be true or false depending on DNS hijacking,
        // but the key invariant is that we got a bool back, not a crash.
        assert!(
            !result || result,
            "mirror_is_reachable must return a bool, not panic, for hostname URLs"
        );
    }

    #[test]
    fn test_mirror_is_reachable_respects_explicit_port() {
        // URLs with an explicit non-default port should connect to that port.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind test listener");
        let port = listener.local_addr().unwrap().port();
        let mirror = DownloadMirror {
            name: "explicit-port".to_string(),
            base_url: format!("https://127.0.0.1:{port}/some/path"),
            ..Default::default()
        };
        assert!(
            mirror_is_reachable(&mirror),
            "mirror should be reachable when the URL specifies the correct port explicitly"
        );
        drop(listener);
    }

    #[test]
    fn test_parse_release_tag_from_url_extracts_download_tag() {
        let tag = parse_release_tag_from_url(
            "https://github.com/platonai/Browser4/releases/download/v4.9.3/browser4-runtime-windows-x64.zip",
        );
        assert_eq!(tag.as_deref(), Some("v4.9.3"));
    }

    #[test]
    fn test_runtime_bundle_root_detection_accepts_nested_folder() {
        let tmp = test_temp_dir();
        let extracted = tmp.path().join("extract");
        let bundle_root = extracted.join("browser4-bundle-runtime-windows-x64");
        fs::create_dir_all(bundle_root.join("runtime").join("bin")).unwrap();
        fs::create_dir_all(bundle_root.join("lib")).unwrap();
        // Create a jar file in lib/ to satisfy install_dir_contains_runtime
        write(bundle_root.join("lib").join("test.jar"), "jar").unwrap();
        write(
            bundle_root
                .join("runtime")
                .join("bin")
                .join(browser4_java_executable_name()),
            "java",
        )
        .unwrap();

        let actual = resolve_runtime_bundle_root(&extracted).unwrap();
        assert_eq!(actual, bundle_root);
    }

    #[test]
    fn test_is_runtime_bundle_root_accepts_top_level_bundle() {
        // The extracted directory itself is the bundle root (no nested folder).
        let tmp = test_temp_dir();
        fs::create_dir_all(tmp.path().join("runtime").join("bin")).unwrap();
        fs::create_dir_all(tmp.path().join("lib")).unwrap();
        write(tmp.path().join("lib").join("browser4.jar"), "jar").unwrap();
        write(
            tmp.path()
                .join("runtime")
                .join("bin")
                .join(browser4_java_executable_name()),
            "java",
        )
        .unwrap();

        // No metadata file — is_runtime_bundle_root should still detect the bundle.
        assert!(is_runtime_bundle_root(tmp.path()));
        assert_eq!(resolve_runtime_bundle_root(tmp.path()).unwrap(), tmp.path());
    }

    /// The bundle build prints its stdout only when it fails, so a bundle that
    /// ships no default plugin used to stay silent until the first swarm command
    /// answered 503 — and a bundle carrying only swarm said nothing about the
    /// images/markdown/media/seo plugins it is supposed to ship.  The build path
    /// must report both.
    #[test]
    fn test_local_bundle_plugin_warning_reports_missing_plugins() {
        let tmp = test_temp_dir();
        let root = tmp.path().join("checkout");
        let work_dir = tmp.path().join("work");
        fs::create_dir_all(&root).unwrap();
        write_root_pom_with_version(&root, "4.14.1-SNAPSHOT");
        fs::create_dir_all(work_dir.join(BROWSER4_PLUGINS_DIR_NAME)).unwrap();

        let warning = local_bundle_plugin_warning(&root, &work_dir)
            .expect("a plugin-less bundle must be reported");
        assert!(
            warning.contains("does not ship every default plugin"),
            "warning must name the condition: {warning}"
        );
        for module in DEFAULT_BUNDLED_PLUGIN_MODULES {
            assert!(
                warning.contains(module),
                "warning must name the missing plugin {module}: {warning}"
            );
        }
        assert!(
            warning.contains("4.14.1-SNAPSHOT")
                && warning.contains("browser4-plugins/browser4-swarm"),
            "warning must name the expected version and an install recipe: {warning}"
        );
        assert!(
            warning.contains("browser4-cli plugin install"),
            "warning must name the CLI install command: {warning}"
        );
        assert!(
            warning.contains("availablePlugins"),
            "warning must point at the manifest's optional-plugin list: {warning}"
        );
    }

    /// A bundle that ships swarm but not the other default plugins still has to
    /// be reported: their tools answer "unknown tool" with no other signal.
    #[test]
    fn test_local_bundle_plugin_warning_reports_partial_default_plugin_set() {
        let tmp = test_temp_dir();
        let root = tmp.path().join("checkout");
        let work_dir = tmp.path().join("work");
        let plugins_dir = work_dir.join(BROWSER4_PLUGINS_DIR_NAME);
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&plugins_dir).unwrap();
        write_root_pom_with_version(&root, "4.14.1-SNAPSHOT");
        write(
            plugins_dir.join("browser4-swarm-4.14.1-SNAPSHOT.jar"),
            "jar",
        )
        .unwrap();

        let warning = local_bundle_plugin_warning(&root, &work_dir)
            .expect("a swarm-only bundle must be reported");
        assert!(warning.contains("browser4-images"), "{warning}");
        assert!(warning.contains("browser4-markdown"), "{warning}");
        assert!(warning.contains("browser4-media"), "{warning}");
        assert!(warning.contains("browser4-seo"), "{warning}");
        assert!(
            !warning.contains("browser4-swarm,"),
            "swarm is present, so it must not be listed as missing: {warning}"
        );
        // No swarm 503 paragraph: swarm is bundled and version-matched.
        assert!(!warning.contains("503"), "{warning}");
    }

    /// The manifest is the source of truth for what the bundle ships, including
    /// the optional plugins it deliberately leaves out.
    #[test]
    fn test_local_bundle_plugin_warning_reads_the_bundle_manifest() {
        let tmp = test_temp_dir();
        let root = tmp.path().join("checkout");
        let work_dir = tmp.path().join("work");
        let plugins_dir = work_dir.join(BROWSER4_PLUGINS_DIR_NAME);
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&plugins_dir).unwrap();
        write_root_pom_with_version(&root, "4.14.1-SNAPSHOT");
        // Every default plugin is bundled, so the warning stays silent — the
        // manifest says so even though these JAR files are not on disk.
        write(
            work_dir.join(BROWSER4_BUNDLE_MANIFEST_FILE_NAME),
            r#"{"plugins":["browser4-swarm-4.14.1-SNAPSHOT.jar","browser4-images-4.14.1-SNAPSHOT.jar",
                "browser4-markdown-4.14.1-SNAPSHOT.jar","browser4-media-4.14.1-SNAPSHOT.jar",
                "browser4-seo-4.14.1-SNAPSHOT.jar"],
                "availablePlugins":["browser4-captcha — needs an external CAPTCHA-solving service; install: browser4-cli plugin install \"x.jar\""]}"#,
        )
        .unwrap();

        assert_eq!(local_bundle_plugin_warning(&root, &work_dir), None);

        // A manifest that omits one default plugin names exactly that one.
        write(
            work_dir.join(BROWSER4_BUNDLE_MANIFEST_FILE_NAME),
            r#"{"plugins":["browser4-swarm-4.14.1-SNAPSHOT.jar","browser4-images-4.14.1-SNAPSHOT.jar"],
                "availablePlugins":[]}"#,
        )
        .unwrap();
        let warning = local_bundle_plugin_warning(&root, &work_dir)
            .expect("a partial default plugin set must be reported");
        assert!(warning.contains("browser4-markdown"), "{warning}");
        assert!(!warning.contains("browser4-swarm,"), "{warning}");
        assert!(!warning.contains("browser4-images,"), "{warning}");
    }

    /// A plugin from another release train is the rc.8-into-rc.10 defect: it
    /// loads, so nothing fails, but the backend is not running the checked-out
    /// code.
    #[test]
    fn test_local_bundle_plugin_warning_reports_version_skew() {
        let tmp = test_temp_dir();
        let root = tmp.path().join("checkout");
        let work_dir = tmp.path().join("work");
        let plugins_dir = work_dir.join(BROWSER4_PLUGINS_DIR_NAME);
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&plugins_dir).unwrap();
        write_root_pom_with_version(&root, "4.14.0-rc.10");
        write(
            plugins_dir.join("browser4-swarm-4.14.0-rc.8.jar"),
            "jar",
        )
        .unwrap();

        let warning = local_bundle_plugin_warning(&root, &work_dir)
            .expect("a version-skewed plugin must be reported");
        assert!(
            warning.contains("browser4-swarm-4.14.0-rc.8.jar")
                && warning.contains("4.14.0-rc.10"),
            "warning must name both the bundled and the checked-out version: {warning}"
        );
    }

    /// The matching plugin set is the happy path and must stay silent — the
    /// warning would otherwise be noise after every dev-mode bundle build.
    #[test]
    fn test_local_bundle_plugin_warning_silent_for_matching_plugin() {
        let tmp = test_temp_dir();
        let root = tmp.path().join("checkout");
        let work_dir = tmp.path().join("work");
        let plugins_dir = work_dir.join(BROWSER4_PLUGINS_DIR_NAME);
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&plugins_dir).unwrap();
        write_root_pom_with_version(&root, "4.14.1-SNAPSHOT");
        // Every default-bundled plugin, at the checked-out version.
        for module in DEFAULT_BUNDLED_PLUGIN_MODULES {
            write(
                plugins_dir.join(format!("{module}-4.14.1-SNAPSHOT.jar")),
                "jar",
            )
            .unwrap();
        }
        // An unrelated optional plugin must not affect the verdict.
        write(plugins_dir.join("browser4-captcha-4.14.1-SNAPSHOT.jar"), "jar").unwrap();

        assert_eq!(local_bundle_plugin_warning(&root, &work_dir), None);
    }

    /// Regression test for the v4.14.0-rc.7 packaging defect: the installer
    /// copied only `runtime/`, `lib/` and `bin/` out of the archive and
    /// silently dropped `plugins/`.  The published rc.7 bundle ships
    /// `plugins/browser4-swarm-4.14.0-rc.7.jar`, so every runtime it installed
    /// lost the swarm backend and `/api/swarm/**` answered
    /// `503 Swarm not installed`.
    #[test]
    fn test_commit_installed_runtime_carries_plugins_directory() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let tag = "v4.14.0-rc.7";
        let _env = TestEnvGuard::lock(&tmp.path());

        // Lay out a bundle exactly like the published archive.
        let extracted_root = tmp.path().join("extracted");
        let lib_dir = extracted_root.join(BROWSER4_LIB_DIR_NAME);
        let runtime_bin_dir = extracted_root
            .join(BROWSER4_RUNTIME_DIR_NAME)
            .join(BROWSER4_BIN_DIR_NAME);
        let plugins_dir = extracted_root.join(BROWSER4_PLUGINS_DIR_NAME);
        let bin_dir = extracted_root.join(BROWSER4_BIN_DIR_NAME);
        fs::create_dir_all(&lib_dir).unwrap();
        fs::create_dir_all(&runtime_bin_dir).unwrap();
        fs::create_dir_all(&plugins_dir).unwrap();
        fs::create_dir_all(&bin_dir).unwrap();
        write(lib_dir.join("Browser4Bundle.jar"), "jar").unwrap();
        write(
            runtime_bin_dir.join(browser4_java_executable_name()),
            "java",
        )
        .unwrap();
        write(
            plugins_dir.join("browser4-swarm-4.14.0-rc.7.jar"),
            "jar",
        )
        .unwrap();
        write(bin_dir.join("start.sh"), "sh").unwrap();
        write(extracted_root.join(BROWSER4_BUNDLE_MANIFEST_FILE_NAME), "{}").unwrap();

        let metadata = InstalledBrowser4RuntimeMetadata {
            tag: tag.to_string(),
            asset_name: "browser4-bundle-runtime-windows-x64.zip".to_string(),
            download_url:
                "https://example.com/releases/download/v4.14.0-rc.7/bundle-windows-x64.zip"
                    .to_string(),
            installed_at: "2026-10-03T00:00:00Z".to_string(),
        };
        commit_installed_browser4_runtime(&extracted_root, metadata, None).unwrap();

        let install_dir = versioned_install_dir(tag);
        assert!(
            install_dir
                .join(BROWSER4_PLUGINS_DIR_NAME)
                .join("browser4-swarm-4.14.0-rc.7.jar")
                .is_file(),
            "plugins/ must survive the install — dropping it makes every \
             bundled plugin (notably the swarm backend) unavailable"
        );
        assert!(install_dir.join(BROWSER4_BIN_DIR_NAME).join("start.sh").is_file());
        assert!(install_dir
            .join(BROWSER4_BUNDLE_MANIFEST_FILE_NAME)
            .is_file());
        assert!(install_dir
            .join(BROWSER4_LIB_DIR_NAME)
            .join("Browser4Bundle.jar")
            .is_file());
    }

    #[test]
    fn test_copy_optional_bundle_members_tolerates_bundle_without_optional_members() {
        // Older bundles may ship neither plugins/ nor a manifest; the copy
        // must stay a no-op rather than fail the install.
        let tmp = test_temp_dir();
        let extracted_root = tmp.path().join("extracted");
        fs::create_dir_all(&extracted_root).unwrap();
        let target = tmp.path().join("install");
        fs::create_dir_all(&target).unwrap();

        let copied = copy_optional_bundle_members(&extracted_root, &target).unwrap();

        assert!(copied.is_empty(), "expected nothing to copy, got {copied:?}");
        assert!(!target.join(BROWSER4_PLUGINS_DIR_NAME).exists());
        assert!(!target.join(BROWSER4_BUNDLE_MANIFEST_FILE_NAME).exists());
    }

    #[test]
    fn test_is_runtime_bundle_root_returns_false_when_lib_dir_missing() {
        let tmp = test_temp_dir();
        fs::create_dir_all(tmp.path().join("runtime").join("bin")).unwrap();
        write(
            tmp.path()
                .join("runtime")
                .join("bin")
                .join(browser4_java_executable_name()),
            "java",
        )
        .unwrap();
        // lib/ directory absent → should not be detected as a bundle root.
        assert!(!is_runtime_bundle_root(tmp.path()));
    }

    #[test]
    fn test_is_runtime_bundle_root_returns_false_when_no_jar_files() {
        let tmp = test_temp_dir();
        fs::create_dir_all(tmp.path().join("lib")).unwrap();
        fs::create_dir_all(tmp.path().join("runtime").join("bin")).unwrap();
        write(
            tmp.path()
                .join("runtime")
                .join("bin")
                .join(browser4_java_executable_name()),
            "java",
        )
        .unwrap();
        // lib/ exists but contains no .jar files.
        assert!(!is_runtime_bundle_root(tmp.path()));
    }

    #[test]
    fn test_is_runtime_bundle_root_returns_false_when_java_binary_missing() {
        let tmp = test_temp_dir();
        fs::create_dir_all(tmp.path().join("lib")).unwrap();
        write(tmp.path().join("lib").join("browser4.jar"), "jar").unwrap();
        fs::create_dir_all(tmp.path().join("runtime").join("bin")).unwrap();
        // runtime/bin/ exists but the java executable is absent.
        assert!(!is_runtime_bundle_root(tmp.path()));
    }

    #[test]
    fn test_is_runtime_bundle_root_still_works_without_metadata_file() {
        // The key distinction from install_dir_contains_runtime: a freshly
        // extracted bundle has no browser4-installation.json yet, but it
        // should still be recognised.
        let tmp = test_temp_dir();
        fs::create_dir_all(tmp.path().join("lib")).unwrap();
        write(tmp.path().join("lib").join("browser4.jar"), "jar").unwrap();
        fs::create_dir_all(tmp.path().join("runtime").join("bin")).unwrap();
        write(
            tmp.path()
                .join("runtime")
                .join("bin")
                .join(browser4_java_executable_name()),
            "java",
        )
        .unwrap();

        // No metadata file present.
        assert!(!tmp.path().join("browser4-installation.json").exists());
        // install_dir_contains_runtime requires the metadata file → false.
        assert!(!install_dir_contains_runtime(tmp.path()));
        // is_runtime_bundle_root deliberately does NOT require it → true.
        assert!(is_runtime_bundle_root(tmp.path()));
    }

    #[test]
    fn test_materialize_installed_runtime_uses_versioned_layout() {
        let _guard = lock_env_mutex();
        let tmp = test_temp_dir();
        unsafe {
            env::set_var("BROWSER4_RUNTIME_DIR", tmp.path().as_os_str());
        }

        let runtime = materialize_installed_runtime(
            InstalledBrowser4RuntimeMetadata {
                tag: "v4.9.3".to_string(),
                asset_name: "browser4-runtime-windows-x64.zip".to_string(),
                download_url: "https://example.invalid/runtime.zip".to_string(),
                installed_at: "2026-05-26T00:00:00Z".to_string(),
            },
            true,
        );

        unsafe {
            env::remove_var("BROWSER4_RUNTIME_DIR");
        }

        // install_dir should be {runtime_data}/runtime/v4.9.3/
        assert!(runtime
            .install_dir
            .ends_with(Path::new("runtime").join("v4.9.3")));
        // lib_dir should be {install_dir}/lib/
        assert!(runtime.lib_dir.ends_with(Path::new("v4.9.3").join("lib")));
        // java_path should be {install_dir}/runtime/bin/java
        assert!(runtime.java_path.ends_with(
            Path::new("v4.9.3")
                .join("runtime")
                .join("bin")
                .join(browser4_java_executable_name())
        ));
        assert!(runtime.reused_existing);
    }

    #[test]
    fn test_server_startup_log_dir_uses_provided_log_dir() {
        let tmp = test_temp_dir();

        assert_eq!(server_startup_log_dir(Some(tmp.path())), tmp.path());
    }

    #[test]
    fn test_server_startup_log_dir_defaults_to_temp_cli_dir() {
        let expected = env::temp_dir()
            .join("browser4")
            .join("browser4-cli")
            .join("tmp")
            .join("cli");
        let actual = server_startup_log_dir(None);

        assert_eq!(actual, expected);
    }

    #[test]
    fn test_server_startup_log_path_includes_launch_kind_and_port() {
        let tmp = test_temp_dir();
        let jar_path = server_startup_log_path(Some(tmp.path()), &sample_launch_spec(), 9292);

        let jar_name = jar_path.file_name().unwrap().to_string_lossy();

        assert!(jar_path.starts_with(tmp.path()));
        assert!(jar_name.starts_with("browser4-server-jar-port9292-"));
        assert!(jar_name.ends_with(".log"));
    }

    #[test]
    fn test_format_server_wait_progress_unreachable_is_not_reported_as_error() {
        let progress = format_server_wait_progress(&ServerState::Unreachable(
            "error sending request for url (http://localhost:8182/actuator/health)".to_string(),
        ));

        assert_eq!(
            progress,
            "TCP port not open yet, JVM may still be loading..."
        );
    }

    #[test]
    fn test_format_server_wait_progress_starting_includes_status() {
        let progress =
            format_server_wait_progress(&ServerState::Starting("{\"status\":\"STARTING\"}".into()));

        assert_eq!(
            progress,
            "Spring Boot is UP, waiting for MCP tools ({\"status\":\"STARTING\"})"
        );
    }

    #[test]
    fn test_first_readiness_probe_is_not_hidden_behind_a_grace_period() {
        // A fixed multi-second wait made an AOT-ready backend (~2.2 s) look
        // like a 5 s cold start; the first probe must go out almost at once.
        assert_eq!(
            first_readiness_probe_delay(Duration::from_secs(60)),
            Duration::from_millis(150)
        );
    }

    #[test]
    fn test_first_readiness_probe_delay_is_capped_by_timeout() {
        assert_eq!(
            first_readiness_probe_delay(Duration::from_millis(50)),
            Duration::from_millis(50)
        );
    }

    #[test]
    fn test_readiness_poll_interval_is_fast_then_backs_off() {
        assert_eq!(
            readiness_poll_interval(Duration::ZERO, Duration::from_secs(120)),
            Duration::from_millis(200)
        );
        assert_eq!(
            readiness_poll_interval(Duration::from_secs(30), Duration::from_secs(120)),
            Duration::from_secs(1)
        );
    }

    #[test]
    fn test_readiness_poll_interval_never_sleeps_past_the_timeout() {
        assert_eq!(
            readiness_poll_interval(Duration::from_secs(5), Duration::from_secs(5)),
            Duration::ZERO
        );
        assert_eq!(
            readiness_poll_interval(Duration::from_millis(4990), Duration::from_secs(5)),
            Duration::from_millis(10)
        );
    }

    #[test]
    fn test_format_startup_log_timeout_details_includes_log_tail() {
        let tmp = test_temp_dir();
        let log_path = tmp.path().join("startup.log");
        write(
            &log_path,
            "line1\nline2\nline3\nline4\nline5\nline6\nline7\nline8\nline9\nline10\n",
        )
        .unwrap();

        let details = format_startup_log_timeout_details(Some(&log_path));

        assert!(details.contains("📄 Browser4 startup log"));
        assert!(details.contains(&format!("Path: {}", log_path.display())));
        assert!(details.contains("Tail:"));
        assert!(details.contains("line10"));
    }

    #[test]
    fn test_format_server_startup_failure_message_includes_sections() {
        let tmp = test_temp_dir();
        let log_path = tmp.path().join("startup.log");
        write(&log_path, "tail line 1\ntail line 2\n").unwrap();

        let message = format_server_startup_failure_message(
            "http://127.0.0.1:8182",
            Some("Browser4 did not become MCP-ready before the startup timeout elapsed."),
            "Last readiness probe result: connection refused",
            Some(Duration::from_secs(60)),
            Some(&log_path),
        );

        assert!(message.contains("🛑 Browser4 server startup failed"));
        assert!(message.contains("Server: http://127.0.0.1:8182"));
        assert!(message.contains("Timeout: 60s"));
        assert!(message.contains("💡 What to try"));
        assert!(message.contains("inspect the Browser4 startup log"));
        assert!(message.contains("🧾 Details"));
        assert!(message.contains("Last readiness probe result: connection refused"));
        assert!(message.contains("📄 Browser4 startup log"));
        assert!(message.contains("tail line 2"));
    }

    #[test]
    fn test_format_server_startup_failure_message_suggests_writable_dir_on_permission_error() {
        let tmp = test_temp_dir();
        let log_path = tmp.path().join("startup.log");
        // GBK-encoded `拒绝访问` after the ASCII exception/class name, matching
        // what a zh-CN Windows JVM writes when it cannot create logs/*.log.
        write(
            &log_path,
            b"java.io.FileNotFoundException: logs\\pulsar.log (\xBE\xDC\xBE\xF8\xB7\xC3\xCE\xCA)\n",
        )
        .unwrap();

        let message = format_server_startup_failure_message(
            "http://127.0.0.1:8182",
            Some("Browser4 did not become MCP-ready before the startup timeout elapsed."),
            "Last readiness probe result: connection refused",
            Some(Duration::from_secs(60)),
            Some(&log_path),
        );

        assert!(message.contains("BROWSER4_RUNTIME_DIR"));
        assert!(message.contains("unwritable logs/runtime directory"));
    }

    #[test]
    fn test_log_mentions_fatal_startup_error_detects_permission_denied() {
        // `拒绝访问` is GBK-encoded non-UTF-8; read as a lossy String the same
        // way read_startup_log_tail does, then the ASCII tokens must match.
        let bytes = b"java.io.FileNotFoundException: logs\\pulsar.dc.log (\xBE\xDC\xBE\xF8\xB7\xC3\xCE\xCA)\n\tat ch.qos.logback.core.FileAppender.openFile";
        let log = String::from_utf8_lossy(bytes);
        assert!(log_mentions_fatal_startup_error(&log));
    }

    #[test]
    fn test_log_mentions_fatal_startup_error_detects_spring_boot_failure() {
        let log = "***************************\nAPPLICATION FAILED TO START\n***************************\nDescription:\n\nWeb server failed to start. Port 8182 was already in use.";
        assert!(log_mentions_fatal_startup_error(log));
    }

    #[test]
    fn test_log_mentions_fatal_startup_error_ignores_transient_progress() {
        let log = "2026-08-15 03:22:51 [main] INFO  o.s.b.StartupInfoLogger - Starting Application v4.13.4-SNAPSHOT using Java 17";
        assert!(!log_mentions_fatal_startup_error(log));
    }

    #[test]
    fn test_log_mentions_fatal_startup_error_ignores_port_conflict_without_web_server() {
        // "already in use" alone must not trip the detector — only the
        // Spring Boot "Web server failed to start" pair is a real port conflict.
        let log = "some other component reports: address already in use";
        assert!(!log_mentions_fatal_startup_error(log));
    }

    #[test]
    fn test_format_server_startup_failure_message_no_writable_hint_without_permission_error() {
        let tmp = test_temp_dir();
        let log_path = tmp.path().join("startup.log");
        write(&log_path, "some unrelated startup failure\n").unwrap();

        let message = format_server_startup_failure_message(
            "http://127.0.0.1:8182",
            Some("Browser4 did not become MCP-ready before the startup timeout elapsed."),
            "Last readiness probe result: connection refused",
            Some(Duration::from_secs(60)),
            Some(&log_path),
        );

        assert!(!message.contains("BROWSER4_RUNTIME_DIR"));
    }

    #[test]
    fn test_read_startup_log_tail_decodes_non_utf8() {
        let tmp = test_temp_dir();
        let log_path = tmp.path().join("startup.log");
        write(
            &log_path,
            b"java.io.FileNotFoundException: logs\\pulsar.log (\xBE\xDC\xBE\xF8)\n",
        )
        .unwrap();

        let tail = read_startup_log_tail(&log_path);

        assert!(!tail.contains("failed to read startup log"));
        assert!(tail.contains("FileNotFoundException"));
        assert!(tail.contains("logs"));
    }

    #[test]
    fn test_create_server_startup_log_writes_header() {
        let tmp = test_temp_dir();
        let log = create_server_startup_log_in(Some(tmp.path()), &sample_launch_spec(), 8123)
            .expect("startup log creation should succeed");

        drop(log.stdout);
        drop(log.stderr);

        let contents = fs::read_to_string(&log.path).expect("startup log should be readable");
        assert!(contents.contains("Launching Browser4 Jar on port 8123"));
        assert!(contents.contains("program: program"));
        assert!(contents.contains("args: arg1 arg2"));
    }

    #[test]
    fn test_append_startup_log_message_writes_status_line() {
        let tmp = test_temp_dir();
        let log = create_server_startup_log_in(Some(tmp.path()), &sample_launch_spec(), 8182)
            .expect("startup log creation should succeed");

        append_startup_log_message_impl(&log.path, "test status line")
            .expect("startup log append should succeed");
        drop(log.stdout);
        drop(log.stderr);

        let contents = fs::read_to_string(&log.path).expect("startup log should be readable");
        assert!(contents.contains("test status line"));
    }

    #[test]
    fn test_is_browser4_root_rejects_missing_root_marker() {
        let tmp = test_temp_dir();
        let root = tmp.path().join("Browser4");
        create_dir_all(root.join("browser4-apps").join("browser4-standalone")).unwrap();
        create_dir_all(root.join("cli").join("browser4-cli")).unwrap();
        write(root.join("pom.xml"), "<project />").unwrap();
        write(
            root.join("browser4-apps")
                .join("browser4-standalone")
                .join("pom.xml"),
            "<project />",
        )
        .unwrap();
        write(
            root.join("cli").join("browser4-cli").join("Cargo.toml"),
            "[package]\nname = \"browser4-cli\"\n",
        )
        .unwrap();

        assert!(!is_browser4_root(&root));
    }

    fn create_browser4_root_in(parent: &Path) -> PathBuf {
        let root = parent.join("Browser4");
        create_dir_all(&root).unwrap();
        create_dir_all(root.join("browser4-apps").join("browser4-standalone")).unwrap();
        create_dir_all(root.join("cli").join("browser4-cli")).unwrap();
        write(root.join("ROOT.md"), "# Browser4\n").unwrap();
        write(root.join("VERSION"), "0.1.0\n").unwrap();
        write(root.join("pom.xml"), "<project />").unwrap();
        write(
            root.join("browser4-apps")
                .join("browser4-standalone")
                .join("pom.xml"),
            "<project />",
        )
        .unwrap();
        write(
            root.join("cli").join("browser4-cli").join("Cargo.toml"),
            "[package]\nname = \"browser4-cli\"\n",
        )
        .unwrap();
        root
    }

    // -------------------------------------------------------------------
    // normalize_release_tag
    // -------------------------------------------------------------------

    #[test]
    fn test_normalize_release_tag_empty_or_latest_returns_none() {
        assert_eq!(normalize_release_tag(None), None);
        assert_eq!(normalize_release_tag(Some("")), None);
        assert_eq!(normalize_release_tag(Some("  ")), None);
        assert_eq!(normalize_release_tag(Some("latest")), None);
        assert_eq!(normalize_release_tag(Some("LATEST")), None);
    }

    #[test]
    fn test_normalize_release_tag_adds_v_prefix() {
        assert_eq!(
            normalize_release_tag(Some("4.9.3")).as_deref(),
            Some("v4.9.3")
        );
        assert_eq!(
            normalize_release_tag(Some("4.10.0")).as_deref(),
            Some("v4.10.0")
        );
    }

    #[test]
    fn test_normalize_release_tag_keeps_existing_v_prefix() {
        assert_eq!(
            normalize_release_tag(Some("v4.9.3")).as_deref(),
            Some("v4.9.3")
        );
        assert_eq!(
            normalize_release_tag(Some("v4.10.0")).as_deref(),
            Some("v4.10.0")
        );
    }

    #[test]
    fn test_normalize_release_tag_trims_whitespace() {
        assert_eq!(
            normalize_release_tag(Some("  v4.9.3  ")).as_deref(),
            Some("v4.9.3")
        );
        assert_eq!(
            normalize_release_tag(Some("  4.10.0\t")).as_deref(),
            Some("v4.10.0")
        );
    }

    // -------------------------------------------------------------------
    // parse_release_tag_from_url (additional edge cases)
    // -------------------------------------------------------------------

    #[test]
    fn test_parse_release_tag_from_url_latest_pattern() {
        // When called on a "latest" URL (before redirect), the segment after
        // "download" is the asset filename, not a version tag.  The validator
        // rejects non-version-tag strings, returning None so callers fall
        // through to metadata-based resolution.
        let tag = parse_release_tag_from_url(
            "https://github.com/platonai/Browser4/releases/latest/download/browser4-runtime.zip",
        );
        assert_eq!(tag, None);
    }

    #[test]
    fn test_parse_release_tag_from_url_non_release_url_returns_none() {
        assert_eq!(
            parse_release_tag_from_url("https://example.com/other/path"),
            None
        );
        assert_eq!(
            parse_release_tag_from_url("https://github.com/platonai/Browser4/releases/tag/v4.9.3"),
            None
        );
    }

    #[test]
    fn test_parse_release_tag_from_url_malformed_url_returns_none() {
        assert_eq!(parse_release_tag_from_url("not-a-url"), None);
        assert_eq!(parse_release_tag_from_url(""), None);
    }

    // -------------------------------------------------------------------
    // is_valid_version_tag
    // -------------------------------------------------------------------

    #[test]
    fn test_is_valid_version_tag_accepts_stable_releases() {
        assert!(is_valid_version_tag("v4.11.2"));
        assert!(is_valid_version_tag("v4.11.9"));
        assert!(is_valid_version_tag("v0.1.0"));
        assert!(is_valid_version_tag("v100.200.300"));
    }

    #[test]
    fn test_is_valid_version_tag_accepts_prerelease() {
        assert!(is_valid_version_tag("v4.11.9-rc.1"));
        assert!(is_valid_version_tag("v4.11.9-alpha.2"));
        assert!(is_valid_version_tag("v4.11.9-beta.3"));
    }

    #[test]
    fn test_is_valid_version_tag_rejects_non_version_strings() {
        assert!(!is_valid_version_tag("latest"));
        assert!(!is_valid_version_tag("browser4-runtime.zip"));
        assert!(!is_valid_version_tag("browser4-linux-x64.tar.gz"));
        assert!(!is_valid_version_tag(""));
        assert!(!is_valid_version_tag("v"));
        assert!(!is_valid_version_tag("v."));
        assert!(!is_valid_version_tag(".v4.11"));
        assert!(!is_valid_version_tag("4.11.2")); // missing 'v' prefix
    }

    // -------------------------------------------------------------------
    // parse_github_owner_repo
    // -------------------------------------------------------------------

    #[test]
    fn test_parse_github_owner_repo_extracts_owner_and_repo() {
        let mirror = DownloadMirror {
            name: "github".to_string(),
            base_url: "https://github.com/platonai/Browser4/releases".to_string(),
            supports_latest_resolution: true,
            latest_path: None,
        };
        let (owner, repo) = parse_github_owner_repo(&mirror).unwrap();
        assert_eq!(owner, "platonai");
        assert_eq!(repo, "Browser4");
    }

    #[test]
    fn test_parse_github_owner_repo_rejects_non_github_mirrors() {
        let mirror = DownloadMirror {
            name: "aliyun-oss".to_string(),
            base_url: "https://browser4.oss-cn-beijing.aliyuncs.com/releases".to_string(),
            supports_latest_resolution: true,
            latest_path: None,
        };
        assert!(parse_github_owner_repo(&mirror).is_none());
    }

    #[test]
    fn test_parse_github_owner_repo_rejects_non_github_host() {
        let mirror = DownloadMirror {
            name: "custom".to_string(),
            base_url: "https://gitlab.example.com/owner/repo/releases".to_string(),
            supports_latest_resolution: true,
            latest_path: None,
        };
        assert!(parse_github_owner_repo(&mirror).is_none());
    }

    // -------------------------------------------------------------------
    // is_rc_tag
    // -------------------------------------------------------------------

    #[test]
    fn test_is_rc_tag_accepts_rc_labels() {
        assert!(is_rc_tag("v4.14.0-rc.1"));
        assert!(is_rc_tag("v4.14.0-rc"));
        assert!(is_rc_tag("v4.14.0-RC.2"));
        assert!(is_rc_tag("v4.14.0-rc.10"));
    }

    #[test]
    fn test_is_rc_tag_rejects_non_rc_labels() {
        assert!(!is_rc_tag("v4.14.0"));
        assert!(!is_rc_tag("v4.14.0-ci.3"));
        assert!(!is_rc_tag("v4.14.0-alpha.1"));
        assert!(!is_rc_tag("v4.14.0-beta.2"));
        assert!(!is_rc_tag("v4.14.0-dry_run.1"));
        assert!(!is_rc_tag("not-a-tag"));
        assert!(!is_rc_tag(""));
    }

    // -------------------------------------------------------------------
    // compare_base_versions / pick_newest_tag_newer_than
    // -------------------------------------------------------------------

    #[test]
    fn test_compare_base_versions_ignores_prerelease_suffix() {
        use std::cmp::Ordering;
        assert_eq!(
            compare_base_versions("v4.14.0-rc.1", "v4.13.11"),
            Ordering::Greater
        );
        assert_eq!(compare_base_versions("v4.14.0-rc.1", "v4.14.0"), Ordering::Equal);
        assert_eq!(compare_base_versions("v4.13.11-rc.9", "v4.13.11"), Ordering::Equal);
        assert_eq!(
            compare_base_versions("v4.13.11-rc.1", "v4.14.0-rc.2"),
            Ordering::Less
        );
    }

    #[test]
    fn test_pick_newest_tag_newer_than_filters_and_orders() {
        let tags = vec![
            "v4.13.11-rc.5".to_string(),
            "v4.14.0-rc.1".to_string(),
            "v4.14.0-rc.2".to_string(),
            "v4.12.0-rc.3".to_string(),
        ];
        assert_eq!(
            pick_newest_tag_newer_than(&tags, "v4.13.11").as_deref(),
            Some("v4.14.0-rc.2")
        );
    }

    #[test]
    fn test_pick_newest_tag_newer_than_ignores_same_base_version() {
        // A release candidate of the *current* stable version is not newer.
        let tags = vec!["v4.13.11-rc.1".to_string(), "v4.13.11-rc.2".to_string()];
        assert_eq!(pick_newest_tag_newer_than(&tags, "v4.13.11"), None);
    }

    #[test]
    fn test_pick_newest_tag_newer_than_none_when_empty_or_older() {
        assert_eq!(pick_newest_tag_newer_than(&[], "v4.13.11"), None);
        let tags = vec!["v4.12.0-rc.1".to_string()];
        assert_eq!(pick_newest_tag_newer_than(&tags, "v4.13.11"), None);
    }

    // -------------------------------------------------------------------
    // install_dir_contains_runtime
    // -------------------------------------------------------------------

    #[test]
    fn test_install_dir_contains_runtime_valid() {
        let tmp = test_temp_dir();
        // The metadata file is required — a missing file signals a truncated
        // or partially-committed install that should be re-downloaded.
        write(
            tmp.path().join("browser4-installation.json"),
            r#"{"tag":"v4.10.0","asset_name":"bundle.tar.gz","download_url":"https://example.com/bundle.tar.gz","installed_at":"2026-01-01T00:00:00Z"}"#,
        )
        .unwrap();
        let lib_dir = tmp.path().join("lib");
        fs::create_dir_all(&lib_dir).unwrap();
        write(lib_dir.join("browser4.jar"), "jar-content").unwrap();
        let runtime_bin = tmp.path().join("runtime").join("bin");
        fs::create_dir_all(&runtime_bin).unwrap();
        write(runtime_bin.join(browser4_java_executable_name()), "java").unwrap();
        set_test_file_executable(&runtime_bin.join(browser4_java_executable_name()));
        assert!(install_dir_contains_runtime(tmp.path()));
    }

    #[test]
    fn test_install_dir_contains_runtime_missing_lib_dir() {
        let tmp = test_temp_dir();
        assert!(!install_dir_contains_runtime(tmp.path()));
    }

    #[test]
    fn test_install_dir_contains_runtime_missing_java() {
        let tmp = test_temp_dir();
        fs::create_dir_all(tmp.path().join("lib")).unwrap();
        write(tmp.path().join("lib").join("browser4.jar"), "jar").unwrap();
        assert!(!install_dir_contains_runtime(tmp.path()));
    }

    #[test]
    fn test_install_dir_contains_runtime_empty_lib_dir() {
        let tmp = test_temp_dir();
        fs::create_dir_all(tmp.path().join("lib")).unwrap();
        let runtime_bin = tmp.path().join("runtime").join("bin");
        fs::create_dir_all(&runtime_bin).unwrap();
        write(runtime_bin.join(browser4_java_executable_name()), "java").unwrap();
        // No jar files in lib/
        assert!(!install_dir_contains_runtime(tmp.path()));
    }

    // -------------------------------------------------------------------
    // read_installed_browser4_runtime_metadata
    // -------------------------------------------------------------------

    #[test]
    fn test_metadata_round_trip() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let tag = "v4.9.3";
        let _env = TestEnvGuard::lock(&tmp.path());
        setup_valid_versioned_runtime(&tmp.path().join("runtime-data"), tag);

        // Write metadata into the versioned install dir.
        let metadata_path = tmp
            .path()
            .join("runtime-data")
            .join("runtime")
            .join(tag)
            .join("browser4-installation.json");
        let metadata = InstalledBrowser4RuntimeMetadata {
            tag: tag.to_string(),
            asset_name: "browser4-runtime-linux-x64.tar.gz".to_string(),
            download_url: "https://example.com/releases/download/v4.9.3/bundle.tar.gz".to_string(),
            installed_at: "2026-06-01T00:00:00Z".to_string(),
        };
        let json = serde_json::to_string_pretty(&metadata).unwrap();
        fs::write(&metadata_path, json).unwrap();

        let read = read_installed_browser4_runtime_metadata();
        assert!(read.is_some(), "Expected metadata to be readable");
        let read = read.unwrap();
        assert_eq!(read.tag, "v4.9.3");
        assert_eq!(read.asset_name, "browser4-runtime-linux-x64.tar.gz");
        assert_eq!(read.installed_at, "2026-06-01T00:00:00Z");
    }

    #[test]
    fn test_metadata_missing_file_returns_none() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let _env = TestEnvGuard::lock(&tmp.path());
        // No runtime installed at all → metadata is None.
        let read = read_installed_browser4_runtime_metadata();
        assert!(read.is_none());
    }

    #[test]
    fn test_metadata_corrupted_json_returns_none() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let tag = "v4.9.3";
        let _env = TestEnvGuard::lock(&tmp.path());
        setup_valid_versioned_runtime(&tmp.path().join("runtime-data"), tag);

        // Corrupt the metadata file.
        let metadata_path = tmp
            .path()
            .join("runtime-data")
            .join("runtime")
            .join(tag)
            .join("browser4-installation.json");
        fs::write(&metadata_path, "not valid json {{{").unwrap();

        let read = read_installed_browser4_runtime_metadata();
        assert!(read.is_none());
    }

    // -------------------------------------------------------------------
    // Development-mode ports (one backend per checkout)
    // -------------------------------------------------------------------

    #[test]
    fn dev_port_range_starts_at_8282() {
        assert_eq!(DEV_SERVER_PORT_START, 8282);
        assert!(is_dev_port(8282));
        assert!(is_dev_port(DEV_SERVER_PORT_START + DEV_SERVER_PORT_SCAN_LIMIT - 1));
        assert!(!is_dev_port(DEV_SERVER_PORT_START + DEV_SERVER_PORT_SCAN_LIMIT));
        // The production default is deliberately outside the dev range.
        assert!(!is_dev_port(8182));
    }

    #[test]
    fn fresh_workspace_allocates_from_the_scanner() {
        // No state file: whatever the allocator returns is used, so a second
        // checkout on an occupied 8282 lands on 8283.
        let (url, decision) = decide_dev_base_url("http://localhost:8182", false, &|_| true, &|| Some(8283));
        assert_eq!(url, "http://127.0.0.1:8283");
        assert_eq!(decision, DevBaseUrlDecision::Allocated);
    }

    #[test]
    fn fresh_workspace_takes_8282_when_free() {
        let (url, decision) = decide_dev_base_url("http://localhost:8182", false, &|_| true, &|| {
            Some(DEV_SERVER_PORT_START)
        });
        assert_eq!(url, "http://127.0.0.1:8282");
        assert_eq!(decision, DevBaseUrlDecision::Allocated);
    }

    #[test]
    fn recorded_dev_port_is_reused_when_free_or_ours() {
        for recorded in ["http://127.0.0.1:8283", "http://localhost:8283/"] {
            let (url, decision) = decide_dev_base_url(recorded, true, &|_| true, &|| Some(8282));
            assert_eq!(url, recorded.trim_end_matches('/'));
            assert_eq!(decision, DevBaseUrlDecision::ReusedRecorded);
        }
    }

    #[test]
    fn recorded_dev_port_taken_over_by_another_workspace_is_reallocated() {
        // 8283 is listening but is NOT this workspace's server (is_usable false).
        let (url, decision) = decide_dev_base_url("http://127.0.0.1:8283", true, &|_| false, &|| Some(8282));
        assert_eq!(url, "http://127.0.0.1:8282");
        assert_eq!(decision, DevBaseUrlDecision::Allocated);
    }

    #[test]
    fn recorded_privileged_loopback_port_is_reallocated_not_sticky() {
        // Regression: a workspace whose state recorded `http://127.0.0.1:1`
        // started its backend on port 1 and reported that as the server URL
        // forever.  A dev backend can never own a privileged port, so the
        // recorded value is stale state, not a choice to honour.
        for recorded in [
            "http://127.0.0.1:1",
            "http://localhost:1",
            "http://127.0.0.1:80",
            "http://127.0.0.1:0",
        ] {
            let (url, decision) =
                decide_dev_base_url(recorded, true, &|_| true, &|| Some(DEV_SERVER_PORT_START));
            assert_eq!(url, "http://127.0.0.1:8282", "recorded {recorded}");
            assert_eq!(decision, DevBaseUrlDecision::Allocated, "recorded {recorded}");
        }
    }

    #[test]
    fn privileged_port_detection_starts_at_1024() {
        for port in [0u16, 1, 80, 1023] {
            assert!(is_privileged_port(port), "{port} is privileged");
        }
        for port in [1024u16, 8282, 18182] {
            assert!(!is_privileged_port(port), "{port} is not privileged");
        }
    }

    #[test]
    fn explicit_recorded_servers_are_honoured() {
        // Remote hosts, hand-picked loopback ports and the production default
        // all survive untouched even when their probe says "not ours".
        for recorded in [
            "http://127.0.0.1:8182",
            "http://localhost:8182",
            "http://127.0.0.1:9999",
            "http://browser4-server:8182",
            "https://browser4.example.com",
        ] {
            let (url, decision) = decide_dev_base_url(recorded, true, &|_| false, &|| Some(8282));
            assert_eq!(url, recorded, "recorded URL {recorded} must be honoured");
            assert_eq!(decision, DevBaseUrlDecision::ReusedRecorded);
        }
    }

    #[test]
    fn dev_allocation_falls_back_to_recorded_url_when_range_is_exhausted() {
        let (url, decision) = decide_dev_base_url("http://localhost:8182", false, &|_| false, &|| None);
        assert_eq!(url, "http://localhost:8182");
        assert_eq!(decision, DevBaseUrlDecision::FellBackToRecorded);
    }

    #[test]
    fn base_url_source_labels_name_the_origin() {
        assert_eq!(BaseUrlSource::ServerFlag.label(), "--server flag");
        assert!(BaseUrlSource::DevAllocation.label().contains("allocation"));
        assert!(BaseUrlSource::RecordedState.label().contains("recorded"));
        assert!(BaseUrlSource::Config.label().contains("config"));
        assert!(BaseUrlSource::DevFallback.label().contains("no free"));
    }

    #[test]
    fn cold_start_progress_degrades_to_a_single_line_when_not_a_terminal() {
        // Regression: piping (or capturing) the CLI used to receive dozens of
        // `\r\x1b[K⠋ Starting server...` animation frames.
        assert_eq!(
            startup_progress_mode(false, true),
            StartupProgressMode::SingleLine
        );
        assert_eq!(
            startup_progress_mode(true, true),
            StartupProgressMode::Animated
        );
        // A warm start says nothing either way: no spinner, no start line.
        assert_eq!(
            startup_progress_mode(true, false),
            StartupProgressMode::Silent
        );
        assert_eq!(
            startup_progress_mode(false, false),
            StartupProgressMode::Silent
        );
    }

    #[test]
    fn workspace_state_slug_is_stable_and_checkout_specific() {
        let a = workspace_state_slug(Path::new("D:/ws/Browser4-4.13"));
        let b = workspace_state_slug(Path::new("D:/ws/Browser4-4.14"));
        assert_eq!(a, workspace_state_slug(Path::new("D:/ws/Browser4-4.13")));
        assert_ne!(a, b, "different checkouts must not share a state namespace");
        assert!(a.starts_with("Browser4-4.13-"), "slug was {a}");
        assert!(!a.contains('/') && !a.contains('\\') && !a.contains(':'));
    }

    #[test]
    fn workspace_state_slug_separates_same_named_checkouts() {
        // Two clones that happen to share a folder name still get their own
        // state dirs (and therefore their own ports).
        let a = workspace_state_slug(Path::new("D:/work/browser4"));
        let b = workspace_state_slug(Path::new("E:/other/browser4"));
        assert_ne!(a, b);
    }

    #[test]
    fn loopback_detection_covers_localhost_and_ip_literals() {
        for url in [
            "http://localhost:8182",
            "http://127.0.0.1:8282",
            "http://[::1]:8282",
        ] {
            let parsed = reqwest::Url::parse(url).unwrap();
            assert!(is_loopback_base_url(&parsed), "{url} is loopback");
        }
        let remote = reqwest::Url::parse("http://browser4-server:8182").unwrap();
        assert!(!is_loopback_base_url(&remote));
    }


    // -------------------------------------------------------------------
    // Development-mode app data isolation
    // -------------------------------------------------------------------

    #[test]
    fn workspace_app_data_path_is_the_app_data_dir_of_the_state_namespace() {
        let Some(path) = workspace_app_data_path() else {
            // BROWSER4_CLI_FORCE_REMOTE_BUNDLE is set — development mode off.
            return;
        };
        assert_eq!(path.file_name().and_then(|n| n.to_str()), Some("app-data"));
        let parent = path.parent().expect("app-data always has a parent");
        // The parent is the effective CLI state dir.  Compared structurally
        // (not by re-resolving it) because other tests mutate
        // BROWSER4_CLI_STATE_DIR / BROWSER4_CLI_INVOKE_DIR concurrently — and
        // because the app data path is *defined* as `<state dir>/app-data`.
        assert!(
            parent.ends_with("workspaces")
                || parent.file_name().is_some(),
            "unexpected app data parent: {}",
            parent.display()
        );
    }

    #[test]
    fn config_tree_fingerprint_tracks_names_and_content() {
        let tmp = test_temp_dir();
        let dir = tmp.path().join("config");
        let enabled = dir.join("conf-enabled");
        create_dir_all(&enabled).unwrap();
        write(enabled.join("application-private.properties"), "a=1\n").unwrap();

        let first = config_tree_fingerprint(&dir);
        assert_eq!(first, config_tree_fingerprint(&dir), "fingerprint is stable");

        write(enabled.join("extra.properties"), "b=1\n").unwrap();
        assert_ne!(
            first,
            config_tree_fingerprint(&dir),
            "a new config file must change the fingerprint"
        );
    }

    #[test]
    fn plain_directories_are_not_mistaken_for_links() {
        let tmp = test_temp_dir();
        assert!(!is_directory_link(tmp.path()));
        assert!(!is_directory_link(&tmp.path().join("does-not-exist")));
    }

    #[test]
    fn seeding_exposes_the_global_config_inside_the_workspace() {
        let tmp = test_temp_dir();
        let source = tmp.path().join("global").join("config");
        create_dir_all(source.join("conf-enabled")).unwrap();
        create_dir_all(source.join("mcp")).unwrap();
        write(
            source.join("conf-enabled").join("application-private.properties"),
            "deepseek.api.key=test-only\n",
        )
        .unwrap();

        let target = tmp.path().join("app-data").join("config");
        seed_config_from(&source, &target).unwrap();

        // Whether the tree was linked or copied, the keys must be readable.
        let seeded = target
            .join("conf-enabled")
            .join("application-private.properties");
        assert_eq!(
            fs::read_to_string(&seeded).unwrap(),
            "deepseek.api.key=test-only\n"
        );

        // Seeding again is idempotent, and additive when the global tree grows
        // (the copy fallback re-syncs from the fingerprint).
        seed_config_from(&source, &target).unwrap();
        write(source.join("conf-enabled").join("added.properties"), "x=1\n").unwrap();
        seed_config_from(&source, &target).unwrap();
        assert!(target.join("conf-enabled").join("added.properties").is_file());
        assert_eq!(fs::read_to_string(&seeded).unwrap(), "deepseek.api.key=test-only\n");
    }

    #[test]
    fn seeding_creates_an_empty_config_dir_when_nothing_is_configured() {
        let tmp = test_temp_dir();
        let source = tmp.path().join("global").join("config"); // never created
        let target = tmp.path().join("app-data").join("config");

        seed_config_from(&source, &target).unwrap();
        assert!(target.is_dir(), "the backend must find a config dir");
        assert_eq!(fs::read_dir(&target).unwrap().count(), 0);
    }

    // -------------------------------------------------------------------
    // Shared browser prototype
    // -------------------------------------------------------------------

    /// Linking is attempted first; on hosts/filesystems where it is
    /// unavailable the function must degrade to "workspace keeps its own
    /// prototype" instead of failing or copying a whole profile tree.
    #[test]
    fn prototype_is_linked_to_the_global_one() {
        let tmp = test_temp_dir();
        let source = tmp.path().join("global").join("prototype");
        create_dir_all(source.join("google-chrome")).unwrap();
        write(source.join("marker.txt"), "prototype-state\n").unwrap();

        let target = tmp.path().join("workspace").join("prototype");
        create_dir_all(target.parent().unwrap()).unwrap();
        share_browser_prototype(&source, &target);

        if !is_directory_link(&target) {
            // Linking unsupported here (e.g. restricted filesystem).
            assert!(!target.exists(), "no copy may be made as a fallback");
            return;
        }
        assert_eq!(
            fs::read_to_string(target.join("marker.txt")).unwrap(),
            "prototype-state\n",
            "the shared prototype must be visible through the link"
        );
        // Writes land in the single shared tree, not in a per-workspace copy.
        write(target.join("written-through-link.txt"), "x\n").unwrap();
        assert!(source.join("written-through-link.txt").is_file());

        // Idempotent.
        share_browser_prototype(&source, &target);
        assert!(is_directory_link(&target));
    }

    #[test]
    fn prototype_link_creates_the_global_prototype_when_missing() {
        let tmp = test_temp_dir();
        let source = tmp.path().join("global").join("prototype"); // not created
        let target = tmp.path().join("workspace").join("prototype");
        create_dir_all(target.parent().unwrap()).unwrap();

        share_browser_prototype(&source, &target);

        if !is_directory_link(&target) {
            return; // linking unsupported
        }
        assert!(source.is_dir(), "the global prototype becomes the single source");
        assert!(is_directory_link(&target));
    }

    #[test]
    fn prototype_replaces_an_empty_workspace_dir_but_never_user_data() {
        let tmp = test_temp_dir();
        let source = tmp.path().join("global").join("prototype");
        create_dir_all(&source).unwrap();

        // Empty workspace prototype: replaced by the shared link.
        let empty = tmp.path().join("ws-empty").join("prototype");
        create_dir_all(&empty).unwrap();
        share_browser_prototype(&source, &empty);
        let linked = is_directory_link(&empty);
        if linked {
            assert!(is_directory_link(&empty));
        }

        // Directory skeleton without files (what the backend creates on first
        // launch) is still replaceable — it holds no user data.
        let skeleton = tmp.path().join("ws-skeleton").join("prototype");
        create_dir_all(skeleton.join("google-chrome").join("Default")).unwrap();
        share_browser_prototype(&source, &skeleton);
        if linked {
            assert!(
                is_directory_link(&skeleton),
                "a file-less prototype skeleton must be replaceable"
            );
        }

        // Non-empty workspace prototype: left untouched (cannot be recovered
        // if we deleted it), regardless of whether linking works.
        let populated = tmp.path().join("ws-data").join("prototype");
        create_dir_all(populated.join("PULSAR_CHROME")).unwrap();
        write(populated.join("PULSAR_CHROME").join("keep.txt"), "user-data\n").unwrap();
        share_browser_prototype(&source, &populated);
        assert!(
            !is_directory_link(&populated),
            "a populated prototype must never be replaced by a link"
        );
        assert_eq!(
            fs::read_to_string(populated.join("PULSAR_CHROME").join("keep.txt")).unwrap(),
            "user-data\n"
        );
    }

    #[test]
    fn shared_app_data_entries_cover_config_and_prototype() {
        let relatives: Vec<String> = SHARED_APP_DATA_ENTRIES
            .iter()
            .map(|entry| entry.relative.join("/"))
            .collect();
        assert_eq!(relatives, vec!["config", "browser/chrome/prototype"]);
        assert!(SHARED_APP_DATA_ENTRIES
            .iter()
            .all(|entry| entry.relative == entry.global_relative));
    }

    #[test]
    fn join_components_uses_native_separators() {
        let root = Path::new("base");
        let joined = join_components(root, BROWSER_PROTOTYPE_COMPONENTS);
        assert_eq!(
            joined,
            root.join("browser").join("chrome").join("prototype")
        );
        // The Windows link step shells out to `cmd`, which reads a forward
        // slash as a switch — the joined path must not contain one.
        assert!(
            joined.components().count() == 4,
            "unexpected component count for {}",
            joined.display()
        );
    }

    #[test]
    fn workspace_match_token_is_regex_safe() {        let Some(token) = workspace_match_token() else {
            return;
        };
        assert!(
            token.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.'),
            "token {token} must be safe to embed in a PowerShell -match pattern"
        );
        assert_eq!(token, workspace_state_slug(&dev_workspace_root().unwrap()));
    }

    #[test]
    fn workspace_browser_data_roots_point_into_the_workspace_app_data() {
        let roots = workspace_browser_data_roots();
        if roots.is_empty() {
            // Development mode off (or a concurrent test flipped the env).
            return;
        }
        assert_eq!(roots.len(), 1, "one browser data root per workspace");
        assert!(
            roots[0].ends_with(Path::new("browser").join("chrome")),
            "unexpected browser data root: {}",
            roots[0].display()
        );
    }


    // -------------------------------------------------------------------
    // resolve_base_url config fallback tests
    // -------------------------------------------------------------------

    #[test]
    fn test_resolve_base_url_falls_back_to_config_server() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let _env = TestEnvGuard::lock(&tmp.path());

        // No persisted state, but config has `server` set.
        fs::write(
            tmp.path().join("state").join("config.json"),
            r#"{"server":"http://config:9000"}"#,
        )
        .unwrap();

        assert_eq!(resolve_base_url(None, None), "http://config:9000");
    }

    #[test]
    fn test_resolve_base_url_config_server_beats_persisted_state() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let _env = TestEnvGuard::lock(&tmp.path());

        fs::write(
            tmp.path().join("state").join("config.json"),
            r#"{"server":"http://config:9000"}"#,
        )
        .unwrap();
        fs::write(
            tmp.path().join("state").join("cli-state.json"),
            r#"{"baseUrl":"http://state:9002"}"#,
        )
        .unwrap();

        assert_eq!(resolve_base_url(None, None), "http://config:9000");
    }

    #[test]
    fn test_resolve_base_url_override_beats_config_server() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let _env = TestEnvGuard::lock(&tmp.path());

        fs::write(
            tmp.path().join("state").join("config.json"),
            r#"{"server":"http://config:9000"}"#,
        )
        .unwrap();

        assert_eq!(
            resolve_base_url(Some("http://flag:9001"), None),
            "http://flag:9001"
        );
    }

    #[test]
    fn test_resolve_base_url_uses_state_when_no_config() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let _env = TestEnvGuard::lock(&tmp.path());

        fs::write(
            tmp.path().join("state").join("cli-state.json"),
            r#"{"baseUrl":"http://state:9002"}"#,
        )
        .unwrap();

        assert_eq!(resolve_base_url(None, None), "http://state:9002");
    }

    // -------------------------------------------------------------------
    // Helpers for new-layout tests
    // -------------------------------------------------------------------

    /// On Unix, mark a file as executable so that `install_dir_contains_runtime`
    /// doesn't reject it for missing the execute bit (it checks `mode & 0o111`).
    /// On other platforms this is a no-op.
    fn set_test_file_executable(path: &Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = fs::metadata(path) {
                let mut perms = meta.permissions();
                perms.set_mode(0o755);
                let _ = fs::set_permissions(path, perms);
            }
        }
        #[cfg(not(unix))]
        {
            let _ = path;
        }
    }

    /// Set up a fully valid versioned runtime directory so that
    /// `install_dir_contains_runtime` and `browser4_install_dir` both succeed.
    /// Also writes `current.tag`.
    fn setup_valid_versioned_runtime(_tmp: &Path, tag: &str) -> PathBuf {
        let dir = versioned_install_dir(tag);
        let lib = dir.join("lib");
        let rt_bin = dir.join("runtime").join("bin");
        fs::create_dir_all(&lib).unwrap();
        fs::create_dir_all(&rt_bin).unwrap();
        fs::write(lib.join("browser4.jar"), "fake-jar").unwrap();
        let java = rt_bin.join(browser4_java_executable_name());
        fs::write(&java, "fake-java").unwrap();
        set_test_file_executable(&java);
        // Write the installation metadata file required by install_dir_contains_runtime.
        fs::write(
            dir.join(BROWSER4_INSTALL_METADATA_FILE_NAME),
            format!(
                r#"{{"tag":"{}","asset_name":"bundle.tar.gz","download_url":"https://example.com/bundle.tar.gz","installed_at":"2026-01-01T00:00:00Z"}}"#,
                tag
            ),
        )
        .unwrap();
        write_current_tag(tag).unwrap();
        dir
    }

    // -------------------------------------------------------------------
    // New layout: versioned install dirs, current.tag, migration
    // -------------------------------------------------------------------

    #[test]
    fn test_current_tag_read_write_round_trip() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let _env = TestEnvGuard::lock(&tmp.path());

        // No tag yet → None (and no legacy install to migrate).
        assert!(read_current_tag().is_none());

        // Write a tag with a valid versioned install → should read back.
        setup_valid_versioned_runtime(&tmp.path().join("runtime-data"), "v4.11.0");
        assert_eq!(read_current_tag().as_deref(), Some("v4.11.0"));

        // Overwrite with a different tag.
        setup_valid_versioned_runtime(&tmp.path().join("runtime-data"), "v4.12.0");
        assert_eq!(read_current_tag().as_deref(), Some("v4.12.0"));
    }

    #[test]
    fn test_versioned_install_dir_path() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let _env = TestEnvGuard::lock(&tmp.path());

        let dir = versioned_install_dir("v4.10.0");
        assert!(dir.ends_with(Path::new("runtime").join("v4.10.0")));

        // Write a valid runtime and verify browser4_install_dir resolves.
        setup_valid_versioned_runtime(&tmp.path().join("runtime-data"), "v4.10.0");
        let resolved = resolve_current_install_dir().unwrap();
        // Both paths should point to the same versioned install (canonicalization
        // may add \\?\ prefix on Windows — compare file names instead).
        assert!(resolved.ends_with(Path::new("runtime").join("v4.10.0")));
        assert!(resolved.join("lib").join("browser4.jar").exists());
    }

    #[test]
    fn test_prune_old_runtime_versions_keeps_newest_three_and_active() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let _env = TestEnvGuard::lock(&tmp.path());

        let versions = runtime_versions_dir();
        create_dir_all(&versions).unwrap();
        for tag in ["v4.10.0", "v4.11.0", "v4.12.0", "v4.13.0", "v4.14.0"] {
            create_dir_all(versions.join(tag)).unwrap();
        }
        // Unrelated entries the pruner must never touch.
        create_dir_all(versions.join(".staging-v4.15.0-123")).unwrap();
        create_dir_all(versions.join("not-a-version")).unwrap();
        write(current_tag_file_path(), "v4.10.0\n").unwrap();
        // Download-cache entries for the same versions.
        let cache = browser4_download_cache_dir();
        for tag in ["v4.10.0", "v4.11.0", "v4.14.0"] {
            create_dir_all(cache.join(tag)).unwrap();
        }

        prune_old_runtime_versions(3);

        // The newest three survive ...
        assert!(versions.join("v4.14.0").is_dir());
        assert!(versions.join("v4.13.0").is_dir());
        assert!(versions.join("v4.12.0").is_dir());
        // ... plus the active tag, even though it is older than the cut-off.
        assert!(versions.join("v4.10.0").is_dir());
        // Everything older than the cut-off is gone.
        assert!(!versions.join("v4.11.0").exists());
        // Non-version entries are left alone.
        assert!(versions.join(".staging-v4.15.0-123").is_dir());
        assert!(versions.join("not-a-version").is_dir());
        // Cached archives follow the same keep set.
        assert!(cache.join("v4.14.0").is_dir());
        assert!(cache.join("v4.10.0").is_dir(), "active version's cache stays");
        assert!(!cache.join("v4.11.0").exists());
    }

    #[test]
    fn test_prune_old_runtime_versions_keeps_pending_tag() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let _env = TestEnvGuard::lock(&tmp.path());

        let versions = runtime_versions_dir();
        create_dir_all(&versions).unwrap();
        for tag in ["v4.10.0", "v4.11.0", "v4.12.0", "v4.13.0", "v4.14.0"] {
            create_dir_all(versions.join(tag)).unwrap();
        }
        write(current_tag_file_path(), "v4.14.0\n").unwrap();
        // A pre-downloaded runtime waiting for activation must never be pruned.
        let mut state = crate::update_check::load_state();
        state.pending_tag = Some("v4.10.0".to_string());
        crate::update_check::save_state(&state);

        prune_old_runtime_versions(3);

        assert!(versions.join("v4.10.0").is_dir(), "pending tag must survive");
        assert!(versions.join("v4.14.0").is_dir());
        assert!(versions.join("v4.12.0").is_dir(), "newest three stay");
        assert!(!versions.join("v4.11.0").exists());
    }

    #[test]
    fn test_java_argfile_token_normalizes_windows_paths() {
        // Verbatim prefix is stripped, backslashes become forward slashes so
        // the java launcher's escape processing (`\t`, `\n`, ...) cannot
        // corrupt paths inside the argfile.
        assert_eq!(
            java_argfile_token(r"\\?\C:\Users\john\app\lib\a.jar"),
            "C:/Users/john/app/lib/a.jar"
        );
        assert_eq!(
            java_argfile_token(r"C:\Program Files\Browser4\lib\a.jar"),
            "\"C:/Program Files/Browser4/lib/a.jar\"" // whitespace → quoted
        );
        // The `-cp` classpath is ONE `;`-joined token whose every entry may
        // carry its own verbatim prefix (the runtime data dir is
        // canonicalized) — all of them must be stripped, not just a leading
        // one, otherwise the entries turn into unopenable `//?/` paths.
        assert_eq!(
            java_argfile_token(
                r"\\?\C:\app\lib\Bundle.jar;\\?\C:\app\lib\EvalEx-2.0.jar;\\?\C:\app\lib\kotlin.jar"
            ),
            "C:/app/lib/Bundle.jar;C:/app/lib/EvalEx-2.0.jar;C:/app/lib/kotlin.jar"
        );
        // AOT cache options embed the verbatim prefix after `=`.
        assert_eq!(
            java_argfile_token(r"-XX:AOTCacheOutput=\\?\C:\Users\runtime\aot\app.aot"),
            "-XX:AOTCacheOutput=C:/Users/runtime/aot/app.aot"
        );
        assert_eq!(
            java_argfile_token(r"-XX:AOTCache=\\?\C:\Users\runtime\aot\app.aot"),
            "-XX:AOTCache=C:/Users/runtime/aot/app.aot"
        );
        // UNC paths canonicalize to `\\?\UNC\server\share\...`.
        assert_eq!(
            java_argfile_token(r"\\?\UNC\server\share\app\lib\a.jar"),
            "//server/share/app/lib/a.jar"
        );
        // Non-path arguments pass through untouched.
        assert_eq!(
            java_argfile_token("--server.port=8182"),
            "--server.port=8182"
        );
        assert_eq!(
            java_argfile_token("-XX:TieredStopAtLevel=1"),
            "-XX:TieredStopAtLevel=1"
        );
    }

    #[test]
    fn test_estimated_windows_command_line_len() {
        let program = Path::new(r"C:\jdk\bin\java.exe");
        let args = vec!["-cp".to_string(), "a".repeat(100)];
        // program (19) + space overhead: "-cp" (3+3) + 100+3
        assert_eq!(
            estimated_windows_command_line_len(program, &args),
            19 + 6 + 103
        );
    }

    #[test]
    fn test_write_java_argfile_round_trip() {
        let file = write_java_argfile(&[
            "-cp".to_string(),
            r"C:\Users\john doe\lib\a.jar".to_string(),
            "ai.platon.pulsar.apps.Browser4BundleApplicationKt".to_string(),
        ])
        .unwrap();
        assert!(file.is_file());
        let contents = fs::read_to_string(&file).unwrap();
        let lines: Vec<&str> = contents.lines().collect();
        assert_eq!(lines[0], "-cp");
        assert_eq!(lines[1], "\"C:/Users/john doe/lib/a.jar\"");
        assert_eq!(
            lines[2],
            "ai.platon.pulsar.apps.Browser4BundleApplicationKt"
        );
        let dir = file.parent().unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn test_legacy_migration_detects_old_layout() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let _env = TestEnvGuard::lock(&tmp.path());

        // Set up legacy layout under state_dir/lib/ (but BROWSER4_CLI_STATE_DIR
        // points to our isolated temp dir, so we must write there).
        let state_dir = tmp.path().join("state");
        let legacy_install = state_dir.join("lib");
        let legacy_lib = legacy_install.join("lib");
        let legacy_runtime_bin = legacy_install.join("runtime").join("bin");
        fs::create_dir_all(&legacy_lib).unwrap();
        fs::create_dir_all(&legacy_runtime_bin).unwrap();
        fs::write(legacy_lib.join("browser4.jar"), "fake-jar").unwrap();
        fs::write(
            legacy_runtime_bin.join(browser4_java_executable_name()),
            "fake-java",
        )
        .unwrap();
        set_test_file_executable(&legacy_runtime_bin.join(browser4_java_executable_name()));
        let metadata = InstalledBrowser4RuntimeMetadata {
            tag: "v4.8.0".to_string(),
            asset_name: "browser4-runtime.zip".to_string(),
            download_url: "https://example.com/bundle.zip".to_string(),
            installed_at: "2025-01-01T00:00:00Z".to_string(),
        };
        fs::write(
            legacy_install.join("browser4-installation.json"),
            serde_json::to_string_pretty(&metadata).unwrap(),
        )
        .unwrap();

        // Migration should move the legacy install to the new layout.
        let tag = read_current_tag();
        assert_eq!(tag.as_deref(), Some("v4.8.0"));

        // The legacy dir should be gone.
        assert!(!legacy_install.exists());

        // The versioned dir should exist in the new location.
        let new_dir = versioned_install_dir("v4.8.0");
        assert!(new_dir.join("lib").join("browser4.jar").exists());
    }

    #[test]
    fn test_find_newest_versioned_install() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let _env = TestEnvGuard::lock(&tmp.path());

        // Set up multiple versioned installs without current.tag.
        for tag in &["v4.8.0", "v4.9.0", "v4.10.0"] {
            let dir = versioned_install_dir(tag);
            let lib = dir.join("lib");
            let rt_bin = dir.join("runtime").join("bin");
            fs::create_dir_all(&lib).unwrap();
            fs::create_dir_all(&rt_bin).unwrap();
            fs::write(lib.join("x.jar"), "jar").unwrap();
            fs::write(rt_bin.join(browser4_java_executable_name()), "java").unwrap();
            set_test_file_executable(&rt_bin.join(browser4_java_executable_name()));
            // Write the required installation metadata file.
            fs::write(
                dir.join(BROWSER4_INSTALL_METADATA_FILE_NAME),
                format!(
                    r#"{{"tag":"{}","asset_name":"bundle.tar.gz","download_url":"https://example.com/bundle.tar.gz","installed_at":"2026-01-01T00:00:00Z"}}"#,
                    tag
                ),
            )
            .unwrap();
        }
        // Remove current.tag if it exists so find_newest is forced to scan.
        let tag_path = current_tag_file_path();
        let _ = fs::remove_file(&tag_path);

        // Without current.tag, should find newest.
        assert_eq!(read_current_tag().as_deref(), Some("v4.10.0"));
        // Now current.tag should have been written.
        assert_eq!(
            fs::read_to_string(current_tag_file_path()).unwrap().trim(),
            "v4.10.0"
        );
    }

    // -------------------------------------------------------------------
    // Mirror preference cache tests
    // -------------------------------------------------------------------

    #[test]
    fn test_mirror_preference_round_trip() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let _env = TestEnvGuard::lock(&tmp.path());

        let pref = MirrorPreference {
            selected_mirror: DownloadMirror {
                name: "test-mirror".to_string(),
                base_url: "https://example.com/releases".to_string(),
                ..Default::default()
            },
            tested_at: "2026-06-11T00:00:00+00:00".to_string(),
            download_speed_bps: 5_000_000,
        };
        save_mirror_preference(&pref);

        let mirrors = vec![pref.selected_mirror.clone()];
        let loaded = load_mirror_preference(&mirrors);
        assert!(loaded.is_some());
        let loaded = loaded.unwrap();
        assert_eq!(loaded.selected_mirror.name, "test-mirror");
        assert_eq!(loaded.download_speed_bps, 5_000_000);

        delete_mirror_preference_cache();
    }

    #[test]
    fn test_mirror_preference_expired() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let _env = TestEnvGuard::lock(&tmp.path());
        let prev_ttl = env::var(MIRROR_PREFERENCE_TTL_ENV).ok();
        unsafe {
            env::set_var(MIRROR_PREFERENCE_TTL_ENV, "1"); // 1-second TTL
        }

        let pref = MirrorPreference {
            selected_mirror: DownloadMirror {
                name: "old-mirror".to_string(),
                base_url: "https://example.com/releases".to_string(),
                ..Default::default()
            },
            // Timestamp is well over 1 second ago.
            tested_at: "2020-01-01T00:00:00+00:00".to_string(),
            download_speed_bps: 100,
        };
        save_mirror_preference(&pref);

        let mirrors = vec![pref.selected_mirror.clone()];
        let loaded = load_mirror_preference(&mirrors);
        assert!(loaded.is_some());
        assert!(
            !is_mirror_preference_valid(&loaded.unwrap()),
            "preference with 2020 timestamp should be expired"
        );

        delete_mirror_preference_cache();
        match prev_ttl {
            Some(v) => unsafe { env::set_var(MIRROR_PREFERENCE_TTL_ENV, v) },
            None => unsafe { env::remove_var(MIRROR_PREFERENCE_TTL_ENV) },
        }
    }

    #[test]
    fn test_mirror_preference_valid_under_ttl() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let _env = TestEnvGuard::lock(&tmp.path());
        let prev_ttl = env::var(MIRROR_PREFERENCE_TTL_ENV).ok();
        unsafe {
            env::set_var(MIRROR_PREFERENCE_TTL_ENV, "86400");
        }

        let pref = MirrorPreference {
            selected_mirror: DownloadMirror {
                name: "recent".to_string(),
                base_url: "https://example.com/releases".to_string(),
                ..Default::default()
            },
            tested_at: chrono::Utc::now().to_rfc3339(),
            download_speed_bps: 200,
        };
        save_mirror_preference(&pref);

        let mirrors = vec![pref.selected_mirror.clone()];
        let loaded = load_mirror_preference(&mirrors);
        assert!(loaded.is_some());
        assert!(
            is_mirror_preference_valid(&loaded.unwrap()),
            "preference saved just now should be valid"
        );

        delete_mirror_preference_cache();
        match prev_ttl {
            Some(v) => unsafe { env::set_var(MIRROR_PREFERENCE_TTL_ENV, v) },
            None => unsafe { env::remove_var(MIRROR_PREFERENCE_TTL_ENV) },
        }
    }

    #[test]
    fn test_mirror_preference_ttl_env_override() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let _env = TestEnvGuard::lock(&tmp.path());
        let prev_ttl = env::var(MIRROR_PREFERENCE_TTL_ENV).ok();
        unsafe {
            env::set_var(MIRROR_PREFERENCE_TTL_ENV, "3600"); // 1 hour
        }

        let pref = MirrorPreference {
            selected_mirror: DownloadMirror {
                name: "custom-ttl".to_string(),
                base_url: "https://example.com/releases".to_string(),
                ..Default::default()
            },
            tested_at: chrono::Utc::now().to_rfc3339(),
            download_speed_bps: 300,
        };
        assert!(
            is_mirror_preference_valid(&pref),
            "with 3600s TTL, just-now timestamp should be valid"
        );

        // Now set a tiny TTL and verify an old timestamp becomes invalid.
        unsafe {
            env::set_var(MIRROR_PREFERENCE_TTL_ENV, "1");
        }
        let old_pref = MirrorPreference {
            selected_mirror: DownloadMirror {
                name: "custom-ttl".to_string(),
                base_url: "https://example.com/releases".to_string(),
                ..Default::default()
            },
            tested_at: "2020-01-01T00:00:00+00:00".to_string(),
            download_speed_bps: 300,
        };
        assert!(
            !is_mirror_preference_valid(&old_pref),
            "with 1s TTL, 2020 timestamp should be expired"
        );

        match prev_ttl {
            Some(v) => unsafe { env::set_var(MIRROR_PREFERENCE_TTL_ENV, v) },
            None => unsafe { env::remove_var(MIRROR_PREFERENCE_TTL_ENV) },
        }
    }

    #[test]
    fn test_mirror_preference_invalid_when_mirror_missing() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let _env = TestEnvGuard::lock(&tmp.path());

        let pref = MirrorPreference {
            selected_mirror: DownloadMirror {
                name: "absent".to_string(),
                base_url: "https://deleted.example.com/releases".to_string(),
                ..Default::default()
            },
            tested_at: chrono::Utc::now().to_rfc3339(),
            download_speed_bps: 100,
        };
        save_mirror_preference(&pref);

        // Load with a different mirror list — the cached mirror is absent.
        let mirrors = vec![DownloadMirror {
            name: "other".to_string(),
            base_url: "https://other.example.com/releases".to_string(),
            ..Default::default()
        }];
        let loaded = load_mirror_preference(&mirrors);
        assert!(
            loaded.is_none(),
            "cached mirror not in the list should return None"
        );

        delete_mirror_preference_cache();
    }

    #[test]
    fn test_mirror_preference_corrupted() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let _env = TestEnvGuard::lock(&tmp.path());

        let path = mirror_preference_cache_path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "not valid json {{{").unwrap();

        let mirrors = builtin_mirrors();
        let loaded = load_mirror_preference(&mirrors);
        assert!(loaded.is_none(), "corrupted cache file should return None");

        delete_mirror_preference_cache();
    }

    #[test]
    fn test_delete_mirror_preference_cache_removes_file() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let _env = TestEnvGuard::lock(&tmp.path());

        let path = mirror_preference_cache_path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{"selected_mirror":{"name":"x","base_url":"https://x.com"},"tested_at":"2026-01-01T00:00:00+00:00","download_speed_bps":1}"#).unwrap();
        assert!(path.exists());

        delete_mirror_preference_cache();
        assert!(!path.exists(), "cache file should be deleted");
    }

    // ------------------------------------------------------------------
    // Playwright browser search tests
    // ------------------------------------------------------------------

    /// Create a mock Playwright browser directory with a fake executable.
    /// Returns the expected binary path.
    fn create_mock_playwright_chromium(playwright_root: &Path) -> PathBuf {
        let version_dir = playwright_root.join("chromium-1150");
        let exe_path = if cfg!(target_os = "windows") {
            version_dir.join("chrome-win64").join("chrome.exe")
        } else if cfg!(target_os = "macos") {
            let mac_bundle = version_dir
                .join("chrome-mac")
                .join("Chromium.app")
                .join("Contents")
                .join("MacOS");
            create_dir_all(&mac_bundle).unwrap();
            mac_bundle.join("Chromium")
        } else {
            version_dir.join("chrome-linux").join("chrome")
        };
        if let Some(parent) = exe_path.parent() {
            create_dir_all(parent).unwrap();
        }
        write(&exe_path, "fake-binary").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&exe_path).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&exe_path, perms).unwrap();
        }
        exe_path
    }

    /// Create a mock Playwright Edge directory with a fake executable.
    fn create_mock_playwright_edge(playwright_root: &Path) -> PathBuf {
        let version_dir = playwright_root.join("msedge-1150");
        let exe_path = if cfg!(target_os = "windows") {
            version_dir.join("chrome-win64").join("msedge.exe")
        } else if cfg!(target_os = "macos") {
            let mac_bundle = version_dir
                .join("chrome-mac")
                .join("Microsoft Edge.app")
                .join("Contents")
                .join("MacOS");
            create_dir_all(&mac_bundle).unwrap();
            mac_bundle.join("Microsoft Edge")
        } else {
            version_dir.join("chrome-linux").join("msedge")
        };
        if let Some(parent) = exe_path.parent() {
            create_dir_all(parent).unwrap();
        }
        write(&exe_path, "fake-binary").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&exe_path).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&exe_path, perms).unwrap();
        }
        exe_path
    }

    /// Guard that sets `PLAYWRIGHT_BROWSERS_PATH` and restores on drop.
    struct PlaywrightPathGuard {
        prev: Option<String>,
    }

    impl PlaywrightPathGuard {
        fn lock(path: &Path) -> Self {
            let prev = env::var("PLAYWRIGHT_BROWSERS_PATH").ok();
            unsafe {
                env::set_var("PLAYWRIGHT_BROWSERS_PATH", path.as_os_str());
            }
            Self { prev }
        }
    }

    impl Drop for PlaywrightPathGuard {
        fn drop(&mut self) {
            match &self.prev {
                Some(v) => unsafe { env::set_var("PLAYWRIGHT_BROWSERS_PATH", v) },
                None => unsafe { env::remove_var("PLAYWRIGHT_BROWSERS_PATH") },
            }
        }
    }

    #[test]
    fn test_find_chrome_in_playwright_discovers_chromium_binary() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let playwright_root = tmp.path().join("ms-playwright");
        let expected = create_mock_playwright_chromium(&playwright_root);
        let _guard = PlaywrightPathGuard::lock(&playwright_root);

        let found = find_chrome_in_playwright();
        assert_eq!(found, Some(expected), "should discover Playwright Chromium");
    }

    #[test]
    fn test_find_edge_in_playwright_discovers_edge_binary() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let playwright_root = tmp.path().join("ms-playwright");
        let expected = create_mock_playwright_edge(&playwright_root);
        let _guard = PlaywrightPathGuard::lock(&playwright_root);

        let found = find_edge_in_playwright();
        assert_eq!(found, Some(expected), "should discover Playwright Edge");
    }

    #[test]
    fn test_find_chrome_in_playwright_returns_none_when_empty() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let playwright_root = tmp.path().join("ms-playwright-empty");
        create_dir_all(&playwright_root).unwrap();
        let _guard = PlaywrightPathGuard::lock(&playwright_root);

        let found = find_chrome_in_playwright();
        assert_eq!(found, None, "empty dir should return None");
    }

    #[test]
    fn test_find_chrome_in_playwright_prefers_newer_version() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let playwright_root = tmp.path().join("ms-playwright");

        // Create an older version first (lower build number).
        let older_dir = playwright_root.join("chromium-1000");
        let older_exe = if cfg!(target_os = "windows") {
            older_dir.join("chrome-win64").join("chrome.exe")
        } else if cfg!(target_os = "macos") {
            let mac_bundle = older_dir
                .join("chrome-mac")
                .join("Chromium.app")
                .join("Contents")
                .join("MacOS");
            create_dir_all(&mac_bundle).unwrap();
            mac_bundle.join("Chromium")
        } else {
            older_dir.join("chrome-linux").join("chrome")
        };
        if let Some(parent) = older_exe.parent() {
            create_dir_all(parent).unwrap();
        }
        write(&older_exe, "older").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = fs::metadata(&older_exe).unwrap().permissions();
            perms.set_mode(0o755);
            fs::set_permissions(&older_exe, perms).unwrap();
        }

        // Create a newer version (higher build number).
        let expected = create_mock_playwright_chromium(&playwright_root); // chromium-1150

        let _guard = PlaywrightPathGuard::lock(&playwright_root);

        let found = find_chrome_in_playwright();
        assert_eq!(
            found,
            Some(expected),
            "should prefer the newer version directory (1150 > 1000)"
        );
    }

    #[test]
    fn test_find_browser_in_playwright_respects_custom_env_var() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let custom_dir = tmp.path().join("custom-playwright-cache");
        let expected = create_mock_playwright_chromium(&custom_dir);
        let _guard = PlaywrightPathGuard::lock(&custom_dir);

        let found = find_chrome_in_playwright();
        assert_eq!(
            found,
            Some(expected),
            "should respect PLAYWRIGHT_BROWSERS_PATH env var"
        );
    }

    #[test]
    fn test_playwright_install_roots_uses_env_var_over_default() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let custom = tmp.path().join("pw-custom");
        let _guard = PlaywrightPathGuard::lock(&custom);

        let roots = playwright_install_roots();
        assert!(
            roots.contains(&custom),
            "roots should contain the custom path from PLAYWRIGHT_BROWSERS_PATH"
        );
    }

    #[test]
    fn test_find_chrome_executable_includes_playwright() {
        let _lock = lock_env_mutex();
        let tmp = test_temp_dir();
        let playwright_root = tmp.path().join("ms-playwright");
        let playwright_exe = create_mock_playwright_chromium(&playwright_root);
        let _guard = PlaywrightPathGuard::lock(&playwright_root);

        // find_chrome_executable() should discover a browser.  If a system
        // Chrome is already installed it may be found first (before the
        // Playwright fallback), which is fine — the point is that the
        // function succeeds.
        let found = find_chrome_executable();
        assert!(
            found.is_some(),
            "find_chrome_executable should find a browser (system or Playwright)"
        );

        // When no system Chrome exists, the Playwright binary should be found.
        // Verify the Playwright binary is discoverable on its own.
        let playwright_found = find_chrome_in_playwright();
        assert_eq!(
            playwright_found,
            Some(playwright_exe),
            "Playwright binary should be independently discoverable"
        );
    }
    // -----------------------------------------------------------------------
    // BrowserChannel tests
    // -----------------------------------------------------------------------

    #[test]
    fn browser_channel_from_str_all_variants() {
        // Chrome variants
        assert_eq!(
            BrowserChannel::from_str("chrome"),
            Some(BrowserChannel::Chrome)
        );
        assert_eq!(
            BrowserChannel::from_str("Chrome"),
            Some(BrowserChannel::Chrome)
        );
        assert_eq!(
            BrowserChannel::from_str("CHROME"),
            Some(BrowserChannel::Chrome)
        );
        assert_eq!(
            BrowserChannel::from_str("google-chrome"),
            Some(BrowserChannel::Chrome)
        );
        assert_eq!(
            BrowserChannel::from_str("google chrome"),
            Some(BrowserChannel::Chrome)
        );

        assert_eq!(
            BrowserChannel::from_str("chrome-beta"),
            Some(BrowserChannel::ChromeBeta)
        );
        assert_eq!(
            BrowserChannel::from_str("chrome-dev"),
            Some(BrowserChannel::ChromeDev)
        );
        assert_eq!(
            BrowserChannel::from_str("chrome-canary"),
            Some(BrowserChannel::ChromeCanary)
        );

        // Edge variants
        assert_eq!(
            BrowserChannel::from_str("msedge"),
            Some(BrowserChannel::MsEdge)
        );
        assert_eq!(
            BrowserChannel::from_str("edge"),
            Some(BrowserChannel::MsEdge)
        );
        assert_eq!(
            BrowserChannel::from_str("microsoft-edge"),
            Some(BrowserChannel::MsEdge)
        );
        assert_eq!(
            BrowserChannel::from_str("MsEdge"),
            Some(BrowserChannel::MsEdge)
        );

        assert_eq!(
            BrowserChannel::from_str("msedge-beta"),
            Some(BrowserChannel::MsEdgeBeta)
        );
        assert_eq!(
            BrowserChannel::from_str("msedge-dev"),
            Some(BrowserChannel::MsEdgeDev)
        );
        assert_eq!(
            BrowserChannel::from_str("msedge-canary"),
            Some(BrowserChannel::MsEdgeCanary)
        );
    }

    #[test]
    fn browser_channel_from_str_unknown() {
        assert_eq!(BrowserChannel::from_str("firefox"), None);
        assert_eq!(BrowserChannel::from_str("safari"), None);
        assert_eq!(BrowserChannel::from_str(""), None);
    }

    #[test]
    fn browser_channel_default_debug_port() {
        assert_eq!(BrowserChannel::Chrome.default_debug_port(), 9222);
        assert_eq!(BrowserChannel::ChromeBeta.default_debug_port(), 9223);
        assert_eq!(BrowserChannel::ChromeDev.default_debug_port(), 9224);
        assert_eq!(BrowserChannel::ChromeCanary.default_debug_port(), 9225);
        assert_eq!(BrowserChannel::MsEdge.default_debug_port(), 9222);
        assert_eq!(BrowserChannel::MsEdgeBeta.default_debug_port(), 9223);
        assert_eq!(BrowserChannel::MsEdgeDev.default_debug_port(), 9224);
        assert_eq!(BrowserChannel::MsEdgeCanary.default_debug_port(), 9225);
    }

    #[test]
    fn browser_channel_executable_name() {
        assert_eq!(BrowserChannel::Chrome.executable_name(), "chrome");
        assert_eq!(BrowserChannel::ChromeBeta.executable_name(), "chrome");
        assert_eq!(BrowserChannel::ChromeDev.executable_name(), "chrome");
        assert_eq!(BrowserChannel::ChromeCanary.executable_name(), "chrome");
        assert_eq!(BrowserChannel::MsEdge.executable_name(), "msedge");
        assert_eq!(BrowserChannel::MsEdgeBeta.executable_name(), "msedge");
        assert_eq!(BrowserChannel::MsEdgeDev.executable_name(), "msedge");
        assert_eq!(BrowserChannel::MsEdgeCanary.executable_name(), "msedge");
    }

    #[test]
    fn browser_channel_display() {
        assert_eq!(format!("{}", BrowserChannel::Chrome), "chrome");
        assert_eq!(format!("{}", BrowserChannel::ChromeCanary), "chrome-canary");
        assert_eq!(format!("{}", BrowserChannel::MsEdge), "msedge");
        assert_eq!(format!("{}", BrowserChannel::MsEdgeDev), "msedge-dev");
    }

    /// Integration test: probes the actual Chrome instance on port 9222.
    /// Requires Chrome running with --remote-debugging-port=9222.
    /// Skipped by default; run with `cargo test -- --ignored`.
    #[test]
    #[ignore = "requires Chrome with --remote-debugging-port=9222"]
    fn cdp_probe_live_chrome_port_9222() {
        assert!(
            probe_cdp_port(9222),
            "Chrome CDP endpoint not responding on port 9222. \
             Start Chrome with: chrome --remote-debugging-port=9222"
        );
    }

    /// Integration test: verifies that a port where nothing listens returns false.
    #[test]
    fn cdp_probe_unused_port_returns_false() {
        // Port 19999 is very unlikely to have anything listening
        assert!(!probe_cdp_port(19999));
    }

    /// Live smoke test: resolves a channel against whatever browser this machine
    /// runs with remote debugging enabled. Skipped by default; run with
    /// `cargo test --bin browser4-cli -- --ignored --nocapture resolve_channel_live_smoke`.
    #[test]
    #[ignore = "requires a running Chrome/Edge with remote debugging enabled"]
    fn resolve_channel_live_smoke() {
        let endpoint = resolve_channel_to_endpoint("chrome")
            .expect("a running chrome with remote debugging must resolve");
        println!("resolve_channel_to_endpoint(\"chrome\") = {endpoint}");
        assert!(endpoint.starts_with("http://localhost:"), "{endpoint}");
    }

    // -------------------------------------------------------------------
    // CDP candidate discovery tests
    // -------------------------------------------------------------------

    /// Minimal HTTP/1.1 stub answering the CDP discovery paths, so probe and
    /// selection behaviour can be tested without a browser.
    struct CdpHttpStub {
        port: u16,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl CdpHttpStub {
        /// `version_status` is what `/json/version` answers; when it is 2xx the
        /// body identifies the browser and `/json` lists `page_targets` pages.
        fn start(version_status: u16, page_targets: usize) -> Self {
            Self::start_with_browser_ws(version_status, page_targets, "")
        }

        /// Same stub, whose `/json/version` also advertises a browser-level
        /// WebSocket (`browser_ws_path`, e.g. `/devtools/browser/from-json`).
        fn start_with_browser_ws(
            version_status: u16,
            page_targets: usize,
            browser_ws_path: &str,
        ) -> Self {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind CDP stub");
            let port = listener.local_addr().expect("CDP stub addr").port();
            listener.set_nonblocking(true).expect("nonblocking CDP stub");
            let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let stop_flag = stop.clone();
            let browser_ws_path = browser_ws_path.to_string();
            let handle = std::thread::spawn(move || {
                while !stop_flag.load(std::sync::atomic::Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let _ = respond_to_cdp_request(
                                stream,
                                version_status,
                                page_targets,
                                &browser_ws_path,
                            );
                        }
                        Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self {
                port,
                stop,
                handle: Some(handle),
            }
        }
    }

    impl Drop for CdpHttpStub {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn respond_to_cdp_request(
        mut stream: std::net::TcpStream,
        version_status: u16,
        page_targets: usize,
        browser_ws_path: &str,
    ) -> std::io::Result<()> {
        // An accepted socket inherits the listener's non-blocking mode on
        // Windows, which would make the read below fail with `WouldBlock`
        // before the request line arrives.
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
        let mut buffer = [0u8; 2048];
        let read = stream.read(&mut buffer)?;
        let request = String::from_utf8_lossy(&buffer[..read]).to_string();
        let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
        let discovery_ok = (200..300).contains(&version_status);

        let (status, body) = if path.starts_with("/json/version") && discovery_ok {
            let browser_ws = if browser_ws_path.is_empty() {
                String::new()
            } else {
                let port = stream.local_addr().map(|addr| addr.port()).unwrap_or(0);
                format!(
                    r#","webSocketDebuggerUrl":"ws://127.0.0.1:{port}{browser_ws_path}""#
                )
            };
            (
                200,
                format!(r#"{{"Browser":"Chrome/Test","Protocol-Version":"1.3"{browser_ws}}}"#),
            )
        } else if path.starts_with("/json/version") {
            (version_status, String::new())
        } else if path.starts_with("/json") && discovery_ok {
            let pages = (0..page_targets)
                .map(|index| {
                    // A query and a fragment on every page: `page_urls` must drop both.
                    format!(
                        r#"{{"id":"p{index}","type":"page","title":"t","url":"https://example.test/p{index}?token=secret#frag"}}"#
                    )
                })
                .collect::<Vec<_>>()
                .join(",");
            (200, format!("[{pages}]"))
        } else {
            (404, String::new())
        };

        let reason = if status == 200 { "OK" } else { "Not Found" };
        let response = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes())?;
        stream.flush()
    }

    fn probe_of(port: u16, source: CdpCandidateSource) -> CdpProbe {
        probe_cdp_candidate(CdpCandidate::new(port, source))
    }

    fn synthetic_probe(
        port: u16,
        source: CdpCandidateSource,
        listening: bool,
        http_discovery: bool,
        version_status: Option<u16>,
        browser: Option<&str>,
        page_targets: Option<usize>,
    ) -> CdpProbe {
        CdpProbe {
            candidate: CdpCandidate::new(port, source),
            listening,
            http_discovery,
            version_status,
            browser: browser.map(|value| value.to_string()),
            page_targets,
            page_urls: Vec::new(),
            browser_ws_url: None,
        }
    }

    /// A WebSocket-only endpoint (Chrome's built-in remote debugging) whose
    /// browser socket is known.
    fn websocket_only_probe(port: u16, browser_ws_path: Option<&str>) -> CdpProbe {
        let candidate = CdpCandidate::with_browser_ws_path(
            port,
            browser_ws_path.map(|path| path.to_string()),
            CdpCandidateSource::DevToolsActivePort,
        );
        CdpProbe {
            candidate,
            listening: true,
            http_discovery: false,
            version_status: Some(404),
            browser: None,
            page_targets: None,
            page_urls: Vec::new(),
            browser_ws_url: browser_ws_path.map(|path| format!("ws://localhost:{port}{path}")),
        }
    }

    #[test]
    fn parse_devtools_active_port_reads_the_port_and_the_browser_socket_path() {
        assert_eq!(
            Some(DevToolsActivePort {
                port: 4887,
                browser_path: Some("/devtools/browser/8b91cacf-d8aa".to_string()),
            }),
            parse_devtools_active_port("4887\n/devtools/browser/8b91cacf-d8aa\n")
        );
        assert_eq!(
            Some(DevToolsActivePort {
                port: 9222,
                browser_path: Some("/devtools/browser/x".to_string()),
            }),
            parse_devtools_active_port("  9222  \r\n/devtools/browser/x\r\n")
        );
        // Port only — the file is written in two steps, so a partial file is valid.
        assert_eq!(
            Some(DevToolsActivePort {
                port: 9222,
                browser_path: None,
            }),
            parse_devtools_active_port("9222")
        );
    }

    #[test]
    fn parse_devtools_active_port_rejects_garbage() {
        assert_eq!(None, parse_devtools_active_port(""));
        assert_eq!(None, parse_devtools_active_port("/devtools/browser/x"));
        assert_eq!(None, parse_devtools_active_port("not-a-port\n/ws"));
        assert_eq!(None, parse_devtools_active_port("0\n/devtools/browser/x"));
        assert_eq!(None, parse_devtools_active_port("99999\n/ws"));
    }

    #[test]
    fn websocket_only_endpoint_with_a_published_socket_is_attachable() {
        // Chrome's built-in remote debugging: no /json at all, but the port file
        // names the browser socket — that is enough to attach.
        let probe = websocket_only_probe(9222, Some("/devtools/browser/8b91cacf"));

        assert!(probe.websocket_only());
        assert!(!probe.attachable(), "there is no HTTP page discovery to use");
        assert!(probe.websocket_attachable());
        assert!(probe.attachable_any());
        assert_eq!(
            Some("ws://localhost:9222/devtools/browser/8b91cacf".to_string()),
            probe.endpoint()
        );
        assert_eq!(Some("ws://localhost:9222/devtools/browser/8b91cacf".to_string()),
            first_attachable_endpoint(&[probe]));
    }

    #[test]
    fn websocket_only_endpoint_without_a_socket_path_is_not_attachable() {
        // A WebSocket-only listener found by the port sweep: nothing published the
        // socket path, so the endpoint cannot be built and must not win.
        let probe = websocket_only_probe(51343, None);

        assert!(probe.websocket_only());
        assert!(!probe.websocket_attachable());
        assert!(!probe.attachable_any());
        assert_eq!(None, probe.endpoint());
        assert!(probe.describe().contains("no /json"), "{}", probe.describe());
        assert_eq!(None, first_attachable_endpoint(std::slice::from_ref(&probe)));
    }

    #[test]
    fn selection_follows_candidate_order_across_transports() {
        // Stage order is the priority: within one stage whichever candidate comes
        // first and can host a page wins, over either transport.
        let websocket_only = || websocket_only_probe(9222, Some("/devtools/browser/x"));
        let http = || {
            synthetic_probe(
                7036,
                CdpCandidateSource::ProcessListener,
                true,
                true,
                Some(200),
                Some("Chrome/154.0.0.0"),
                Some(1),
            )
        };

        assert_eq!(
            Some("ws://localhost:9222/devtools/browser/x".to_string()),
            first_attachable_endpoint(&[websocket_only(), http()])
        );
        assert_eq!(
            Some("http://localhost:7036".to_string()),
            first_attachable_endpoint(&[http(), websocket_only()])
        );
        // A candidate that cannot host a page never wins, even when it is first.
        let page_less = synthetic_probe(
            9223,
            CdpCandidateSource::DefaultPort,
            true,
            true,
            Some(200),
            Some("Chrome/154.0.0.0"),
            Some(0),
        );
        assert_eq!(
            Some("http://localhost:7036".to_string()),
            first_attachable_endpoint(&[page_less, http()])
        );
    }

    #[test]
    fn parse_user_data_dirs_handles_quoted_and_plain_forms() {
        assert_eq!(
            vec![PathBuf::from(r"C:\Users\me\browser4")],
            parse_user_data_dirs_from_line(
                r#""C:\Program Files\Google\Chrome\Application\chrome.exe" --user-data-dir=C:\Users\me\browser4 --remote-debugging-port=0"#
            )
        );
        assert_eq!(
            vec![PathBuf::from(r"C:\Users\me\App Data\profile")],
            parse_user_data_dirs_from_line(
                r#"chrome.exe --user-data-dir="C:\Users\me\App Data\profile" --headless"#
            )
        );
        // An unquoted path that contains a space runs to the next flag — a
        // portable launcher may pass one, and truncating it loses the profile.
        assert_eq!(
            vec![PathBuf::from(r"C:\Portable Chrome\Data\profile")],
            parse_user_data_dirs_from_line(
                r#"chrome.exe --user-data-dir=C:\Portable Chrome\Data\profile --headless --mute-audio"#
            )
        );
        // ...including when it is the last argument.
        assert_eq!(
            vec![PathBuf::from(r"C:\Portable Chrome\profile")],
            parse_user_data_dirs_from_line("chrome.exe --user-data-dir=C:\\Portable Chrome\\profile")
        );
        // Windows reports a space-containing path with a stray closing quote
        // (`/prefetch:4` follows); the quote ends the value.
        assert_eq!(
            vec![PathBuf::from(r"C:\Users\me\App Data\profile")],
            parse_user_data_dirs_from_line(
                r#"chrome.exe --user-data-dir=C:\Users\me\App Data\profile" /prefetch:4 --type=renderer"#
            )
        );
        assert!(parse_user_data_dirs_from_line("chrome.exe --headless").is_empty());
        assert!(parse_user_data_dirs_from_line("chrome.exe --user-data-dir=").is_empty());
    }

    #[test]
    fn user_data_dir_value_keeps_the_longest_existing_prefix() {
        // A path with no spaces is returned as-is, also when a single-dash token
        // follows it (Windows appends `/prefetch:N` to child processes) — no
        // longer prefix exists, so the token is not swallowed.
        let existing = test_temp_dir();
        let existing_path = existing.path().to_string_lossy().to_string();
        assert_eq!(
            existing_path,
            user_data_dir_value(&format!("{existing_path} /prefetch:4"))
        );
        assert_eq!(existing_path, user_data_dir_value(&existing_path));

        // Nothing on disk matches: the whole window is kept so the caller can
        // report/scan it rather than silently truncating the path.
        assert_eq!(
            "C:\\not\\a\\real\\Portable Chrome\\profile",
            user_data_dir_value("C:\\not\\a\\real\\Portable Chrome\\profile")
        );
        assert_eq!("", user_data_dir_value("   "));

        // A directory whose name contains spaces is reassembled token by token,
        // and a shorter sibling directory must not win over the full path.
        let parent = test_temp_dir();
        let shorter = parent.path().join("App");
        let spaced = shorter.join("Data").join("profile");
        std::fs::create_dir_all(&spaced).unwrap();
        std::fs::create_dir_all(&shorter).unwrap();
        let spaced_str = spaced.to_string_lossy().to_string();
        assert_eq!(
            spaced_str,
            user_data_dir_value(&format!("{spaced_str} --headless"))
        );
    }

    #[test]
    fn parse_remote_debugging_port_keeps_the_last_value() {
        let lines = vec![
            "chrome.exe --remote-debugging-port=9222".to_string(),
            "chrome.exe --remote-debugging-port=0".to_string(),
        ];
        assert_eq!(Some(0), parse_remote_debugging_port(&lines));
        assert_eq!(
            Some(9333),
            parse_remote_debugging_port(&["chrome.exe --remote-debugging-port=9333".to_string()])
        );
        assert_eq!(None, parse_remote_debugging_port(&["chrome.exe".to_string()]));
    }

    #[test]
    fn devtools_active_port_dirs_prefers_the_running_browsers_own_dir() {
        let lines = vec![r#"chrome.exe --user-data-dir=C:\profiles\one --remote-debugging-port=0"#
            .to_string()];
        let dirs = devtools_active_port_dirs(&BrowserChannel::Chrome, &lines);
        assert_eq!(Some(&PathBuf::from(r"C:\profiles\one")), dirs.first());
    }

    #[test]
    fn read_devtools_active_port_accepts_root_and_default_profile_layouts() {
        let temp = test_temp_dir();
        let root = temp.path().join("User Data");
        create_dir_all(&root).unwrap();

        write(root.join("DevToolsActivePort"), "4887\n/devtools/browser/x\n").unwrap();
        assert_eq!(
            Some(DevToolsActivePort {
                port: 4887,
                browser_path: Some("/devtools/browser/x".to_string()),
            }),
            read_devtools_active_port(&root)
        );

        // Chrome writes the file into the user-data-dir; keep the Default/
        // layout working for browsers that publish it per profile.
        let profile_root = temp.path().join("Profile Data");
        let profile = profile_root.join("Default");
        create_dir_all(&profile).unwrap();
        write(profile.join("DevToolsActivePort"), "9222\n/devtools/browser/y\n").unwrap();
        assert_eq!(
            Some(DevToolsActivePort {
                port: 9222,
                browser_path: Some("/devtools/browser/y".to_string()),
            }),
            read_devtools_active_port(&profile_root)
        );

        assert_eq!(None, read_devtools_active_port(&temp.path().join("missing")));
    }

    #[test]
    fn probe_candidate_reports_identity_and_page_targets() {
        let stub = CdpHttpStub::start(200, 2);
        let probe = probe_of(stub.port, CdpCandidateSource::DevToolsActivePort);

        assert!(probe.listening);
        assert!(probe.http_discovery);
        assert_eq!(Some(200), probe.version_status);
        assert_eq!(Some("Chrome/Test".to_string()), probe.browser);
        assert_eq!(Some(2), probe.page_targets);
        // The pages' URLs without query and fragment: what `discover` shows so an
        // agent can tell which browser already has the target site open.
        assert_eq!(
            vec![
                "https://example.test/p0".to_string(),
                "https://example.test/p1".to_string()
            ],
            probe.page_urls
        );
        assert!(probe.attachable());
        assert!(!probe.websocket_only());
        // The stub publishes no webSocketDebuggerUrl, so no socket is known.
        assert_eq!(None, probe.browser_ws_url);
    }

    #[test]
    fn page_targets_of_counts_pages_and_keeps_five_stripped_urls() {
        let listing = serde_json::json!([
            {"type": "browser", "url": "devtools://devtools/bundled/inspector.html"},
            {"type": "page", "url": "https://a.test/one?token=secret#top"},
            {"type": "page", "url": "https://a.test/two#"},
            {"type": "page", "url": "https://a.test/three?q=1"},
            {"type": "service_worker", "url": "https://a.test/sw.js"},
            {"type": "page", "url": "https://a.test/four"},
            {"type": "page", "url": "https://a.test/five"},
            {"type": "page", "url": "https://a.test/six"},
            {"type": "page", "url": "   "},
            {"type": "page"},
        ]);

        let (page_targets, page_urls) = page_targets_of(&listing);

        assert_eq!(8, page_targets, "every page counts, the blank one included");
        assert_eq!(
            vec![
                "https://a.test/one".to_string(),
                "https://a.test/two".to_string(),
                "https://a.test/three".to_string(),
                "https://a.test/four".to_string(),
                "https://a.test/five".to_string(),
            ],
            page_urls,
            "at most five, query and fragment dropped, non-pages skipped"
        );
    }

    #[test]
    fn page_targets_of_cuts_a_long_url_on_a_character_boundary() {
        let long = format!("https://a.test/{}", "é".repeat(DISCOVER_MAX_PAGE_URL_CHARS));
        let (page_targets, page_urls) = page_targets_of(&serde_json::json!([
            {"type": "page", "url": long}
        ]));

        assert_eq!(1, page_targets);
        assert_eq!(DISCOVER_MAX_PAGE_URL_CHARS, page_urls[0].chars().count());
        assert!(page_urls[0].starts_with("https://a.test/"));

        // Not a JSON array: nothing listed.
        assert_eq!((0, Vec::<String>::new()), page_targets_of(&serde_json::json!({})));
    }

    #[test]
    fn page_urls_carry_no_credential_bearing_part() {
        // These URLs are the user's own tabs and end up in an agent prompt and in
        // logs: the query (session tokens), the fragment and embedded credentials
        // must all be gone before they leave the machine.
        assert_eq!(
            Some("http://router.local/admin".to_string()),
            page_url_without_query("http://admin:pw@router.local/admin?token=secret#top")
        );
        // An `@` later in the path is data, not userinfo.
        assert_eq!(
            Some("https://x.com/@someone/posts".to_string()),
            page_url_without_query("https://x.com/@someone/posts")
        );
        // A URL with no scheme has no authority to rewrite.
        assert_eq!(Some("about:blank".to_string()), page_url_without_query("about:blank"));
        // Blank is nothing to report; an over-long path is still cut.
        assert_eq!(None, page_url_without_query("   "));
        let long = format!("https://u:p@a.test/{}", "x".repeat(DISCOVER_MAX_PAGE_URL_CHARS * 2));
        let cut = page_url_without_query(&long).unwrap();
        assert_eq!(DISCOVER_MAX_PAGE_URL_CHARS, cut.chars().count());
        assert!(cut.starts_with("https://a.test/"), "userinfo must not eat the budget: {cut}");
    }

    /// A discovered browser as `discover_debuggable_browsers` reports it; only
    /// the Chrome family answers on this endpoint.
    fn a_discovered_browser(family: &'static str, port: u16) -> DiscoveredBrowser {
        DiscoveredBrowser {
            family,
            port,
            user_data_dir: None,
            reachable: family == "chrome",
            websocket_only: false,
            headless: false,
            browser_ws_url: None,
            browser: Some("Chrome/141.0.7390.55".to_string()),
            page_targets: Some(3),
            page_urls: Vec::new(),
        }
    }

    #[test]
    fn system_browser_process_names_covers_every_family() {
        let names = system_browser_process_names();

        for family in system_browser_families() {
            for name in family.process_names {
                assert!(names.contains(name), "{name} is missing from the OS query");
            }
        }
    }

    #[test]
    fn discover_cache_ttl_defaults_and_can_be_disabled() {
        // Unset and malformed values keep the short default; 0 disables the cache
        // so `discover` never reuses a listing on a machine that changes fast.
        assert_eq!(
            Some(Duration::from_secs(DISCOVER_CACHE_TTL_SECS)),
            discover_cache_ttl_from(None)
        );
        assert_eq!(
            Some(Duration::from_secs(DISCOVER_CACHE_TTL_SECS)),
            discover_cache_ttl_from(Some("not-a-number"))
        );
        assert_eq!(Some(Duration::from_secs(120)), discover_cache_ttl_from(Some("120")));
        assert_eq!(None, discover_cache_ttl_from(Some("0")));
        assert_eq!(None, discover_cache_ttl_from(Some(" 0 ")));
    }

    #[test]
    fn discover_cache_freshness_is_bounded_by_the_ttl() {
        let ttl = Duration::from_secs(15);
        assert!(discover_cache_is_fresh(1_000, 1_500, ttl));
        assert!(discover_cache_is_fresh(1_000, 16_000, ttl));
        // Older than the TTL — re-scan, so a closed browser disappears.
        assert!(!discover_cache_is_fresh(1_000, 16_001, ttl));
        // A clock that moved backwards must not turn the cache into a miss loop.
        assert!(discover_cache_is_fresh(2_000, 1_000, ttl));
    }

    #[test]
    fn discovery_cache_round_trips_through_the_file() {
        let temp = tempfile::TempDir::new().expect("temp dir");
        let path = temp.path().join(DISCOVER_CACHE_FILE);
        let process_lines = vec![
            r#""C:\Chrome\chrome.exe" --remote-debugging-port=9222 --user-data-dir=C:\p"#.to_string(),
        ];
        let browsers = vec![DiscoveredBrowser {
            family: "chrome",
            port: 9222,
            user_data_dir: Some(r"C:\p".to_string()),
            reachable: true,
            websocket_only: false,
            headless: false,
            browser_ws_url: Some(
                "ws://localhost:9222/devtools/browser/8b91cacf-0000-0000-0000-000000000000"
                    .to_string(),
            ),
            browser: Some("Chrome/141.0.7390.55".to_string()),
            page_targets: Some(2),
            page_urls: vec!["https://a.test/".to_string()],
        }];

        write_discovery_cache_to(&path, &process_lines, &browsers).expect("write cache");
        let (cached_lines, cached_browsers, age) =
            read_discovery_cache_from(&path, Duration::from_secs(60)).expect("fresh cache");

        assert_eq!(process_lines, cached_lines);
        assert_eq!(browsers, cached_browsers);
        assert!(age < Duration::from_secs(60), "unexpected age: {age:?}");

        // A schema bump invalidates rather than misreads the file.
        let bumped = std::fs::read_to_string(&path)
            .expect("read")
            .replace(
                &format!("\"version\":{}", DISCOVER_CACHE_VERSION),
                &format!("\"version\":{}", DISCOVER_CACHE_VERSION + 1),
            );
        std::fs::write(&path, bumped).expect("write bumped");
        assert!(read_discovery_cache_from(&path, Duration::from_secs(60)).is_none());
    }

    #[test]
    fn discover_from_process_lines_dedupes_and_sorts_ports() {
        let first = closed_local_port();
        let second = closed_local_port();
        let (low, high) = if first < second { (first, second) } else { (second, first) };
        let lines = vec![
            format!(r#""C:\Chrome\chrome.exe" --remote-debugging-port={high}"#),
            // The same port twice: one entry, not two probes.
            format!(r#""C:\Chrome\chrome.exe" --remote-debugging-port={high}"#),
            format!(r#""C:\Chrome\chrome.exe" --remote-debugging-port={low}"#),
        ];

        let discovered = discover_debuggable_browsers_from(&lines);

        // Probing is concurrent, but the listing stays deterministic and the
        // closed ports are reported as not reachable rather than dropped.
        let ports: Vec<u16> = discovered.iter().map(|browser| browser.port).collect();
        assert_eq!(vec![low, high], ports);
        assert!(discovered.iter().all(|browser| !browser.reachable));
        assert!(discovered.iter().all(|browser| browser.family == "chrome"));
    }

    #[test]
    fn parallel_probes_keep_input_order() {
        let ports: Vec<u16> = (0..3).map(|_| closed_local_port()).collect();
        let candidates: Vec<CdpCandidate> = ports
            .iter()
            .map(|port| CdpCandidate::new(*port, CdpCandidateSource::ProcessFlag))
            .collect();

        let probes = probe_cdp_ports_parallel(&candidates);

        assert_eq!(ports.len(), probes.len());
        for (port, probe) in ports.iter().zip(probes.iter()) {
            assert_eq!(*port, probe.candidate.port);
            assert!(!probe.http_discovery);
        }
    }

    #[test]
    fn headless_is_detected_from_argv_only() {
        // `--headless=new` reports a normal Chrome UA, so UA sniffing cannot
        // find it; the flag is the only reliable evidence.
        assert!(is_headless_command_line(
            r#""C:\chrome.exe" --headless=new --remote-debugging-port=9455"#
        ));
        assert!(is_headless_command_line("chrome --headless"));
        // Near-miss flags must not count.
        assert!(!is_headless_command_line("chrome --disable-headless"));
        assert!(!is_headless_command_line("chrome --headless-shell-note"));
    }

    #[test]
    fn pending_browsers_finds_built_in_debugging_without_a_flag() {
        // Chrome ≥144's built-in "Allow remote debugging" toggle writes only
        // `DevToolsActivePort` — no `--remote-debugging-port` anywhere — so the
        // endpoint used to be invisible to `discover` although `attach --cdp
        // chrome` already supported it.
        let temp = tempfile::TempDir::new().expect("temp dir");
        let profile = temp.path().join("User Data");
        std::fs::create_dir_all(&profile).expect("profile dir");
        std::fs::write(
            profile.join("DevToolsActivePort"),
            "4999\n/devtools/browser/8b91cacf-1111-2222-3333-444455556666\n",
        )
        .expect("write active port");

        let lines = vec![r#""C:\Program Files\Google\Chrome\Application\chrome.exe""#.to_string()];
        let pending = pending_browsers_with_roots(&lines, |family| {
            if family == "chrome" {
                vec![profile.clone()]
            } else {
                Vec::new()
            }
        });

        assert_eq!(1, pending.len());
        assert_eq!("chrome", pending[0].family);
        assert_eq!(4999, pending[0].port);
        assert!(!pending[0].from_flag, "a file-derived port must prove itself");
        assert_eq!(
            Some("/devtools/browser/8b91cacf-1111-2222-3333-444455556666"),
            pending[0].browser_ws_path.as_deref()
        );
    }

    #[test]
    fn pending_browsers_does_not_borrow_another_familys_profile_root() {
        // An Edge command line must not pick up Chrome's published port just
        // because both roots exist on the machine.
        let temp = tempfile::TempDir::new().expect("temp dir");
        let chrome_root = temp.path().join("Chrome");
        let edge_root = temp.path().join("Edge");
        std::fs::create_dir_all(&chrome_root).expect("chrome root");
        std::fs::create_dir_all(&edge_root).expect("edge root");
        std::fs::write(chrome_root.join("DevToolsActivePort"), "5001\n").expect("write");

        let lines = vec!["/opt/microsoft-edge/msedge --no-first-run".to_string()];
        let pending = pending_browsers_with_roots(&lines, |family| match family {
            "chrome" => vec![chrome_root.clone()],
            "edge" => vec![edge_root.clone()],
            _ => Vec::new(),
        });

        assert!(pending.is_empty(), "Edge must not report Chrome's port");
    }

    #[test]
    fn channel_names_cover_every_discovered_family() {
        assert_eq!(Some("chrome"), channel_name_for_family("chrome"));
        assert_eq!(Some("msedge"), channel_name_for_family("edge"));
        assert_eq!(Some("brave"), channel_name_for_family("brave"));
        assert_eq!(Some("ego-lite"), channel_name_for_family("ego-lite"));
        assert_eq!(None, channel_name_for_family("unknown"));
    }

    /// A localhost port nothing listens on, so a probe fails fast and
    /// deterministically.
    fn closed_local_port() -> u16 {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        drop(listener);
        port
    }

    #[test]
    fn system_browser_inventory_groups_the_given_inputs_by_family() {        let chrome = r#""C:\Program Files\Google\Chrome\Application\chrome.exe" --remote-debugging-port=9222 --user-data-dir=C:\profiles\chrome""#;
        let edge = r#""C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe" --user-data-dir=C:\profiles\edge""#;
        let debuggable = vec![
            a_discovered_browser("chrome", 9222),
            a_discovered_browser("unknown", 9333),
        ];

        let rows =
            system_browser_inventory_from(&[chrome.to_string(), edge.to_string()], &debuggable);
        let row = |family: &str| {
            rows.iter()
                .find(|row| row.family == family)
                .unwrap_or_else(|| panic!("no {family} row"))
        };

        // The debug port lands on the family the command line names.
        assert_eq!(row("chrome").debug_ports, vec![9222]);
        assert!(row("chrome").cdp_reachable);
        assert_eq!(
            row("chrome").cdp_identity.as_deref(),
            Some("Chrome/141.0.7390.55")
        );
        assert_eq!(row("edge").running_processes, 1);
        assert!(row("edge").debug_ports.is_empty());
        assert!(!row("edge").cdp_reachable);
        assert_eq!(row("firefox").running_processes, 0);

        // A browser no family claims gets a row of its own.
        let unknown = rows.last().unwrap();
        assert_eq!(unknown.family, "unknown");
        assert_eq!(unknown.debug_ports, vec![9333]);
        assert!(!unknown.cdp_reachable);
    }

    #[test]
    fn probe_candidate_adopts_the_published_browser_websocket() {
        // A legacy endpoint advertises its browser socket in /json/version; the
        // probe keeps it, which is what a WebSocket-only sibling would need.
        let stub = CdpHttpStub::start_with_browser_ws(200, 1, "/devtools/browser/from-json");
        let probe = probe_of(stub.port, CdpCandidateSource::DefaultPort);

        assert_eq!(
            Some(format!("ws://127.0.0.1:{}/devtools/browser/from-json", stub.port)),
            probe.browser_ws_url
        );
    }

    #[test]
    fn probe_candidate_detects_websocket_only_endpoint() {
        // Chrome's built-in remote debugging: the port answers, /json* does not.
        let stub = CdpHttpStub::start(404, 0);
        let probe = probe_of(stub.port, CdpCandidateSource::DevToolsActivePort);

        assert!(probe.listening, "an HTTP 404 still proves a listener");
        assert!(!probe.http_discovery);
        assert_eq!(Some(404), probe.version_status);
        assert!(probe.websocket_only());
        assert!(!probe.attachable());
        assert!(probe.describe().contains("no /json"), "{}", probe.describe());
    }

    #[test]
    fn probe_candidate_builds_the_socket_url_from_devtools_active_port() {
        // The published path is what turns a /json-less endpoint into an
        // attachable one, so the probe must reconstruct the URL from it.
        let stub = CdpHttpStub::start(404, 0);
        let candidate = CdpCandidate::with_browser_ws_path(
            stub.port,
            Some("/devtools/browser/8b91cacf".to_string()),
            CdpCandidateSource::DevToolsActivePort,
        );
        let probe = probe_cdp_candidate(candidate);

        assert!(probe.websocket_only());
        assert!(probe.websocket_attachable());
        assert_eq!(
            Some(format!("ws://localhost:{}/devtools/browser/8b91cacf", stub.port)),
            probe.endpoint()
        );
    }

    #[test]
    fn probe_candidate_reports_page_less_endpoint() {
        let stub = CdpHttpStub::start(200, 0);
        let probe = probe_of(stub.port, CdpCandidateSource::ProcessListener);

        assert!(probe.http_discovery);
        assert_eq!(Some(0), probe.page_targets);
        assert!(!probe.attachable());
        assert!(!probe.websocket_only());
    }

    #[test]
    fn probe_candidates_skips_seen_ports_and_stops_at_the_first_attachable() {
        let page_less = CdpHttpStub::start(200, 0);
        let attachable = CdpHttpStub::start(200, 1);
        let mut seen = vec![page_less.port];

        let probes = probe_candidates(
            &[
                CdpCandidate::new(page_less.port, CdpCandidateSource::DefaultPort),
                CdpCandidate::new(attachable.port, CdpCandidateSource::ProcessListener),
                // Never probed: the attachable candidate above stops the walk.
                CdpCandidate::new(19998, CdpCandidateSource::PortScan),
            ],
            &mut seen,
        );

        assert_eq!(1, probes.len());
        assert_eq!(attachable.port, probes[0].candidate.port);
        assert_eq!(
            Some(format!("http://localhost:{}", attachable.port)),
            first_attachable_endpoint(&probes)
        );
    }

    #[test]
    fn describe_no_attachable_endpoint_names_built_in_remote_debugging() {
        let probes = vec![
            synthetic_probe(
                9222,
                CdpCandidateSource::DevToolsActivePort,
                true,
                false,
                Some(404),
                None,
                None,
            ),
            synthetic_probe(
                51343,
                CdpCandidateSource::ProcessListener,
                true,
                true,
                Some(200),
                Some("Chrome/153.0.8010.48"),
                Some(0),
            ),
        ];

        let message = describe_no_attachable_endpoint(&probes, "chrome", "chrome", 9222);

        assert!(message.contains("port 9222"), "{message}");
        assert!(message.contains("HTTP 404"), "{message}");
        assert!(message.contains("chrome://inspect/#remote-debugging"), "{message}");
        assert!(message.contains("browser4-cli attach --extension"), "{message}");
        // The page-less endpoint is named too instead of being silently dropped.
        assert!(message.contains("51343"), "{message}");
    }

    #[test]
    fn describe_no_attachable_endpoint_asks_for_a_tab_when_discovery_works() {
        let probes = vec![synthetic_probe(
            9222,
            CdpCandidateSource::ProcessFlag,
            true,
            true,
            Some(200),
            Some("Chrome/153.0.8010.48"),
            Some(0),
        )];

        let message = describe_no_attachable_endpoint(&probes, "chrome", "chrome", 9222);

        assert!(message.contains("lists no page target"), "{message}");
        assert!(message.contains("Open a tab in that browser"), "{message}");
        assert!(message.contains("attach --extension"), "{message}");
    }

    #[test]
    fn describe_no_attachable_endpoint_keeps_the_not_found_wording() {
        let probes = vec![synthetic_probe(
            9222,
            CdpCandidateSource::ProcessFlag,
            false,
            false,
            None,
            None,
            None,
        )];

        let message = describe_no_attachable_endpoint(&probes, "chrome", "chrome", 9222);

        assert!(
            message.starts_with("Could not find a running chrome browser with remote debugging enabled."),
            "{message}"
        );
        assert!(
            message.contains("nothing is listening on that port"),
            "{message}"
        );
    }

    #[test]
    fn platform_discovery_note_explains_the_windows_only_tier() {
        // Windows can enumerate the browser's listening ports, so there is
        // nothing extra to explain.
        assert_eq!("", platform_discovery_note(true));

        let note = platform_discovery_note(false);
        assert!(note.contains("Windows-only"), "{note}");
        assert!(note.contains("DevToolsActivePort"), "{note}");
        assert!(
            note.contains("browser4-cli attach --cdp http://localhost:<port>"),
            "{note}"
        );
        assert!(note.contains("ws://localhost:<port><path>"), "{note}");
    }

    #[test]
    fn describe_no_attachable_endpoint_adds_the_platform_note_where_it_applies() {
        let probes = vec![synthetic_probe(
            9222,
            CdpCandidateSource::ProcessFlag,
            false,
            false,
            None,
            None,
            None,
        )];

        let message = describe_no_attachable_endpoint(&probes, "chrome", "chrome", 9222);
        let expected = platform_discovery_note(cfg!(target_os = "windows"));

        if expected.is_empty() {
            assert!(!message.contains("Windows-only"), "{message}");
        } else {
            assert!(message.contains(expected), "{message}");
        }
    }

    // -------------------------------------------------------------------
    // BrowserChannel::from_str tests
    // -------------------------------------------------------------------

    #[test]
    fn channel_from_str_chrome_variants() {
        assert_eq!(
            BrowserChannel::from_str("chrome"),
            Some(BrowserChannel::Chrome)
        );
        assert_eq!(
            BrowserChannel::from_str("Chrome"),
            Some(BrowserChannel::Chrome)
        );
        assert_eq!(
            BrowserChannel::from_str("CHROME"),
            Some(BrowserChannel::Chrome)
        );
        assert_eq!(
            BrowserChannel::from_str("google-chrome"),
            Some(BrowserChannel::Chrome)
        );
        assert_eq!(
            BrowserChannel::from_str("google chrome"),
            Some(BrowserChannel::Chrome)
        );
    }

    #[test]
    fn channel_from_str_chrome_beta_variants() {
        assert_eq!(
            BrowserChannel::from_str("chrome-beta"),
            Some(BrowserChannel::ChromeBeta)
        );
        assert_eq!(
            BrowserChannel::from_str("google-chrome-beta"),
            Some(BrowserChannel::ChromeBeta)
        );
    }

    #[test]
    fn channel_from_str_chrome_dev_variants() {
        assert_eq!(
            BrowserChannel::from_str("chrome-dev"),
            Some(BrowserChannel::ChromeDev)
        );
        assert_eq!(
            BrowserChannel::from_str("google-chrome-dev"),
            Some(BrowserChannel::ChromeDev)
        );
    }

    #[test]
    fn channel_from_str_chrome_canary_variants() {
        assert_eq!(
            BrowserChannel::from_str("chrome-canary"),
            Some(BrowserChannel::ChromeCanary)
        );
        assert_eq!(
            BrowserChannel::from_str("google-chrome-canary"),
            Some(BrowserChannel::ChromeCanary)
        );
    }

    #[test]
    fn channel_from_str_edge_variants() {
        assert_eq!(
            BrowserChannel::from_str("msedge"),
            Some(BrowserChannel::MsEdge)
        );
        assert_eq!(
            BrowserChannel::from_str("edge"),
            Some(BrowserChannel::MsEdge)
        );
        assert_eq!(
            BrowserChannel::from_str("EDGE"),
            Some(BrowserChannel::MsEdge)
        );
        assert_eq!(
            BrowserChannel::from_str("microsoft-edge"),
            Some(BrowserChannel::MsEdge)
        );
        assert_eq!(
            BrowserChannel::from_str("microsoft edge"),
            Some(BrowserChannel::MsEdge)
        );
    }

    #[test]
    fn channel_from_str_edge_beta_variants() {
        assert_eq!(
            BrowserChannel::from_str("msedge-beta"),
            Some(BrowserChannel::MsEdgeBeta)
        );
        assert_eq!(
            BrowserChannel::from_str("edge-beta"),
            Some(BrowserChannel::MsEdgeBeta)
        );
        assert_eq!(
            BrowserChannel::from_str("microsoft-edge-beta"),
            Some(BrowserChannel::MsEdgeBeta)
        );
    }

    #[test]
    fn channel_from_str_edge_dev_variants() {
        assert_eq!(
            BrowserChannel::from_str("msedge-dev"),
            Some(BrowserChannel::MsEdgeDev)
        );
        assert_eq!(
            BrowserChannel::from_str("edge-dev"),
            Some(BrowserChannel::MsEdgeDev)
        );
        assert_eq!(
            BrowserChannel::from_str("microsoft-edge-dev"),
            Some(BrowserChannel::MsEdgeDev)
        );
    }

    #[test]
    fn channel_from_str_edge_canary_variants() {
        assert_eq!(
            BrowserChannel::from_str("msedge-canary"),
            Some(BrowserChannel::MsEdgeCanary)
        );
        assert_eq!(
            BrowserChannel::from_str("edge-canary"),
            Some(BrowserChannel::MsEdgeCanary)
        );
        assert_eq!(
            BrowserChannel::from_str("microsoft-edge-canary"),
            Some(BrowserChannel::MsEdgeCanary)
        );
    }

    #[test]
    fn channel_from_str_unknown_returns_none() {
        assert_eq!(BrowserChannel::from_str("firefox"), None);
        assert_eq!(BrowserChannel::from_str("safari"), None);
        assert_eq!(BrowserChannel::from_str(""), None);
        assert_eq!(BrowserChannel::from_str("chromium"), None);
    }

    #[test]
    fn egolite_channel_parses_every_spelling_and_stays_cdp_only() {
        for alias in ["ego-lite", "ego", "ego lite", "egolite", "EGO-LITE"] {
            assert_eq!(
                BrowserChannel::from_str(alias),
                Some(BrowserChannel::EgoLite),
                "{alias} must name ego lite"
            );
        }
        assert_eq!(BrowserChannel::EgoLite.to_string(), "ego-lite");
        assert_eq!(BrowserChannel::EgoLite.executable_name(), "ego");
        assert_eq!(BrowserChannel::EgoLite.family(), "ego");
        assert!(is_egolite_channel("ego"));
        assert!(!is_egolite_channel("chrome"));
        // ego lite is the only release of its family: it must never fall back
        // to the Chrome/Edge executable finders.
        assert!(!BrowserChannel::EgoLite.is_stable());
        // Its CDP product string is Chrome's, so a conventional-port probe could
        // bind a Chrome running on 9222 — the port tiers are skipped for it.
        assert!(!BrowserChannel::EgoLite.has_conventional_debug_port());
        assert!(BrowserChannel::Chrome.has_conventional_debug_port());
        assert!(BrowserChannel::MsEdge.has_conventional_debug_port());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn egolite_executable_candidates_name_the_citro_install() {
        let candidates = channel_executable_candidates(&BrowserChannel::EgoLite);
        assert!(
            !candidates.is_empty(),
            "ego lite must resolve from its install directory"
        );
        for candidate in &candidates {
            let path = candidate.to_string_lossy().to_ascii_lowercase();
            assert!(
                path.contains(r"citro labs\ego lite\application\ego.exe"),
                "unexpected ego lite install path: {}",
                candidate.display()
            );
        }
    }

    #[test]
    fn channel_default_ports() {
        assert_eq!(BrowserChannel::Chrome.default_debug_port(), 9222);
        assert_eq!(BrowserChannel::ChromeBeta.default_debug_port(), 9223);
        assert_eq!(BrowserChannel::ChromeDev.default_debug_port(), 9224);
        assert_eq!(BrowserChannel::ChromeCanary.default_debug_port(), 9225);
        assert_eq!(BrowserChannel::MsEdge.default_debug_port(), 9222);
        assert_eq!(BrowserChannel::MsEdgeBeta.default_debug_port(), 9223);
        assert_eq!(BrowserChannel::MsEdgeDev.default_debug_port(), 9224);
        assert_eq!(BrowserChannel::MsEdgeCanary.default_debug_port(), 9225);
    }

    #[test]
    fn channel_executable_names() {
        assert_eq!(BrowserChannel::Chrome.executable_name(), "chrome");
        assert_eq!(BrowserChannel::ChromeCanary.executable_name(), "chrome");
        assert_eq!(BrowserChannel::MsEdge.executable_name(), "msedge");
        assert_eq!(BrowserChannel::MsEdgeDev.executable_name(), "msedge");
    }

    #[test]
    fn channel_display_format() {
        assert_eq!(BrowserChannel::Chrome.to_string(), "chrome");
        assert_eq!(BrowserChannel::ChromeBeta.to_string(), "chrome-beta");
        assert_eq!(BrowserChannel::MsEdge.to_string(), "msedge");
        assert_eq!(BrowserChannel::MsEdgeCanary.to_string(), "msedge-canary");
    }

    #[test]
    fn channel_family_and_stability() {
        assert_eq!(BrowserChannel::Chrome.family(), "chrome");
        assert_eq!(BrowserChannel::ChromeBeta.family(), "chrome");
        assert_eq!(BrowserChannel::MsEdge.family(), "edge");
        assert_eq!(BrowserChannel::MsEdgeCanary.family(), "edge");
        // Only the stable channels may fall back to the family-wide finder.
        assert!(BrowserChannel::Chrome.is_stable());
        assert!(BrowserChannel::MsEdge.is_stable());
        assert!(!BrowserChannel::ChromeBeta.is_stable());
        assert!(!BrowserChannel::MsEdgeDev.is_stable());
    }

    #[test]
    fn channel_executable_candidates_never_cross_families_or_channels() {
        // `attach --extension msedge` used to fall back to Chrome's executable
        // when Edge was not installed. Every candidate for an Edge channel must
        // therefore name an Edge install — and a channel-specific one for
        // Beta/Dev/Canary, so a request never lands on a different release.
        for channel in [
            BrowserChannel::Chrome,
            BrowserChannel::ChromeBeta,
            BrowserChannel::ChromeDev,
            BrowserChannel::ChromeCanary,
        ] {
            for candidate in channel_executable_candidates(&channel) {
                let path = candidate.to_string_lossy().to_ascii_lowercase();
                assert!(
                    path.contains("chrome") && !path.contains("edge"),
                    "{channel} candidate must be a Chrome install, got {}",
                    candidate.display()
                );
            }
        }
        for channel in [
            BrowserChannel::MsEdge,
            BrowserChannel::MsEdgeBeta,
            BrowserChannel::MsEdgeDev,
            BrowserChannel::MsEdgeCanary,
        ] {
            for candidate in channel_executable_candidates(&channel) {
                let path = candidate.to_string_lossy().to_ascii_lowercase();
                assert!(
                    path.contains("edge") && !path.contains("google"),
                    "{channel} candidate must be an Edge install, got {}",
                    candidate.display()
                );
            }
        }

        // The non-stable channels resolve only their own product directory.
        let beta = channel_executable_candidates(&BrowserChannel::MsEdgeBeta)
            .into_iter()
            .map(|p| p.to_string_lossy().to_ascii_lowercase())
            .collect::<Vec<_>>();
        assert!(
            beta.iter().all(|path| path.contains("beta")),
            "Edge Beta must not resolve the stable install: {beta:?}"
        );
    }

    #[test]
    fn find_browser_executable_for_channel_rejects_unknown_channels() {
        // An unknown channel must not silently fall back to any browser: the
        // caller (extension attach) refuses it before this point.
        assert_eq!(None, find_browser_executable_for_channel("firefox"));
        assert_eq!(None, find_browser_executable_for_channel(""));
    }

    #[test]
    fn browser_family_of_process_line_classifies_running_browsers() {
        // Windows command lines: the executable may be quoted, and the family
        // token can be buried behind a space inside the quoted path — the
        // whole-line fallback has to settle it.
        assert_eq!(
            Some("edge"),
            browser_family_of_process_line(
                r#""C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe" --type=renderer --user-data-dir="C:\Users\me\AppData\Local\Microsoft\Edge\User Data""#
            )
        );
        assert_eq!(
            Some("chrome"),
            browser_family_of_process_line(
                r#""C:\Program Files\Google\Chrome\Application\chrome.exe" --type=renderer --user-data-dir="C:\Users\me\AppData\Local\Google\Chrome\User Data""#
            )
        );
        // macOS: the binary is called "Microsoft Edge", with no msedge token.
        assert_eq!(
            Some("edge"),
            browser_family_of_process_line(
                "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge --type=renderer"
            )
        );
        assert_eq!(
            Some("chrome"),
            browser_family_of_process_line(
                "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --type=renderer"
            )
        );
        // Linux wrapper names.
        assert_eq!(
            Some("edge"),
            browser_family_of_process_line("/usr/bin/microsoft-edge --type=renderer")
        );
        assert_eq!(
            Some("chrome"),
            browser_family_of_process_line("/usr/bin/chromium --type=gpu-process")
        );
        // The executable token wins over a path that merely contains a family
        // name: an Edge binary whose profile directory says "chrome" is Edge.
        assert_eq!(
            Some("edge"),
            browser_family_of_process_line(
                r#"msedge.exe --user-data-dir="D:\Chrome-like\EdgeProfile""#
            )
        );
        assert_eq!(None, browser_family_of_process_line("firefox --new-window"));
        assert_eq!(None, browser_family_of_process_line(""));
    }

    // -------------------------------------------------------------------
    // Plugins warm restart
    // -------------------------------------------------------------------

    /// Env guard that isolates the state dir and the plugin warm-restart env
    /// var for a single test, restoring the previous values on drop.
    struct WarmRestartEnvGuard {
        prev_disable: Option<String>,
        prev_state: Option<String>,
    }

    impl WarmRestartEnvGuard {
        fn lock(state_dir: &Path) -> Self {
            let prev_disable = env::var(DISABLE_PLUGIN_WARM_RESTART_ENV).ok();
            let prev_state = env::var("BROWSER4_CLI_STATE_DIR").ok();
            let _ = fs::create_dir_all(state_dir);
            unsafe {
                env::set_var("BROWSER4_CLI_STATE_DIR", state_dir.as_os_str());
                env::remove_var(DISABLE_PLUGIN_WARM_RESTART_ENV);
            }
            Self {
                prev_disable,
                prev_state,
            }
        }
    }

    impl Drop for WarmRestartEnvGuard {
        fn drop(&mut self) {
            match &self.prev_disable {
                Some(v) => unsafe { env::set_var(DISABLE_PLUGIN_WARM_RESTART_ENV, v) },
                None => unsafe { env::remove_var(DISABLE_PLUGIN_WARM_RESTART_ENV) },
            }
            match &self.prev_state {
                Some(v) => unsafe { env::set_var("BROWSER4_CLI_STATE_DIR", v) },
                None => unsafe { env::remove_var("BROWSER4_CLI_STATE_DIR") },
            }
        }
    }

    fn write_test_jar(dir: &Path, name: &str, content: &[u8]) {
        create_dir_all(dir).unwrap();
        write(dir.join(name), content).unwrap();
    }

    #[test]
    fn plugins_fingerprint_stable_for_unchanged_jars() {
        let tmp = test_temp_dir();
        let plugins = tmp.path().join("plugins");
        write_test_jar(&plugins, "b-plugin.jar", b"bbb");
        write_test_jar(&plugins, "a-plugin.jar", b"aaa");

        // Order of directory iteration must not matter (sorted by file name).
        let first = compute_plugins_fingerprint(&plugins);
        let second = compute_plugins_fingerprint(&plugins);
        assert_eq!(first, second);
        assert_eq!(first.len(), 64, "sha256 hex digest expected");
    }

    #[test]
    fn plugins_fingerprint_missing_dir_equals_empty_dir() {
        let tmp = test_temp_dir();
        let empty = tmp.path().join("plugins");
        create_dir_all(&empty).unwrap();
        let missing = tmp.path().join("does-not-exist");

        assert_eq!(
            compute_plugins_fingerprint(&empty),
            compute_plugins_fingerprint(&missing)
        );
    }

    #[test]
    fn plugins_fingerprint_changes_on_jar_added_removed_modified() {
        let tmp = test_temp_dir();
        let plugins = tmp.path().join("plugins");
        write_test_jar(&plugins, "a-plugin.jar", b"aaa");

        let base = compute_plugins_fingerprint(&plugins);

        // Added
        write_test_jar(&plugins, "b-plugin.jar", b"bbb");
        assert_ne!(compute_plugins_fingerprint(&plugins), base);

        // Removed (back to base set)
        let _ = fs::remove_file(plugins.join("b-plugin.jar"));
        assert_eq!(compute_plugins_fingerprint(&plugins), base);

        // Modified (different size; mtime granularity is not relied upon)
        write_test_jar(&plugins, "a-plugin.jar", b"aaaaaa");
        assert_ne!(compute_plugins_fingerprint(&plugins), base);

        // Non-jar files are ignored: adding notes.txt must not change the
        // fingerprint, so removing it again restores the previous value.
        let before_txt = compute_plugins_fingerprint(&plugins);
        write_test_jar(&plugins, "notes.txt", b"ignored");
        assert_eq!(compute_plugins_fingerprint(&plugins), before_txt);
        let _ = fs::remove_file(plugins.join("notes.txt"));
        assert_eq!(compute_plugins_fingerprint(&plugins), before_txt);
    }

    #[test]
    fn plugins_change_detection_lifecycle() {
        let tmp = test_temp_dir();
        let _guard = lock_env_mutex();
        let _env = WarmRestartEnvGuard::lock(&tmp.path().join("state"));

        let plugins = tmp.path().join("server").join("plugins");
        write_test_jar(&plugins, "a-plugin.jar", b"aaa");

        // No recorded entry yet: never restart (server may be external).
        assert!(!plugins_changed_since_server_start(8182));

        record_plugins_fingerprint(8182, &plugins);
        assert!(!plugins_changed_since_server_start(8182));

        // Other ports are unaffected.
        assert!(!plugins_changed_since_server_start(8183));

        // Installing a new plugin triggers a restart.
        write_test_jar(&plugins, "b-plugin.jar", b"bbb");
        assert!(plugins_changed_since_server_start(8182));

        // Opt-out env var suppresses the restart.
        unsafe { env::set_var(DISABLE_PLUGIN_WARM_RESTART_ENV, "1") };
        assert!(!plugins_changed_since_server_start(8182));
        unsafe { env::remove_var(DISABLE_PLUGIN_WARM_RESTART_ENV) };

        // Clearing the entry disables detection again (external server).
        clear_plugins_fingerprint(8182);
        assert!(!plugins_changed_since_server_start(8182));
    }

    #[test]
    fn plugins_fingerprint_store_round_trip_and_port_replace() {
        let tmp = test_temp_dir();
        let _guard = lock_env_mutex();
        let _env = WarmRestartEnvGuard::lock(&tmp.path().join("state"));

        let plugins = tmp.path().join("plugins");
        write_test_jar(&plugins, "a-plugin.jar", b"aaa");

        record_plugins_fingerprint(8182, &plugins);
        record_plugins_fingerprint(8183, &plugins);

        let store = load_plugins_fingerprint_store(&plugins_fingerprint_file());
        assert_eq!(store.entries.len(), 2);
        assert!(store.entries.iter().all(|e| !e.fingerprint.is_empty()));

        // Re-recording the same port replaces, not duplicates.
        record_plugins_fingerprint(8182, &plugins);
        let store = load_plugins_fingerprint_store(&plugins_fingerprint_file());
        assert_eq!(store.entries.len(), 2);
        assert_eq!(store.entries.iter().filter(|e| e.port == 8182).count(), 1);

        clear_plugins_fingerprint(8183);
        let store = load_plugins_fingerprint_store(&plugins_fingerprint_file());
        assert_eq!(store.entries.len(), 1);
        assert_eq!(store.entries[0].port, 8182);
    }

    // -------------------------------------------------------------------
    // Runtime-bundle staleness detection (Issue: dev-mode auto-start can
    // silently reuse a stale bundle that does not match checked-out sources)
    // -------------------------------------------------------------------

    fn write_root_pom_with_version(root: &Path, version: &str) {
        write(
            root.join("pom.xml"),
            format!(
                "<?xml version=\"1.0\"?>\n<project>\n  <parent>\n    \
                 <groupId>ai.platon</groupId>\n    <artifactId>pulsar-parent</artifactId>\n    \
                 <version>4.5.0</version>\n  </parent>\n  <groupId>ai.platon.pulsar</groupId>\n  \
                 <artifactId>browser4</artifactId>\n  <version>{version}</version>\n</project>\n"
            ),
        )
        .unwrap();
    }

    /// Force a file's modification time.
    ///
    /// Windows (and some Linux filesystems) stamp mtimes from the system timer
    /// tick, so files written a few microseconds apart commonly share one
    /// timestamp.  Tests that assert on mtime *order* must set it explicitly
    /// instead of racing the filesystem clock.
    fn set_mtime(path: &Path, mtime: std::time::SystemTime) {
        let file = std::fs::File::options().write(true).open(path).unwrap();
        file.set_modified(mtime).unwrap();
    }

    fn write_bundle_lib_jar(lib_dir: &Path, name: &str) {
        create_dir_all(lib_dir).unwrap();
        write(lib_dir.join(name), "jar-content").unwrap();
    }


    #[test]
    fn checked_out_project_version_reads_root_artifact_not_parent() {
        let tmp = test_temp_dir();
        write_root_pom_with_version(tmp.path(), "4.13.13-SNAPSHOT");
        assert_eq!(
            checked_out_project_version(tmp.path()).as_deref(),
            Some("4.13.13-SNAPSHOT")
        );
    }

    #[test]
    fn checked_out_project_version_returns_none_for_unrelated_pom() {
        let tmp = test_temp_dir();
        write(
            tmp.path().join("pom.xml"),
            "<project><artifactId>other</artifactId></project>",
        )
        .unwrap();
        assert_eq!(checked_out_project_version(tmp.path()), None);
    }

    #[test]
    fn bundled_project_version_extracts_version_from_jar_names() {
        let tmp = test_temp_dir();
        let lib_dir = tmp.path().join("lib");
        write_bundle_lib_jar(&lib_dir, "browser4-rest-4.13.11-SNAPSHOT.jar");
        write_bundle_lib_jar(&lib_dir, "browser4-rest-4.13.13-SNAPSHOT.jar");
        write_bundle_lib_jar(&lib_dir, "caffeine-3.2.3.jar");
        let (version, _) = bundled_project_version(&lib_dir).expect("version expected");
        // The newest jar (written last) wins.
        assert_eq!(version, "4.13.13-SNAPSHOT");
    }

    #[test]
    fn bundled_project_version_returns_none_without_project_jars() {
        let tmp = test_temp_dir();
        let lib_dir = tmp.path().join("lib");
        write_bundle_lib_jar(&lib_dir, "caffeine-3.2.3.jar");
        assert_eq!(bundled_project_version(&lib_dir), None);
    }

    #[test]
    fn project_version_newer_compares_segments_numerically() {
        assert!(project_version_newer("4.13.13-SNAPSHOT", "4.13.11-SNAPSHOT"));
        assert!(project_version_newer("4.13.10-SNAPSHOT", "4.13.9-SNAPSHOT"));
        assert!(!project_version_newer("4.13.9-SNAPSHOT", "4.13.10-SNAPSHOT"));
        assert!(project_version_newer("5.0.0-SNAPSHOT", "4.99.99-SNAPSHOT"));
        // Trailing qualifier after `-` is ignored; equal prefixes are not newer.
        assert_eq!(
            project_version_newer("4.13.13-SNAPSHOT", "4.13.13-SNAPSHOT"),
            false
        );
        assert_eq!(project_version_newer("4.13.13", "4.13.13-SNAPSHOT"), false);
        assert_eq!(project_version_newer("4.13.13-SNAPSHOT", "4.13.13"), false);
    }

    #[test]
    fn detect_staleness_flags_version_mismatch() {
        let tmp = test_temp_dir();
        write_root_pom_with_version(tmp.path(), "4.13.13-SNAPSHOT");
        let lib_dir = tmp.path().join("lib");
        write_bundle_lib_jar(&lib_dir, "browser4-rest-4.13.11-SNAPSHOT.jar");

        let staleness = detect_local_bundle_staleness(tmp.path(), &lib_dir);
        assert_eq!(
            staleness,
            Some(LocalBundleStaleness::VersionMismatch {
                checked_out: "4.13.13-SNAPSHOT".to_string(),
                bundled: "4.13.11-SNAPSHOT".to_string(),
            })
        );
    }

    #[test]
    fn detect_staleness_flags_newer_sources() {
        let tmp = test_temp_dir();
        write_root_pom_with_version(tmp.path(), "4.13.13-SNAPSHOT");
        let lib_dir = tmp.path().join("lib");
        write_bundle_lib_jar(&lib_dir, "browser4-rest-4.13.13-SNAPSHOT.jar");

        // No newer sources yet — bundle is fresh.
        assert_eq!(detect_local_bundle_staleness(tmp.path(), &lib_dir), None);

        // Back-date the bundle jar: "newer source" must be a fact on disk, not
        // a race against the filesystem clock (see `set_mtime`).
        set_mtime(
            &lib_dir.join("browser4-rest-4.13.13-SNAPSHOT.jar"),
            std::time::SystemTime::now() - std::time::Duration::from_secs(60),
        );

        // Touch a Kotlin source under a bundled module after the jar time.
        let src = tmp.path().join("browser4-rest").join("src").join("main");
        create_dir_all(&src).unwrap();
        let source_file = src.join("Fresh.kt");
        write(&source_file, "package fresh\n").unwrap();
        assert_eq!(
            detect_local_bundle_staleness(tmp.path(), &lib_dir),
            Some(LocalBundleStaleness::SourcesNewerThanBundle)
        );
    }

    #[test]
    fn detect_staleness_compares_each_module_against_its_own_jar() {
        let tmp = test_temp_dir();
        write_root_pom_with_version(tmp.path(), "4.13.13-SNAPSHOT");
        let lib_dir = tmp.path().join("lib");
        // An incremental Maven build rewrites only the module whose contents
        // changed, so the other jars keep their original timestamps.
        write_bundle_lib_jar(&lib_dir, "browser4-rest-4.13.13-SNAPSHOT.jar");
        write_bundle_lib_jar(&lib_dir, "browser4-agentic-4.13.13-SNAPSHOT.jar");

        let rest_jar = lib_dir.join("browser4-rest-4.13.13-SNAPSHOT.jar");
        let rest_mtime = rest_jar.metadata().unwrap().modified().unwrap();
        let agentic_jar = lib_dir.join("browser4-agentic-4.13.13-SNAPSHOT.jar");
        fs::File::options()
            .write(true)
            .open(&agentic_jar)
            .unwrap()
            .set_modified(rest_mtime + std::time::Duration::from_secs(3600))
            .unwrap();

        // The agentic source is older than the agentic jar (it was rebuilt) but
        // newer than the much older rest jar.  Comparing every source against a
        // single baseline would call this stale forever, and now refuse to start.
        let src = tmp.path().join("browser4-agentic").join("src").join("main");
        create_dir_all(&src).unwrap();
        let source_file = src.join("Fresh.kt");
        write(&source_file, "package fresh\n").unwrap();
        fs::File::options()
            .write(true)
            .open(&source_file)
            .unwrap()
            .set_modified(rest_mtime + std::time::Duration::from_secs(60))
            .unwrap();

        assert_eq!(detect_local_bundle_staleness(tmp.path(), &lib_dir), None);
    }

    #[test]
    fn detect_staleness_flags_a_module_missing_from_the_bundle() {
        let tmp = test_temp_dir();
        write_root_pom_with_version(tmp.path(), "4.13.13-SNAPSHOT");
        let lib_dir = tmp.path().join("lib");
        write_bundle_lib_jar(&lib_dir, "browser4-rest-4.13.13-SNAPSHOT.jar");

        // A module with sources but no jar in the bundle cannot be part of the
        // backend that is about to be served.
        let src = tmp.path().join("browser4-agentic").join("src").join("main");
        create_dir_all(&src).unwrap();
        write(src.join("Fresh.kt"), "package fresh\n").unwrap();

        assert_eq!(
            detect_local_bundle_staleness(tmp.path(), &lib_dir),
            Some(LocalBundleStaleness::SourcesNewerThanBundle)
        );
    }

    #[test]
    fn detect_staleness_skips_core_sub_modules_the_bundle_does_not_carry() {
        // browser4-core/ is scanned by discovery, so a sub-directory that never
        // reaches the bundle (test support, tooling) must not be read as stale:
        // a module without a jar means "cannot be part of the served backend",
        // and reporting it would rebuild on every start, forever.
        let tmp = test_temp_dir();
        write_root_pom_with_version(tmp.path(), "4.13.13-SNAPSHOT");
        let lib_dir = tmp.path().join("lib");
        write_bundle_lib_jar(&lib_dir, "browser4-rest-4.13.13-SNAPSHOT.jar");

        let src = tmp
            .path()
            .join("browser4-core")
            .join("browser4-tests-support")
            .join("src")
            .join("main");
        create_dir_all(&src).unwrap();
        let source_file = src.join("Fresh.kt");
        write(&source_file, "package fresh\n").unwrap();
        set_newer_than_bundle_jar(&source_file, &lib_dir, "browser4-rest-4.13.13-SNAPSHOT.jar");

        assert_eq!(detect_local_bundle_staleness(tmp.path(), &lib_dir), None);
    }

    #[test]
    fn detect_staleness_flags_newer_sources_in_every_bundled_top_level_module() {
        // These modules ship jars in the bundle's lib/ but were missing from the
        // monitored roots, so an edit there was invisible: dev mode kept serving
        // the older jar and `status` still reported "Matches checkout: yes".
        for module in ["browser4-agent-tools", "browser4-boot", "browser4-coding"] {
            let tmp = test_temp_dir();
            write_root_pom_with_version(tmp.path(), "4.13.13-SNAPSHOT");
            let lib_dir = tmp.path().join("lib");
            // browser4-rest is the sentinel whose jar name carries the bundle's
            // project version; without it the bundle is "not locally built".
            write_bundle_lib_jar(&lib_dir, "browser4-rest-4.13.13-SNAPSHOT.jar");
            let jar_name = format!("{module}-4.13.13-SNAPSHOT.jar");
            write_bundle_lib_jar(&lib_dir, &jar_name);

            let src = tmp.path().join(module).join("src").join("main");
            create_dir_all(&src).unwrap();
            let source_file = src.join("Fresh.kt");
            write(&source_file, "package fresh\n").unwrap();
            set_newer_than_bundle_jar(&source_file, &lib_dir, &jar_name);

            assert_eq!(
                detect_local_bundle_staleness(tmp.path(), &lib_dir),
                Some(LocalBundleStaleness::SourcesNewerThanBundle),
                "a {module} source edit must mark the bundle stale"
            );
        }
    }

    #[test]
    fn detect_staleness_flags_browser4_common_through_the_core_scan() {
        // browser4-common is not a top-level module — it lives under
        // browser4-core/ and is monitored by the sub-module scan there.
        let tmp = test_temp_dir();
        write_root_pom_with_version(tmp.path(), "4.13.13-SNAPSHOT");
        let lib_dir = tmp.path().join("lib");
        let jar_name = "browser4-common-4.13.13-SNAPSHOT.jar";
        write_bundle_lib_jar(&lib_dir, "browser4-rest-4.13.13-SNAPSHOT.jar");
        write_bundle_lib_jar(&lib_dir, jar_name);

        let src = tmp
            .path()
            .join("browser4-core")
            .join("browser4-common")
            .join("src")
            .join("main");
        create_dir_all(&src).unwrap();
        let source_file = src.join("Fresh.kt");
        write(&source_file, "package fresh\n").unwrap();
        set_newer_than_bundle_jar(&source_file, &lib_dir, jar_name);

        assert_eq!(
            detect_local_bundle_staleness(tmp.path(), &lib_dir),
            Some(LocalBundleStaleness::SourcesNewerThanBundle)
        );
    }

    #[test]
    fn detect_staleness_ignores_plugin_sources() {
        // Plugin jars are assembled into the bundle's plugins/ directory and are
        // installed on demand, so a plugin edit must not invalidate the backend.
        // Monitoring browser4-plugins/* would instead report stale forever: its
        // jars never reach lib/, and a module without a jar counts as "cannot be
        // part of the bundle" (see the missing-module test above).
        let tmp = test_temp_dir();
        write_root_pom_with_version(tmp.path(), "4.13.13-SNAPSHOT");
        let lib_dir = tmp.path().join("lib");
        let jar_name = "browser4-rest-4.13.13-SNAPSHOT.jar";
        write_bundle_lib_jar(&lib_dir, jar_name);

        let src = tmp
            .path()
            .join("browser4-plugins")
            .join("browser4-swarm")
            .join("src")
            .join("main");
        create_dir_all(&src).unwrap();
        let source_file = src.join("Fresh.kt");
        write(&source_file, "package fresh\n").unwrap();
        set_newer_than_bundle_jar(&source_file, &lib_dir, jar_name);

        assert_eq!(detect_local_bundle_staleness(tmp.path(), &lib_dir), None);
    }

    #[test]
    fn a_build_stamp_records_the_commit_and_rejects_a_different_one() {
        let tmp = test_temp_dir();
        let lib_dir = tmp.path().join("lib");
        create_dir_all(&lib_dir).unwrap();

        // No stamp yet → nothing to compare.
        assert_eq!(read_bundle_build_stamp_commit(&lib_dir), None);
        assert!(!bundle_commit_mismatch(None, Some("a1b2c3")));

        // The stamp records `commit=`; `unknown` (no git available) never makes a bundle stale.
        write(&bundle_build_stamp_path(&lib_dir), "rebuilt from the checked-out sources\ncommit=deadbeef\ndirty=false\n").unwrap();
        assert_eq!(
            read_bundle_build_stamp_commit(&lib_dir),
            Some("deadbeef".to_string())
        );
        assert!(bundle_commit_mismatch(Some("deadbeef"), Some("cafebabe")), "a different commit is stale");
        assert!(!bundle_commit_mismatch(Some("deadbeef"), Some("deadbeef")));

        write(&bundle_build_stamp_path(&lib_dir), "rebuilt from the checked-out sources\ncommit=unknown\n").unwrap();
        assert_eq!(read_bundle_build_stamp_commit(&lib_dir), None);
        assert!(!bundle_commit_mismatch(None, Some("cafebabe")));
    }

    #[test]
    fn a_build_stamp_clears_newer_source_timestamps() {
        let tmp = test_temp_dir();
        write_root_pom_with_version(tmp.path(), "4.13.13-SNAPSHOT");
        let lib_dir = tmp.path().join("lib");
        write_bundle_lib_jar(&lib_dir, "browser4-rest-4.13.13-SNAPSHOT.jar");

        let src = tmp.path().join("browser4-rest").join("src").join("main");
        create_dir_all(&src).unwrap();
        let source_file = src.join("Fresh.kt");
        write(&source_file, "package fresh\n").unwrap();
        set_newer_than_bundle_jar(&source_file, &lib_dir, "browser4-rest-4.13.13-SNAPSHOT.jar");

        assert_eq!(
            detect_local_bundle_staleness(tmp.path(), &lib_dir),
            Some(LocalBundleStaleness::SourcesNewerThanBundle)
        );

        // A rebuild whose recompiled content is byte-identical leaves the jar
        // timestamp untouched (reproducible builds pin the archive entries), so
        // without the stamp this reading would never clear and dev mode would
        // rebuild — or refuse — forever.
        let jar_mtime = lib_dir
            .join("browser4-rest-4.13.13-SNAPSHOT.jar")
            .metadata()
            .unwrap()
            .modified()
            .unwrap();
        write_bundle_build_stamp(tmp.path(), &lib_dir);
        fs::File::options()
            .write(true)
            .open(bundle_build_stamp_path(&lib_dir))
            .unwrap()
            .set_modified(jar_mtime + std::time::Duration::from_secs(120))
            .unwrap();

        assert_eq!(detect_local_bundle_staleness(tmp.path(), &lib_dir), None);
    }

    /// Set a file's mtime relative to the bundle jar so staleness is decided by
    /// the ordering, never by a sleep (the filesystem rounds to the clock tick).
    fn set_newer_than_bundle_jar(path: &Path, lib_dir: &Path, jar_name: &str) {
        let jar_mtime = lib_dir
            .join(jar_name)
            .metadata()
            .unwrap()
            .modified()
            .unwrap();
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(jar_mtime + std::time::Duration::from_secs(60))
            .unwrap();
    }

    #[test]
    fn detect_staleness_ignores_test_sources() {
        let tmp = test_temp_dir();
        write_root_pom_with_version(tmp.path(), "4.13.13-SNAPSHOT");
        let lib_dir = tmp.path().join("lib");
        write_bundle_lib_jar(&lib_dir, "browser4-rest-4.13.13-SNAPSHOT.jar");

        // Test sources are not compiled into the runtime bundle.  Counting them
        // would refuse dev-mode startup — and demand a full Maven + jlink rebuild
        // — for a test edit that cannot change the served backend.
        let test_src = tmp.path().join("browser4-rest").join("src").join("test");
        create_dir_all(&test_src).unwrap();
        let test_file = test_src.join("FreshTest.kt");
        write(&test_file, "package fresh\n").unwrap();
        set_newer_than_bundle_jar(&test_file, &lib_dir, "browser4-rest-4.13.13-SNAPSHOT.jar");

        assert_eq!(detect_local_bundle_staleness(tmp.path(), &lib_dir), None);
    }

    #[test]
    fn detect_staleness_flags_a_changed_bundle_pom() {
        let tmp = test_temp_dir();
        write_root_pom_with_version(tmp.path(), "4.13.13-SNAPSHOT");
        let lib_dir = tmp.path().join("lib");
        write_bundle_lib_jar(&lib_dir, "browser4-rest-4.13.13-SNAPSHOT.jar");

        // A dependency or plugin change alters the assembled bundle without
        // touching a .kt file, so the bundle POM is a build input too.
        let module_dir = tmp
            .path()
            .join("browser4-apps")
            .join("browser4-bundle");
        create_dir_all(&module_dir).unwrap();
        let pom = module_dir.join("pom.xml");
        write(&pom, "<project/>\n").unwrap();
        set_newer_than_bundle_jar(&pom, &lib_dir, "browser4-rest-4.13.13-SNAPSHOT.jar");

        assert_eq!(
            detect_local_bundle_staleness(tmp.path(), &lib_dir),
            Some(LocalBundleStaleness::SourcesNewerThanBundle)
        );
    }

    // -------------------------------------------------------------------
    // Stale-bundle policy: dev mode runs the checked-out code by default,
    // and serving an outdated bundle requires an explicit opt-out.  The
    // decision is pure, so these tests need neither Maven nor a bundle.
    // -------------------------------------------------------------------

    fn version_mismatch_staleness() -> LocalBundleStaleness {
        LocalBundleStaleness::VersionMismatch {
            checked_out: "4.13.14-SNAPSHOT".to_string(),
            bundled: "4.13.13-SNAPSHOT".to_string(),
        }
    }

    #[test]
    fn fresh_bundle_is_served_without_opt_out() {
        assert_eq!(
            decide_local_bundle_action(None, false),
            LocalBundleAction::ServeExisting { staleness: None }
        );
    }

    #[test]
    fn version_skew_is_refused_by_default() {
        // The bundle names a different project version, so it is unambiguously
        // not the checked-out code — that used to serve 4.13.13 while the tree
        // was 4.13.14.
        assert_eq!(
            decide_local_bundle_action(Some(version_mismatch_staleness()), false),
            LocalBundleAction::RefuseStale(version_mismatch_staleness())
        );
    }

    #[test]
    fn newer_sources_trigger_a_rebuild_instead_of_a_refusal() {
        // The mtime signal cannot tell a real source change from a tree whose
        // files were merely touched, so the default is to rebuild: correct in
        // the first case, a no-op repackage in the second.  Refusing here would
        // block dev-mode startup on a false positive.
        assert_eq!(
            decide_local_bundle_action(Some(LocalBundleStaleness::SourcesNewerThanBundle), false),
            LocalBundleAction::RebuildAndServe {
                staleness: LocalBundleStaleness::SourcesNewerThanBundle
            }
        );
    }

    #[test]
    fn stale_bundle_is_served_when_the_opt_out_is_set() {
        // The opt-out changes the action, not the detection: the staleness is
        // still reported so the caller can warn loudly.
        assert_eq!(
            decide_local_bundle_action(Some(version_mismatch_staleness()), true),
            LocalBundleAction::ServeExisting {
                staleness: Some(version_mismatch_staleness())
            }
        );
        assert_eq!(
            decide_local_bundle_action(Some(LocalBundleStaleness::SourcesNewerThanBundle), true),
            LocalBundleAction::ServeExisting {
                staleness: Some(LocalBundleStaleness::SourcesNewerThanBundle)
            }
        );
    }

    #[test]
    fn env_flag_is_on_accepts_only_documented_spellings() {
        for value in ["1", "true", "TRUE", "yes", "YES", "on", "ON"] {
            assert!(env_flag_is_on(Some(value)), "{value} should be on");
        }
        // Unset and typos must not silently change the bundle policy.
        for value in [None, Some(""), Some("0"), Some("True"), Some("no"), Some("off")] {
            assert!(!env_flag_is_on(value), "{value:?} should be off");
        }
    }

    /// `BROWSER4_CLI_FORCE_REBUILD_BUNDLE=1` is a no-op while a server is
    /// already running; the already-running branch must say so instead of
    /// letting the user believe a rebuild happened.
    #[test]
    fn force_rebuild_flag_announces_the_no_op_on_a_running_server() {
        let _lock = lock_env_mutex();

        let previous = env::var(FORCE_REBUILD_BUNDLE_ENV).ok();
        unsafe { env::remove_var(FORCE_REBUILD_BUNDLE_ENV) };
        assert_eq!(
            force_rebuild_ignored_message(8283),
            None,
            "an unset flag must not print a notice"
        );

        unsafe { env::set_var(FORCE_REBUILD_BUNDLE_ENV, "1") };
        let message = force_rebuild_ignored_message(8283).expect("the flag must be reported");
        assert!(
            message.contains("ignoring") && message.contains(FORCE_REBUILD_BUNDLE_ENV),
            "notice must name the ignored flag: {message}"
        );
        assert!(
            message.contains("8283"),
            "notice must name the port holding the running server: {message}"
        );
        assert!(
            message.contains(" stop"),
            "notice must name the way to make the flag take effect: {message}"
        );
        assert!(
            message.contains("may be older than the sources"),
            "notice must say the run uses the already-running server: {message}"
        );

        match previous {
            Some(value) => unsafe { env::set_var(FORCE_REBUILD_BUNDLE_ENV, value) },
            None => unsafe { env::remove_var(FORCE_REBUILD_BUNDLE_ENV) },
        }
    }

    #[test]
    fn refusal_message_names_reason_provenance_rebuild_and_opt_out() {
        let tmp = test_temp_dir();
        write_root_pom_with_version(tmp.path(), "4.13.14-SNAPSHOT");
        let paths = LocalBundlePaths {
            module_dir: tmp.path().join("browser4-apps").join("browser4-bundle"),
            runtime_bundle_dir: tmp.path().join("runtime-bundle"),
            work_dir: tmp.path().join("work"),
        };
        let staleness = version_mismatch_staleness();
        let provenance = LocalBundleProvenance {
            work_dir: paths.work_dir.clone(),
            lib_dir: paths.lib_dir(),
            bundled_version: Some("4.13.13-SNAPSHOT".to_string()),
            checked_out_version: Some("4.13.14-SNAPSHOT".to_string()),
            built_at: Some("2026-08-25 09:12:03 +08:00".to_string()),
            staleness: Some(staleness_kind(&staleness)),
            allow_stale: false,
        };

        let message = stale_bundle_refusal_message(tmp.path(), &provenance, &staleness);
        // The reason, the bundled and checked-out versions, and the build time.
        assert!(message.contains("4.13.13-SNAPSHOT"), "{message}");
        assert!(message.contains("4.13.14-SNAPSHOT"), "{message}");
        assert!(message.contains("2026-08-25 09:12:03 +08:00"), "{message}");
        // A copy-pasteable rebuild command for this platform.
        assert!(
            message.contains("build-runtime-bundle.ps1"),
            "{message}"
        );
        // Exactly one documented escape hatch, and both levers named.
        assert!(message.contains(ALLOW_STALE_BUNDLE_ENV), "{message}");
        assert!(message.contains(FORCE_REBUILD_BUNDLE_ENV), "{message}");
        // The user must not be left guessing whether the server started.
        assert!(message.contains("Nothing was started"), "{message}");
    }

    #[test]
    fn staleness_kind_labels_are_stable() {
        // `status` / `doctor` JSON exposes these labels; tests and users key on
        // them, so their spelling is part of the contract.
        assert_eq!(
            staleness_kind(&version_mismatch_staleness()),
            "version_mismatch"
        );
        assert_eq!(
            staleness_kind(&LocalBundleStaleness::SourcesNewerThanBundle),
            "sources_newer_than_bundle"
        );
    }

    /// Provenance with only the staleness inputs under test varied.
    fn provenance_with_staleness(
        staleness: Option<&'static str>,
        allow_stale: bool,
    ) -> LocalBundleProvenance {
        let tmp = test_temp_dir();
        LocalBundleProvenance {
            work_dir: tmp.path().join("work"),
            lib_dir: tmp.path().join("work").join("lib"),
            bundled_version: Some("4.13.13-SNAPSHOT".to_string()),
            checked_out_version: Some("4.13.14-SNAPSHOT".to_string()),
            built_at: Some("2026-08-25 09:12:03 +08:00".to_string()),
            staleness,
            allow_stale,
        }
    }

    #[test]
    fn report_rows_name_the_action_dev_mode_actually_takes() {
        // Only a version mismatch refuses to start; newer sources are rebuilt
        // and served.  Rendering the refusal wording for both kinds pointed
        // users at a manual rebuild that was never needed (issue 2 of
        // 20261016-180650-bulk-scale-routing).
        fn matches_row(staleness: Option<&'static str>, allow_stale: bool) -> String {
            provenance_with_staleness(staleness, allow_stale)
                .report_rows()
                .into_iter()
                .find(|(label, _)| *label == "Matches checkout")
                .map(|(_, value)| value)
                .expect("the status report has a 'Matches checkout' row")
        }

        assert_eq!(matches_row(None, false), "yes");

        let newer_sources = matches_row(Some(SOURCES_NEWER_THAN_BUNDLE_KIND), false);
        assert!(
            newer_sources.starts_with("no (sources_newer_than_bundle)"),
            "{newer_sources}"
        );
        assert!(
            newer_sources.contains("rebuilds and starts it automatically"),
            "{newer_sources}"
        );
        assert!(!newer_sources.contains("refuses"), "{newer_sources}");

        let version_mismatch = matches_row(Some(VERSION_MISMATCH_KIND), false);
        assert!(
            version_mismatch.ends_with("dev mode refuses to start"),
            "{version_mismatch}"
        );

        let allowed = matches_row(Some(SOURCES_NEWER_THAN_BUNDLE_KIND), true);
        assert!(allowed.contains(ALLOW_STALE_BUNDLE_ENV), "{allowed}");
        assert!(!allowed.contains("rebuilds and starts"), "{allowed}");
    }

    #[test]
    fn provenance_rows_and_json_carry_the_versions_and_build_time() {
        let tmp = test_temp_dir();
        let provenance = LocalBundleProvenance {
            work_dir: tmp.path().join("work"),
            lib_dir: tmp.path().join("work").join("lib"),
            bundled_version: Some("4.13.13-SNAPSHOT".to_string()),
            checked_out_version: Some("4.13.14-SNAPSHOT".to_string()),
            built_at: Some("2026-08-25 09:12:03 +08:00".to_string()),
            staleness: Some("version_mismatch"),
            allow_stale: true,
        };

        let rows = provenance.report_rows();
        let rendered = rows
            .iter()
            .map(|(label, value)| format!("{label}: {value}"))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(rendered.contains("4.13.13-SNAPSHOT"), "{rendered}");
        assert!(rendered.contains("4.13.14-SNAPSHOT"), "{rendered}");
        assert!(
            rendered.contains("2026-08-25 09:12:03 +08:00"),
            "{rendered}"
        );
        // With the opt-out in effect the rows must say so, not report "yes".
        assert!(rendered.contains(ALLOW_STALE_BUNDLE_ENV), "{rendered}");

        let json = provenance.to_json();
        assert_eq!(json["bundled_version"], "4.13.13-SNAPSHOT");
        assert_eq!(json["checked_out_version"], "4.13.14-SNAPSHOT");
        assert_eq!(json["built_at"], "2026-08-25 09:12:03 +08:00");
        assert_eq!(json["staleness"], "version_mismatch");
        assert_eq!(json["allow_stale"], true);
    }

    #[test]
    fn existing_runtime_bundle_rejects_broken_jvm_cfg_runtime() {
        let tmp = test_temp_dir();
        let work_dir = tmp.path().join("bundle");
        let lib_dir = work_dir.join("lib");
        let bin_dir = work_dir.join("runtime").join("bin");
        create_dir_all(&lib_dir).unwrap();
        create_dir_all(&bin_dir).unwrap();
        write_bundle_lib_jar(&lib_dir, "browser4-rest-4.13.13-SNAPSHOT.jar");
        let java_path = bin_dir.join(browser4_java_executable_name());
        write(&java_path, "java").unwrap();

        // Missing lib/jvm.cfg → broken (partially deleted) runtime → None,
        // so the caller rebuilds instead of serving a bundle whose java.exe
        // reports "could not open jvm.cfg".
        assert_eq!(
            existing_runtime_bundle(&lib_dir, &java_path, &work_dir),
            None
        );

        // Adding jvm.cfg makes the bundle valid again.
        create_dir_all(work_dir.join("runtime").join("lib")).unwrap();
        write(work_dir.join("runtime").join("lib").join("jvm.cfg"), "-server").unwrap();
        assert!(existing_runtime_bundle(&lib_dir, &java_path, &work_dir).is_some());
    }

    #[test]
    fn output_tail_keeps_the_last_lines_and_trims_blank_edges() {
        assert_eq!(output_tail(b"one\ntwo\nthree\n", 2), "two\nthree");
        assert_eq!(output_tail(b"one\ntwo\nthree\n", 10), "one\ntwo\nthree");
        assert_eq!(output_tail(b"one\ntwo\nthree\n", 0), "");
        assert_eq!(output_tail(b"\n\n", 5), "");
    }

    #[test]
    fn maven_failure_message_names_the_step_and_includes_the_output_tail() {
        // Actually spawn a failing process: ExitStatus has no public
        // constructor, and the point is to prove both streams are reported.
        let output = if cfg!(windows) {
            Command::new("cmd")
                .args(["/C", "echo stdout & echo stderr 1>&2 & exit /b 3"])
                .output()
                .unwrap()
        } else {
            Command::new("sh")
                .args(["-c", "echo stdout; echo stderr 1>&2; exit 3"])
                .output()
                .unwrap()
        };
        let message = maven_failure_message("clean", &output);
        assert!(
            message.contains("Maven clean for browser4-bundle exited with 3"),
            "{message}"
        );
        assert!(message.contains("stdout"), "{message}");
        assert!(message.contains("stderr"), "{message}");
    }

    /// The runtime bundle is downloaded over the network and unpacked, so every
    /// entry name in it is attacker-influenced. `zip` 9 rewrote its path handling
    /// (the 2.x line is affected by the zip-cloaking parser differential and the
    /// unbounded symlink-target exhaustion), and `extract_zip_archive` had no
    /// coverage at all — a regression here writes outside the destination
    /// without ever failing.
    #[test]
    fn test_extract_zip_archive_skips_entries_that_escape_the_destination() {
        let tmp = TempDir::new().unwrap();
        let archive_path = tmp.path().join("bundle.zip");
        let destination = tmp.path().join("out");

        {
            let file = fs::File::create(&archive_path).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);

            writer.add_directory("bundle", options).unwrap();
            writer.start_file("bundle/readme.txt", options).unwrap();
            writer.write_all(b"payload").unwrap();
            writer.start_file("../escape.txt", options).unwrap();
            writer.write_all(b"escaped").unwrap();
            writer.finish().unwrap();
        }

        extract_zip_archive(&archive_path, &destination).unwrap();

        let extracted = destination.join("bundle").join("readme.txt");
        assert_eq!(fs::read(&extracted).unwrap(), b"payload");

        // The traversal entry must not be written — neither into the destination
        // nor into its parent, which is where `../escape.txt` resolves to.
        assert!(
            !tmp.path().join("escape.txt").exists(),
            "a traversal entry escaped the destination directory"
        );
        assert!(!destination.join("escape.txt").exists());
    }

    /// A truncated or corrupt bundle must fail loudly. The CLI deletes and
    /// re-downloads the bundle on an extraction error, so a silent partial
    /// unpack would leave a half-installed runtime behind.
    #[test]
    fn test_extract_zip_archive_reports_a_corrupt_archive() {
        let tmp = TempDir::new().unwrap();
        let archive_path = tmp.path().join("bundle.zip");
        write(&archive_path, b"this is not a zip archive").unwrap();
        let destination = tmp.path().join("out");

        let error = extract_zip_archive(&archive_path, &destination).unwrap_err();
        assert!(!error.is_empty(), "an extraction failure must explain itself");
    }

}
