#![allow(dead_code)]

//! End-to-end tests for the `browser4-cli` Rust binary.
//!
//! The scenarios run sequentially in a custom `harness = false` test target so
//! they can reuse the proven ordering without libtest starting multiple
//! Browser4 backends concurrently. A dedicated coverage check cross-references
//! the `e2e_coverage` field on each `CommandDef` against the tested-commands
//! list, and the custom runner prints per-test timings to make slow cases easy
//! to spot.
//!
//! # Running
//!
//! ```bash
//! cargo test --test e2e -- --nocapture
//! cargo test --test e2e -- --nocapture --enable-all
//! cargo test --test e2e -- --nocapture --batch-only
//! cargo test --test e2e -- --nocapture --level=SMOKE
//! cargo test --test e2e -- --nocapture --level=EXTENDED --enable-all
//! cargo test --test e2e -- --nocapture --scenario=*open*
//! cargo test --test e2e -- --nocapture --scenario=test_e2e_batch_*
//! cargo test --test e2e -- --nocapture --scenario=test_e2e_swarm_*
//! cargo test --test e2e -- --nocapture --scenario=test_e2e_agent_*
//! cargo test --test e2e -- --nocapture --scenario=test_e2e_agent_task_commands
//! cargo test --test e2e -- --nocapture --scenario-from=test_e2e_mouse_and_dialog
//! cargo test --test e2e -- --nocapture --scenario-limit=5
//! cargo test --test e2e -- --nocapture --scenario-from=test_e2e_navigation_and_storage --scenario-limit=5
//! cargo test --test e2e -- --nocapture --failed
//! cargo test --test e2e -- --nocapture --scenario=test_e2e_eval_command --fail-fast
//! cargo test --test e2e -- --nocapture --force-remote-bundle
//! ```
//!
//! The `--failed` selector reruns scenario names stored by the previous run in
//! `%TEMP%/browser4/browser4-cli/e2e/last-failed-scenarios.json`.
//! By default, the full e2e run skips scenarios marked `exclude_by_default`
//! (batch-command and install/upgrade scenarios); pass `--enable-all` to
//! include them, or `--batch-only` to run only excluded-by-default scenarios.
//!
//! Up to `MAX_ALLOWED_FAILED_SCENARIOS` (5) failing scenarios are tolerated so a
//! single known-flaky scenario does not fail the whole suite.  Tolerated
//! failures are printed with the pass rate and, under GitHub Actions, surfaced
//! as `::warning::` annotations.  Pass `--max-failures=0` to make every failing
//! scenario fail the run — CI gates that must not hide damage use that.
//!
//! The Browser4 service is resolved in this order:
//! 1. `BROWSER4_E2E_SERVICE_URL` environment variable – connect to an already-running
//!    service (Docker-friendly; no JAR is needed).
//! 2. `BROWSER4_E2E_SERVER_URL` environment variable – alias for the above.
//! 3. Otherwise, each local run lets `browser4-cli` auto-start the backend.
//!    The browser4-bundle runtime bundle is used for local backend startup.
//!
//! When running against an external Docker service, also set:
//! - `BROWSER4_E2E_FIXTURE_HOST` – hostname/IP the Browser4 container uses to
//!   reach the fixture HTTP server on the host (e.g. `host.docker.internal` or
//!   the Docker bridge gateway IP such as `172.17.0.1`). Defaults to `127.0.0.1`.

use base64::Engine as _;
use browser4_cli::commands::{all_commands, E2eCoverage};
use browser4_cli::managed_processes::stop_owned_browser4_servers_forcibly;
use chrono::Local;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::thread::{sleep, JoinHandle};
use std::time::{Duration, Instant};

pub mod constants;
pub mod scenarios;
pub use constants::*;

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Environment helpers
// ---------------------------------------------------------------------------

fn cli_binary() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_BIN_EXE_browser4-cli"));
    if path.exists() {
        return path;
    }
    // The target directory may have been copied from another checkout
    // (e.g. when reusing a build cache across worktrees or directory
    // renames).  Fall back to a path derived from the running test
    // binary's location.
    let exe = std::env::current_exe().expect("failed to determine current executable path");
    // Test binary is at:  target/{profile}/deps/e2e-<hash>
    // Main binary is at:   target/{profile}/browser4-cli
    let target_dir = exe
        .parent() // deps/
        .and_then(|p| p.parent()) // debug/ or release/
        .expect("failed to find target directory from test binary path");
    target_dir.join("browser4-cli")
}

/// Returns the external Browser4 service URL if one has been provided via
/// `BROWSER4_E2E_SERVICE_URL` (or its alias `BROWSER4_E2E_SERVER_URL`).
/// When this is `Some`, the test suite connects to the running service instead
/// of spawning its own JAR process.
fn external_service_url() -> Option<String> {
    std::env::var("BROWSER4_E2E_SERVICE_URL")
        .or_else(|_| std::env::var("BROWSER4_E2E_SERVER_URL"))
        .ok()
        .filter(|s| !s.is_empty())
}

/// Host name or IP that the Browser4 service (possibly inside Docker) should
/// use to reach the fixture HTTP server running on the test host.
/// Defaults to `127.0.0.1` (loopback, suitable for local runs).
fn fixture_host() -> String {
    std::env::var("BROWSER4_E2E_FIXTURE_HOST").unwrap_or_else(|_| "127.0.0.1".to_string())
}

/// Whether the Browser4 service shares a host with this test process, i.e.
/// whether a listener bound here on `127.0.0.1` is reachable from it.
///
/// The harness only overrides [fixture_host] when the service runs elsewhere
/// (a remote service would otherwise be handed `127.0.0.1` fixture URLs that
/// point at itself), so that value doubles as "which host is the service on".
fn service_shares_this_host(fixture_host: &str) -> bool {
    matches!(
        fixture_host.trim().to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "::1" | "[::1]"
    )
}

fn use_maven_startup_for_local_server() -> bool {
    std::env::var(USE_MAVEN_STARTUP_ENV)
        .ok()
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

fn force_remote_bundle_for_local_server() -> bool {
    std::env::var(FORCE_REMOTE_BUNDLE_ENV)
        .ok()
        .map(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes" | "on"
            )
        })
        .unwrap_or(false)
}

// ---------------------------------------------------------------------------
// HTML fixtures
// ---------------------------------------------------------------------------

fn load_html_fixture(file_name: &str) -> String {
    let path = fixture_path(env!("CARGO_MANIFEST_DIR"), file_name);
    if path.exists() {
        return fs::read_to_string(&path).unwrap_or_else(|error| {
            panic!(
                "failed to load HTML fixture {file_name} from {}: {error}",
                path.display()
            )
        });
    }
    // The manifest directory baked in at compile time may point to a
    // different checkout when the target directory was copied as a build
    // cache.  Fall back to the current working directory.
    let cwd = std::env::current_dir().expect("failed to get current directory");
    let fallback = fixture_path(&cwd.to_string_lossy(), file_name);
    fs::read_to_string(&fallback).unwrap_or_else(|error| {
        panic!(
            "failed to load HTML fixture {file_name} from {} (also tried {}): {error}",
            fallback.display(),
            path.display()
        )
    })
}

fn fixture_path(base: &str, file_name: &str) -> PathBuf {
    PathBuf::from(base)
        .join("..")
        .join("..")
        .join("browser4-tests")
        .join("pulsar-tests-common")
        .join("src")
        .join("main")
        .join("resources")
        .join("static")
        .join("b4")
        .join(file_name)
}

// ---------------------------------------------------------------------------
// Free-port helper
// ---------------------------------------------------------------------------

fn find_free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind on port 0 failed");
    listener.local_addr().unwrap().port()
}

// ---------------------------------------------------------------------------
// Minimal HTTP fixture server
// ---------------------------------------------------------------------------

struct FixtureServer {
    port: u16,
    /// Host advertised in fixture URLs that are *sent to* the Browser4 service.
    /// When the service runs inside Docker this must be the host's reachable
    /// address (e.g. `host.docker.internal` or the Docker bridge gateway IP).
    fixture_host: String,
    shutdown: Arc<AtomicBool>,
}

struct FixturePages {
    interactive_html: String,
    other_html: String,
    emulation_html: String,
    form_html: String,
    mouse_html: String,
    keyboard_html: String,
    drag_html: String,
    network_html: String,
    download_html: String,
    frame_switch_html: String,
    frame_pay_html: String,
    frame_other_html: String,
    frame_nested_html: String,
    frame_inner_html: String,
    console_probe_html: String,
    experience_html: String,
    formats_html: String,
    auth_in_html: String,
    auth_out_html: String,
    auth_probe_html: String,
    auth_api_json: String,
    /// Port the cross-origin listener ([`CrossOriginFixtureServer`]) actually
    /// bound on `127.0.0.2`, published by the scenario that starts it.  The
    /// cross-origin page's iframe `src` must carry this port, and it cannot be
    /// derived from the fixture listener: with an external Docker service the
    /// fixture binds `0.0.0.0:<port>`, which already owns `127.0.0.2:<port>`.
    cross_origin_port: Arc<Mutex<Option<u16>>>,
    /// How many times the attachment ([`DOWNLOAD_FILE_PATH`]) has been fetched.
    /// The browser fetches it over HTTP when a download is triggered, so this
    /// counter is evidence a download started — including when the browser runs
    /// on another host (Docker), where the written file is unobservable.
    download_requests: Arc<AtomicUsize>,
}

impl FixtureServer {
    /// Start the fixture HTTP server.
    ///
    /// * `bind_addr` – network interface to listen on (`"127.0.0.1"` for
    ///   local-only, `"0.0.0.0"` when an external Docker service must reach it).
    /// * `fixture_host` – hostname/IP used in URLs handed to the Browser4
    ///   service (see [`fixture_host`]).
    /// * `cross_origin_port` – slot shared with the scenario that starts the
    ///   cross-origin listener (see [`FixturePages::cross_origin_port`]).
    /// * `download_requests` – counter shared with the download scenario (see
    ///   [`FixturePages::download_requests`]).
    fn start(
        bind_addr: &str,
        fixture_host: &str,
        cross_origin_port: Arc<Mutex<Option<u16>>>,
        download_requests: Arc<AtomicUsize>,
    ) -> Self {
        let listener = TcpListener::bind(format!("{}:0", bind_addr))
            .unwrap_or_else(|e| panic!("fixture server bind failed on {bind_addr}:0 – {e}"));
        let port = listener.local_addr().unwrap().port();
        let shutdown = Arc::new(AtomicBool::new(false));
        let flag = shutdown.clone();
        let pages = Arc::new(FixturePages {
            interactive_html: load_html_fixture(INTERACTIVE_FIXTURE_FILE),
            other_html: load_html_fixture(OTHER_FIXTURE_FILE),
            emulation_html: load_html_fixture(EMULATION_FIXTURE_FILE),
            form_html: load_html_fixture(FORM_FIXTURE_FILE),
            mouse_html: load_html_fixture(MOUSE_FIXTURE_FILE),
            keyboard_html: load_html_fixture(KEYBOARD_FIXTURE_FILE),
            drag_html: load_html_fixture(DRAG_FIXTURE_FILE),
            network_html: load_html_fixture(NETWORK_FIXTURE_FILE),
            download_html: load_html_fixture(DOWNLOAD_FIXTURE_FILE),
            frame_switch_html: load_html_fixture(FRAME_FIXTURE_FILE),
            frame_pay_html: load_html_fixture(FRAME_PAY_FIXTURE_FILE),
            frame_other_html: load_html_fixture(FRAME_OTHER_FIXTURE_FILE),
            frame_nested_html: load_html_fixture(FRAME_NESTED_FIXTURE_FILE),
            frame_inner_html: load_html_fixture(FRAME_INNER_FIXTURE_FILE),
            console_probe_html: load_html_fixture(CONSOLE_PROBE_FIXTURE_FILE),
            experience_html: load_html_fixture(EXPERIENCE_FIXTURE_FILE),
            formats_html: load_html_fixture(FORMATS_FIXTURE_FILE),
            auth_in_html: load_html_fixture("site-auth-in.html"),
            auth_out_html: load_html_fixture("site-auth-out.html"),
            auth_probe_html: load_html_fixture("site-auth-probe.html"),
            auth_api_json: load_html_fixture("site-auth-api-me.json"),
            cross_origin_port,
            download_requests,
        });

        thread::spawn(move || {
            listener
                .set_nonblocking(true)
                .expect("fixture server set_nonblocking failed");
            loop {
                if flag.load(Ordering::Relaxed) {
                    break;
                }
                match listener.accept() {
                    Ok((stream, _)) => {
                        let request_pages = pages.clone();
                        thread::spawn(move || serve_fixture_request(stream, request_pages));
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(e) => {
                        eprintln!("[fixture server] accept error (listener continues): {e}");
                        thread::sleep(Duration::from_millis(5));
                    }
                }
            }
        });

        Self {
            port,
            fixture_host: fixture_host.to_string(),
            shutdown,
        }
    }

    fn base_url(&self) -> String {
        format!("http://{}:{}", self.fixture_host, self.port)
    }
}

impl Drop for FixtureServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
    }
}

fn serve_fixture_request(mut stream: std::net::TcpStream, pages: Arc<FixturePages>) {
    let mut buf = vec![0u8; 8192];
    let n = match stream.read(&mut buf) {
        Ok(n) => n,
        Err(_) => return,
    };

    let request = std::str::from_utf8(&buf[..n]).unwrap_or("");
    let path = request
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .unwrap_or("/");

    // Slow endpoints used by the swarm concurrency scenario (issue #577):
    // they hold a browser slot for several seconds so a small privacy context
    // pool is deterministically exhausted by concurrent tasks.
    if path.starts_with("/slow/") {
        std::thread::sleep(Duration::from_secs(6));
        let slow_body = pages.interactive_html.clone();
        let slow_response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            slow_body.len(),
            slow_body
        );
        let _ = stream.write_all(slow_response.as_bytes());
        return;
    }

    let (status, content_type, body) = if path == INTERACTIVE_PATH || path == "/" {
        (
            "200 OK",
            "text/html; charset=utf-8",
            pages.interactive_html.clone(),
        )
    } else if path == OTHER_PATH {
        (
            "200 OK",
            "text/html; charset=utf-8",
            pages.other_html.clone(),
        )
    } else if path == FORM_PATH {
        (
            "200 OK",
            "text/html; charset=utf-8",
            pages.form_html.clone(),
        )
    } else if path == MOUSE_PATH {
        (
            "200 OK",
            "text/html; charset=utf-8",
            pages.mouse_html.clone(),
        )
    } else if path == KEYBOARD_PATH {
        (
            "200 OK",
            "text/html; charset=utf-8",
            pages.keyboard_html.clone(),
        )
    } else if path == DRAG_PATH {
        (
            "200 OK",
            "text/html; charset=utf-8",
            pages.drag_html.clone(),
        )
    } else if path == NETWORK_PATH {
        (
            "200 OK",
            "text/html; charset=utf-8",
            pages.network_html.clone(),
        )
    } else if path == DOWNLOAD_PATH {
        (
            "200 OK",
            "text/html; charset=utf-8",
            pages.download_html.clone(),
        )
    } else if path == FORMATS_PATH {
        (
            "200 OK",
            "text/html; charset=utf-8",
            pages.formats_html.clone(),
        )
    } else if path == FRAME_PATH {
        (
            "200 OK",
            "text/html; charset=utf-8",
            pages.frame_switch_html.clone(),
        )
    } else if path == FRAME_PAY_PATH {
        (
            "200 OK",
            "text/html; charset=utf-8",
            pages.frame_pay_html.clone(),
        )
    } else if path == FRAME_OTHER_PATH {
        (
            "200 OK",
            "text/html; charset=utf-8",
            pages.frame_other_html.clone(),
        )
    } else if path == FRAME_NESTED_PATH {
        (
            "200 OK",
            "text/html; charset=utf-8",
            pages.frame_nested_html.clone(),
        )
    } else if path == FRAME_INNER_PATH {
        (
            "200 OK",
            "text/html; charset=utf-8",
            pages.frame_inner_html.clone(),
        )
    } else if path == FRAME_CROSS_PATH {
        // Cross-origin frame fixture: the page is opened on 127.0.0.1 but its
        // iframe points at 127.0.0.2 — a different origin (and a different
        // renderer process), so the driver can list and select the frame but
        // cannot operate inside it. The scenario starts a dedicated listener
        // on 127.0.0.2 and publishes its port here (see
        // CrossOriginFixtureServer); until then the iframe would point at a
        // dead port, which is why the slot is read rather than guessed.
        let port = pages
            .cross_origin_port
            .lock()
            .expect("cross-origin port mutex poisoned")
            .unwrap_or(0);
        let body = format!(
            r#"<!DOCTYPE html>
<html lang="en">
<head><meta charset="UTF-8"><title>Browser4 CLI Cross-Origin Frame Fixture</title></head>
<body>
  <h2>Cross-origin frame fixture (127.0.0.1 vs 127.0.0.2)</h2>
  <button id="cross-main-button" type="button"
    onclick="document.getElementById('cross-state').textContent = 'cross-main-clicked'">Main Button</button>
  <div id="cross-state">cross-initial</div>
  <iframe id="cross-frame" name="crossframe" src="http://127.0.0.2:{port}/frame-other.html"></iframe>
</body>
</html>"#
        );
        (
            "200 OK",
            "text/html; charset=utf-8",
            body,
        )
    } else if path == DOWNLOAD_FILE_PATH {
        // Attachment download: Chrome saves this to the download directory
        // configured via `download --dir` (Browser.setDownloadBehavior).
        // The fetch is recorded because it is the only download evidence that
        // survives when the browser runs on another host (see
        // `FixturePages::download_requests`).
        pages.download_requests.fetch_add(1, Ordering::Relaxed);
        let body = DOWNLOAD_FILE_CONTENT.as_bytes();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Disposition: attachment; filename=\"download-me.txt\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes());
        let _ = stream.write_all(body);
        return;
    } else if path == NETWORK_OK_ENDPOINT {
        (
            "200 OK",
            "application/json; charset=utf-8",
            r#"{"status":"ok","source":"fixture"}"#.to_string(),
        )
    } else if path == CONSOLE_PROBE_PATH {
        (
            "200 OK",
            "text/html; charset=utf-8",
            pages.console_probe_html.clone(),
        )
    } else if path == EMULATION_PATH {
        (
            "200 OK",
            "text/html; charset=utf-8",
            pages.emulation_html.clone(),
        )
    } else if path.split('?').next() == Some(EXPERIENCE_PATH) {
        // The experience-replay fixture derives its expected query from
        // `?nonce=<value>`, so this route matches on the path only — every other
        // route above is query-free and keeps its exact-match semantics.
        (
            "200 OK",
            "text/html; charset=utf-8",
            pages.experience_html.clone(),
        )
    } else if path == "/site-auth-in.html" {
        (
            "200 OK",
            "text/html; charset=utf-8",
            pages.auth_in_html.clone(),
        )
    } else if path == "/site-auth-out.html" {
        (
            "200 OK",
            "text/html; charset=utf-8",
            pages.auth_out_html.clone(),
        )
    } else if path == "/site-auth-probe.html" {
        (
            "200 OK",
            "text/html; charset=utf-8",
            pages.auth_probe_html.clone(),
        )
    } else if path == "/site-auth-api-me.json" {
        (
            "200 OK",
            "application/json; charset=utf-8",
            pages.auth_api_json.clone(),
        )
    } else {
        (
            "404 Not Found",
            "text/plain; charset=utf-8",
            "not found".to_string(),
        )
    };

    let response = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        status,
        content_type,
        body.len(),
        body
    );
    let _ = stream.write_all(response.as_bytes());
}

// ---------------------------------------------------------------------------
// Fake runtime bundle builder (for install / upgrade e2e tests)
// ---------------------------------------------------------------------------

/// Build a minimal fake runtime bundle archive that satisfies
/// `install_dir_contains_runtime` checks: a `lib/` dir with a jar file and
/// a `runtime/bin/` dir with a platform-appropriate java executable.
///
/// On Windows the archive is a ZIP file; on all other platforms it is a
/// tar.gz file — matching the real runtime bundle formats.
///
/// Returns the archive bytes and the bundle root directory name inside the
/// archive (e.g. `browser4-bundle-runtime-windows-x64`).
fn build_fake_runtime_bundle(tag: &str) -> (Vec<u8>, String) {
    let platform = if cfg!(windows) {
        "windows-x64"
    } else if cfg!(target_os = "macos") {
        if cfg!(target_arch = "aarch64") {
            "darwin-arm64"
        } else {
            "darwin-x64"
        }
    } else {
        "linux-x64"
    };
    let dir_name = format!("browser4-bundle-runtime-{platform}");
    let java_name = if cfg!(windows) { "java.exe" } else { "java" };

    if cfg!(windows) {
        build_fake_zip_bundle(tag, &dir_name, &java_name)
    } else {
        build_fake_tar_gz_bundle(tag, &dir_name, &java_name)
    }
}

fn build_fake_zip_bundle(tag: &str, dir_name: &str, java_name: &str) -> (Vec<u8>, String) {
    let mut buffer = Vec::new();
    {
        let mut zip_writer = zip::ZipWriter::new(std::io::Cursor::new(&mut buffer));
        let options = zip::write::SimpleFileOptions::default();

        // lib/sample.jar (a minimal non-empty file)
        zip_writer
            .start_file(format!("{dir_name}/lib/browser4-core.jar"), options)
            .unwrap();
        zip_writer.write_all(b"fake-jar-content").unwrap();

        // runtime/bin/java
        zip_writer
            .start_file(format!("{dir_name}/runtime/bin/{java_name}"), options)
            .unwrap();
        zip_writer.write_all(b"fake-java-binary").unwrap();

        // bin/ launcher script (needed for bundle validation)
        zip_writer
            .start_file(format!("{dir_name}/bin/launcher"), options)
            .unwrap();
        zip_writer.write_all(b"#!/bin/sh\necho fake").unwrap();

        // Write the tag into a VERSION file so we can verify correct extraction.
        zip_writer
            .start_file(format!("{dir_name}/VERSION"), options)
            .unwrap();
        zip_writer.write_all(tag.as_bytes()).unwrap();

        zip_writer.finish().unwrap();
    }
    (buffer, dir_name.to_string())
}

fn build_fake_tar_gz_bundle(tag: &str, dir_name: &str, java_name: &str) -> (Vec<u8>, String) {
    let mut buffer = Vec::new();
    {
        let gz_encoder = flate2::write::GzEncoder::new(&mut buffer, flate2::Compression::default());
        let mut tar_builder = tar::Builder::new(gz_encoder);

        fn add_tar_entry(builder: &mut tar::Builder<impl std::io::Write>, path: &str, data: &[u8]) {
            add_tar_entry_with_mode(builder, path, data, 0o644);
        }

        fn add_tar_entry_with_mode(
            builder: &mut tar::Builder<impl std::io::Write>,
            path: &str,
            data: &[u8],
            mode: u32,
        ) {
            let mut header = tar::Header::new_gnu();
            header.set_path(path).unwrap();
            header.set_size(data.len() as u64);
            header.set_mode(mode);
            header.set_cksum();
            builder.append_data(&mut header, path, data).unwrap();
        }

        add_tar_entry(
            &mut tar_builder,
            &format!("{dir_name}/lib/browser4-core.jar"),
            b"fake-jar-content",
        );
        // Java binary must have the execute bit set, otherwise
        // install_dir_contains_runtime rejects it on Unix and the
        // "already installed" fast-path never fires (test bug).
        add_tar_entry_with_mode(
            &mut tar_builder,
            &format!("{dir_name}/runtime/bin/{java_name}"),
            b"fake-java-binary",
            0o755,
        );
        add_tar_entry(
            &mut tar_builder,
            &format!("{dir_name}/bin/launcher"),
            b"#!/bin/sh\necho fake",
        );
        add_tar_entry(
            &mut tar_builder,
            &format!("{dir_name}/VERSION"),
            tag.as_bytes(),
        );

        let gz_encoder = tar_builder.into_inner().unwrap();
        gz_encoder.finish().unwrap();
    }
    (buffer, dir_name.to_string())
}

// ---------------------------------------------------------------------------
// Minimal HTTP server that serves fake runtime bundles for install/upgrade e2e
// ---------------------------------------------------------------------------

struct FixtureDownloadServer {
    port: u16,
    shutdown: Arc<AtomicBool>,
    /// Recorded request paths.
    requests: Arc<Mutex<Vec<String>>>,
    /// Release tag served by this fixture (reported in /latest-release.json).
    tag: String,
    /// Optional release-candidate tag reported in /latest-rc.json (simulating
    /// a mirror that publishes RC metadata next to the stable metadata).
    latest_rc: Option<String>,
    /// Artificial latency applied before serving each request (for speed-test
    /// scenarios that need one mirror to appear slower than another).
    latency: Duration,
    /// When set, the bundle download body is delayed by this much before it is
    /// written (after [`Self::latency`]). The manifest lookup is unaffected, so the
    /// resolve timeout stays safe while a prefetch agent downloading the fake bundle
    /// lives long enough for the e2e harness to observe its process tree (#638).
    download_throttle: Option<Duration>,
}

impl FixtureDownloadServer {
    fn start(bundle_bytes: Vec<u8>, tag: &str) -> Self {
        Self::start_with_latency(bundle_bytes, tag, Duration::ZERO)
    }

    /// Like [`Self::start`], but also serves a `/latest-rc.json` metadata
    /// endpoint reporting `rc_tag` (a newer release candidate).
    fn start_with_rc(bundle_bytes: Vec<u8>, tag: &str, rc_tag: &str) -> Self {
        Self::start_with_latency_and_rc(
            bundle_bytes,
            tag,
            Duration::ZERO,
            Some(rc_tag.to_string()),
            None,
        )
    }

    fn start_with_latency(bundle_bytes: Vec<u8>, tag: &str, latency: Duration) -> Self {
        Self::start_with_latency_and_rc(bundle_bytes, tag, latency, None, None)
    }

    /// Like [`Self::start_with_latency`], but additionally delays the bundle
    /// download body by `download_throttle` (after `latency`). The manifest
    /// lookup is unaffected, so the resolve timeout stays safe while a prefetch
    /// agent downloading the fake bundle lives long enough to be observed (#638).
    fn start_with_latency_and_throttle(
        bundle_bytes: Vec<u8>,
        tag: &str,
        latency: Duration,
        download_throttle: Duration,
    ) -> Self {
        Self::start_with_latency_and_rc(bundle_bytes, tag, latency, None, Some(download_throttle))
    }

    fn start_with_latency_and_rc(
        bundle_bytes: Vec<u8>,
        tag: &str,
        latency: Duration,
        latest_rc: Option<String>,
        download_throttle: Option<Duration>,
    ) -> Self {
        let listener =
            TcpListener::bind("127.0.0.1:0").expect("fixture download server bind failed");
        let port = listener.local_addr().unwrap().port();
        let shutdown = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let flag = shutdown.clone();
        let reqs = requests.clone();
        let bytes = Arc::new(bundle_bytes);
        let tag_owned = tag.to_string();
        let rc_owned = latest_rc.clone();

        let tag_for_thread = tag_owned.clone();
        thread::spawn(move || {
            listener
                .set_nonblocking(true)
                .expect("fixture download server set_nonblocking failed");
            loop {
                if flag.load(Ordering::Relaxed) {
                    break;
                }
                match listener.accept() {
                    Ok((stream, _)) => {
                        let b = bytes.clone();
                        let r = reqs.clone();
                        let t = tag_for_thread.clone();
                        let rc = rc_owned.clone();
                        thread::spawn(move || {
                            serve_download_request(stream, b, r, t, rc, latency, download_throttle)
                        });
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(e) => {
                        eprintln!("[fixture download server] accept error (continuing): {e}");
                        thread::sleep(Duration::from_millis(5));
                    }
                }
            }
        });

        Self {
            port,
            shutdown,
            requests,
            tag: tag_owned,
            latest_rc,
            latency,
            download_throttle,
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}/releases", self.port)
    }

    fn snapshot_requests(&self) -> Vec<String> {
        self.requests
            .lock()
            .expect("download requests mutex poisoned")
            .clone()
    }
}

impl Drop for FixtureDownloadServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
    }
}

fn serve_download_request(
    mut stream: TcpStream,
    bundle_bytes: Arc<Vec<u8>>,
    requests: Arc<Mutex<Vec<String>>>,
    tag: String,
    latest_rc: Option<String>,
    latency: Duration,
    download_throttle: Option<Duration>,
) {
    if !latency.is_zero() {
        thread::sleep(latency);
    }
    let mut buf = vec![0u8; 8192];
    let n = match stream.read(&mut buf) {
        Ok(n) => n,
        Err(_) => return,
    };

    let request = std::str::from_utf8(&buf[..n]).unwrap_or("");
    let first_line = request.lines().next().unwrap_or("");
    let path = first_line.split_whitespace().nth(1).unwrap_or("/");

    requests
        .lock()
        .expect("download requests mutex poisoned")
        .push(path.to_string());

    // Serve 404 for HEAD requests or non-GET methods (simulating GitHub).
    let method = first_line.split_whitespace().next().unwrap_or("");
    if method != "GET" {
        write_http_response(&mut stream, "405 Method Not Allowed", "text/plain", "");
        return;
    }

    // Serve /latest-release.json metadata endpoint (simulating OSS metadata).
    if path == "/releases/latest-release.json" {
        let body = format!(
            r#"{{"tag":"{}","version":"{}","published_at":"2026-01-01T00:00:00Z","release_url":"https://github.com/platonai/Browser4/releases/tag/{}","assets":[]}}"#,
            tag,
            tag.trim_start_matches('v'),
            tag
        );
        let content_type = "application/json";
        write_http_response(&mut stream, "200 OK", content_type, &body);
        return;
    }

    // Serve /latest-rc.json metadata endpoint (simulating a mirror that
    // publishes RC metadata; 404 when the fixture has no RC tag).
    if path == "/releases/latest-rc.json" {
        match latest_rc {
            Some(rc_tag) => {
                let body = format!(
                    r#"{{"tag":"{}","version":"{}","published_at":"2026-01-01T00:00:00Z","release_url":"https://github.com/platonai/Browser4/releases/tag/{}","assets":[]}}"#,
                    rc_tag,
                    rc_tag.trim_start_matches('v'),
                    rc_tag
                );
                write_http_response(&mut stream, "200 OK", "application/json", &body);
            }
            None => {
                write_http_response(&mut stream, "404 Not Found", "text/plain", "not found")
            }
        }
        return;
    }

    // GitHub-style paths:
    //   /releases/latest/download/{asset}
    //   /releases/download/{tag}/{asset}
    // Serve the same fake bundle for all paths that match the pattern.
    if path.contains("/download/") {
        let body_len = bundle_bytes.len();
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body_len
        );
        let _ = stream.write_all(response.as_bytes());
        if let Some(delay) = download_throttle {
            thread::sleep(delay);
        }
        let _ = stream.write_all(&bundle_bytes);
    } else {
        write_http_response(&mut stream, "404 Not Found", "text/plain", "not found");
    }
}

// ---------------------------------------------------------------------------
// Cross-origin fixture server: serves one page on 127.0.0.2:<port> — a
// different origin from the main fixture (127.0.0.1), so an iframe pointing
// at it renders as a cross-origin / out-of-process frame in Chrome.
// ---------------------------------------------------------------------------

struct CrossOriginFixtureServer {
    port: u16,
    shutdown: Arc<AtomicBool>,
    /// Slot published to the fixture server so the cross-origin page embeds
    /// this listener's port (see [`FixturePages::cross_origin_port`]).
    published_port: Arc<Mutex<Option<u16>>>,
}

impl CrossOriginFixtureServer {
    /// Serves [html] on a free port of `127.0.0.2` and publishes that port to
    /// `published_port` so the fixture's cross-origin page points its iframe at
    /// this listener.
    ///
    /// The listener deliberately takes a port of its own instead of reusing the
    /// fixture server's port: against an external Docker service the fixture
    /// binds `0.0.0.0:<port>`, and a second bind of `127.0.0.2:<port>` then
    /// fails with `EADDRINUSE`.
    fn start(html: String, published_port: Arc<Mutex<Option<u16>>>) -> Self {
        let listener = TcpListener::bind("127.0.0.2:0")
            .expect("cross-origin fixture server bind on 127.0.0.2 failed");
        let port = listener
            .local_addr()
            .expect("cross-origin fixture server local_addr failed")
            .port();
        *published_port
            .lock()
            .expect("cross-origin port mutex poisoned") = Some(port);
        let shutdown = Arc::new(AtomicBool::new(false));
        let flag = shutdown.clone();
        thread::spawn(move || {
            listener
                .set_nonblocking(true)
                .expect("cross-origin fixture server set_nonblocking failed");
            loop {
                if flag.load(Ordering::Relaxed) {
                    break;
                }
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let body = html.clone();
                        thread::spawn(move || {
                            let response = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            );
                            let _ = stream.write_all(response.as_bytes());
                        });
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(e) => {
                        eprintln!("[cross-origin fixture server] accept error (continuing): {e}");
                        thread::sleep(Duration::from_millis(5));
                    }
                }
            }
        });
        Self {
            port,
            shutdown,
            published_port,
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.2:{}", self.port)
    }
}

impl Drop for CrossOriginFixtureServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        *self
            .published_port
            .lock()
            .expect("cross-origin port mutex poisoned") = None;
    }
}

// ---------------------------------------------------------------------------
// Mock Browser4 server for Agent/Collective E2E coverage
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct RecordedToolCall {
    tool: String,
    arguments: serde_json::Value,
}

#[derive(Clone, Debug, Default)]
struct MockBrowser4State {
    tool_calls: Vec<RecordedToolCall>,
    plain_commands: Vec<String>,
    swarm_queries: Vec<serde_json::Value>,
    status_queries: Vec<String>,
    result_queries: Vec<String>,
    next_agent_task_id: usize,
    next_swarm_task_id: usize,
    listed_sessions: Vec<MockListedSession>,
    queued_open_session_ids: Vec<String>,
    queued_tool_failures: Vec<MockToolFailure>,
    health_status: Option<(u16, String, String)>, // (status_code, content_type, body)
    close_session_calls: Vec<String>,
    close_all_sessions_calls: Vec<serde_json::Value>,
    /// Number of DELETE /api/swarm calls (swarm close cleanup, issue #577).
    swarm_close_calls: u32,
    crawl_submissions: Vec<serde_json::Value>,
    crawl_cancel_calls: Vec<String>,
    crawl_clear_calls: u32,
    /// `POST /api/crawl/{id}/resume` requests, as full request paths (query
    /// string included) so tests can assert `force`/`retryFailed` were sent.
    crawl_resume_calls: Vec<String>,
    /// Custom command_status responses keyed by task ID. When set, these override
    /// the default response for `command_status`.
    custom_command_statuses: HashMap<String, serde_json::Value>,
    /// Custom command_result responses keyed by task ID. When set, these override
    /// the default response for `command_result`.
    custom_command_results: HashMap<String, String>,
    /// Custom GET /api/crawl/{id}/result bodies keyed by task ID. When set,
    /// these override the canned OK response so tests can exercise listing /
    /// diagnostic rendering paths (e.g. linksDiscovered=0 warnings).
    custom_crawl_results: HashMap<String, String>,
    /// Custom browser_snapshot response. When set, overrides the default mock
    /// response for `browser_snapshot` tool calls (used by snapshot-grep, etc.).
    custom_browser_snapshot_response: Option<String>,
    /// Custom html_snapshot_query response. When set, overrides the default OK
    /// envelope so tests can exercise X-SQL error envelopes end-to-end
    /// (e.g. statusCode 417 must produce a nonzero exit code).
    custom_html_snapshot_query_response: Option<String>,
    /// Custom agent_extract tool response. When set, overrides the default
    /// clean JSON so tests can exercise the double-encoded ExtractResult
    /// envelope unwrap path end-to-end.
    custom_agent_extract_response: Option<String>,
    /// Track async chat submissions (prompt → task_id).
    chat_async_submissions: Vec<(String, String)>,
    next_chat_task_id: usize,
    /// Recorded `POST /api/commands/{id}/cancel` calls (agent cancel).
    agent_cancel_calls: Vec<String>,
    /// Recorded `POST /api/commands/{id}/answer` calls: (task id, text, question id).
    agent_answer_calls: Vec<(String, String, Option<String>)>,
    /// Recorded `POST /api/commands/{id}/input` steering messages: (task id, text).
    command_input_calls: Vec<(String, String)>,
    /// Session ids every `command_run` submission carried, in order — what
    /// `-i --continue` is asserted against.
    plain_command_sessions: Vec<String>,
    /// Scripted step events per task id, served by `GET /api/commands/{id}/events`.
    custom_command_events: HashMap<String, Vec<serde_json::Value>>,
    /// Scripted run counters per task id, served by `GET /api/commands/{id}/stats`
    /// (the `stats` object only; the envelope is built by the mock).
    custom_command_stats: HashMap<String, serde_json::Value>,
    /// Scripted cursor window per task id: `firstRetainedSeq`, `dropped`, `resynced`.
    ///
    /// A backend whose 1000-event ring already evicted steps reports these on the
    /// events page; without them the mock answers the older shape (fields absent),
    /// which is itself a case worth testing (issue #652, P0-D).
    command_events_windows: HashMap<String, (u64, u64, bool)>,
    /// When true, the stats endpoint answers 404 — a backend that predates it.
    command_stats_disabled: bool,
    /// Recorded `GET /api/commands/{id}/stats` task ids.
    command_stats_calls: Vec<String>,
    /// Scripted `goal` objects per task id, served by `GET /api/commands/{id}/goal`.
    ///
    /// The endpoint answers `{taskId, goal, isDone}`; only the `goal` object is
    /// scripted here — the goal text, the plan the run committed to and the counts
    /// the backend derived — because that is what `/goal` renders
    /// (`docs-dev/copilot/agent-goal-mode.md`).
    custom_command_goals: HashMap<String, serde_json::Value>,
    /// Recorded `GET /api/commands/{id}/goal` task ids, in order.
    command_goal_calls: Vec<String>,
    /// Recorded `POST /api/commands/{id}/goal` changes as (task id, new text).
    command_goal_changes: Vec<(String, String)>,
    /// When true, `POST /api/commands/{id}/goal` answers `accepted=false` — the
    /// operator typed a change for a task that is no longer running.
    command_goal_refused: bool,
    /// Scripted trace listings per task id, served by `GET /api/commands/{id}/trace`.
    ///
    /// The backend serves what a run actually wrote (artifact names, sizes, last write); the
    /// mock scripts that envelope so the CLI's listing panel is testable without a real run
    /// (issue #652, gap 5).
    custom_command_trace: HashMap<String, serde_json::Value>,
    /// Scripted trace artifact lines per `"{taskId}|{name}"`, served by
    /// `GET /api/commands/{id}/trace/file?name=`.
    custom_command_trace_files: HashMap<String, Vec<String>>,
    /// Recorded `GET /api/commands/{id}/trace[/file]` calls as "taskId|name" (an empty name
    /// is the listing request).
    command_trace_calls: Vec<String>,    /// Recorded `/api/agent/{id}/access...` calls as "METHOD route" (the
    /// interactive session's `/access`, `/approve` and `/deny` commands).
    agent_access_calls: Vec<String>,
    /// Scripted `GET /api/agent/{id}/access` bodies per task id. Unscripted tasks
    /// report nothing pending, so the session's periodic poll stays quiet unless a
    /// test asks for a request.
    agent_access_views: HashMap<String, serde_json::Value>,
    /// Task ids whose events endpoint keeps reporting `running` until a steering
    /// input arrives (the interactive-steering scenario).
    command_events_await_input: Vec<String>,
    /// When true, the events endpoint answers 404 — an older backend without it.
    command_events_disabled: bool,
    /// Recorded `/api/config/{key}` REST calls as (method, key, value).
    config_calls: Vec<(String, String, String)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MockToolFailure {
    tool: String,
    session_id: Option<String>,
    url: Option<String>,
    message: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MockListedSession {
    session_id: String,
    status: String,
    url: String,
    created_at: Option<i64>,
    last_accessed_at: Option<i64>,
}

fn mock_epoch_millis() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

impl MockListedSession {
    fn active(session_id: &str) -> Self {
        let now = mock_epoch_millis();
        Self {
            session_id: session_id.to_string(),
            status: "active".to_string(),
            url: "https://mock.browser4.local/current".to_string(),
            created_at: Some(now - 3600_000), // 1 hour ago
            last_accessed_at: Some(now),
        }
    }

    fn stopped(session_id: &str) -> Self {
        let now = mock_epoch_millis();
        Self {
            session_id: session_id.to_string(),
            status: "stopped".to_string(),
            url: "https://mock.browser4.local/current".to_string(),
            created_at: Some(now - 7200_000),      // 2 hours ago
            last_accessed_at: Some(now - 600_000), // 10 min ago
        }
    }
}

struct MockBrowser4Server {
    port: u16,
    shutdown: Arc<AtomicBool>,
    state: Arc<Mutex<MockBrowser4State>>,
}

impl MockBrowser4Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("mock Browser4 server bind failed");
        let port = listener.local_addr().unwrap().port();
        let shutdown = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(MockBrowser4State::default()));
        let flag = shutdown.clone();
        let shared_state = state.clone();

        thread::spawn(move || {
            listener
                .set_nonblocking(true)
                .expect("mock Browser4 server set_nonblocking failed");
            loop {
                if flag.load(Ordering::Relaxed) {
                    break;
                }
                match listener.accept() {
                    Ok((stream, _)) => {
                        let request_state = shared_state.clone();
                        thread::spawn(move || serve_mock_browser4_request(stream, request_state));
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(e) => {
                        eprintln!("[mock Browser4 server] accept error (listener continues): {e}");
                        thread::sleep(Duration::from_millis(5));
                    }
                }
            }
        });

        Self {
            port,
            shutdown,
            state,
        }
    }

    fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn snapshot(&self) -> MockBrowser4State {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .clone()
    }

    /// Configure a custom response body for `GET /api/crawl/{task_id}/result`.
    fn set_crawl_result(&self, task_id: &str, body: &str) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .custom_crawl_results
            .insert(task_id.to_string(), body.to_string());
    }

    fn set_listed_sessions(&self, listed_sessions: Vec<MockListedSession>) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .listed_sessions = listed_sessions;
    }

    fn queue_open_session_ids(&self, session_ids: Vec<&str>) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .queued_open_session_ids = session_ids.into_iter().map(str::to_string).collect();
    }

    fn queue_tool_failure(
        &self,
        tool: &str,
        session_id: Option<&str>,
        url: Option<&str>,
        message: &str,
    ) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .queued_tool_failures
            .push(MockToolFailure {
                tool: tool.to_string(),
                session_id: session_id.map(str::to_string),
                url: url.map(str::to_string),
                message: message.to_string(),
            });
    }

    /// Configure a custom response for `GET /actuator/health`.
    fn set_health_response(&self, status_code: u16, content_type: &str, body: &str) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .health_status = Some((status_code, content_type.to_string(), body.to_string()));
    }

    /// Remove the health response override so the mock falls back to the
    /// default `{"status":"UP"}` behaviour.
    fn clear_health_response(&self) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .health_status = None;
    }

    /// Register a custom JSON response for `command_status` for a specific task ID.
    /// When `command_status` is queried for this task, the custom response is returned
    /// instead of the default `{"id": ..., "status": "RUNNING"}`.
    fn set_command_status_response(&self, task_id: &str, response: serde_json::Value) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .custom_command_statuses
            .insert(task_id.to_string(), response);
    }

    /// Register a custom text response for `command_result` for a specific task ID.
    /// When `command_result` is queried for this task, the custom response is returned
    /// instead of the default `"result for {task_id}"`.
    fn set_command_result_response(&self, task_id: &str, response: &str) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .custom_command_results
            .insert(task_id.to_string(), response.to_string());
    }

    /// Script the steps `GET /api/commands/{id}/events` serves for [task_id].
    ///
    /// The endpoint reports `done` once every scripted event was served (and
    /// immediately when nothing is scripted), so a follower exits quickly.
    fn set_command_events(&self, task_id: &str, events: Vec<serde_json::Value>) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .custom_command_events
            .insert(task_id.to_string(), events);
    }

    /// Script the cursor window `GET /api/commands/{id}/events` reports for
    /// [task_id]: the oldest retained step, how many were dropped, and whether the
    /// caller's cursor fell behind the ring (`resynced`).
    ///
    /// This is what a backend with a wrapped 1000-event buffer answers; without it
    /// the mock omits the fields, exactly like a backend written before they existed.
    fn set_command_events_window(
        &self,
        task_id: &str,
        first_retained_seq: u64,
        dropped: u64,
        resynced: bool,
    ) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .command_events_windows
            .insert(
                task_id.to_string(),
                (first_retained_seq, dropped, resynced),
            );
    }

    /// Keep [task_id] `running` until a steering input arrives, so a REPL test
    /// can deterministically type into a live task.
    fn await_command_input(&self, task_id: &str) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .command_events_await_input
            .push(task_id.to_string());
    }

    /// Pretend this backend predates the events endpoint (404), so followers
    /// exercise their status-polling fallback.
    fn disable_command_events(&self) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .command_events_disabled = true;
    }

    /// Script the `stats` object `GET /api/commands/{id}/stats` serves for
    /// [task_id] (the interactive session's `/stats` command).
    ///
    /// Only the counters are scripted — the envelope (`taskId`, `status`,
    /// `isDone`, `elapsedMs`) is built by the mock, so a test states the numbers
    /// it cares about and nothing else.
    fn set_command_stats(&self, task_id: &str, stats: serde_json::Value) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .custom_command_stats
            .insert(task_id.to_string(), stats);
    }

    /// Script the access view `GET /api/agent/{id}/access` serves for [task_id]:
    /// the pending requests and grants an operator would see.
    ///
    /// Unscripted tasks answer "nothing pending" — the session polls this endpoint
    /// while a coding task runs, and an unconditional pending request would put an
    /// approval notice in every interactive scenario.
    fn set_agent_access_view(&self, task_id: &str, view: serde_json::Value) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .agent_access_views
            .insert(task_id.to_string(), view);
    }

    /// Pretend this backend predates the stats endpoint (404), so `/stats`
    /// exercises its local-counting fallback.
    /// Script the trace listing `GET /api/commands/{id}/trace` serves for [task_id].
    fn set_command_trace(&self, task_id: &str, listing: serde_json::Value) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .custom_command_trace
            .insert(task_id.to_string(), listing);
    }

    /// Script the lines `GET /api/commands/{id}/trace/file?name=` serves for [task_id] and
    /// [name]; the mock pages them with the request's offset/limit.
    fn set_command_trace_file(&self, task_id: &str, name: &str, lines: Vec<String>) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .custom_command_trace_files
            .insert(format!("{task_id}|{name}"), lines);
    }

    /// Recorded `GET /api/commands/{id}/trace[/file]` calls as "taskId|name".
    fn command_trace_calls(&self) -> Vec<String> {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .command_trace_calls
            .clone()
    }
    fn disable_command_stats(&self) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .command_stats_disabled = true;
    }

    /// Task ids whose run statistics were requested, in order.
    fn command_stats_calls(&self) -> Vec<String> {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .command_stats_calls
            .clone()
    }

    /// Script the `goal` object `GET /api/commands/{id}/goal` serves for [task_id]
    /// (the interactive session's `/goal` command and the supervise panel).
    ///
    /// Only the goal is scripted — `taskId` and `isDone` are built by the mock from
    /// the same terminal event the other command endpoints derive the status from, so
    /// a test states the goal text, plan and counts and nothing else.
    fn set_command_goal(&self, task_id: &str, goal: serde_json::Value) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .custom_command_goals
            .insert(task_id.to_string(), goal);
    }

    /// Task ids whose goal was read, in order.
    fn command_goal_calls(&self) -> Vec<String> {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .command_goal_calls
            .clone()
    }

    /// Recorded goal changes as (task id, new text).
    fn command_goal_changes(&self) -> Vec<(String, String)> {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .command_goal_changes
            .clone()
    }

    /// Make `POST /api/commands/{id}/goal` answer `accepted=false`, the way a real
    /// backend answers a change for a task that already finished.
    fn refuse_command_goal_changes(&self) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .command_goal_refused = true;
    }

    /// Session ids the `command_run` submissions carried, in order — what
    /// `-i --continue` is asserted against.
    fn plain_command_sessions(&self) -> Vec<String> {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .plain_command_sessions
            .clone()
    }
    /// Set a custom response for the `browser_snapshot` tool.  When set, every
    /// `browser_snapshot` call returns this text instead of the default
    /// `"mock snapshot"`.  Call [clear_browser_snapshot_response] to restore
    /// the default.
    fn set_browser_snapshot_response(&self, response: &str) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .custom_browser_snapshot_response = Some(response.to_string());
    }

    fn clear_browser_snapshot_response(&self) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .custom_browser_snapshot_response = None;
    }

    /// Set a custom response for the `html_snapshot_query` tool.  When set,
    /// every `html_snapshot_query` call returns this text instead of the
    /// default OK envelope, letting tests exercise X-SQL error envelopes
    /// (e.g. statusCode 417) end-to-end.
    fn set_html_snapshot_query_response(&self, response: &str) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .custom_html_snapshot_query_response = Some(response.to_string());
    }

    /// Set a custom response for the `agent_extract` tool.  When set, every
    /// `agent_extract` call returns this text instead of the default clean
    /// JSON, letting tests exercise the double-encoded ExtractResult
    /// envelope unwrap path end-to-end.
    fn set_agent_extract_response(&self, response: &str) {
        self.state
            .lock()
            .expect("mock Browser4 state mutex poisoned")
            .custom_agent_extract_response = Some(response.to_string());
    }

    /// Shut down the mock server's listener thread without dropping the recorded
    /// state. After calling this, further requests will fail with a connection
    /// error (simulating an unreachable backend).
    fn shutdown(&self) {
        self.shutdown.store(true, Ordering::Relaxed);
    }
}

impl Drop for MockBrowser4Server {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
    }
}

/// Plugin fixtures `GET /api/plugins` serves: `(JAR file name, manifest name)`.
///
/// Two entries are enough to pin the two names `plugin info` accepts — the full
/// JAR name and the short name the CLI advertises (`captcha`).
const MOCK_PLUGIN_FILES: &[(&str, &str)] = &[
    ("browser4-swarm-4.14.1-SNAPSHOT.jar", "browser4-swarm"),
    ("browser4-captcha-4.14.1-SNAPSHOT.jar", "browser4-captcha"),
];

/// One `PluginInfo` object, matching the backend's `GET /api/plugins` shape.
fn mock_plugin_info_json(file_name: &str, manifest_name: &str) -> String {
    serde_json::json!({
        "fileName": file_name,
        "fileSize": 1024,
        "path": format!("/plugins/{file_name}"),
        "loaded": true,
        "enabled": true,
        "manifest": {
            "name": manifest_name,
            "version": "4.12.0-rc.1",
            "sdkVersion": "4.14.1-SNAPSHOT",
            "description": "Mock plugin",
        }
    })
    .to_string()
}

/// The plugin list array `GET /api/plugins` answers with.
fn mock_plugin_list_json() -> String {
    let plugins: Vec<serde_json::Value> = MOCK_PLUGIN_FILES
        .iter()
        .map(|(file_name, manifest_name)| {
            serde_json::from_str(&mock_plugin_info_json(file_name, manifest_name))
                .expect("plugin fixture must be valid JSON")
        })
        .collect();
    serde_json::Value::Array(plugins).to_string()
}

/// The `PluginInfo` JSON for [requested], matching the backend's lookup rules
/// (manifest name, JAR file name, or file name without `.jar`).
fn mock_plugin_json(requested: &str) -> Option<String> {
    MOCK_PLUGIN_FILES
        .iter()
        .find(|(file_name, manifest_name)| {
            *file_name == requested
                || file_name.trim_end_matches(".jar") == requested
                || *manifest_name == requested
        })
        .map(|(file_name, manifest_name)| mock_plugin_info_json(file_name, manifest_name))
}

/// The value of query parameter [key] in [path] (`/x?a=1&b=2`), if present.
fn query_param(path: &str, key: &str) -> Option<String> {
    let query = path.split_once('?')?.1;
    query.split('&').find_map(|pair| {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        (name == key).then(|| value.to_string())
    })
}

fn serve_mock_browser4_request(mut stream: TcpStream, state: Arc<Mutex<MockBrowser4State>>) {    let Some((method, path, body)) = read_http_request(&mut stream) else {
        return;
    };

    let route = path.split('?').next().unwrap_or(path.as_str());

    match (method.as_str(), route) {
        ("GET", "/actuator/health") => {
            let guard = state.lock().expect("mock Browser4 state mutex poisoned");
            if let Some((status_code, ref content_type, ref body)) = guard.health_status {
                let status_text = match status_code {
                    200 => "200 OK",
                    503 => "503 Service Unavailable",
                    other => {
                        eprintln!(
                            "[mock Browser4 server] unsupported health status {other}, using 200 OK"
                        );
                        "200 OK"
                    }
                };
                write_http_response(&mut stream, status_text, content_type, body);
            } else {
                write_http_response(
                    &mut stream,
                    "200 OK",
                    "application/json",
                    r#"{"status":"UP"}"#,
                );
            }
        }
        ("GET", "/mcp/tools") => write_http_response(
            &mut stream,
            "200 OK",
            "application/json",
            r#"{"tools":["open_session","list_sessions","browser_navigate","agent_extract","agent_summarize","crawl_submit","markdown_read","markdown_fetch","profile_import_list_sources","profile_import_import"]}"#,
        ),
        // Cheap readiness probe the CLI prefers over /mcp/tools.
        ("GET", "/mcp/ready") => write_http_response(
            &mut stream,
            "200 OK",
            "application/json",
            r#"{"ready":true,"domains":["session","page"]}"#,
        ),
        ("GET", "/mcp/tools/specs") => write_http_response(
            &mut stream,
            "200 OK",
            "application/json",
            r#"{"tools":[{"cliName":"profile import","domain":"profile_import","method":"import","description":"Import browser data","arguments":[{"name":"source","type":"String","defaultValue":null},{"name":"data","type":"String","defaultValue":null}],"examples":[{"title":"Import Chrome bookmarks","args":{"source":"chrome"},"expectsError":false},{"title":"Import with a task id","args":{"source":"chrome","data":"bookmarks"},"notes":"Feed the returned import dir to open --profile","expectsError":false}]}]}"#,
        ),
        ("POST", "/mcp/call-tool") => {
            let payload: serde_json::Value =
                serde_json::from_slice(&body).expect("mock Browser4 tool payload must be JSON");
            let tool = payload
                .get("tool")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string();
            let arguments = payload
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));

            state
                .lock()
                .expect("mock Browser4 state mutex poisoned")
                .tool_calls
                .push(RecordedToolCall {
                    tool: tool.clone(),
                    arguments: arguments.clone(),
                });

            // Record session-close operations before the failure check so
            // tests can verify they were attempted even when the mock returns
            // an error response.
            let mut guard = state.lock().expect("mock Browser4 state mutex poisoned");
            match tool.as_str() {
                "close_session" => {
                    if let Some(sid) = arguments.get("sessionId").and_then(|v| v.as_str()) {
                        guard.close_session_calls.push(sid.to_string());
                    }
                }
                "close_all_sessions" => {
                    guard.close_all_sessions_calls.push(arguments.clone());
                }
                _ => {}
            }
            drop(guard);

            if let Some(message) = {
                let mut guard = state.lock().expect("mock Browser4 state mutex poisoned");
                let failure_index = guard.queued_tool_failures.iter().position(|failure| {
                    failure.tool == tool
                        && failure
                            .session_id
                            .as_deref()
                            .map(|expected| {
                                arguments.get("sessionId").and_then(|value| value.as_str())
                                    == Some(expected)
                            })
                            .unwrap_or(true)
                        && failure
                            .url
                            .as_deref()
                            .map(|expected| {
                                arguments.get("url").and_then(|value| value.as_str())
                                    == Some(expected)
                            })
                            .unwrap_or(true)
                });
                failure_index.map(|index| guard.queued_tool_failures.remove(index).message)
            } {
                let response = serde_json::json!({
                    "isError": true,
                    "content": [
                        {
                            "type": "text",
                            "text": message,
                        }
                    ]
                })
                .to_string();
                write_http_response(&mut stream, "200 OK", "application/json", &response);
                return;
            }

            let tool_response_state = state
                .lock()
                .expect("mock Browser4 state mutex poisoned")
                .clone();

            let text = match tool.as_str() {
                "open_session" => {
                    let session_id = {
                        let mut guard = state.lock().expect("mock Browser4 state mutex poisoned");
                        let session_id = if guard.queued_open_session_ids.is_empty() {
                            // SWARM sessions must return the fixed session ID "SWARM".
                            let requested_session_id = arguments
                                .get("capabilities")
                                .and_then(|caps| caps.get("sessionId"))
                                .and_then(|v| v.as_str())
                                .unwrap_or_default();
                            if requested_session_id.eq_ignore_ascii_case("SWARM") {
                                "SWARM".to_string()
                            } else {
                                "swarm-session-1".to_string()
                            }
                        } else {
                            guard.queued_open_session_ids.remove(0)
                        };
                        guard.listed_sessions = vec![MockListedSession::active(&session_id)];
                        session_id
                    };
                    serde_json::json!({ "sessionId": session_id }).to_string()
                }
                "list_sessions" => {
                    let listed_sessions = state
                        .lock()
                        .expect("mock Browser4 state mutex poisoned")
                        .listed_sessions
                        .clone();
                    serde_json::Value::Array(
                        listed_sessions
                            .into_iter()
                            .map(|session| {
                                let mut obj = serde_json::json!({
                                    "sessionId": session.session_id,
                                    "url": session.url,
                                    "status": session.status,
                                });
                                if let Some(created) = session.created_at {
                                    obj["createdAt"] = serde_json::json!(created);
                                }
                                if let Some(accessed) = session.last_accessed_at {
                                    obj["lastAccessedAt"] = serde_json::json!(accessed);
                                }
                                obj
                            })
                            .collect(),
                    )
                    .to_string()
                }
                "command_run" => {
                    let command = arguments
                        .get("command")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    let session_id = arguments
                        .get("sessionId")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string();
                    let task_id = if command == "task missing llm key" {
                        state
                            .lock()
                            .expect("mock Browser4 state mutex poisoned")
                            .plain_commands
                            .push(command);
                        "agent-task-missing-llm".to_string()
                    } else {
                        let mut guard = state.lock().expect("mock Browser4 state mutex poisoned");
                        guard.plain_commands.push(command.clone());
                        guard.plain_command_sessions.push(session_id);
                        if command.starts_with("http://") || command.starts_with("https://") {
                            guard.next_swarm_task_id += 1;
                            format!("swarm-task-{}", guard.next_swarm_task_id)
                        } else {
                            guard.next_agent_task_id += 1;
                            format!("agent-task-{}", guard.next_agent_task_id)
                        }
                    };
                    format!(r#""{}""#, task_id)
                }
                "command_status" => {
                    let task_id = arguments
                        .get("id")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string();
                    let mut guard = state
                        .lock()
                        .expect("mock Browser4 state mutex poisoned");
                    guard
                        .status_queries
                        .push(task_id.clone());
                    // Check for test-registered custom response first
                    if let Some(custom) = guard.custom_command_statuses.get(&task_id) {
                        custom.to_string()
                    } else if task_id == "agent-task-missing-llm" {
                        serde_json::json!({
                            "id": task_id,
                            "status": "EXPECTATION_FAILED",
                            "statusCode": 417,
                            "processState": "done",
                            "message": "The LLM is not configured. Set an API key environment variable such as DEEPSEEK_API_KEY, OPENROUTER_API_KEY, or OPENAI_API_KEY.",
                        })
                        .to_string()
                    } else {
                        serde_json::json!({
                            "id": task_id,
                            "status": "RUNNING",
                        })
                        .to_string()
                    }
                }
                "command_result" => {
                    let task_id = arguments
                        .get("id")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string();
                    let mut guard = state
                        .lock()
                        .expect("mock Browser4 state mutex poisoned");
                    guard
                        .result_queries
                        .push(task_id.clone());
                    // Check for test-registered custom response first
                    if let Some(custom) = guard.custom_command_results.get(&task_id) {
                        custom.clone()
                    } else {
                        format!("result for {task_id}")
                    }
                }
                "command_batch" => mock_command_batch_response(&arguments, &tool_response_state),
                "close_session" => "Session closed.".to_string(),
                "close_all_sessions" => "All sessions closed.".to_string(),
                "agent_extract" => {
                    let guard = state.lock().expect("mock Browser4 state mutex poisoned");
                    guard.custom_agent_extract_response.clone().unwrap_or_else(|| {
                        r#"{"items":[{"title":"Mock Product","price":"$19.99"}]}"#.to_string()
                    })
                }
                "agent_summarize" => "Mock summary for #page-marker".to_string(),
                "crawl_submit" => {
                    state
                        .lock()
                        .expect("mock Browser4 state mutex poisoned")
                        .crawl_submissions
                        .push(arguments.clone());
                    r#""crawl-job-42""#.to_string()
                }
                "html_snapshot_capture" => {
                    r#"{"url":"https://mock.browser4.local","title":"Mock Page","sizeBytes":"12345","capturedAt":"2026-07-20T00:00:00Z","contentType":"text/html","imageCount":3,"linkCount":10}"#.to_string()
                }
                "html_snapshot_inspect" => {
                    r#"{"selector":".product","matchCount":5,"analyzed":5,"autoDiscovered":false,"suggestedSelectors":[{"selector":".product h2","count":5,"score":100,"type":"text"}]}"#.to_string()
                }
                "html_snapshot_readability" => {
                    r#"{"url":"https://mock.browser4.local","title":"Mock Article Title","byline":"Mock Author","siteName":"Mock Site","excerpt":"A mock excerpt.","length":1234,"confidence":0.85,"textContent":"This is the extracted article text from the mock server.","content":"<article><h1>Mock Article Title</h1><p>This is the extracted article text from the mock server.</p></article>"}"#.to_string()
                }
                "markdown_read" => {
                    r##"{"markdown":"# Mock Read Article\n\nRead via the markdown plugin pipeline.","title":"Mock Read Article","byline":"","siteName":"","url":"https://mock.browser4.local","source":"extractor","charCount":64,"outline":[]}"##.to_string()
                }
                // Mirrors the shape the real markdown plugin returns for a
                // failed fetch: HTTP 200 with a payload-level failure, which
                // `tool call` must not present as success.
                "markdown_fetch" => {
                    r#"{"url":"https://example.com/404","linkCount":0,"success":false,"error":"HTTP 404: "}"#.to_string()
                }
                "html_snapshot_query" => {
                    let guard = state.lock().expect("mock Browser4 state mutex poisoned");
                    guard.custom_html_snapshot_query_response.clone().unwrap_or_else(|| {
                        r#"{"statusCode":200,"status":"OK","resultSet":[{"url":"https://mock.browser4.local","title":"Mock Page"}]}"#.to_string()
                    })
                }
                "execute_cdp_command" => {
                    let method = arguments
                        .get("method")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default();
                    let params = arguments.get("params");
                    let params_str = params
                        .map(|p| format!(r#","params":{}"#, serde_json::to_string(p).unwrap_or_default()))
                        .unwrap_or_default();
                    format!(
                        r#"{{"method":"{method}"{params_str},"result":"mock-cdp-result"}}"#,
                    )
                }
                other => mock_browser_tool_text(other, &arguments, &tool_response_state),
            };

            let response = serde_json::json!({
                "content": [
                    {
                        "type": "text",
                        "text": text,
                    }
                ]
            })
            .to_string();
            write_http_response(&mut stream, "200 OK", "application/json", &response);
        }
        _ if method == "POST" && route == "/api/commands/plain" => {
            let command = String::from_utf8_lossy(&body).trim().to_string();
            let task_id = {
                let mut guard = state.lock().expect("mock Browser4 state mutex poisoned");
                guard.plain_commands.push(command.clone());
                if command.starts_with("http://") || command.starts_with("https://") {
                    guard.next_swarm_task_id += 1;
                    format!("swarm-task-{}", guard.next_swarm_task_id)
                } else {
                    guard.next_agent_task_id += 1;
                    format!("agent-task-{}", guard.next_agent_task_id)
                }
            };

            // An async submission is accepted (202) and answers `{"id": "<task id>"}` — the
            // endpoint declares `application/json`, so a bare id string is not an option.
            write_http_response(
                &mut stream,
                "202 Accepted",
                "application/json",
                &format!(r#"{{"id":"{}"}}"#, task_id),
            );
        }
        _ if method == "POST"
            && (route == "/api/x/submit"
                || route == "/api/x/s"
                || route == "/api/swarm/submit") =>
        {
            let payload = String::from_utf8_lossy(&body).trim().to_string();
            let task_id = {
                let mut guard = state.lock().expect("mock Browser4 state mutex poisoned");
                guard.plain_commands.push(payload);
                guard.next_swarm_task_id += 1;
                format!("swarm-task-{}", guard.next_swarm_task_id)
            };

            write_http_response(
                &mut stream,
                "200 OK",
                "application/json",
                &serde_json::json!(task_id).to_string(),
            );
        }
        _ if method == "POST" && route == "/api/swarm/query" => {
            let query: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
            let task_id = {
                let mut guard = state.lock().expect("mock Browser4 state mutex poisoned");
                guard.swarm_queries.push(query);
                guard.next_swarm_task_id += 1;
                format!("swarm-task-{}", guard.next_swarm_task_id)
            };

            write_http_response(
                &mut stream,
                "200 OK",
                "application/json",
                &serde_json::json!(task_id).to_string(),
            );
        }
        _ if method == "DELETE" && route == "/api/swarm" => {
            state
                .lock()
                .expect("mock Browser4 state mutex poisoned")
                .swarm_close_calls += 1;
            write_http_response(
                &mut stream,
                "200 OK",
                "application/json",
                r#"{"closed":true,"abortedPendingTasks":0}"#,
            );
        }
        ("GET", "/api/plugins") => {
            let body = mock_plugin_list_json();
            write_http_response(&mut stream, "200 OK", "application/json", &body);
        }
        _ if method == "GET" && route.starts_with("/api/plugins/") => {
            let requested = route.trim_start_matches("/api/plugins/");
            match mock_plugin_json(requested) {
                Some(body) => {
                    write_http_response(&mut stream, "200 OK", "application/json", &body);
                }
                None => write_http_response(&mut stream, "404 Not Found", "text/plain", "not found"),
            }
        }
        _ if method == "GET"
            && route.starts_with("/api/commands/")
            && route.ends_with("/status") =>
        {
            let Some(task_id) = route
                .strip_prefix("/api/commands/")
                .and_then(|rest| rest.strip_suffix("/status"))
            else {
                write_http_response(&mut stream, "404 Not Found", "text/plain", "not found");
                return;
            };

            state
                .lock()
                .expect("mock Browser4 state mutex poisoned")
                .status_queries
                .push(task_id.to_string());

            // A scripted envelope wins, so a scenario can state the step count and
            // message `/status` renders; unscripted tasks stay "RUNNING".
            let scripted = state
                .lock()
                .expect("mock Browser4 state mutex poisoned")
                .custom_command_statuses
                .get(task_id)
                .cloned();
            let response = match scripted {
                Some(scripted) => scripted.to_string(),
                None => serde_json::json!({
                    "id": task_id,
                    "status": "RUNNING",
                })
                .to_string(),
            };
            write_http_response(&mut stream, "200 OK", "application/json", &response);
        }
        _ if method == "GET"
            && (route.starts_with("/api/x/") || route.starts_with("/api/swarm/"))
            && route.ends_with("/status") =>
        {
            let Some(task_id) = extract_swarm_task_id(route, "/status") else {
                write_http_response(&mut stream, "404 Not Found", "text/plain", "not found");
                return;
            };

            state
                .lock()
                .expect("mock Browser4 state mutex poisoned")
                .status_queries
                .push(task_id.to_string());

            let response = serde_json::json!({
                "id": task_id,
                "statusCode": 102,
                "pageStatusCode": 102,
                "isDone": false,
                "resultSet": null,
                "status": "Processing",
            })
            .to_string();
            write_http_response(&mut stream, "200 OK", "application/json", &response);
        }
        _ if method == "GET"
            && route.starts_with("/api/commands/")
            && route.ends_with("/result") =>
        {
            let Some(task_id) = route
                .strip_prefix("/api/commands/")
                .and_then(|rest| rest.strip_suffix("/result"))
            else {
                write_http_response(&mut stream, "404 Not Found", "text/plain", "not found");
                return;
            };

            state
                .lock()
                .expect("mock Browser4 state mutex poisoned")
                .result_queries
                .push(task_id.to_string());

            let response = format!("result for {task_id}");
            write_http_response(
                &mut stream,
                "200 OK",
                "text/plain; charset=utf-8",
                &response,
            );
        }
        // ---- agent task step log (agent run --follow / -i) ----
        _ if method == "GET"
            && route.starts_with("/api/commands/")
            && route.ends_with("/events") =>
        {
            let Some(task_id) = route
                .strip_prefix("/api/commands/")
                .and_then(|rest| rest.strip_suffix("/events"))
            else {
                write_http_response(&mut stream, "404 Not Found", "text/plain", "not found");
                return;
            };
            let after: u64 = query_param(&path, "after")
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);

            let guard = state.lock().expect("mock Browser4 state mutex poisoned");
            if guard.command_events_disabled {
                drop(guard);
                write_http_response(&mut stream, "404 Not Found", "text/plain", "not found");
                return;
            }

            let scripted = guard
                .custom_command_events
                .get(task_id)
                .cloned()
                .unwrap_or_default();
            let last_seq = scripted
                .iter()
                .filter_map(|event| event.get("seq").and_then(|value| value.as_u64()))
                .max()
                .unwrap_or(0);
            let page: Vec<serde_json::Value> = scripted
                .iter()
                .filter(|event| {
                    event.get("seq").and_then(|value| value.as_u64()).unwrap_or(0) > after
                })
                .cloned()
                .collect();
            let next_seq = page
                .last()
                .and_then(|event| event.get("seq").and_then(|value| value.as_u64()))
                .unwrap_or(after);

            let steered = guard
                .command_input_calls
                .iter()
                .any(|(id, _)| id == task_id);
            let await_input = guard
                .command_events_await_input
                .iter()
                .any(|id| id == task_id);
            let done = if await_input { steered } else { next_seq >= last_seq };
            // A scripted `task.failed` terminal event makes the task report
            // `failed`, so a follower's failure path is testable without a
            // second knob.
            let failed = scripted.iter().any(|event| {
                event.get("type").and_then(|value| value.as_str()) == Some("task.failed")
            });
            let window = guard.command_events_windows.get(task_id).copied();
            drop(guard);

            let status = if !done {
                "running"
            } else if failed {
                "failed"
            } else {
                "done"
            };
            let mut response = serde_json::json!({
                "taskId": task_id,
                "status": status,
                "done": done,
                "nextSeq": next_seq,
                "events": page,
            });
            // A scripted cursor window is the "your cursor fell behind the ring"
            // answer (issue #652, P0-D); without one the fields are omitted, which is
            // the older-backend shape a follower must also tolerate.
            if let Some((first_retained, dropped, resynced)) = window {
                response["firstRetainedSeq"] = serde_json::json!(first_retained);
                response["dropped"] = serde_json::json!(dropped);
                response["resynced"] = serde_json::json!(resynced);
            }
            write_http_response(&mut stream, "200 OK", "application/json", &response.to_string());
        }
        // ---- agent task full run trace (agent trace) ----
        _ if method == "GET"
            && route.starts_with("/api/commands/")
            && route.ends_with("/trace/file") =>
        {
            let Some(task_id) = route
                .strip_prefix("/api/commands/")
                .and_then(|rest| rest.strip_suffix("/trace/file"))
            else {
                write_http_response(&mut stream, "404 Not Found", "text/plain", "not found");
                return;
            };
            let name = query_param(&path, "name").unwrap_or_default();
            let offset: usize = query_param(&path, "offset")
                .and_then(|value| value.parse().ok())
                .unwrap_or(0);
            let limit: usize = query_param(&path, "limit")
                .and_then(|value| value.parse().ok())
                .unwrap_or(500);

            let mut guard = state.lock().expect("mock Browser4 state mutex poisoned");
            guard.command_trace_calls.push(format!("{task_id}|{name}"));
            let scripted = guard
                .custom_command_trace_files
                .get(&format!("{task_id}|{name}"))
                .cloned();
            drop(guard);

            let Some(lines) = scripted else {
                write_http_response(&mut stream, "404 Not Found", "text/plain", "not found");
                return;
            };
            let total = lines.len();
            let page: Vec<String> = lines.into_iter().skip(offset).take(limit).collect();
            let response = serde_json::json!({
                "taskId": task_id,
                "file": name,
                "offset": offset,
                "limit": limit,
                "totalLines": total,
                "lines": page,
            })
            .to_string();
            write_http_response(&mut stream, "200 OK", "application/json", &response);
        }
        _ if method == "GET"
            && route.starts_with("/api/commands/")
            && route.ends_with("/trace") =>
        {
            let Some(task_id) = route
                .strip_prefix("/api/commands/")
                .and_then(|rest| rest.strip_suffix("/trace"))
            else {
                write_http_response(&mut stream, "404 Not Found", "text/plain", "not found");
                return;
            };
            let mut guard = state.lock().expect("mock Browser4 state mutex poisoned");
            guard.command_trace_calls.push(format!("{task_id}|"));
            let listing = guard.custom_command_trace.get(task_id).cloned();
            drop(guard);

            match listing {
                Some(listing) => write_http_response(
                    &mut stream,
                    "200 OK",
                    "application/json",
                    &listing.to_string(),
                ),
                None => {
                    write_http_response(&mut stream, "404 Not Found", "text/plain", "not found")
                }
            }
        }        // ---- agent task run statistics (interactive `/stats`) ----
        _ if method == "GET"
            && route.starts_with("/api/commands/")
            && route.ends_with("/stats") =>
        {
            let Some(task_id) = route
                .strip_prefix("/api/commands/")
                .and_then(|rest| rest.strip_suffix("/stats"))
            else {
                write_http_response(&mut stream, "404 Not Found", "text/plain", "not found");
                return;
            };

            let mut guard = state.lock().expect("mock Browser4 state mutex poisoned");
            if guard.command_stats_disabled {
                drop(guard);
                write_http_response(&mut stream, "404 Not Found", "text/plain", "not found");
                return;
            }
            guard.command_stats_calls.push(task_id.to_string());
            let stats = guard
                .custom_command_stats
                .get(task_id)
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            // The task is done once a scripted terminal step exists — the same
            // signal the events route derives its `status` from.
            let done = guard
                .custom_command_events
                .get(task_id)
                .map(|events| {
                    events.iter().any(|event| {
                        matches!(
                            event.get("type").and_then(|value| value.as_str()),
                            Some("task.done") | Some("task.failed") | Some("task.cancelled")
                        )
                    })
                })
                .unwrap_or(true);
            drop(guard);

            let response = serde_json::json!({
                "taskId": task_id,
                "status": if done { "done" } else { "running" },
                "processState": if done { "completed" } else { "in_progress" },
                "isDone": done,
                "elapsedMs": 41_300,
                "stats": stats,
            })
            .to_string();
            write_http_response(&mut stream, "200 OK", "application/json", &response);
        }
        // ---- the goal of a task (interactive `/goal`, supervise panel) ----
        _ if method == "GET"
            && route.starts_with("/api/commands/")
            && route.ends_with("/goal") =>
        {
            let Some(task_id) = route
                .strip_prefix("/api/commands/")
                .and_then(|rest| rest.strip_suffix("/goal"))
            else {
                write_http_response(&mut stream, "404 Not Found", "text/plain", "not found");
                return;
            };

            let mut guard = state.lock().expect("mock Browser4 state mutex poisoned");
            guard.command_goal_calls.push(task_id.to_string());
            let goal = guard
                .custom_command_goals
                .get(task_id)
                .cloned()
                .unwrap_or(serde_json::Value::Null);
            // Same terminal-step signal the stats route uses: a task is done once a
            // scripted `task.done`/`task.failed`/`task.cancelled` step was served.
            let done = guard
                .custom_command_events
                .get(task_id)
                .map(|events| {
                    events.iter().any(|event| {
                        matches!(
                            event.get("type").and_then(|value| value.as_str()),
                            Some("task.done") | Some("task.failed") | Some("task.cancelled")
                        )
                    })
                })
                .unwrap_or(false);
            drop(guard);

            let response = serde_json::json!({
                "taskId": task_id,
                "goal": goal,
                "isDone": done,
            })
            .to_string();
            write_http_response(&mut stream, "200 OK", "application/json", &response);
        }
        _ if method == "POST"
            && route.starts_with("/api/commands/")
            && route.ends_with("/input") =>
        {            let Some(task_id) = route
                .strip_prefix("/api/commands/")
                .and_then(|rest| rest.strip_suffix("/input"))
            else {
                write_http_response(&mut stream, "404 Not Found", "text/plain", "not found");
                return;
            };
            let text = serde_json::from_str::<serde_json::Value>(
                String::from_utf8_lossy(&body).as_ref(),
            )
                .ok()
                .and_then(|value| {
                    value
                        .get("text")
                        .and_then(|text| text.as_str())
                        .map(str::to_string)
                })
                .unwrap_or_default();
            state
                .lock()
                .expect("mock Browser4 state mutex poisoned")
                .command_input_calls
                .push((task_id.to_string(), text));

            let response = serde_json::json!({
                "taskId": task_id,
                "accepted": true,
                "message": "queued: the agent sees it at its next model round",
            })
            .to_string();
            write_http_response(&mut stream, "200 OK", "application/json", &response);
        }
        // ---- replacing the goal (the operator's channel: `/goal <text>`) ----
        _ if method == "POST"
            && route.starts_with("/api/commands/")
            && route.ends_with("/goal") =>
        {
            let Some(task_id) = route
                .strip_prefix("/api/commands/")
                .and_then(|rest| rest.strip_suffix("/goal"))
            else {
                write_http_response(&mut stream, "404 Not Found", "text/plain", "not found");
                return;
            };
            let text = serde_json::from_str::<serde_json::Value>(
                String::from_utf8_lossy(&body).as_ref(),
            )
                .ok()
                .and_then(|value| {
                    value
                        .get("text")
                        .and_then(|text| text.as_str())
                        .map(str::to_string)
                })
                .unwrap_or_default();

            let mut guard = state.lock().expect("mock Browser4 state mutex poisoned");
            guard
                .command_goal_changes
                .push((task_id.to_string(), text.clone()));
            let refused = guard.command_goal_refused;
            // The revision the change produces: the scripted goal's revision + 1. A
            // refused change leaves the goal alone, so it reports the current one.
            let current = guard
                .custom_command_goals
                .get(task_id)
                .and_then(|goal| goal.get("revision"))
                .and_then(|value| value.as_u64());
            drop(guard);

            let response = serde_json::json!({
                "taskId": task_id,
                "accepted": !refused,
                "message": if refused {
                    "task is not running or has no goal channel"
                } else {
                    "queued: the agent applies it at its next round and is told about it"
                },
                "amendmentId": if refused { serde_json::Value::Null } else { serde_json::json!("amendment-1") },
                "revision": if refused { current } else { current.map(|revision| revision + 1) },
            })
            .to_string();
            write_http_response(&mut stream, "200 OK", "application/json", &response);
        }
        _ if method == "GET"
            && (route.starts_with("/api/x/") || route.starts_with("/api/swarm/"))
            && route.ends_with("/result") =>
        {
            let Some(task_id) = extract_swarm_task_id(route, "/result") else {
                write_http_response(&mut stream, "404 Not Found", "text/plain", "not found");
                return;
            };

            state
                .lock()
                .expect("mock Browser4 state mutex poisoned")
                .result_queries
                .push(task_id.to_string());

            let response = serde_json::json!({
                "id": task_id,
                "statusCode": 200,
                "pageStatusCode": 200,
                "isDone": true,
                "resultSet": [
                    {
                        "url": format!("https://mock.browser4.local/result/{task_id}"),
                    }
                ],
                "status": "OK",
            })
            .to_string();
            write_http_response(&mut stream, "200 OK", "application/json", &response);
        }
        // ---- crawl REST endpoints ----
        _ if method == "POST" && route.starts_with("/api/crawl/") && route.ends_with("/cancel") => {
            let task_id = route
                .strip_prefix("/api/crawl/")
                .and_then(|rest| rest.strip_suffix("/cancel"))
                .unwrap_or_default()
                .to_string();
            state
                .lock()
                .expect("mock Browser4 state mutex poisoned")
                .crawl_cancel_calls
                .push(task_id.clone());
            write_http_response(
                &mut stream,
                "200 OK",
                "text/plain; charset=utf-8",
                &format!("Task {} cancelled.", task_id),
            );
        }
        _ if method == "POST" && route.starts_with("/api/crawl/") && route.ends_with("/resume") => {
            let task_id = route
                .strip_prefix("/api/crawl/")
                .and_then(|rest| rest.strip_suffix("/resume"))
                .unwrap_or_default()
                .to_string();
            state
                .lock()
                .expect("mock Browser4 state mutex poisoned")
                .crawl_resume_calls
                .push(path.clone());
            // A task with no checkpoint is a *benign* rejection: 200 with
            // `resumed: false` and a reason, which the CLI must still report as
            // a failure.  A task id containing "no-checkpoint" selects it.
            let response = if task_id.contains("no-checkpoint") {
                serde_json::json!({
                    "taskId": task_id,
                    "resumed": false,
                    "status": "Interrupted",
                    "message": format!(
                        "Crawl {task_id} has no checkpoint on disk, so there is nothing to \
                         continue from; submit the crawl again"
                    ),
                    "remaining": 0,
                    "skippedAlreadyFetched": 0,
                    "resumeCount": 0,
                })
            } else {
                serde_json::json!({
                    "taskId": task_id,
                    "resumed": true,
                    "status": "Created",
                    "message": format!("Crawl {task_id} resumed from its checkpoint"),
                    "remaining": 3,
                    "skippedAlreadyFetched": 7,
                    "resumeCount": 1,
                })
            }
            .to_string();
            write_http_response(&mut stream, "200 OK", "application/json", &response);
        }
        _ if method == "POST" && route == "/api/crawl/clear" => {
            state
                .lock()
                .expect("mock Browser4 state mutex poisoned")
                .crawl_clear_calls += 1;
            write_http_response(
                &mut stream,
                "200 OK",
                "text/plain; charset=utf-8",
                "Cleared 2 terminal crawl tasks.",
            );
        }
        _ if method == "GET" && route.starts_with("/api/crawl/") && route.ends_with("/status") => {
            let task_id = route
                .strip_prefix("/api/crawl/")
                .and_then(|rest| rest.strip_suffix("/status"))
                .unwrap_or_default()
                .to_string();
            state
                .lock()
                .expect("mock Browser4 state mutex poisoned")
                .status_queries
                .push(task_id.clone());
            let response = serde_json::json!({
                "id": task_id,
                "statusCode": 102,
                "pageStatusCode": 102,
                "isDone": false,
                "pagesFound": 0,
                "status": "Processing",
                "error": null,
            })
            .to_string();
            write_http_response(&mut stream, "200 OK", "application/json", &response);
        }
        _ if method == "GET" && route.starts_with("/api/crawl/") && route.ends_with("/result") => {
            let task_id = route
                .strip_prefix("/api/crawl/")
                .and_then(|rest| rest.strip_suffix("/result"))
                .unwrap_or_default()
                .to_string();
            state
                .lock()
                .expect("mock Browser4 state mutex poisoned")
                .result_queries
                .push(task_id.clone());
            // A test-registered custom body wins when present; otherwise the
            // canned OK response below applies.
            let custom = {
                let guard = state.lock().expect("mock Browser4 state mutex poisoned");
                guard.custom_crawl_results.get(&task_id).cloned()
            };
            let response = match custom {
                Some(custom) => custom,
                None => serde_json::json!({
                    "id": task_id,
                    "statusCode": 200,
                    "pageStatusCode": 200,
                    "isDone": true,
                    "status": "OK",
                    "pagesFound": 1,
                    "pages": [
                        {
                            "url": "https://mock.browser4.local/result/page",
                            "title": "Mock Crawled Page",
                            "depth": 0,
                        }
                    ],
                    "error": null,
                })
                .to_string(),
            };
            write_http_response(&mut stream, "200 OK", "application/json", &response);
        }
        // ---- chat REST endpoints ----
        _ if method == "POST" && route == "/api/conversations" => {
            let prompt = String::from_utf8_lossy(&body).trim().to_string();
            state
                .lock()
                .expect("mock Browser4 state mutex poisoned")
                .plain_commands
                .push(prompt);
            // Return a mock AI chat response
            write_http_response(
                &mut stream,
                "200 OK",
                "text/plain; charset=utf-8",
                "Mock chat response for your prompt.",
            );
        }
        _ if method == "POST" && route == "/api/conversations/async" => {
            let prompt = String::from_utf8_lossy(&body).trim().to_string();
            let task_id = {
                let mut guard = state.lock().expect("mock Browser4 state mutex poisoned");
                guard.next_chat_task_id += 1;
                let task_id = format!("chat-task-{}", guard.next_chat_task_id);
                guard
                    .chat_async_submissions
                    .push((prompt.clone(), task_id.clone()));
                guard.plain_commands.push(prompt);
                task_id
            };
            write_http_response(
                &mut stream,
                "200 OK",
                "text/plain; charset=utf-8",
                &format!("\"{}\"", task_id),
            );
        }
        _ if method == "GET" && route.starts_with("/api/conversations/") => {
            let task_id = route
                .strip_prefix("/api/conversations/")
                .unwrap_or_default();
            state
                .lock()
                .expect("mock Browser4 state mutex poisoned")
                .result_queries
                .push(task_id.to_string());
            write_http_response(
                &mut stream,
                "200 OK",
                "text/plain; charset=utf-8",
                &format!("Mock chat result for task {task_id}."),
            );
        }
        // ---- agent cancel REST endpoint ----
        _ if method == "POST" && route.starts_with("/api/commands/") && route.ends_with("/cancel") => {
            let task_id = route
                .strip_prefix("/api/commands/")
                .and_then(|rest| rest.strip_suffix("/cancel"))
                .unwrap_or_default()
                .to_string();
            state
                .lock()
                .expect("mock Browser4 state mutex poisoned")
                .agent_cancel_calls
                .push(task_id.clone());
            let response = serde_json::json!({
                "cancelled": true,
                "message": format!("Task {task_id} cancelled."),
            })
            .to_string();
            write_http_response(&mut stream, "200 OK", "application/json", &response);
        }
        // ---- agent answer REST endpoint (system.askUser) ----
        _ if method == "POST"
            && route.starts_with("/api/commands/")
            && route.ends_with("/answer") =>
        {
            let Some(task_id) = route
                .strip_prefix("/api/commands/")
                .and_then(|rest| rest.strip_suffix("/answer"))
            else {
                write_http_response(&mut stream, "404 Not Found", "text/plain", "not found");
                return;
            };
            let payload = serde_json::from_str::<serde_json::Value>(
                String::from_utf8_lossy(&body).as_ref(),
            )
            .ok()
            .unwrap_or(serde_json::Value::Null);
            let text = payload
                .get("text")
                .and_then(|text| text.as_str())
                .unwrap_or_default()
                .to_string();
            let question_id = payload
                .get("questionId")
                .and_then(|value| value.as_str())
                .map(str::to_string);
            state
                .lock()
                .expect("mock Browser4 state mutex poisoned")
                .agent_answer_calls
                .push((task_id.to_string(), text, question_id.clone()));

            let response = serde_json::json!({
                "taskId": task_id,
                "answered": true,
                "questionId": question_id,
                "reason": "answered",
            })
            .to_string();
            write_http_response(&mut stream, "200 OK", "application/json", &response);
        }
        // ---- agent access-approval REST endpoints (interactive /access, /approve, /deny) ----
        _ if method == "GET" && route.starts_with("/api/agent/") && route.ends_with("/access") => {
            let Some(task_id) = route
                .strip_prefix("/api/agent/")
                .and_then(|rest| rest.strip_suffix("/access"))
            else {
                write_http_response(&mut stream, "404 Not Found", "text/plain", "not found");
                return;
            };
            state
                .lock()
                .expect("mock Browser4 state mutex poisoned")
                .agent_access_calls
                .push(format!("{method} {route}"));
            // A scripted view wins; an unscripted task reports nothing pending, so
            // the session's periodic poll stays quiet unless a test asks for a
            // request to be announced.
            let view = state
                .lock()
                .expect("mock Browser4 state mutex poisoned")
                .agent_access_views
                .get(task_id)
                .cloned()
                .unwrap_or_else(|| {
                    serde_json::json!({
                        "taskId": task_id,
                        "state": "idle",
                        "pending": [],
                        "grants": [],
                        "report": "0 pending request(s), 0 active grant(s)",
                    })
                });
            let response = view.to_string();
            write_http_response(&mut stream, "200 OK", "application/json", &response);
        }
        // ---- agent access decision: POST /api/agent/{task}/access/{request}/{approve|deny} ----
        _ if method == "POST" && route.starts_with("/api/agent/") && route.contains("/access/") => {
            let segments: Vec<&str> = route
                .strip_prefix("/api/agent/")
                .unwrap_or_default()
                .split('/')
                .collect();
            if segments.len() != 4 || segments[1] != "access" {
                write_http_response(&mut stream, "404 Not Found", "text/plain", "not found");
                return;
            }
            let (request_id, action) = (segments[2], segments[3]);
            state
                .lock()
                .expect("mock Browser4 state mutex poisoned")
                .agent_access_calls
                .push(format!("{method} {route}"));
            match (request_id, action) {
                ("req-1", "approve") => {
                    let response = serde_json::json!({
                        "requestId": "req-1",
                        "state": "approved",
                        "effect": "fs.write",
                        "target": "src/generated",
                        "expiresAt": "task-end",
                    })
                    .to_string();
                    write_http_response(&mut stream, "200 OK", "application/json", &response);
                }
                // The real server answers a successful deny with 409 and the
                // decision body (a quirk of `decision()`), not with 200.
                ("req-2", "deny") => {
                    let response = serde_json::json!({
                        "requestId": "req-2",
                        "state": "denied",
                        "effect": "fs.exec",
                        "target": "cargo build",
                        "expiresAt": "task-end",
                    })
                    .to_string();
                    write_http_response(&mut stream, "409 Conflict", "application/json", &response);
                }
                _ => write_http_response(&mut stream, "404 Not Found", "text/plain", "not found"),
            }
        }
        // ---- unified /api/config/{key} REST interface (config get/set/delete) ----
        _ if route.starts_with("/api/config/") => {
            let key = route
                .strip_prefix("/api/config/")
                .unwrap_or_default()
                .to_string();
            let value = path
                .split_once('?')
                .and_then(|(_, query)| query.strip_prefix("value="))
                .map(|v| v.to_string())
                .unwrap_or_default();
            state
                .lock()
                .expect("mock Browser4 state mutex poisoned")
                .config_calls
                .push((method.to_string(), key.clone(), value.clone()));
            let response = match method.as_str() {
                "PUT" => serde_json::json!({
                    "key": key,
                    "configured": null,
                    "default": "8192",
                    "override": value,
                    "effective": value,
                    "unlimited": false,
                }),
                _ => serde_json::json!({
                    "key": key,
                    "configured": null,
                    "default": "8192",
                    "override": null,
                    "effective": "8192",
                    "unlimited": false,
                }),
            }
            .to_string();
            write_http_response(&mut stream, "200 OK", "application/json", &response);
        }
        // ---- aggregated system status panel (doctor status) ----
        ("GET", "/api/system/status") => write_http_response(
            &mut stream,
            "200 OK",
            "application/json",
            r#"{"health":{"status":"UP"},"build":{"version":"4.14.0-mock","buildTime":"2026-08-01T00:00:00Z"},"runtime":{"uptimeSeconds":60,"pid":4242},"llm":{"configured":true},"sessions":{"active":1,"total":2},"browsers":{"running":1},"drivers":{"attached":1},"privacy":{"contexts":1},"plugins":[{"name":"mock-plugin"}],"skills":[{"id":"mock-skill"}],"metrics":{"requests":7},"logs":{"entries":3}}"#,
        ),
        _ => write_http_response(
            &mut stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            "not found",
        ),
    }
}

fn extract_swarm_task_id(route: &str, suffix: &str) -> Option<String> {
    for prefix in ["/api/x/", "/api/swarm/"] {
        if let Some(rest) = route.strip_prefix(prefix) {
            return rest
                .strip_suffix(suffix)
                .map(|value| value.trim_end_matches('/').to_string())
                .filter(|value| !value.is_empty());
        }
    }
    None
}

fn mock_browser_tool_text(
    tool: &str,
    arguments: &serde_json::Value,
    state: &MockBrowser4State,
) -> String {
    match tool {
        "browser_evaluate" => {
            let expression = arguments
                .get("expression")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let target_ref = arguments.get("ref").and_then(|v| v.as_str());
            match (expression, target_ref) {
                ("document.title", None) => "Mock Browser4 Page".to_string(),
                ("element => element.textContent", Some(target)) => {
                    format!("Mock element text for {target}")
                }
                // eval --json regression: a numeric JS result arrives as the text "6"
                ("document.querySelectorAll('a').length", None) => "6".to_string(),
                _ => "mock evaluation result".to_string(),
            }
        }
        "page_url" => "https://mock.browser4.local/current".to_string(),
        "page_title" => "Mock Browser4 Page".to_string(),
        "browser_snapshot" => state
            .custom_browser_snapshot_response
            .clone()
            .unwrap_or_else(|| "mock snapshot".to_string()),
        "browser_tabs" => {
            let action = arguments
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            match action {
                "new" => {
                    r#"{"guid":"mock-tab-guid-1","index":0,"url":"about:blank","title":"Mock Tab"}"#
                        .to_string()
                }
                "list" => {
                    r#"[{"index":0,"guid":"mock-tab-guid-1","url":"about:blank","title":"Mock Tab","active":true}]"#
                        .to_string()
                }
                _ => "mock response for browser_tabs".to_string(),
            }
        }
        "profile_import_list_sources" => {
            r#"{"chrome":[{"directory":"Default","name":"Person 1","userDataDir":"/mock/chrome","profileDir":"/mock/chrome/Default"}],"edge":[],"safari":{}}"#
                .to_string()
        }
        "profile_import_import" => {
            r#"{"importDir":"/mock/imports/chrome-Default-20260825","profileDir":"/mock/imports/chrome-Default-20260825/profile/Default","browser":"chrome","sourceProfile":"chrome:Default","filesCopied":42,"data":["bookmarks","cookies"],"warnings":["Passwords were not imported (disabled by default)."],"nextStep":"browser4-cli open --profile /mock/imports/chrome-Default-20260825/profile/Default"}"#
                .to_string()
        }
        "html_snapshot_algorithms" => serde_json::json!([
            {
                "id": "wpsi",
                "displayName": "Web Page Summary Index",
                "description": "Built-in compressed page summary (WPSI)",
                "version": null,
                "builtin": true,
                "default": true
            },
            {
                "id": "mock-algo",
                "displayName": "Mock Algorithm",
                "description": "A plugin-contributed summary algorithm",
                "version": "1.0.0",
                "builtin": false,
                "default": false
            }
        ])
        .to_string(),
        other => format!("mock response for {other}"),
    }
}

fn mock_command_batch_response(arguments: &serde_json::Value, state: &MockBrowser4State) -> String {
    let mut current_session_id = arguments
        .get("sessionId")
        .and_then(|value| value.as_str())
        .map(str::to_string);
    let mut results = Vec::new();

    for (index, step) in arguments
        .get("steps")
        .and_then(|value| value.as_array())
        .into_iter()
        .flatten()
        .enumerate()
    {
        let op = step
            .get("op")
            .and_then(|value| value.as_str())
            .unwrap_or_default();
        let result = match op {
            "open" => {
                let session_id = current_session_id
                    .clone()
                    .unwrap_or_else(|| "swarm-session-1".to_string());
                let text = if current_session_id.is_some() {
                    format!("Session already open: {session_id}")
                } else {
                    format!("Session opened: {session_id}")
                };
                current_session_id = Some(session_id.clone());
                serde_json::json!({
                    "index": index,
                    "ok": true,
                    "sessionId": session_id,
                    "text": text,
                })
            }
            "close" => {
                current_session_id = None;
                serde_json::json!({
                    "index": index,
                    "ok": true,
                    "text": "Session closed.",
                })
            }
            "tool" => {
                let tool = step
                    .get("tool")
                    .and_then(|value| value.as_str())
                    .unwrap_or_default();
                let step_arguments = step
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| serde_json::json!({}));
                serde_json::json!({
                    "index": index,
                    "ok": true,
                    "text": mock_browser_tool_text(tool, &step_arguments, state),
                })
            }
            "snapshot" => serde_json::json!({
                "index": index,
                "ok": true,
                "pageUrl": "https://mock.browser4.local/current",
                "pageTitle": "Mock Browser4 Page",
                "snapshot": "mock snapshot",
            }),
            "screenshot" => serde_json::json!({
                "index": index,
                "ok": true,
                "screenshot": base64::engine::general_purpose::STANDARD.encode(b"mock screenshot"),
            }),
            _ => serde_json::json!({
                "index": index,
                "ok": false,
                "error": format!("Unsupported batch step op: {op}"),
            }),
        };
        results.push(result);
    }

    serde_json::json!({
        "sessionId": current_session_id,
        "failureCount": results.iter().filter(|result| result["ok"] != serde_json::json!(true)).count(),
        "stoppedOnError": false,
        "results": results,
    })
    .to_string()
}

fn read_http_request(stream: &mut TcpStream) -> Option<(String, String, Vec<u8>)> {
    stream.set_read_timeout(Some(Duration::from_secs(2))).ok();

    let mut buffer = Vec::new();
    let mut content_length = 0usize;
    let mut header_end = None;
    let mut empty_read_attempts = 0u32;
    const MAX_EMPTY_READ_ATTEMPTS: u32 = 200; // 2 s with 10 ms sleep per attempt

    loop {
        let mut chunk = [0u8; 4096];
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                empty_read_attempts = 0;
                buffer.extend_from_slice(&chunk[..n]);
            }
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                if buffer.is_empty() {
                    empty_read_attempts += 1;
                    if empty_read_attempts >= MAX_EMPTY_READ_ATTEMPTS {
                        eprintln!(
                            "[read_http_request] giving up after {MAX_EMPTY_READ_ATTEMPTS} empty reads"
                        );
                        return None;
                    }
                    thread::sleep(Duration::from_millis(10));
                    continue;
                }
                continue;
            }
            Err(_) => return None,
        }

        if header_end.is_none() {
            header_end = buffer.windows(4).position(|window| window == b"\r\n\r\n");
            if let Some(end) = header_end {
                let headers = String::from_utf8_lossy(&buffer[..end]);
                content_length = headers
                    .lines()
                    .find_map(|line| {
                        line.split_once(':').and_then(|(name, value)| {
                            if name.eq_ignore_ascii_case("Content-Length") {
                                value.trim().parse::<usize>().ok()
                            } else {
                                None
                            }
                        })
                    })
                    .unwrap_or(0);
            }
        }

        if let Some(end) = header_end {
            let total_length = end + 4 + content_length;
            if buffer.len() >= total_length {
                break;
            }
        }
    }

    let end = header_end?;
    let headers = String::from_utf8_lossy(&buffer[..end]);
    let request_line = headers.lines().next()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let body_start = end + 4;
    let body_end = body_start + content_length;
    let body = buffer.get(body_start..body_end)?.to_vec();

    Some((method, path, body))
}

fn write_http_response(stream: &mut TcpStream, status: &str, content_type: &str, body: &str) {
    let response = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        status,
        content_type,
        body.len(),
        body
    );
    if let Err(e) = stream.write_all(response.as_bytes()) {
        eprintln!("[write_http_response] failed to write response (status={status}): {e}");
    }
    // Best-effort flush: ignore errors since the connection is about to close.
    let _ = stream.flush();
}

// ---------------------------------------------------------------------------
// Unit tests for internal HTTP helpers
// ---------------------------------------------------------------------------

/// Validate `read_http_request` and `write_http_response` core behaviours.
///
/// These tests use real TCP sockets to exercise the read/write helpers under
/// conditions that the mock-server scenarios depend on.  They run once at
/// startup (after coverage checks) and panic on failure so regressions are
/// caught before any scenario runs.
fn verify_internal_http_helpers() {
    // ── round-trip: write a request, read it back ──────────────────────
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind for http helper test");
    let port = listener.local_addr().unwrap().port();

    let client_thread = thread::spawn(move || {
        let mut stream =
            TcpStream::connect(format!("127.0.0.1:{port}")).expect("connect for http helper test");
        // Write a minimal POST request with a JSON body.
        let body = r#"{"tool":"open_session","arguments":{"url":"https://example.com"}}"#;
        let request = format!(
            "POST /mcp/call-tool HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(request.as_bytes()).expect("write request");
        // Read back the response to drain it.
        let mut buf = vec![0u8; 4096];
        let _ = stream.read(&mut buf);
    });

    let (mut server_stream, _) = listener.accept().expect("accept for http helper test");
    let parsed = read_http_request(&mut server_stream)
        .expect("read_http_request should parse a well-formed request");
    assert_eq!(parsed.0, "POST", "method mismatch");
    assert_eq!(parsed.1, "/mcp/call-tool", "path mismatch");
    let parsed_body = String::from_utf8(parsed.2).expect("body is valid UTF-8");
    assert!(
        parsed_body.contains("open_session"),
        "body should contain open_session, got: {parsed_body}"
    );

    // Send a response back so the client thread can finish.
    write_http_response(
        &mut server_stream,
        "200 OK",
        "application/json",
        r#"{"ok":true}"#,
    );
    drop(server_stream);
    client_thread.join().expect("client thread should finish");

    // ── empty stream returns None ─────────────────────────────────────
    let listener2 = TcpListener::bind("127.0.0.1:0").expect("bind for empty-stream test");
    let port2 = listener2.local_addr().unwrap().port();

    let client_thread2 = thread::spawn(move || {
        let _stream = TcpStream::connect(format!("127.0.0.1:{port2}"))
            .expect("connect for empty-stream test");
        // Immediately drop the stream — server sees EOF / WouldBlock then EOF.
    });

    let (mut server_stream2, _) = listener2.accept().expect("accept for empty-stream test");
    // Wait a bit for the client to close.
    thread::sleep(Duration::from_millis(50));
    let result = read_http_request(&mut server_stream2);
    assert!(
        result.is_none(),
        "read_http_request should return None for an empty/closed stream, got: {result:?}"
    );
    // Should not hang — we hit the max-empty-read-attempts path.

    drop(server_stream2);
    client_thread2
        .join()
        .expect("client thread 2 should finish");
}

// ---------------------------------------------------------------------------
// Browser4 backend service readiness
// ---------------------------------------------------------------------------

fn wait_for_health(base_url: &str, timeout_ms: u64) -> Result<(), String> {
    let health_url = format!("{}/actuator/health", base_url.trim_end_matches('/'));
    let tools_url = format!("{}/mcp/tools", base_url.trim_end_matches('/'));
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()
        .expect("reqwest blocking client build failed");

    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut last_error = String::from("unknown");

    while Instant::now() < deadline {
        match client.get(&health_url).send() {
            Ok(resp) => {
                let body = resp.text().unwrap_or_default();
                if body.contains("\"status\":\"UP\"") {
                    match client.get(&tools_url).send() {
                        Ok(tools_resp) => {
                            let tools_body = tools_resp.text().unwrap_or_default();
                            if tools_body.contains("open_session")
                                && tools_body.contains("browser_navigate")
                            {
                                return Ok(());
                            }
                            last_error = format!("MCP tools endpoint not ready: {tools_body}");
                        }
                        Err(e) => {
                            last_error = format!("MCP tools endpoint not ready: {e}");
                        }
                    }
                } else {
                    last_error = body;
                }
            }
            Err(e) => last_error = e.to_string(),
        }
        thread::sleep(Duration::from_secs(1));
    }

    Err(format!(
        "Browser4 did not become healthy within {}ms. Last response: {}",
        timeout_ms, last_error
    ))
}

fn is_browser4_healthy_now(base_url: &str) -> bool {
    let health_url = format!("{}/actuator/health", base_url.trim_end_matches('/'));
    let client = match reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
    {
        Ok(client) => client,
        Err(_) => return false,
    };

    match client.get(&health_url).send() {
        Ok(resp) => resp
            .text()
            .map(|body| body.contains("\"status\":\"UP\""))
            .unwrap_or(false),
        Err(_) => false,
    }
}

/// Check whether the running backend reports the file-backed test LLM via
/// `/api/doctor/llm-status`. Older or misconfigured backends return false, in
/// which case the mock-LLM scenario is skipped with a warning instead of
/// silently using a real LLM.
fn backend_supports_file_backed_mock_llm(base_url: &str) -> bool {
    let url = format!(
        "{}/api/doctor/llm-status",
        base_url.trim_end_matches('/')
    );
    let client = match reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
    {
        Ok(client) => client,
        Err(_) => return false,
    };

    let response = match client.get(&url).send() {
        Ok(response) => response,
        Err(_) => return false,
    };
    if !response.status().is_success() {
        return false;
    }
    let body = match response.text() {
        Ok(body) => body,
        Err(_) => return false,
    };
    let status: serde_json::Value = match serde_json::from_str(&body) {
        Ok(status) => status,
        Err(_) => return false,
    };
    status
        .get("detectedVia")
        .and_then(|value| value.as_str())
        == Some("test_file_backed")
}

// ---------------------------------------------------------------------------
// CLI runner
// ---------------------------------------------------------------------------

struct CliRunResult {
    stdout: String,
    stderr: String,
    exit_code: i32,
}

#[derive(Clone, Debug, serde::Serialize)]
struct TimedStep {
    name: String,
    duration_secs: f64,
    #[serde(skip)]
    duration: Duration,
}

impl TimedStep {
    fn new(name: impl Into<String>, duration: Duration) -> Self {
        Self {
            name: name.into(),
            duration_secs: duration.as_secs_f64(),
            duration,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize)]
struct TimingReport {
    name: String,
    duration_secs: f64,
    #[serde(skip)]
    total: Duration,
    steps: Vec<TimedStep>,
}

impl TimingReport {
    fn new(name: impl Into<String>, total: Duration, steps: Vec<TimedStep>) -> Self {
        Self {
            name: name.into(),
            duration_secs: total.as_secs_f64(),
            total,
            steps,
        }
    }
}

#[derive(Clone, Debug, serde::Serialize)]
struct FailureDetail {
    phase: String,
    expected: String,
    actual: String,
    message: String,
}

#[derive(Clone, Debug)]
struct ScenarioOutcome {
    report: TimingReport,
    failures: Vec<FailureDetail>,
    /// Why the scenario did not run, when it was deliberately skipped before its
    /// setup (see [scenarios::SAME_HOST_ONLY_SCENARIOS]).
    skipped: Option<&'static str>,
}

type CleanupJoinHandle = JoinHandle<Result<Vec<TimedStep>, String>>;

impl ScenarioOutcome {
    fn passed(&self) -> bool {
        self.failures.is_empty()
    }

    /// A deliberate, reported skip: nothing ran, nothing failed.
    fn skipped(reason: &'static str, report: TimingReport) -> Self {
        ScenarioOutcome {
            report,
            failures: Vec::new(),
            skipped: Some(reason),
        }
    }

    /// The scenario ran to completion (successfully or not).
    fn ran(report: TimingReport, failures: Vec<FailureDetail>) -> Self {
        ScenarioOutcome {
            report,
            failures,
            skipped: None,
        }
    }
}

/// Context for running CLI commands in isolation.
#[derive(Clone)]
struct E2ECtx {
    fixture_base_url: String,
    /// Port slot shared with the fixture server; the cross-origin frame
    /// scenario publishes the `127.0.0.2` listener's port through it (see
    /// [`FixturePages::cross_origin_port`]).
    cross_origin_port: Arc<Mutex<Option<u16>>>,
    /// How many times the download fixture attachment has been fetched by the
    /// browser (see [`FixturePages::download_requests`]).
    download_requests: Arc<AtomicUsize>,
    /// `true` when the Browser4 service (and therefore its browser) runs on
    /// another host, e.g. the Docker image in CI.  Files the browser writes —
    /// downloads in particular — then land on the service host's filesystem and
    /// are not observable here, so scenarios that inspect such files must say
    /// what they can still verify instead.
    external_service: bool,
    /// `true` when the Browser4 service shares a host with this test process —
    /// i.e. the service reaches this harness over loopback.  Scenarios that need
    /// to hand the backend a listener of their own (an attached browser, a local
    /// port) require this; see [scenarios::SAME_HOST_ONLY_SCENARIOS].
    ///
    /// Inferred from `BROWSER4_E2E_FIXTURE_HOST`, the one knob the harness sets
    /// when the service runs elsewhere: a remote service would otherwise receive
    /// `127.0.0.1` fixture URLs that only point at itself.
    service_on_same_host: bool,
    browser4_base_url: String,
    invocation_dir: PathBuf,
    use_maven_startup: bool,
    workspace_dir: PathBuf,
    state_dir: PathBuf,
    runtime_dir: PathBuf,
    upload_file_path: PathBuf,
    step_timings: Vec<TimedStep>,
    /// Extra environment variables to set for every CLI child process.
    extra_env: Vec<(String, String)>,
    /// `true` once a CLI-managed Browser4 backend has been started in this
    /// test process. The backend JVM's working directory lives inside
    /// `runtime_dir` (the CLI spawns it from the installed runtime), and on
    /// Linux/macOS deleting that directory while the JVM is running orphans
    /// its cwd: every later `ProcessBuilder` launch then fails with
    /// `posix_spawn failed, error: 2 (No such file or directory)` (JDK 21+
    /// spawn mechanism). `reset_cli_artifacts` must therefore keep
    /// `runtime_dir` intact once a local backend may be running from it.
    backend_cwd_in_runtime_dir: bool,
}

impl E2ECtx {
    fn set_env(&mut self, key: &str, value: &str) {
        self.extra_env.retain(|(k, _)| k != key);
        self.extra_env.push((key.to_string(), value.to_string()));
    }

    /// Remove an environment variable override previously applied via
    /// [set_env], restoring the inherited value for later scenarios.
    fn unset_env(&mut self, key: &str) {
        self.extra_env.retain(|(k, _)| k != key);
    }
}

impl E2ECtx {
    fn interactive_url(&self) -> String {
        format!("{}{}", self.fixture_base_url, INTERACTIVE_PATH)
    }

    fn other_url(&self) -> String {
        format!("{}{}", self.fixture_base_url, OTHER_PATH)
    }

    fn form_url(&self) -> String {
        format!("{}{}", self.fixture_base_url, FORM_PATH)
    }

    fn mouse_url(&self) -> String {
        format!("{}{}", self.fixture_base_url, MOUSE_PATH)
    }

    fn keyboard_url(&self) -> String {
        format!("{}{}", self.fixture_base_url, KEYBOARD_PATH)
    }

    fn drag_url(&self) -> String {
        format!("{}{}", self.fixture_base_url, DRAG_PATH)
    }

    fn network_url(&self) -> String {
        format!("{}{}", self.fixture_base_url, NETWORK_PATH)
    }

    fn download_url(&self) -> String {
        format!("{}{}", self.fixture_base_url, DOWNLOAD_PATH)
    }

    fn frame_switch_url(&self) -> String {
        format!("{}{}", self.fixture_base_url, FRAME_PATH)
    }

    fn frame_cross_url(&self) -> String {
        format!("{}{}", self.fixture_base_url, FRAME_CROSS_PATH)
    }

    /// The console serialization probe page (see `console-probe-fixture.html`).
    fn console_probe_url(&self) -> String {
        format!("{}{}", self.fixture_base_url, CONSOLE_PROBE_PATH)
    }

    /// The device-metrics probe page (see `emulation-fixture.html`).
    fn emulation_url(&self) -> String {
        format!("{}{}", self.fixture_base_url, EMULATION_PATH)
    }

    /// The experience-replay fixture.  `nonce` makes the query this page expects
    /// unique per run, so a replay that merely guessed cannot pass.
    fn experience_url(&self, nonce: &str) -> String {
        format!("{}{}?nonce={}", self.fixture_base_url, EXPERIENCE_PATH, nonce)
    }

    /// The formats fixture: article body + nav noise, a table, three repeated
    /// cards with `data-*` attributes, an image without `alt`, and internal plus
    /// external links.
    fn formats_url(&self) -> String {
        format!("{}{}", self.fixture_base_url, FORMATS_PATH)
    }

    /// A slow fixture URL (served after a fixed delay) used to hold browser
    /// slots in the swarm concurrency scenario.
    fn slow_url(&self, i: usize) -> String {
        format!("{}/slow/{}", self.fixture_base_url, i)
    }

    fn clear_step_timings(&mut self) {
        self.step_timings.clear();
    }

    fn record_step(&mut self, name: impl Into<String>, duration: Duration) {
        self.step_timings.push(TimedStep::new(name, duration));
    }

    fn take_step_timings(&mut self) -> Vec<TimedStep> {
        std::mem::take(&mut self.step_timings)
    }
}

struct E2ETestResources {
    _temp_dir: tempfile::TempDir,
    _fixture: FixtureServer,
    /// `true` when the Browser4 service was provided externally via
    /// `BROWSER4_E2E_SERVICE_URL`. In this mode the suite never starts or
    /// restarts the server process.
    external_service: bool,
    /// Tracks whether this harness has already started the local Browser4
    /// server on `ctx.browser4_base_url`. Once started, later scenarios may
    /// legitimately reuse the same healthy process without reprinting startup
    /// diagnostics.
    local_browser4_started: bool,
    /// True once a file-backed mock-LLM scenario has (re)started the backend
    /// with `BROWSER4_TEST_LLM_RESPONSE_DIR` set. Subsequent mock-LLM
    /// scenarios can reuse that backend without another restart.
    file_backed_llm_backend_ready: bool,
    /// Deferred Browser4 cleanup running in the background, if any.
    pending_cleanup: Option<(String, CleanupJoinHandle)>,
    ctx: E2ECtx,
}

impl E2ETestResources {
    fn ensure_browser4(&mut self) -> Vec<TimedStep> {
        let mut steps = Vec::new();
        if self.external_service {
            let started_at = Instant::now();
            wait_for_health(&self.ctx.browser4_base_url, 120_000)
                .expect("Browser4 did not become healthy in time");
            steps.push(TimedStep::new(
                "browser4 service ready wait (external)",
                started_at.elapsed(),
            ));
            return steps;
        }

        let was_healthy_before = is_browser4_healthy_now(&self.ctx.browser4_base_url);
        let started_at = Instant::now();
        // Use the retry path so that transient Chrome-launch failures don't
        // abort the entire suite.  "failed to launch browser" is classified as a
        // known transient retryable failure (is_transient_retryable_failure).
        let startup_result = run_cli_process_with_retry(
            &self.ctx,
            &[
                "open",
                &self.ctx.interactive_url(),
                OPEN_PROFILE_MODE_ARG,
                OPEN_INTERACT_LEVEL_ARG,
            ],
        );
        let startup_log_hint = format_browser4_startup_log_hint(&startup_result.stderr);
        let started_via_maven = startup_result
            .stderr
            .contains("Starting server via Maven spring-boot:run");
        let expect_maven_startup = self.ctx.use_maven_startup;
        assert_eq!(
            startup_result.exit_code, 0,
            "Expected CLI-managed Browser4 startup to succeed.{}\nstdout:>>>\n{}\n<<<\n\nstderr:>>>\n{}\n<<<\n",
            startup_log_hint, startup_result.stdout, startup_result.stderr,
        );
        if !self.local_browser4_started {
            if !was_healthy_before {
                if expect_maven_startup {
                    assert!(
                        started_via_maven,
                        "Expected local e2e startup to use Maven spring-boot:run when {USE_MAVEN_STARTUP_ENV}=true.{}\nstdout:>>>\n\n{}\n<<<\nstderr:>>>\n{}\n<<<\n",
                        startup_log_hint,
                        startup_result.stdout,
                        startup_result.stderr,
                    );
                } else {
                    assert!(
                        !started_via_maven,
                        "Expected local e2e startup to default to jar fallback (set {USE_MAVEN_STARTUP_ENV}=true to opt in to Maven).{}\nstdout:>>>\n\n{}\n<<<\nstderr:>>>\n{}\n<<<\n",
                        startup_log_hint,
                        startup_result.stdout,
                        startup_result.stderr,
                    );
                    // Note: Browser4 root-search diagnostics were intentionally
                    // removed (the eprintln! in find_browser4_root_from was a
                    // stray debug log). The root search is still anchored to
                    // ROOT_SEARCH_START_DIR_ENV — verified implicitly by the
                    // server reaching the ready state below.
                }
                assert!(
                    startup_result.stderr.contains("Server ready"),
                    "Expected startup diagnostics to include 'Server ready' message.{}\nstdout:>>>\n\n{}\n<<<\nstderr:>>>\n{}\n<<<\n",
                    startup_log_hint,
                    startup_result.stdout,
                    startup_result.stderr,
                );
            }
            self.local_browser4_started = true;
            // The backend JVM runs with its working directory inside
            // runtime_dir; record that so reset_cli_artifacts does not
            // delete the live cwd (see E2ECtx.backend_cwd_in_runtime_dir).
            self.ctx.backend_cwd_in_runtime_dir = true;
            let step_name = if started_via_maven {
                "browser4 cli startup trigger"
            } else {
                "browser4 cli readiness probe"
            };
            steps.push(TimedStep::new(step_name, started_at.elapsed()));
        } else {
            if started_via_maven {
                assert!(
                    startup_result.stderr.contains("Browser4 startup log:"),
                    "Expected startup diagnostics to include the Browser4 startup log path when Browser4 restarts.{}\nstdout:>>>\n\n{}\n<<<\nstderr:>>>\n{}\n<<<\n",
                    startup_log_hint,
                    startup_result.stdout,
                    startup_result.stderr,
                );
                steps.push(TimedStep::new(
                    "browser4 cli startup trigger",
                    started_at.elapsed(),
                ));
            } else {
                steps.push(TimedStep::new(
                    "browser4 cli readiness probe",
                    started_at.elapsed(),
                ));
            }
        }

        let started_at = Instant::now();
        wait_for_health(&self.ctx.browser4_base_url, 120_000).unwrap_or_else(|error| {
            panic!(
                "Browser4 did not become healthy in time.{}\nhealth error: {}\nstartup stdout:\n{}\nstartup stderr:\n{}",
                startup_log_hint,
                error,
                startup_result.stdout,
                startup_result.stderr,
            )
        });
        steps.push(TimedStep::new(
            "browser4 service ready wait",
            started_at.elapsed(),
        ));

        // println!("end ensuring browser4");

        steps
    }

    fn restart_browser4(&mut self) -> Vec<TimedStep> {
        let mut steps = Vec::new();
        // Kill any lingering Chrome processes from the previous server before
        // starting a fresh one.  Without this, the new Java server may see
        // stale BrowserProtocol browser contexts, leading to intermittent
        // "Cannot find context with specified id" errors.
        // Ownership-scoped: only this checkout's backends/browsers are swept, so
        // a neighbouring checkout's e2e run (or agent task) keeps running
        // (issue #640).
        let cleanup_started_at = Instant::now();
        stop_owned_browser4_servers_forcibly();
        self.local_browser4_started = false;
        steps.push(TimedStep::new(
            "browser4 pre-restart cleanup",
            cleanup_started_at.elapsed(),
        ));
        steps.extend(self.ensure_browser4());
        steps
    }

    fn join_pending_cleanup_if_any(&mut self) -> Result<Vec<TimedStep>, String> {
        let Some((origin, handle)) = self.pending_cleanup.take() else {
            return Ok(Vec::new());
        };

        let started_at = Instant::now();
        let mut steps = vec![TimedStep::new(
            format!("wait for async cleanup from {origin}"),
            started_at.elapsed(),
        )];

        let cleanup_result = handle
            .join()
            .map_err(|payload| panic_payload_to_string(payload.as_ref()))
            .map_err(|error| format!("Async Browser4 cleanup from '{origin}' panicked: {error}"))?;

        match cleanup_result {
            Ok(mut cleanup_steps) => {
                if !self.external_service {
                    self.local_browser4_started = true;
                }
                steps.append(&mut cleanup_steps);
                Ok(steps)
            }
            Err(error) => Err(format!(
                "Async Browser4 cleanup from '{origin}' failed:\n{error}"
            )),
        }
    }
}

/// Run `browser4-cli --server=<url> <args...>` in the workspace dir with the isolated state dir.
fn run_cli_process(ctx: &E2ECtx, args: &[&str]) -> CliRunResult {
    run_cli_process_internal(ctx, args, None, false)
}

fn extract_browser4_startup_log_path(stderr: &str) -> Option<&str> {
    // Check the legacy format (cold start success) and the failure format.
    for prefix in &["Browser4 startup log:", "Startup log:"] {
        if let Some(path) = stderr.lines().find_map(|line| {
            line.trim()
                .strip_prefix(*prefix)
                .map(str::trim)
                .filter(|path| !path.is_empty())
        }) {
            return Some(path);
        }
    }
    // Also try the new failure format: "📄 Browser4 startup log\n  Path: ..."
    let mut lines = stderr.lines();
    while let Some(line) = lines.next() {
        if line.contains("📄 Browser4 startup log") {
            if let Some(next_line) = lines.next() {
                if let Some(path) = next_line.trim().strip_prefix("Path:") {
                    let trimmed = path.trim();
                    if !trimmed.is_empty() {
                        return Some(trimmed);
                    }
                }
            }
        }
    }
    None
}

fn format_browser4_startup_log_hint(stderr: &str) -> String {
    extract_browser4_startup_log_path(stderr)
        .map(|path| format!("\nStartup log: {path}"))
        .unwrap_or_default()
}

fn run_cli_process_with_live_output(ctx: &E2ECtx, args: &[&str]) -> CliRunResult {
    run_cli_process_internal(ctx, args, None, true)
}

fn run_cli_process_with_stdin(
    ctx: &E2ECtx,
    args: &[&str],
    stdin_payload: Option<&str>,
) -> CliRunResult {
    run_cli_process_internal(ctx, args, stdin_payload, false)
}

fn run_cli_process_internal(
    ctx: &E2ECtx,
    args: &[&str],
    stdin_payload: Option<&str>,
    stream_output: bool,
) -> CliRunResult {
    let server_arg = format!("--server={}", ctx.browser4_base_url);
    let mut full_args: Vec<&str> = vec![server_arg.as_str()];
    if ctx.use_maven_startup {
        full_args.push(USE_MAVEN_STARTUP_FLAG);
    }
    full_args.extend_from_slice(args);

    let mut command = Command::new(cli_binary());
    command
        .args(&full_args)
        .current_dir(&ctx.workspace_dir)
        .env("BROWSER4_CLI_STATE_DIR", &ctx.state_dir)
        .env("BROWSER4_RUNTIME_DIR", &ctx.runtime_dir)
        // Point the AI-agent skills install (~/.agents/skills) at a temp dir
        // so install/upgrade scenarios never touch the real user home.
        // Scenarios may override this via ctx.set_env.
        .env(
            "BROWSER4_AGENTS_SKILLS_DIR",
            ctx.workspace_dir.join("agents-skills"),
        )
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    // Always anchor Browser4.jar root search to the CLI launch directory,
    // not the isolated temporary workspace used for test artifacts.
    command.env(ROOT_SEARCH_START_DIR_ENV, &ctx.invocation_dir);

    // Apply scenario-specific extra env vars (e.g. BROWSER4_RELEASES_BASE_URL).
    for (key, value) in &ctx.extra_env {
        command.env(key, value);
    }

    let output = if let Some(payload) = stdin_payload {
        let mut child = command
            .stdin(Stdio::piped())
            .spawn()
            .expect("failed to spawn browser4-cli process");
        child
            .stdin
            .as_mut()
            .expect("stdin pipe should be available")
            .write_all(payload.as_bytes())
            .expect("failed to write stdin payload");
        drop(child.stdin.take());
        wait_for_cli_output(child, &full_args, stream_output)
    } else {
        let child = command
            .stdin(Stdio::null())
            .spawn()
            .expect("failed to spawn browser4-cli process");
        wait_for_cli_output(child, &full_args, stream_output)
    };

    CliRunResult {
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        exit_code: output.status.code().unwrap_or(-1),
    }
}

fn wait_for_cli_output(
    mut child: Child,
    full_args: &[&str],
    stream_output: bool,
) -> std::process::Output {
    let stdout_handle = spawn_output_collector(
        child
            .stdout
            .take()
            .expect("stdout pipe should be available"),
        "stdout",
        stream_output,
    );
    let stderr_handle = spawn_output_collector(
        child
            .stderr
            .take()
            .expect("stderr pipe should be available"),
        "stderr",
        stream_output,
    );
    let timeout = cli_process_timeout(full_args);
    let started_at = Instant::now();
    let mut next_progress_log_at = Duration::from_secs(15);

    let status = loop {
        if let Some(status) = child
            .try_wait()
            .expect("failed to inspect browser4-cli process")
        {
            break status;
        }

        let elapsed = started_at.elapsed();
        if elapsed >= timeout {
            let _ = child.kill();
            let status = child
                .wait()
                .expect("failed to wait for timed out browser4-cli process");
            let mut stdout = finish_output_collector(stdout_handle, "stdout", full_args);
            let mut stderr = finish_output_collector(stderr_handle, "stderr", full_args);
            if !stderr.ends_with('\n') && !stderr.is_empty() {
                stderr.push('\n');
            }
            stderr.push_str(&format!(
                "Timed out after {}s waiting for browser4-cli command: {}\n",
                timeout.as_secs(),
                full_args.join(" ")
            ));
            return std::process::Output {
                status,
                stdout: std::mem::take(&mut stdout).into_bytes(),
                stderr: std::mem::take(&mut stderr).into_bytes(),
            };
        }

        if stream_output && elapsed >= next_progress_log_at {
            eprintln!(
                "[browser4-cli wait] still running after {}s: {}",
                elapsed.as_secs(),
                full_args.join(" ")
            );
            next_progress_log_at += Duration::from_secs(15);
        }

        thread::sleep(Duration::from_millis(200));
    };

    let stdout = finish_output_collector(stdout_handle, "stdout", full_args);
    let stderr = finish_output_collector(stderr_handle, "stderr", full_args);
    let session_suffix = extract_session_id_from_cli_output(&stdout)
        .map(|session_id| format!(" | sessionId={session_id}"))
        .unwrap_or_default();

    println!(
        "browser4-cli command completed in {}s with exit code {}: {}{}",
        started_at.elapsed().as_secs(),
        status.code().unwrap_or(-1),
        full_args.join(" "),
        session_suffix
    );

    std::process::Output {
        status,
        stdout: stdout.into_bytes(),
        stderr: stderr.into_bytes(),
    }
}

fn extract_session_id_from_cli_output(stdout: &str) -> Option<String> {
    ["Session opened:", "Session already open:"]
        .into_iter()
        .find_map(|prefix| {
            stdout
                .lines()
                .find_map(|line| line.trim().strip_prefix(prefix))
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        })
}

struct OutputCollector {
    handle: JoinHandle<()>,
    buffer: Arc<Mutex<String>>,
}

fn spawn_output_collector<R>(
    reader: R,
    stream_name: &'static str,
    stream_output: bool,
) -> OutputCollector
where
    R: Read + Send + 'static,
{
    let buffer = Arc::new(Mutex::new(String::new()));
    let buffer_for_thread = Arc::clone(&buffer);

    let handle = thread::spawn(move || {
        let mut reader = BufReader::new(reader);
        let mut line = String::new();

        loop {
            line.clear();
            let bytes_read = reader
                .read_line(&mut line)
                .expect("failed to read browser4-cli child output");
            if bytes_read == 0 {
                break;
            }

            if stream_output {
                match stream_name {
                    "stderr" => eprint!("[browser4-cli stderr] {line}"),
                    _ => print!("[browser4-cli stdout] {line}"),
                }
            }

            buffer_for_thread
                .lock()
                .expect("output collector buffer lock poisoned")
                .push_str(&line);
        }
    });

    OutputCollector { handle, buffer }
}

fn finish_output_collector(
    collector: OutputCollector,
    stream_name: &str,
    full_args: &[&str],
) -> String {
    let started_at = Instant::now();
    while !collector.handle.is_finished() && started_at.elapsed() < OUTPUT_COLLECTOR_DRAIN_TIMEOUT {
        thread::sleep(Duration::from_millis(25));
    }

    if collector.handle.is_finished() {
        collector
            .handle
            .join()
            .unwrap_or_else(|_| panic!("failed to join browser4-cli {stream_name} collector"));
        return collector
            .buffer
            .lock()
            .expect("output collector buffer lock poisoned")
            .clone();
    }

    let mut output = collector
        .buffer
        .lock()
        .expect("output collector buffer lock poisoned")
        .clone();
    if !output.ends_with('\n') && !output.is_empty() {
        output.push('\n');
    }
    output.push_str(&format!(
        "[test harness] Timed out draining browser4-cli {stream_name} after process exit for command: {}\n",
        full_args.join(" ")
    ));
    output
}

fn cli_process_timeout(full_args: &[&str]) -> Duration {
    if let Ok(raw) = std::env::var("BROWSER4_E2E_CLI_TIMEOUT_SECS") {
        if let Ok(seconds) = raw.trim().parse::<u64>() {
            if seconds > 0 {
                return Duration::from_secs(seconds);
            }
        }
    }

    if full_args.iter().any(|arg| *arg == "list") {
        Duration::from_secs(240)
    } else if full_args.iter().any(|arg| *arg == "--wait") {
        // `swarm query --wait` polls until all jobs reach a terminal state,
        // up to the CLI's own 5-minute cap (main.rs wait_for_swarm_jobs
        // max_wait = 300 s). The harness must not kill the command before the
        // CLI gives up: with a small privacy context pool, concurrent swarm
        // jobs legitimately wait through 30-44 s retry delays, and a tighter
        // harness timeout turns a valid run into a false failure.
        Duration::from_secs(300)
    } else {
        Duration::from_secs(120)
    }
}

fn truncate_timing_label(text: &str, max_chars: usize) -> String {
    let char_count = text.chars().count();
    if char_count <= max_chars {
        return text.to_string();
    }

    let mut truncated = text
        .chars()
        .take(max_chars.saturating_sub(1))
        .collect::<String>();
    truncated.push('…');
    truncated
}

fn render_timing_arg(arg: &str) -> String {
    if arg.chars().any(char::is_whitespace) || arg.contains('"') || arg.contains('\'') {
        format!("{arg:?}")
    } else {
        arg.to_string()
    }
}

fn format_cli_step_label(args: &[&str], stdin_payload: bool, expects_failure: bool) -> String {
    let rendered = args
        .iter()
        .map(|arg| render_timing_arg(arg))
        .collect::<Vec<_>>()
        .join(" ");
    let mut label = String::from("cli ");
    if expects_failure {
        label.push_str("(expect failure) ");
    }
    label.push_str(&truncate_timing_label(&rendered, 120));
    if stdin_payload {
        label.push_str(" [stdin]");
    }
    label
}

fn format_eval_step_label(expression: &str) -> String {
    format!("cli eval {}", truncate_timing_label(expression.trim(), 96))
}

fn run_checked_cli_process(ctx: &E2ECtx, args: &[&str]) -> CliRunResult {
    let result = run_cli_process_with_retry(ctx, args);
    assert_eq!(
        result.exit_code, 0,
        "Command {:?} failed (exit={}):\nstdout:>>>\n{}\n<<<\nstderr:>>>\n{}\n<<<",
        args, result.exit_code, result.stdout, result.stderr
    );
    result
}

fn run_checked_cli_process_with_stdin(
    ctx: &E2ECtx,
    args: &[&str],
    stdin_payload: &str,
) -> CliRunResult {
    let result = run_cli_process_with_retry_and_stdin(ctx, args, stdin_payload);
    assert_eq!(
        result.exit_code, 0,
        "Command {:?} failed (exit={}):\nstdout:>>>\n{}\n<<<\nstderr:>>>\n{}\n<<<",
        args, result.exit_code, result.stdout, result.stderr
    );
    result
}

fn run_checked_cli_process_expecting_failure(
    ctx: &E2ECtx,
    args: &[&str],
    pattern: &str,
) -> CliRunResult {
    let result = run_cli_process_with_retry(ctx, args);
    assert_ne!(
        result.exit_code, 0,
        "Expected command {:?} to fail, but it exited with 0.\nstdout:>>>\n{}\n<<<\nstderr:>>>\n{}\n<<<",
        args, result.stdout, result.stderr
    );
    let combined = format!("{}\n{}", result.stdout, result.stderr);
    assert!(
        combined.contains(pattern),
        "Expected output to contain '{pattern}', but got:\n{combined}"
    );
    result
}

/// Run a command, asserting it succeeds (exit code 0).
fn run_command<'a>(ctx: &mut E2ECtx, args: &[&'a str]) -> CliRunResult {
    let started_at = Instant::now();
    let result = run_checked_cli_process(ctx, args);
    ctx.record_step(
        format_cli_step_label(args, false, false),
        started_at.elapsed(),
    );
    result
}

fn run_command_with_stdin(ctx: &mut E2ECtx, args: &[&str], stdin_payload: &str) -> CliRunResult {
    let started_at = Instant::now();
    let result = run_checked_cli_process_with_stdin(ctx, args, stdin_payload);
    ctx.record_step(
        format_cli_step_label(args, true, false),
        started_at.elapsed(),
    );
    result
}

/// Run a command, asserting it fails (exit code != 0) and that the combined
/// stdout+stderr contains `pattern`.
fn run_command_expecting_failure(ctx: &mut E2ECtx, args: &[&str], pattern: &str) -> CliRunResult {
    let started_at = Instant::now();
    let result = run_checked_cli_process_expecting_failure(ctx, args, pattern);
    ctx.record_step(
        format_cli_step_label(args, false, true),
        started_at.elapsed(),
    );
    result
}

fn run_command_allowing_failure<'a>(ctx: &mut E2ECtx, args: &[&'a str]) -> CliRunResult {
    let started_at = Instant::now();
    let result = run_cli_process_with_retry(ctx, args);
    ctx.record_step(
        format_cli_step_label(args, false, result.exit_code != 0),
        started_at.elapsed(),
    );
    result
}

fn run_cli_process_with_retry(ctx: &E2ECtx, args: &[&str]) -> CliRunResult {
    run_cli_process_with_retry_and_stdin(ctx, args, "")
}

fn run_cli_process_with_retry_and_stdin(
    ctx: &E2ECtx,
    args: &[&str],
    stdin_payload: &str,
) -> CliRunResult {
    let max_attempts = 5;
    let mut attempt = 0;
    let use_stdin = !stdin_payload.is_empty();

    loop {
        attempt += 1;
        let result = if use_stdin {
            run_cli_process_with_stdin(ctx, args, Some(stdin_payload))
        } else {
            run_cli_process(ctx, args)
        };
        if attempt >= max_attempts || !is_transient_retryable_failure(&result) {
            return result;
        }
        let delay_secs = (attempt as u64) * 2;
        thread::sleep(Duration::from_secs(delay_secs));
    }
}

fn is_transient_retryable_failure(result: &CliRunResult) -> bool {
    if result.exit_code == 0 {
        return false;
    }

    let combined = format!("{}\n{}", result.stdout, result.stderr).to_lowercase();
    combined.contains("http request failed: error sending request for url")
        || combined.contains("http request timed out")
        || combined.contains("connection refused")
        || combined.contains("tcp connect error")
        || combined.contains("failed to launch browser")
        || combined.contains("createtab")
        || combined.contains("cannot find context")
        || combined.contains("createdevtools")
        || combined.contains("browser connection lost")
        || combined.contains("browser unavailable")
        || combined.contains("enableapiagents")
        || combined.contains("failed to enable cdt agents")
}

// ---------------------------------------------------------------------------
// Output helpers
// ---------------------------------------------------------------------------

/// Strip the auto-appended `### Page` snapshot block from CLI stdout and
/// filter out CLI-formatted success confirmation lines (e.g. "✓ Pressed ...").
fn strip_snapshot_output(stdout: &str) -> String {
    let marker = "\n### Page";
    let without = match stdout.find(marker) {
        Some(idx) => &stdout[..idx],
        None => stdout,
    };
    without
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && *l != "ensuring server..." && !l.starts_with("✓ "))
        .collect::<Vec<_>>()
        .join("\n")
}

fn extract_submitted_task_id(output: &str) -> String {
    output
        .lines()
        .find_map(|line| line.trim().strip_prefix("Task submitted:"))
        // The CLI annotates a session-less task on the same line
        // ("agent-task-1 (no session — a session-less task)"). The id is the first
        // token; the annotation is prose, not part of what a command accepts.
        .and_then(|rest| rest.split_whitespace().next())
        .unwrap_or_else(|| panic!("Expected 'Task submitted:' line with a task id in output:\n{output}"))
        .to_string()
}

/// Extract the zero-based tab index for the given URL from `tab-list` output.
///
/// The output is a JSON array of `{index, guid, title, url}` objects.  We
/// parse it as JSON first so we are robust against formatting variations
/// (pretty-print, line-wrapping, etc.).  If that fails we fall back to the
/// legacy regex-based extraction for backward compatibility.
fn extract_tab_index(output: &str, url: &str) -> usize {
    // Primary path: try the JSON envelope format first:
    // {"status":"ok","command":"tab-list","output":{"count":N,"tabs":[...]}}
    if let Ok(envelope) = serde_json::from_str::<serde_json::Value>(output) {
        if let Some(tabs) = envelope
            .get("output")
            .and_then(|o| o.get("tabs"))
            .and_then(|t| t.as_array())
        {
            for tab in tabs {
                if let Some(tab_url) = tab.get("url").and_then(|v| v.as_str()) {
                    if tab_url == url {
                        // index can be either a JSON number or string
                        if let Some(idx) = tab.get("index").and_then(|v| {
                            v.as_u64()
                                .map(|n| n as usize)
                                .or_else(|| v.as_str().and_then(|s| s.parse::<usize>().ok()))
                        }) {
                            return idx;
                        }
                        panic!(
                            "Found URL '{}' in tab-list but index field is missing or not parseable:\n{}",
                            url, output
                        );
                    }
                }
            }
            panic!("Could not find tab index for '{}' in:\n{}", url, output);
        }
    }

    // Secondary path: parse as plain JSON array of {index, url} objects
    // (legacy format).
    if let Ok(tabs) = serde_json::from_str::<Vec<serde_json::Value>>(output) {
        for tab in &tabs {
            if let Some(tab_url) = tab.get("url").and_then(|v| v.as_str()) {
                if tab_url == url {
                    // index can be either a JSON number or string
                    if let Some(idx) = tab.get("index").and_then(|v| {
                        v.as_u64()
                            .map(|n| n as usize)
                            .or_else(|| v.as_str().and_then(|s| s.parse::<usize>().ok()))
                    }) {
                        return idx;
                    }
                    panic!(
                        "Found URL '{}' in tab-list but index field is missing or not parseable:\n{}",
                        url, output
                    );
                }
            }
        }
        panic!("Could not find tab index for '{}' in:\n{}", url, output);
    }

    // Fallback: legacy regex extraction for non-JSON or unusual formats.
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| {
        regex::Regex::new(r#"url\s*[:=]\s*"?([^",}\s]+)"?"#).expect("tab url regex compile")
    });

    let urls: Vec<String> = re
        .captures_iter(output)
        .map(|cap| cap[1].to_string())
        .collect();

    if !urls.is_empty() {
        return urls
            .iter()
            .position(|candidate| candidate == url)
            .unwrap_or_else(|| panic!("Could not find tab index for '{}' in:\n{}", url, output));
    }

    // Second fallback: parse human-readable table format (Index | Title | URL).
    // Lines look like: "  0      My Title  http://example.com/path"
    static TABLE_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let table_re = TABLE_RE.get_or_init(|| {
        regex::Regex::new(r#"^\s*(\d+)\s+.*\s+(https?://\S+)\s*$"#)
            .expect("tab table regex compile")
    });

    for line in output.lines() {
        if let Some(caps) = table_re.captures(line) {
            let line_url = caps[2].to_string();
            if line_url == url {
                return caps[1]
                    .parse::<usize>()
                    .unwrap_or_else(|_| panic!("Could not parse tab index from line: {}", line));
            }
        }
    }

    panic!("Could not find tab index for '{}' in:\n{}", url, output)
}

/// Extract the GUID for a tab from tab-list output by matching its URL.
///
/// The output can be JSON (--json mode) or human-readable table format.
fn extract_tab_guid(output: &str, url: &str) -> String {
    // Primary path: try the JSON envelope format first:
    // {"status":"ok","command":"tab-list","output":{"count":N,"tabs":[...]}}
    if let Ok(envelope) = serde_json::from_str::<serde_json::Value>(output) {
        if let Some(tabs) = envelope
            .get("output")
            .and_then(|o| o.get("tabs"))
            .and_then(|t| t.as_array())
        {
            for tab in tabs {
                if let Some(tab_url) = tab.get("url").and_then(|v| v.as_str()) {
                    if tab_url == url {
                        if let Some(guid) = tab.get("guid").and_then(|v| v.as_str()) {
                            return guid.to_string();
                        }
                        panic!(
                            "Found URL '{}' in tab-list but guid field is missing:\n{}",
                            url, output
                        );
                    }
                }
            }
            panic!("Could not find tab guid for '{}' in:\n{}", url, output);
        }
    }

    // Secondary path: parse as plain JSON array of {index, guid, url} objects
    // (legacy format).
    if let Ok(tabs) = serde_json::from_str::<Vec<serde_json::Value>>(output) {
        for tab in &tabs {
            if let Some(tab_url) = tab.get("url").and_then(|v| v.as_str()) {
                if tab_url == url {
                    if let Some(guid) = tab.get("guid").and_then(|v| v.as_str()) {
                        return guid.to_string();
                    }
                    panic!(
                        "Found URL '{}' in tab-list but guid field is missing:\n{}",
                        url, output
                    );
                }
            }
        }
        panic!("Could not find tab guid for '{}' in:\n{}", url, output);
    }

    // Fallback: parse human-readable table (Index | GUID | Title | URL).
    // Lines look like: "  0  217099183  My Title  http://example.com/path"
    static TABLE_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let table_re = TABLE_RE.get_or_init(|| {
        regex::Regex::new(r#"^\s*(\d+)\s+(\S+)\s+.*\s+(https?://\S+)\s*$"#)
            .expect("tab table guid regex compile")
    });

    for line in output.lines() {
        if let Some(caps) = table_re.captures(line) {
            let line_url = caps[3].to_string();
            if line_url == url {
                return caps[2].to_string();
            }
        }
    }

    panic!("Could not find tab guid for '{}' in:\n{}", url, output)
}

// ---------------------------------------------------------------------------
// Swarm / agent helpers
// ---------------------------------------------------------------------------

fn extract_swarm_submissions(output: &str) -> Vec<(String, String)> {
    output
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let rest = line.strip_prefix("Task Submitted: ")?;
            let (url, task_id) = rest.split_once(" -> Task ID: ")?;
            let url = url.trim();
            let task_id = task_id.trim();
            if url.is_empty() || task_id.is_empty() {
                return None;
            }
            Some((url.to_string(), task_id.to_string()))
        })
        .collect()
}

/// Parse the first JSON object from CLI stdout. Handles trailing advisory
/// notes (e.g. "Note: resultSet is empty...") emitted after the JSON payload.
fn parse_json_output(stdout: &str, command_name: &str) -> serde_json::Value {
    let payload = strip_snapshot_output(stdout);
    // Strip any trailing advisory note emitted after the JSON body.
    let json_part = match payload.find("\nNote:") {
        Some(idx) => &payload[..idx],
        None => &payload,
    };
    serde_json::from_str(json_part).unwrap_or_else(|error| {
        panic!("Expected JSON payload from {command_name}, got:\n{payload}\nparse error: {error}")
    })
}

fn swarm_done_flag(payload: &serde_json::Value) -> Option<bool> {
    // Primary: check isDone/done (present in swarm status output).
    if let Some(v) = payload
        .get("isDone")
        .and_then(|value| value.as_bool())
        .or_else(|| payload.get("done").and_then(|value| value.as_bool()))
    {
        return Some(v);
    }
    // Fallback: swarm result output omits isDone. Detect completion by the
    // presence of a non-null resultSet with entries, or a non-null error.
    if let Some(result_set) = payload.get("resultSet") {
        if result_set.is_array() && !result_set.as_array().map(|a| a.is_empty()).unwrap_or(true) {
            return Some(true);
        }
    }
    if payload
        .get("error")
        .and_then(|v| v.as_str())
        .map(|e| !e.is_empty())
        .unwrap_or(false)
    {
        return Some(true);
    }
    // pageContentBytes being non-null also indicates a completed result.
    if payload
        .get("pageContentBytes")
        .and_then(|v| v.as_str())
        .is_some()
    {
        return Some(true);
    }
    // Terminal status codes (404, 500, etc.) indicate the task won't complete
    // successfully — treat as done so tests can handle the error gracefully.
    if payload["statusCode"]
        .as_i64()
        .map(|s| !(200..400).contains(&s))
        .unwrap_or(false)
    {
        return Some(true);
    }
    None
}

fn wait_for_swarm_result(ctx: &mut E2ECtx, task_id: &str, timeout_ms: u64) -> serde_json::Value {
    wait_for_swarm_result_with_error(ctx, task_id, timeout_ms)
        .unwrap_or_else(|last_payload| {
            panic!(
                "Timed out after {timeout_ms}ms waiting for swarm result '{task_id}' to complete. Last payload:\n{last_payload}"
            )
        })
}

/// Like [`wait_for_swarm_result`] but returns `Err(last_payload)` instead of
/// panicking on timeout. Also considers a task done when it reports an error
/// status (e.g. 404 Not Found) even if `done` is `false`, so tests can handle
/// server-side unavailability gracefully.
fn wait_for_swarm_result_with_error(
    ctx: &mut E2ECtx,
    task_id: &str,
    timeout_ms: u64,
) -> Result<serde_json::Value, String> {
    let started_at = Instant::now();
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut last_payload = String::new();

    while Instant::now() < deadline {
        let result = run_checked_cli_process(ctx, &["swarm", "result", task_id]);
        let payload = strip_snapshot_output(&result.stdout);
        last_payload = payload.clone();
        let parsed = parse_json_output(&result.stdout, "swarm result");
        if parsed["id"].as_str() == Some(task_id) && swarm_done_flag(&parsed) == Some(true) {
            ctx.record_step(
                format!(
                    "wait for swarm result {task_id} done (timeout={}ms)",
                    timeout_ms
                ),
                started_at.elapsed(),
            );
            return Ok(parsed);
        }
        // Also consider the task finished when the server reports a terminal
        // error status (e.g. 4xx / 5xx), even if `done` is still false.
        // statusCode may be stripped from result output, so also check error field.
        let has_terminal_error = parsed["statusCode"]
            .as_i64()
            .map(|s| !(200..400).contains(&s))
            .unwrap_or(false)
            || parsed
                .get("error")
                .and_then(|v| v.as_str())
                .map(|e| !e.is_empty())
                .unwrap_or(false);
        if has_terminal_error {
            ctx.record_step(
                format!(
                    "wait for swarm result {task_id} terminal error (timeout={}ms)",
                    timeout_ms
                ),
                started_at.elapsed(),
            );
            return Ok(parsed);
        }
        thread::sleep(Duration::from_millis(500));
    }

    Err(last_payload)
}

/// Like [`wait_for_swarm_result`] but polls `crawl result <task-id>`.
fn wait_for_crawl_result(
    ctx: &mut E2ECtx,
    task_id: &str,
    timeout_ms: u64,
) -> Result<serde_json::Value, String> {
    let started_at = Instant::now();
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut last_payload = String::new();

    while Instant::now() < deadline {
        let result = run_checked_cli_process(ctx, &["crawl", "result", task_id]);
        let payload = strip_snapshot_output(&result.stdout);
        last_payload = payload.clone();
        let parsed = parse_json_output(&result.stdout, "crawl result");
        // Crawl is done when status is "OK" / "SC_OK" or has terminal error
        let status = parsed["status"].as_str().unwrap_or("");
        let is_done = matches!(status, "OK" | "SC_OK");
        let has_terminal = matches!(status, "SC_REQUEST_TIMEOUT" | "SC_INTERNAL_SERVER_ERROR");
        let has_error_status = parsed["statusCode"]
            .as_i64()
            .map(|s| !(200..400).contains(&s))
            .unwrap_or(false);
        if parsed["taskId"].as_str() == Some(task_id)
            && (is_done || has_terminal || has_error_status)
        {
            ctx.record_step(
                format!(
                    "wait for crawl result {task_id} done (timeout={}ms)",
                    timeout_ms
                ),
                started_at.elapsed(),
            );
            return Ok(parsed);
        }
        thread::sleep(Duration::from_millis(500));
    }

    Err(last_payload)
}

// ---------------------------------------------------------------------------
// State helpers
// ---------------------------------------------------------------------------

fn state_file_path(state_dir: &Path, session_name: Option<&str>) -> PathBuf {
    match session_name {
        Some(name) => state_dir.join("sessions").join(format!("{name}.json")),
        None => state_dir.join("cli-state.json"),
    }
}

fn read_persisted_session_id_for_session(state_dir: &Path, session_name: Option<&str>) -> String {
    let path = state_file_path(state_dir, session_name);
    let raw = fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("persisted state file not found: {}", path.display()));
    let parsed: serde_json::Value =
        serde_json::from_str(&raw).expect("persisted state file is not valid JSON");
    parsed["sessionId"]
        .as_str()
        .expect("no sessionId in persisted state file")
        .to_string()
}

fn read_persisted_session_id(state_dir: &Path) -> String {
    read_persisted_session_id_for_session(state_dir, None)
}

fn eval_text(ctx: &mut E2ECtx, expression: &str) -> String {
    let started_at = Instant::now();
    let result = run_checked_cli_process(ctx, &["eval", expression]);
    ctx.record_step(format_eval_step_label(expression), started_at.elapsed());
    strip_snapshot_output(&result.stdout)
}

fn eval_text_for_target(ctx: &mut E2ECtx, expression: &str, target: &str) -> String {
    let started_at = Instant::now();
    let result = run_checked_cli_process(ctx, &["eval", expression, target]);
    ctx.record_step(
        format!(
            "{} [{}]",
            format_eval_step_label(expression),
            truncate_timing_label(target.trim(), 32)
        ),
        started_at.elapsed(),
    );
    strip_snapshot_output(&result.stdout)
}

fn read_interactive_state(ctx: &mut E2ECtx) -> serde_json::Value {
    let text = run_checked_cli_process(
        ctx,
        &["eval", "document.getElementById('state-log').textContent"],
    );
    let text = strip_snapshot_output(&text.stdout);
    serde_json::from_str(text.trim()).unwrap_or(serde_json::Value::Null)
}

/// Read the mouse fixture's **page-level pointer log** (`window.__browser4Pointer`).
///
/// Unlike `#state-log` (which only records events inside `#mouse-track-area`),
/// this log covers every pointer event the page received: `last`/`first`
/// (client coordinates), `moves`, `maxClientX`/`maxClientY`,
/// `minClientX`/`minClientY` (the extremes of the whole trail, which is what
/// proves an out-of-viewport point never reached the page), `leaveCount`,
/// `down`/`up` (coordinates + target id), `viewport` and `scroll`.
///
/// It is what the coordinate-space and pointer-state scenarios assert against,
/// because the requested coordinate is not necessarily the delivered one: an
/// out-of-viewport move is clamped and produces a `mouseleave`, and a
/// document-space move is converted by the engine before dispatch.
fn read_pointer_state(ctx: &mut E2ECtx) -> serde_json::Value {
    let text = eval_text(ctx, "JSON.stringify(window.__browser4Pointer || null)");
    serde_json::from_str(text.trim()).unwrap_or(serde_json::Value::Null)
}

/// Poll [`read_pointer_state`] until [predicate] holds, or abort the scenario.
fn wait_for_pointer_or_abort<F>(
    ctx: &mut E2ECtx,
    predicate: F,
    timeout_ms: u64,
    failure_message: &str,
) -> serde_json::Value
where
    F: Fn(&serde_json::Value) -> bool,
{
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        let state = read_pointer_state(ctx);
        if predicate(&state) {
            return state;
        }
        if Instant::now() >= deadline {
            panic!("{failure_message}\npointer state: {state}");
        }
        thread::sleep(Duration::from_millis(150));
    }
}

fn key_event_count(state: &serde_json::Value) -> usize {
    state["keyEvents"]
        .as_array()
        .map_or(0, |events| events.len())
}

// ---------------------------------------------------------------------------
// Direct DOM / JS-state read helpers
// ---------------------------------------------------------------------------
// These bypass the #state-log <pre> element (which is a JS-maintained copy)
// and instead read form-control values from the DOM or JS-state fields from
// window.__browser4State directly.  This is more reliable when CDP event
// delivery is racy — the browser's native form-control state stays current
// even when JS event handlers are delayed or dropped.

/// Read an element's `.value` property directly from the DOM.
///
/// The CLI prints the literal `""` when an eval returns an empty string
/// (to distinguish JS null/undefined from an empty result), so normalize
/// that back to an empty string — otherwise `wait_for_dom_value_or_abort`
/// can never observe a cleared field.
fn read_dom_value(ctx: &mut E2ECtx, selector: &str) -> String {
    let text = eval_text(
        ctx,
        &format!(
            "(document.querySelector('{}') || {{}}).value || ''",
            selector
        ),
    );
    let text = text.trim();
    if text == "\"\"" {
        String::new()
    } else {
        text.to_string()
    }
}

/// Read `window.__browser4State.keyEvents` directly via JSON.stringify.
fn read_key_events(ctx: &mut E2ECtx) -> Vec<String> {
    let text = eval_text(
        ctx,
        "JSON.stringify((window.__browser4State || {}).keyEvents || [])",
    );
    // The fixture stores structured objects {type: "down", key: "Shift", ...},
    // not plain strings.  Parse as Vec<Value> and format each as "type:key".
    let events: Vec<serde_json::Value> = serde_json::from_str(text.trim()).unwrap_or_default();
    events
        .iter()
        .filter_map(|ev| {
            let ty = ev.get("type")?.as_str().unwrap_or("");
            let key = ev.get("key")?.as_str().unwrap_or("");
            if ty.is_empty() || key.is_empty() {
                None
            } else {
                Some(format!("{ty}:{key}"))
            }
        })
        .collect()
}

/// Read `window.__browser4State.lastWheel` directly via JSON.stringify.
fn read_last_wheel(ctx: &mut E2ECtx) -> Option<(i64, i64)> {
    let text = eval_text(
        ctx,
        "JSON.stringify((window.__browser4State || {}).lastWheel)",
    );
    let arr: Vec<i64> = serde_json::from_str(text.trim()).unwrap_or_default();
    if arr.len() == 2 {
        Some((arr[0], arr[1]))
    } else {
        None
    }
}

/// Read `window.scrollX` — the native horizontal scroll offset.
fn read_scroll_x(ctx: &mut E2ECtx) -> i64 {
    let text = eval_text(ctx, "window.scrollX.toString()");
    text.trim().parse().unwrap_or(0)
}

/// Read `window.scrollY` — the native vertical scroll offset.
fn read_scroll_y(ctx: &mut E2ECtx) -> i64 {
    let text = eval_text(ctx, "window.scrollY.toString()");
    text.trim().parse().unwrap_or(0)
}

/// Poll until `window.scrollY` reaches at least `min_expected`.  Panics on timeout.
fn wait_for_scroll_y_or_abort(
    ctx: &mut E2ECtx,
    min_expected: i64,
    timeout_ms: u64,
    failure_message: &str,
) {
    let started_at = Instant::now();
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut last_value = 0i64;
    while Instant::now() < deadline {
        last_value = read_scroll_y(ctx);
        if last_value >= min_expected {
            ctx.record_step(
                format!(
                    "wait for scrollY >= {} (timeout={}ms)",
                    min_expected, timeout_ms
                ),
                started_at.elapsed(),
            );
            return;
        }
        thread::sleep(Duration::from_millis(300));
    }
    panic!(
        "{failure_message}. Timed out after {timeout_ms}ms.\n\
         Expected scrollY >= {min_expected}, got {last_value}"
    );
}

/// Poll until a DOM element's `.value` matches `expected`.  Panics on timeout.
fn wait_for_dom_value_or_abort(
    ctx: &mut E2ECtx,
    selector: &str,
    expected: &str,
    timeout_ms: u64,
    failure_message: &str,
) {
    let started_at = Instant::now();
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut last_value = String::new();
    while Instant::now() < deadline {
        last_value = read_dom_value(ctx, selector);
        if last_value == expected {
            ctx.record_step(
                format!(
                    "wait for dom value {} == {} (timeout={}ms)",
                    truncate_timing_label(selector, 32),
                    truncate_timing_label(expected, 32),
                    timeout_ms
                ),
                started_at.elapsed(),
            );
            return;
        }
        thread::sleep(Duration::from_millis(300));
    }
    panic!(
        "{failure_message}. Timed out after {timeout_ms}ms.\nExpected '{expected}', got '{last_value}'"
    );
}

/// Poll until `window.__browser4State.lastWheel` satisfies `predicate`.
/// Panics on timeout.
fn wait_for_last_wheel_or_abort<F>(
    ctx: &mut E2ECtx,
    predicate: F,
    timeout_ms: u64,
    failure_message: &str,
) where
    F: Fn(i64, i64) -> bool,
{
    let started_at = Instant::now();
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut last_value = None;
    while Instant::now() < deadline {
        last_value = read_last_wheel(ctx);
        if let Some((x, y)) = last_value {
            if predicate(x, y) {
                ctx.record_step(
                    format!("wait for lastWheel (timeout={}ms)", timeout_ms),
                    started_at.elapsed(),
                );
                return;
            }
        }
        thread::sleep(Duration::from_millis(300));
    }
    panic!("{failure_message}. Timed out after {timeout_ms}ms.\nLast lastWheel: {last_value:?}");
}

/// Poll until `window.__browser4State.keyEvents` has at least
/// `before_count + 2` entries and the tail includes the down/up pair for
/// `key`.  Panics on timeout.
fn wait_for_press_key_events_or_abort(
    ctx: &mut E2ECtx,
    key: &str,
    before_count: usize,
    timeout_ms: u64,
    failure_message: &str,
) {
    let started_at = Instant::now();
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut last_events = Vec::new();
    while Instant::now() < deadline {
        last_events = read_key_events(ctx);
        if last_events.len() >= before_count + 2 {
            let down = format!("down:{key}");
            let up = format!("up:{key}");
            let new_events: Vec<&str> = last_events
                .iter()
                .skip(before_count)
                .map(String::as_str)
                .collect();
            if new_events.iter().any(|e| *e == down) && new_events.iter().any(|e| *e == up) {
                ctx.record_step(
                    format!(
                        "wait for press key events for '{}' (timeout={}ms)",
                        key, timeout_ms
                    ),
                    started_at.elapsed(),
                );
                return;
            }
        }
        thread::sleep(Duration::from_millis(300));
    }
    panic!(
        "{failure_message}. Timed out after {timeout_ms}ms.\n\
         Last keyEvents ({} total, {before_count} before): {last_events:?}",
        last_events.len(),
    );
}

/// Poll until `window.__browser4State.keyEvents` grows beyond
/// `before_count` and the last entry equals `expected_event`.
/// Panics on timeout.
fn wait_for_key_event_or_abort(
    ctx: &mut E2ECtx,
    expected_event: &str,
    before_count: usize,
    timeout_ms: u64,
    failure_message: &str,
) {
    let started_at = Instant::now();
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut last_events = Vec::new();
    while Instant::now() < deadline {
        last_events = read_key_events(ctx);
        if last_events.len() > before_count
            && last_events.last().map(String::as_str) == Some(expected_event)
        {
            ctx.record_step(
                format!(
                    "wait for key event '{}' (timeout={}ms)",
                    expected_event, timeout_ms
                ),
                started_at.elapsed(),
            );
            return;
        }
        thread::sleep(Duration::from_millis(300));
    }
    panic!(
        "{failure_message}. Timed out after {timeout_ms}ms.\n\
         Last keyEvents ({} total, {before_count} before): {last_events:?}",
        last_events.len(),
    );
}

/// Non-fatal variant of `wait_for_key_event_or_abort` — prints a warning
/// on timeout instead of panicking.  Key events via CDP Input.dispatchKeyEvent
/// may not reliably trigger JS DOM listeners in headless Chrome.
fn assume_wait_for_key_event(
    ctx: &mut E2ECtx,
    expected_event: &str,
    before_count: usize,
    timeout_ms: u64,
    failure_message: &str,
) {
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut last_events = Vec::new();
    while Instant::now() < deadline {
        last_events = read_key_events(ctx);
        if last_events.len() > before_count
            && last_events.last().map(String::as_str) == Some(expected_event)
        {
            return;
        }
        thread::sleep(Duration::from_millis(300));
    }
    eprintln!(
        "[assumption] {failure_message}. Timed out after {timeout_ms}ms.\n\
         Last keyEvents ({} total, {before_count} before): {last_events:?}",
        last_events.len(),
    );
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum WaitForStateFailureMode {
    ReturnError,
    AbortScenario,
}

fn format_wait_for_state_timeout_failure(
    timeout_ms: u64,
    failure_message: &str,
    state: &serde_json::Value,
) -> String {
    let parse_hint = if state.is_null() {
        "\nLast state could not be parsed from #state-log and was read as JSON null."
    } else {
        ""
    };
    format!(
        "{failure_message}. Timed out after {timeout_ms}ms waiting for interactive state.{parse_hint}\nLast state:\n{state:#?}"
    )
}

fn wait_for_state<F>(
    ctx: &mut E2ECtx,
    predicate: F,
    timeout_ms: u64,
    failure_message: &str,
    failure_mode: WaitForStateFailureMode,
) -> Result<serde_json::Value, String>
where
    F: Fn(&serde_json::Value) -> bool,
{
    let started_at = Instant::now();
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    while Instant::now() < deadline {
        let state = read_interactive_state(ctx);
        if predicate(&state) {
            ctx.record_step(
                format!(
                    "wait for state {} (timeout={}ms)",
                    truncate_timing_label(failure_message.trim(), 64),
                    timeout_ms
                ),
                started_at.elapsed(),
            );
            return Ok(state);
        }
        thread::sleep(Duration::from_millis(300));
    }
    let state = read_interactive_state(ctx);
    let error = format_wait_for_state_timeout_failure(timeout_ms, failure_message, &state);
    match failure_mode {
        WaitForStateFailureMode::ReturnError => Err(error),
        WaitForStateFailureMode::AbortScenario => panic!("{error}"),
    }
}

fn wait_for_state_or_abort<F>(
    ctx: &mut E2ECtx,
    predicate: F,
    timeout_ms: u64,
    failure_message: &str,
) -> serde_json::Value
where
    F: Fn(&serde_json::Value) -> bool,
{
    wait_for_state(
        ctx,
        predicate,
        timeout_ms,
        failure_message,
        WaitForStateFailureMode::AbortScenario,
    )
    .unwrap_or_else(|error| panic!("{error}"))
}

fn wait_for_state_or_return_error<F>(
    ctx: &mut E2ECtx,
    predicate: F,
    timeout_ms: u64,
    failure_message: &str,
) -> Result<serde_json::Value, String>
where
    F: Fn(&serde_json::Value) -> bool,
{
    wait_for_state(
        ctx,
        predicate,
        timeout_ms,
        failure_message,
        WaitForStateFailureMode::ReturnError,
    )
}

fn assume_wait_for_state<F>(ctx: &mut E2ECtx, predicate: F, timeout_ms: u64, failure_message: &str)
where
    F: Fn(&serde_json::Value) -> bool,
{
    if let Err(error) = wait_for_state_or_return_error(ctx, predicate, timeout_ms, failure_message)
    {
        eprintln!("[assumption] {error}");
    }
}

fn wait_for_eval_text(
    ctx: &mut E2ECtx,
    expression: &str,
    expected: &str,
    timeout_ms: u64,
    failure_message: &str,
) {
    let started_at = Instant::now();
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let mut last_value = String::new();

    while Instant::now() < deadline {
        let result = run_checked_cli_process(ctx, &["eval", expression]);
        last_value = strip_snapshot_output(&result.stdout);
        println!(
            "eval expression: {} \nlast_value:\n>>>{}<<<",
            expression, last_value
        );
        if last_value == expected {
            ctx.record_step(
                format!(
                    "wait for eval {} == {} (timeout={}ms)",
                    truncate_timing_label(expression.trim(), 48),
                    truncate_timing_label(expected.trim(), 32),
                    timeout_ms
                ),
                started_at.elapsed(),
            );
            return;
        }
        thread::sleep(Duration::from_millis(300));
    }

    println!("{failure_message}. Expected '{expected}', got '{last_value}'");
}

// ---------------------------------------------------------------------------
// Per-test isolation helper
// ---------------------------------------------------------------------------

/// Name of the backend app data root a development-mode CLI creates inside the
/// state dir (`-Dapp.data.dir=<state_dir>/app-data`).
const STATE_DIR_APP_DATA_ENTRY: &str = "app-data";

/// Reset the CLI's own artifacts in [state_dir], keeping the backend app data
/// root.
///
/// Development mode launches the backend with its app data root inside the CLI
/// state dir, and a *running* backend keeps H2 databases, browser profiles,
/// agent memory and logs open in there.  Deleting the directory out from under
/// it corrupts every later scenario: sessions reappear as "already open" (the
/// `open` assertions expect a fresh session), wiped H2 loses the task state the
/// agent/swarm assertions rely on, and `kill-all` finds backends the harness
/// believed were stopped.  Same reasoning as the runtime-dir guard below —
/// never delete a live process's storage.
fn reset_state_dir_keeping_app_data(state_dir: &Path) {
    let Ok(entries) = fs::read_dir(state_dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name() == STATE_DIR_APP_DATA_ENTRY {
            continue;
        }
        let path = entry.path();
        let removed = match entry.file_type() {
            Ok(file_type) if file_type.is_dir() => fs::remove_dir_all(&path),
            _ => fs::remove_file(&path),
        };
        let _ = removed;
    }
}

fn reset_cli_artifacts(ctx: &mut E2ECtx) {
    let started_at = Instant::now();
    reset_state_dir_keeping_app_data(&ctx.state_dir);
    fs::create_dir_all(&ctx.state_dir).ok();
    let _ = fs::remove_dir_all(ctx.workspace_dir.join(".browser4-cli"));
    // Clean the runtime dir too so that tests that set up an installed
    // runtime (e.g. test_status_installed_runtime) don't leak state into
    // subsequent scenarios that expect a clean slate.  But keep it when a
    // CLI-managed backend is (or may be) running from it: its JVM cwd lives
    // inside runtime_dir, and on Linux/macOS deleting a running process's
    // cwd makes every later process spawn fail with `posix_spawn failed,
    // error: 2 (No such file or directory)` (JDK 21+ launch mechanism).
    // Scenarios that genuinely need an empty runtime dir (status tests,
    // install tests) clear it themselves.
    if !ctx.backend_cwd_in_runtime_dir {
        let _ = fs::remove_dir_all(&ctx.runtime_dir);
        fs::create_dir_all(&ctx.runtime_dir).ok();
    }
    // Clear scenario-specific env vars that persist across tests so each
    // test starts with a predictable environment.  Tests that need these
    // vars must set them explicitly after calling reset_cli_artifacts.
    // BROWSER4_RUNTIME_DIR may have been redirected by isolate_runtime_dir
    // (install scenarios) or canonicalized by status scenarios; restore the
    // shared runtime dir so nothing leaks into later scenarios.
    let shared_runtime_dir = ctx.runtime_dir.to_string_lossy().into_owned();
    ctx.set_env("BROWSER4_RUNTIME_DIR", &shared_runtime_dir);
    ctx.set_env("BROWSER4_RELEASES_BASE_URL", "");
    ctx.set_env("BROWSER4_MIRRORS_CONFIG", "");
    ctx.set_env("BROWSER4_CLI_DISABLE_MIRROR_SPEED_TEST", "");
    ctx.record_step("reset CLI artifacts", started_at.elapsed());
}

fn e2e_temp_root_dir() -> PathBuf {
    std::env::temp_dir()
        .join("browser4")
        .join("browser4-cli")
        .join("e2e")
}

fn last_failed_scenarios_file_path() -> PathBuf {
    e2e_temp_root_dir().join(LAST_FAILED_SCENARIOS_FILE)
}

fn save_last_failed_scenarios(names: impl IntoIterator<Item = String>) {
    let path = last_failed_scenarios_file_path();
    let parent = path
        .parent()
        .expect("failed-scenarios path should always have a parent directory");
    fs::create_dir_all(parent).unwrap_or_else(|error| {
        panic!(
            "failed to create failed-scenarios directory {}: {error}",
            parent.display()
        )
    });

    let unique_sorted: BTreeSet<String> = names
        .into_iter()
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect();
    let payload = serde_json::to_string_pretty(&unique_sorted.into_iter().collect::<Vec<_>>())
        .expect("failed to serialize failed-scenarios JSON");
    fs::write(&path, format!("{payload}\n")).unwrap_or_else(|error| {
        panic!(
            "failed to write failed scenarios to {}: {error}",
            path.display()
        )
    });
}

fn test_report_file_path() -> PathBuf {
    e2e_temp_root_dir().join("test-report.json")
}

fn save_test_report(
    timings: &[TimingReport],
    scenario_failures: &[(String, FailureDetail)],
    failed_scenario_names: HashSet<String>,
    skipped_scenarios: &[(String, &'static str)],
    passed: usize,
    failed: usize,
    filtered_out: usize,
    total: usize,
) {
    let path = test_report_file_path();
    let parent = path
        .parent()
        .expect("test-report path should always have a parent directory");
    fs::create_dir_all(parent).unwrap_or_else(|error| {
        panic!(
            "failed to create test-report directory {}: {error}",
            parent.display()
        )
    });

    let scenarios: Vec<serde_json::Value> = timings
        .iter()
        .map(|t| {
            // A skipped scenario ran nothing: reporting it as "pass" would make
            // the artifact claim coverage the run never had.
            let skipped_reason = skipped_scenarios
                .iter()
                .find(|(name, _)| name == &t.name)
                .map(|(_, reason)| *reason);
            serde_json::json!({
                "name": t.name,
                "result": if failed_scenario_names.contains(&t.name) {
                    "fail"
                } else if skipped_reason.is_some() {
                    "skip"
                } else {
                    "pass"
                },
                "skip_reason": skipped_reason,
                "duration_secs": t.duration_secs,
                "steps": t.steps,
            })
        })
        .collect();

    let failures: Vec<serde_json::Value> = scenario_failures
        .iter()
        .map(|(scenario_name, failure)| {
            serde_json::json!({
                "scenario": scenario_name,
                "phase": failure.phase,
                "expected": failure.expected,
                "actual": failure.actual,
                "message": failure.message,
            })
        })
        .collect();

    let skipped: Vec<serde_json::Value> = skipped_scenarios
        .iter()
        .map(|(scenario_name, reason)| {
            serde_json::json!({ "scenario": scenario_name, "reason": reason })
        })
        .collect();

    let report = serde_json::json!({
        "passed": passed,
        "failed": failed,
        "skipped": skipped.len(),
        "filtered_out": filtered_out,
        "total": total,
        "scenarios": scenarios,
        "failures": failures,
        "skipped_scenarios": skipped,
    });

    let payload =
        serde_json::to_string_pretty(&report).expect("failed to serialize test-report JSON");
    fs::write(&path, format!("{payload}\n")).unwrap_or_else(|error| {
        panic!("failed to write test report to {}: {error}", path.display())
    });
}

fn load_last_failed_scenarios() -> Vec<String> {
    let path = last_failed_scenarios_file_path();
    if !path.exists() {
        return Vec::new();
    }

    let raw = match fs::read_to_string(&path) {
        Ok(raw) => raw,
        Err(error) => {
            eprintln!(
                "[warn] failed to read last failed scenarios from {}: {error}",
                path.display()
            );
            return Vec::new();
        }
    };

    match serde_json::from_str::<Vec<String>>(&raw) {
        Ok(entries) => entries
            .into_iter()
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
            .collect(),
        Err(error) => {
            eprintln!(
                "[warn] failed to parse last failed scenarios JSON from {}: {error}",
                path.display()
            );
            Vec::new()
        }
    }
}

// ---------------------------------------------------------------------------
// Pre-build the Browser4 runtime bundle (Maven JAR + jlink assembly)
// ---------------------------------------------------------------------------

/// Walk up from the current directory looking for the Browser4 repository
/// root (a directory that contains both `ROOT.md` and `pom.xml`).
fn find_browser4_root_from_cwd() -> Option<PathBuf> {
    let mut current = std::env::current_dir().ok()?;
    loop {
        if current.join("ROOT.md").is_file() && current.join("pom.xml").is_file() {
            return Some(current);
        }
        if !current.pop() {
            return None;
        }
    }
}

/// Resolve the Maven launcher (`mvnw` / `mvnw.cmd` / `mvn`) relative to the
/// Browser4 repository root. Prefers the checked-in wrapper when available.
fn resolve_maven_program_for_root(root: &Path) -> PathBuf {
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

/// Ensure the Browser4 runtime bundle is pre-built before the first scenario
/// runs.  Without this step the CLI daemon builds everything inside the first
/// `browser4-cli` child process, which can take minutes and exceeds the
/// per-command timeout (default 120 s).
///
/// The function checks two artifacts independently, skipping each when its
/// output already exists — unless [force_rebuild] is set (`--force-rebuild-bundle`), which
/// rebuilds both so the scenarios cannot run against backend code that predates the checkout:
/// 1. `Browser4Bundle.jar` (Maven `package`).
/// 2. The full runtime bundle (PowerShell `build-runtime-bundle.ps1`).
fn ensure_browser4_runtime_bundle_prebuilt(force_rebuild: bool) {
    // When the user opted into a remote bundle or an external service, no
    // local build is needed — the CLI daemon will skip it as well.
    if force_remote_bundle_for_local_server() {
        eprintln!("[e2e pre-build] --force-remote-bundle is active; skipping local build.");
        return;
    }
    if external_service_url().is_some() {
        eprintln!("[e2e pre-build] External Browser4 service configured; skipping local build.");
        return;
    }

    let root = match find_browser4_root_from_cwd() {
        Some(r) => r,
        None => {
            eprintln!(
                "[e2e pre-build] Browser4 repository root not found; \
                 skipping pre-build (the CLI daemon will handle it)."
            );
            return;
        }
    };

    let bundle_dir = root.join("browser4-apps").join("browser4-bundle");
    if !bundle_dir.is_dir() {
        eprintln!(
            "[e2e pre-build] browser4-bundle module not found at {}; skipping pre-build.",
            bundle_dir.display()
        );
        return;
    }

    // ---- Step 1: Maven package (Browser4Bundle.jar) -----------------------

    let jar_path = bundle_dir.join("target").join("Browser4Bundle.jar");
    let jar_valid = jar_path.is_file()
        && jar_path
            .metadata()
            .map(|m| m.len() > 4_096)
            .unwrap_or(false);

    if jar_valid && !force_rebuild {
        eprintln!(
            "[e2e pre-build] Browser4Bundle.jar found at {}; skipping Maven.",
            jar_path.display()
        );
    } else {
        eprintln!(
            "[e2e pre-build] Browser4Bundle.jar {} Running Maven package \
             (this may take a while on the first run)...",
            if force_rebuild { "rebuild forced." } else { "not found." }
        );
        let mvn = resolve_maven_program_for_root(&root);
        let mut mvn_command = Command::new(&mvn);
        mvn_command
            .args([
                "install",
                // `asset-bundle` adds only the bundle module; `all-main-modules`
                // would also repackage the 107 MB standalone Spring Boot jar,
                // which no bundle build consumes.
                "-Passet-bundle",
                "-DskipTests",
                "-Dkotlin.compiler.incremental=true",
                "-T",
                "1C",
                "-q",
            ])
            .current_dir(&root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        match browser4_cli::java::find_build_jdk() {
            Ok(jdk_home) => browser4_cli::java::set_java_home(&mut mvn_command, &jdk_home),
            Err(error) => {
                if force_rebuild {
                    panic!("[e2e pre-build] --force-rebuild-bundle: {error}");
                }
                eprintln!("[e2e pre-build] {error}; falling back to daemon-side build.");
                return;
            }
        }
        let started = Instant::now();
        let status = mvn_command.status();

        match status {
            Ok(s) if s.success() => {
                eprintln!(
                    "[e2e pre-build] Maven package completed in {:.1}s.",
                    started.elapsed().as_secs_f64()
                );
            }
            Ok(s) => {
                if force_rebuild {
                    panic!(
                        "[e2e pre-build] --force-rebuild-bundle: Maven package exited with {}; \
                         refusing to run scenarios against the bundle on disk.",
                        s.code()
                            .map_or_else(|| "signal".to_string(), |c| c.to_string())
                    );
                }
                eprintln!(
                    "[e2e pre-build] Maven package exited with {}; \
                     falling back to daemon-side build.",
                    s.code()
                        .map_or_else(|| "signal".to_string(), |c| c.to_string())
                );
                return;
            }
            Err(error) => {
                if force_rebuild {
                    panic!(
                        "[e2e pre-build] --force-rebuild-bundle: failed to run Maven: {error}; \
                         refusing to run scenarios against the bundle on disk."
                    );
                }
                eprintln!(
                    "[e2e pre-build] Failed to run Maven: {error}; \
                     falling back to daemon-side build."
                );
                return;
            }
        }
    }

    // ---- Step 2: Platform runtime bundle (jlink + assembly) ----------------

    // Detect the platform directory name that the build script produces.
    // This mirrors `detect_current_runtime_bundle_platform` in daemon.rs.
    let platform_dir_name = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "browser4-bundle-runtime-windows-x64",
        ("linux", "x86_64") => "browser4-bundle-runtime-linux-x64",
        ("macos", "x86_64") => "browser4-bundle-runtime-darwin-x64",
        ("macos", "aarch64") => "browser4-bundle-runtime-darwin-arm64",
        _ => {
            eprintln!("[e2e pre-build] Unsupported platform; skipping runtime bundle assembly.");
            return;
        }
    };

    let work_dir = bundle_dir
        .join("target")
        .join("runtime-bundle")
        .join("_work")
        .join(platform_dir_name)
        .join(platform_dir_name);

    let lib_dir = work_dir.join("lib");
    let java_exe = if cfg!(windows) { "java.exe" } else { "java" };
    let java_path = work_dir.join("runtime").join("bin").join(java_exe);

    let has_bundle = lib_dir.is_dir()
        && fs::read_dir(&lib_dir)
            .map(|mut entries| {
                entries.any(|e| {
                    e.ok()
                        .and_then(|entry| entry.path().extension().map(|ext| ext == "jar"))
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false)
        && java_path.is_file();

    if has_bundle && !force_rebuild {
        eprintln!(
            "[e2e pre-build] Runtime bundle already assembled at {}.",
            work_dir.display()
        );
        return;
    }

    let build_script = bundle_dir.join("build-runtime-bundle.ps1");
    if !build_script.is_file() {
        eprintln!(
            "[e2e pre-build] Build script not found at {}; skipping runtime bundle assembly.",
            build_script.display()
        );
        return;
    }

    eprintln!(
        "[e2e pre-build] Assembling runtime bundle (jdeps + jlink; \
         may take ~30–60 s)..."
    );
    let started = Instant::now();

    // Use the same PowerShell invocation as the CLI daemon:
    // powershell.exe -NoProfile -ExecutionPolicy Bypass -Command "..."
    let shell = if cfg!(windows) {
        "powershell.exe"
    } else {
        "pwsh"
    };

    let script_path_escaped = build_script.to_string_lossy().replace('\'', "''");

    let ps_command = format!(
        "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
         [Console]::ErrorEncoding = [System.Text.Encoding]::UTF8; \
         & '{}' -SkipMavenInstall -SkipArchive",
        script_path_escaped
    );

    let status = Command::new(shell)
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &ps_command,
        ])
        .current_dir(&bundle_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .status();

    match status {
        Ok(s) if s.success() => {
            eprintln!(
                "[e2e pre-build] Runtime bundle assembled in {:.1}s.",
                started.elapsed().as_secs_f64()
            );
        }
        Ok(s) => {
            if force_rebuild {
                panic!(
                    "[e2e pre-build] --force-rebuild-bundle: build script exited with {}; \
                     refusing to run scenarios against the bundle on disk.",
                    s.code()
                        .map_or_else(|| "signal".to_string(), |c| c.to_string())
                );
            }
            eprintln!(
                "[e2e pre-build] Build script exited with {}; \
                 falling back to daemon-side build.",
                s.code()
                    .map_or_else(|| "signal".to_string(), |c| c.to_string())
            );
        }
        Err(error) => {
            if force_rebuild {
                panic!(
                    "[e2e pre-build] --force-rebuild-bundle: failed to run build script: {error}; \
                     refusing to run scenarios against the bundle on disk."
                );
            }
            eprintln!(
                "[e2e pre-build] Failed to run build script: {error}; \
                 falling back to daemon-side build."
            );
        }
    }
}

fn create_e2e_test_resources() -> E2ETestResources {
    let service_url = external_service_url();
    let is_external = service_url.is_some();
    let use_maven_startup = use_maven_startup_for_local_server();
    assert!(
        cli_binary().exists(),
        "CLI binary not found at {:?}. Run `cargo build` first.",
        cli_binary()
    );

    // Bind to 0.0.0.0 when running against an external Docker service so the
    // container can reach the fixture HTTP server on the host machine.
    // NOTE: 0.0.0.0 temporarily exposes the fixture server on all interfaces for
    // the duration of the test run; this is intentional and required for Docker
    // containers to connect back to the host, but should only occur in CI where
    // the runner is not exposed to untrusted networks.
    let bind_addr = if is_external { "0.0.0.0" } else { "127.0.0.1" };
    let fhost = fixture_host();
    let cross_origin_port: Arc<Mutex<Option<u16>>> = Arc::new(Mutex::new(None));
    let download_requests: Arc<AtomicUsize> = Arc::new(AtomicUsize::new(0));
    let fixture = FixtureServer::start(
        bind_addr,
        &fhost,
        cross_origin_port.clone(),
        download_requests.clone(),
    );
    let fixture_base_url = fixture.base_url();

    let browser4_base_url =
        service_url.unwrap_or_else(|| format!("http://127.0.0.1:{}", find_free_port()));

    let temp_root = e2e_temp_root_dir();
    fs::create_dir_all(&temp_root).unwrap_or_else(|error| {
        panic!(
            "failed to create e2e temp root {}: {error}",
            temp_root.display()
        )
    });
    let temp_dir = tempfile::Builder::new()
        .prefix("e2e-")
        .tempdir_in(&temp_root)
        .unwrap_or_else(|error| {
            panic!(
                "tempdir creation failed under {}: {error}",
                temp_root.display()
            )
        });
    let workspace_dir = temp_dir.path().join("workspace");
    let state_dir = temp_dir.path().join("state");
    let runtime_dir = temp_dir.path().join("runtime-data");
    fs::create_dir_all(&workspace_dir).unwrap();
    fs::create_dir_all(&state_dir).unwrap();
    fs::create_dir_all(&runtime_dir).unwrap();

    let invocation_dir = std::env::current_dir().expect("failed to read e2e invocation directory");

    let upload_file_path = temp_dir.path().join("upload.txt");
    fs::write(&upload_file_path, b"browser4-cli e2e upload payload")
        .expect("write upload file failed");

    // When --force-remote-bundle is active, forward the corresponding env
    // var to every CLI child process so it skips the local Maven/jlink build.
    let mut extra_env = Vec::new();
    if force_remote_bundle_for_local_server() {
        extra_env.push((FORCE_REMOTE_BUNDLE_CLI_ENV.to_string(), "1".to_string()));
    }
    // Tag the backend JVM so process-management tooling can distinguish
    // test-server instances from production ones, and pin the PEM knowledge
    // store inside this run's temp tree.  The store otherwise defaults to the
    // cwd-relative `knowledge/` of the installed runtime (see KnowledgeStore),
    // which survives into later scenarios of the same run — the experience
    // scenario would then be asserting against another scenario's deposits.
    //
    // `BROWSER4_SERVER_OPTS` is split on whitespace (see daemon.rs), so a temp
    // path containing spaces cannot be passed here; in that case the per-run
    // runtime dir still isolates the store between runs and the scenario's
    // assertions stay delta-based.  Against an external service
    // (`BROWSER4_E2E_SERVICE_URL`) this variable never reaches the backend, so
    // the scenario must not depend on it.
    let knowledge_dir = temp_dir.path().join("knowledge");
    let knowledge_dir_opt = if knowledge_dir.to_string_lossy().contains(char::is_whitespace) {
        eprintln!(
            "[e2e] temp path contains whitespace — leaving the PEM knowledge store at its \
             cwd-relative default for this run"
        );
        String::new()
    } else {
        format!(" -Dknowledge.dir={}", knowledge_dir.display())
    };
    extra_env.push((
        "BROWSER4_SERVER_OPTS".to_string(),
        format!("-Dapp.name=browser4-test{knowledge_dir_opt}"),
    ));
    // Skip JVM AOT cache training (JEP 483/515): on a fresh runtime bundle the
    // one-time training run can take ~2 minutes, blowing past the CLI command
    // timeout on the very first CLI-managed server start.  e2e tests do not
    // benchmark startup, so launch without AOT acceleration.
    extra_env.push((
        "BROWSER4_CLI_DISABLE_AOT_CACHE".to_string(),
        "1".to_string(),
    ));

    E2ETestResources {
        _temp_dir: temp_dir,
        _fixture: fixture,
        external_service: is_external,
        local_browser4_started: false,
        file_backed_llm_backend_ready: false,
        pending_cleanup: None,
        ctx: E2ECtx {
            fixture_base_url,
            cross_origin_port,
            download_requests,
            external_service: is_external,
            service_on_same_host: service_shares_this_host(&fhost),
            browser4_base_url,
            invocation_dir,
            use_maven_startup,
            workspace_dir,
            state_dir,
            runtime_dir,
            upload_file_path,
            step_timings: Vec::new(),
            extra_env,
            backend_cwd_in_runtime_dir: false,
        },
    }
}

// ---------------------------------------------------------------------------
// Scenario helpers
// ---------------------------------------------------------------------------

fn goto_interactive_page(ctx: &mut E2ECtx) {
    let interactive_url = ctx.interactive_url();
    run_command(ctx, &["goto", &interactive_url]);
    sleep(Duration::from_secs(2));
}

fn run_open_command(ctx: &mut E2ECtx) -> CliRunResult {
    let result = run_command(
        ctx,
        &[
            "open",
            &ctx.interactive_url(),
            OPEN_PROFILE_MODE_ARG,
            OPEN_INTERACT_LEVEL_ARG,
        ],
    );
    sleep(Duration::from_secs(2));
    return result;
}

/// Number of tool calls `mock_server` has recorded so far.
///
/// Call this immediately after [run_open_command] and slice the later snapshot
/// with it (`&tool_calls[after_open..]`).  A mock scenario opens with that
/// `open`, and the CLI records its own post-navigation work alongside it: one
/// `browser_evaluate` for the advisory block/challenge probe (`BLOCK_PROBE_JS`
/// in `main.rs`) plus the auto-appended `### Page` block's `page_url`/
/// `browser_snapshot`/`page_title`.  Counting from this offset keeps a scenario
/// measuring the command it runs instead of the navigation that precedes it, so
/// the navigation path can grow a call without every counting scenario silently
/// measuring the wrong thing.
fn tool_calls_before_command(mock_server: &MockBrowser4Server) -> usize {
    mock_server.snapshot().tool_calls.len()
}

fn batch_navigate_command(url: &str) -> String {
    format!("goto {url}")
}

fn write_json_fixture(ctx: &E2ECtx, file_name: &str, value: &serde_json::Value) -> PathBuf {
    let path = ctx.workspace_dir.join(file_name);
    let json = serde_json::to_string_pretty(value).expect("serialize JSON fixture failed");
    fs::write(&path, json).expect("write JSON fixture failed");
    path
}

fn open_resized_interactive_page(ctx: &mut E2ECtx) {
    goto_interactive_page(ctx);

    let resize_result = run_command(ctx, &["resize", "1280", "900"]);
    assert!(
        resize_result.stdout.contains("✓ Resized to"),
        "Expected '✓ Resized to' in resize output:\n{}",
        resize_result.stdout
    );

    let vw: u64 = eval_text(ctx, "window.innerWidth.toString()")
        .parse()
        .unwrap_or(0);
    let vh: u64 = eval_text(ctx, "window.innerHeight.toString()")
        .parse()
        .unwrap_or(0);
    assert_eq!(vw, 1280, "Expected viewport width 1280, got {vw}");
    assert_eq!(vh, 900, "Expected viewport height 900, got {vh}");
}

fn start_mock_swarm_session(ctx: &mut E2ECtx) -> MockBrowser4Server {
    let started_at = Instant::now();
    let mock_server = MockBrowser4Server::start();
    ctx.record_step("mock Browser4 server start", started_at.elapsed());
    ctx.browser4_base_url = mock_server.base_url();

    let swarm_create_result = run_command(
        ctx,
        &[
            "swarm",
            "create",
            "--profile-mode=TEMPORARY",
            "--max-open-tabs=12",
            "--max-browser-contexts=3",
            "--display-mode=HEADLESS",
        ],
    );
    assert!(
        swarm_create_result
            .stdout
            .contains("Swarm session created: SWARM"),
        "Expected swarm session creation output in:\n{}",
        swarm_create_result.stdout
    );
    assert_eq!(
        read_persisted_session_id_for_session(&ctx.state_dir, Some("SWARM")),
        "SWARM"
    );

    mock_server
}

fn assert_swarm_session_call(mock_server: &MockBrowser4Server) {
    let tool_calls = mock_server.snapshot().tool_calls;
    let open_session_call = tool_calls
        .iter()
        .find(|call| call.tool == "open_session")
        .expect("expected open_session call");
    assert_eq!(
        open_session_call.arguments["capabilities"]["profileMode"],
        "TEMPORARY"
    );
    assert_eq!(
        open_session_call.arguments["capabilities"]["maxOpenTabs"],
        "12"
    );
    assert_eq!(
        open_session_call.arguments["capabilities"]["maxBrowserContexts"],
        "3"
    );
    assert_eq!(
        open_session_call.arguments["capabilities"]["displayMode"],
        "HEADLESS"
    );
}

fn start_mock_crawl_session(ctx: &mut E2ECtx) -> MockBrowser4Server {
    let started_at = Instant::now();
    let mock_server = MockBrowser4Server::start();
    ctx.record_step("mock Browser4 server start (crawl)", started_at.elapsed());
    ctx.browser4_base_url = mock_server.base_url();

    // Write a minimal state file so the CLI can read and write session state.
    let state = serde_json::json!({
        "sessionId": "crawl-session-1",
        "baseUrl": mock_server.base_url(),
    });
    fs::write(state_file_path(&ctx.state_dir, None), state.to_string())
        .expect("write state fixture for crawl");

    mock_server
}

fn cleanup_browser4_sessions_with_ctx(ctx: &E2ECtx) -> Result<Vec<TimedStep>, String> {
    let started_at = Instant::now();
    let result = run_cli_process(ctx, &["close-all"]);
    let duration = started_at.elapsed();

    let mut steps = vec![TimedStep::new(
        "browser4 session cleanup (close-all)",
        duration,
    )];
    if result.exit_code == 0 {
        assert!(
            !result.stderr.contains("Unknown diagnostic command"),
            "browser4-cli close-all should not emit JVM diagnostic errors.\nstdout:>>>\n{}\n<<<\nstderr:>>>\n{}\n<<<",
            result.stdout,
            result.stderr
        );
        let health_started_at = Instant::now();
        wait_for_health(&ctx.browser4_base_url, 15_000).map_err(|error| {
            format!(
                "browser4-cli close-all should keep the Browser4 backend alive for subsequent commands:\n{}\nstdout:>>>\n{}\n<<<\nstderr:>>>\n{}\n<<<",
                error, result.stdout, result.stderr
            )
        })?;
        steps.push(TimedStep::new(
            "browser4 service remains healthy after close-all",
            health_started_at.elapsed(),
        ));
        return Ok(steps);
    }

    let fallback_started_at = Instant::now();
    stop_owned_browser4_servers_forcibly();
    steps.push(TimedStep::new(
        "browser4 forced cleanup fallback",
        fallback_started_at.elapsed(),
    ));
    let errors = vec![format!(
        "browser4-cli close-all failed (exit={}):\nstdout:>>>\n{}\n<<<\nstderr:>>>\n{}\n<<<",
        result.exit_code, result.stdout, result.stderr
    )];
    Err(errors.join("\n\n"))
}

fn cleanup_browser4_sessions(resources: &mut E2ETestResources) -> Result<Vec<TimedStep>, String> {
    let steps = cleanup_browser4_sessions_with_ctx(&resources.ctx)?;
    if !resources.external_service {
        resources.local_browser4_started = true;
    }
    Ok(steps)
}

#[derive(Clone, Copy, Debug)]
enum ScenarioCleanupMode {
    Synchronous,
    Deferred,
    None,
}

fn cleanup_after_scenario(
    resources: &mut E2ETestResources,
    scenario_name: &str,
    requires_browser4: bool,
    cleanup_mode: ScenarioCleanupMode,
) -> Result<Vec<TimedStep>, String> {
    if !requires_browser4 {
        return Ok(Vec::new());
    }

    match cleanup_mode {
        ScenarioCleanupMode::Synchronous => cleanup_browser4_sessions(resources),
        ScenarioCleanupMode::Deferred => {
            assert!(
                resources.pending_cleanup.is_none(),
                "pending Browser4 cleanup already exists"
            );

            let started_at = Instant::now();
            let ctx = resources.ctx.clone();
            resources.pending_cleanup = Some((
                scenario_name.to_string(),
                thread::spawn(move || cleanup_browser4_sessions_with_ctx(&ctx)),
            ));

            Ok(vec![TimedStep::new(
                "browser4 session cleanup scheduled (async)",
                started_at.elapsed(),
            )])
        }
        ScenarioCleanupMode::None => Ok(Vec::new()),
    }
}

fn run_final_cleanup() -> Result<Vec<TimedStep>, String> {
    let started_at = Instant::now();
    stop_owned_browser4_servers_forcibly();
    let steps = vec![TimedStep::new(
        "browser4 final service cleanup",
        started_at.elapsed(),
    )];
    Ok(steps)
}

// ---------------------------------------------------------------------------
// Command-coverage helpers
// ---------------------------------------------------------------------------
//
// Exclusion status is now encoded directly in each CommandDef via the
// `e2e_coverage: E2eCoverage::Excluded` field in `commands.rs`.  The compiler
// guarantees every command declares its status, so there is no separate
// excluded list to maintain here.

/// The set of commands that the e2e scenario functions exercise via
/// [`run_command`] / [`run_command_expecting_failure`].  This must be kept in
/// sync with what the test functions actually call.
///
/// Commands marked `E2eCoverage::Tested` in `commands.rs` must appear here;
/// commands marked `E2eCoverage::Excluded` must not (except `batch`, which
/// is conditionally promoted when `--enable-batch-scenario` is active).
fn tested_commands(include_batch_command: bool) -> HashSet<&'static str> {
    let mut commands: HashSet<&'static str> = [
        // test_session_lifecycle
        "open",
        "list",
        "close",
        // test_attach_tab_self_heal_and_create_tab — attach to an external
        // Chrome, survive its driven tab being closed, and `--create-tab`
        "attach",
        // test_close_active_session — the documented alias of close
        "disconnect",
        // test_session_default_*
        "session-default",
        // test_close_*, test_close_all_*
        "close-all",
        // test_kill_all_*
        "kill-all",
        // test_stop_*
        "stop",
        // test_status_*
        "status",
        // discover — one-shot browser inventory, client-side (no backend)
        "discover",
        // test_install_*, test_upgrade_*
        "install",
        "upgrade",
        // test_navigation_and_storage
        "goto",
        "go-back",
        "go-forward",
        "reload",
        "delete-data",
        // test_storage_state_commands
        "state-save",
        "state-load",
        "cookie-list",
        "cookie-get",
        "cookie-set",
        "cookie-delete",
        "cookie-clear",
        "localstorage-list",
        "localstorage-get",
        "localstorage-set",
        "localstorage-delete",
        "localstorage-clear",
        "sessionstorage-list",
        "sessionstorage-get",
        "sessionstorage-set",
        "sessionstorage-delete",
        "sessionstorage-clear",
        // test_interaction_commands
        "resize",
        "type",
        "fill",
        "press",
        "keydown",
        "keyup",
        // test_pointer_commands
        "click",
        "dblclick",
        "hover",
        "drag",
        // test_form_controls_and_exports
        "select",
        "check",
        "uncheck",
        "upload",
        "console",
        "snapshot",
        "snapshot-grep",
        "screenshot",
        "pdf",
        // test_swarm_session_and_agent_tools
        "extract",
        "summarize",
        // test_agent_task_commands
        "agent-run",
        "agent-status",
        "agent-result",
        // test_agent_list_*, test_agent_full_lifecycle_with_mock
        "agent-list",
        // test_chat_commands
        "chat",
        "chat-result",
        // test_swarm_submission_commands
        "swarm-create",
        "swarm-submit",
        "swarm-status",
        "swarm-result",
        // test_mouse_and_dialog
        "mousemove",
        "mousedown",
        "mouseup",
        "dialog-accept",
        "dialog-dismiss",
        // test_mousewheel
        "mousewheel",
        // test_tab_commands
        "tab-list",
        "tab-new",
        "tab-select",
        "tab-close",
        // test_e2e_frame_switch_commands
        "frame",
        "frames",
        "page-info",
        // eval is exercised directly by dedicated scenarios and shared helpers
        "eval",
        // test_cdp_command
        "cdp",
        // test_network_requests_and_har
        "network-requests",
        "network-request",
        "network-route",
        "network-unroute",
        "network-routes",
        "har-start",
        "har-stop",
        // test_tool_call_command
        "tool-call",
        // test_htmlsnapshot_*
        "htmlsnapshot",
        "htmlsnapshot-capture",
        "htmlsnapshot-get",
        "htmlsnapshot-get-all",
        "htmlsnapshot-query",
        "htmlsnapshot-export",
        "htmlsnapshot-summary",
        "htmlsnapshot-algorithms",
        "htmlsnapshot-grep",
        "htmlsnapshot-inspect",
        "htmlsnapshot-readability",
        // crawl commands
        "crawl",
        "crawl-cancel",
        "crawl-clear",
        "crawl-list",
        "crawl-result",
        "crawl-resume",
        "crawl-status",
        // test_wait_*
        "wait",
        // webdb commands
        "webdb-export",
        "webdb-normalize",
        // page scrape commands
        "scrape",
        "scrape-formats",
        // test_e2e_mock_profile_import_command
        "profile-import",
        // test_e2e_mock_star_gh_api
        "star",
        // test_mock_agent_browser_command_gaps
        "dialog-status",
        "errors",
        "focus",
        "is-visible",
        "is-enabled",
        "is-checked",
        "key",
        "keyboard",
        "scrollintoview",
        "pushstate",
        "highlight",
        "set",
        "window-new",
        // test_mock_config_commands
        "config",
        "config-list",
        "config-get",
        "config-set",
        "config-delete",
        // test_mock_agent_cancel_command
        "agent-cancel",
        // test_mock_agent_answer_command
        "agent-answer",
        // test_mock_snapshot_diff_command
        "diff-snapshot",
        // test_mock_profiles_list_command
        "profiles-list",
        // test_mock_code_command_family
        "code-read",
        "code-write",
        "code-append",
        "code-replace",
        "code-delete",
        "code-copy",
        "code-move",
        "code-list",
        "code-stat",
        "code-glob",
        "code-grep",
        "code-mkdir",
        "code-diff",
        "code-changes",
        "code-shell",
        "code-shell-output",
        "code-shell-status",
        "code-shell-kill",
        "code-shell-wait",
        "code-scaffold",
        "code-validate",
        "code-mvn",
        "code-run",
        "code-devtask",
        "code-impact",
        "code-workspace",
        "code-javap",
        // test_mock_vitals_commands
        "vitals",
        "web-vitals",
        // test_mock_doctor_status_command
        "doctor-status",
        // test_live_download_command (real browser + download fixture)
        "download",
        // test_live_profiler_commands (real browser CDP profiler)
        "profiler-start",
        "profiler-stop",
        // test_experience_web_roundtrip (real page → save/query/list/deep-learn)
        "experience-save",
        "experience-query",
        "experience-list",
        "experience-deep-learn",
    ]
    .into();

    if include_batch_command {
        commands.insert("batch");
    }

    commands
}

// ---------------------------------------------------------------------------
// Entry point — custom sequential harness
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Coverage assertion — runs without a server
// ---------------------------------------------------------------------------

/// Verify that every command defined in `all_commands()` has a consistent
/// e2e coverage status.
///
/// Commands carry their exclusion status in the `e2e_coverage` field of
/// [`CommandDef`].  This function cross-references those fields with
/// [`tested_commands`] to catch mismatches:
///
/// - A command marked `E2eCoverage::Tested` must have a corresponding entry
///   in `tested_commands()` (otherwise the scenario is missing).
/// - A command marked `E2eCoverage::Excluded` must *not* appear in
///   `tested_commands()` (otherwise the field is stale).
/// - Every name in `tested_commands()` must resolve to a command whose field
///   is `Tested` (or `batch`, which is promoted at runtime).
///
/// This check does **not** require a running server.
fn verify_e2e_command_coverage(include_batch_command: bool) {
    let commands = all_commands();
    let tested = tested_commands(include_batch_command);

    // 1. Every Tested command must appear in tested_commands().
    let mut untested: Vec<&str> = commands
        .iter()
        .filter(|c| {
            let effective = if c.name == "batch" && include_batch_command {
                E2eCoverage::Tested
            } else {
                c.e2e_coverage
            };
            effective == E2eCoverage::Tested && !tested.contains(c.name)
        })
        .map(|c| c.name)
        .collect();
    untested.sort();
    assert!(
        untested.is_empty(),
        "Commands marked E2eCoverage::Tested but missing from tested_commands(): \
         {untested:?}. Add a scenario and include the command in tested_commands()."
    );

    // 2. Every Excluded command (except batch) must NOT appear in tested_commands().
    let mut overincluded: Vec<&str> = commands
        .iter()
        .filter(|c| {
            c.e2e_coverage == E2eCoverage::Excluded && c.name != "batch" && tested.contains(c.name)
        })
        .map(|c| c.name)
        .collect();
    overincluded.sort();
    assert!(
        overincluded.is_empty(),
        "Commands marked E2eCoverage::Excluded but present in tested_commands(): \
         {overincluded:?}. Either write an e2e test and change the status to \
         Tested, or remove it from tested_commands()."
    );

    // 3. No stale entries: every name in tested_commands() must exist.
    let all_names: HashSet<&str> = commands.iter().map(|c| c.name).collect();
    let mut stale: Vec<&str> = tested
        .iter()
        .copied()
        .filter(|name| !all_names.contains(name))
        .collect();
    stale.sort();
    assert!(
        stale.is_empty(),
        "Stale command names in tested_commands() that no longer exist in \
         commands.rs: {stale:?}"
    );
}

fn format_duration(duration: Duration) -> String {
    format!("{:.2}s", duration.as_secs_f64())
}

fn format_duration_human(duration: Duration) -> String {
    let secs = duration.as_secs();
    if secs == 0 {
        return "<1s".to_string();
    }

    let hours = secs / 3600;
    let minutes = (secs % 3600) / 60;
    let seconds = secs % 60;

    if hours > 0 {
        format!("{}h {}m", hours, minutes)
    } else if minutes > 0 {
        format!("{}m {}s", minutes, seconds)
    } else {
        format!("{}s", seconds)
    }
}

fn render_progress_bar(done: usize, total: usize, width: usize) -> String {
    if total == 0 {
        return "-".repeat(width);
    }

    let filled = ((done * width) + (total / 2)) / total;
    let filled = filled.min(width);
    format!("{}{}", "#".repeat(filled), "-".repeat(width - filled))
}

fn render_progress_percent(done: usize, total: usize) -> usize {
    if total == 0 {
        100
    } else {
        (done * 100) / total
    }
}

fn print_timing_steps(steps: &[TimedStep]) {
    for (index, step) in steps.iter().enumerate() {
        println!(
            "    {}. {}: {}",
            index + 1,
            step.name,
            format_duration(step.duration)
        );
    }
}

fn run_named_test<F>(name: &str, test_fn: F) -> TimingReport
where
    F: FnOnce(),
{
    print!("{} test {name} ... ", Local::now());

    std::io::stdout().flush().expect("stdout flush failed");
    let started_at = Instant::now();
    test_fn();
    let duration = started_at.elapsed();
    println!("ok ({})", format_duration(duration));
    TimingReport::new(name, duration, vec![TimedStep::new("test body", duration)])
}

fn panic_payload_to_string(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "<non-string panic>".to_string())
}

fn parse_expected_actual_from_message(message: &str) -> Option<(String, String)> {
    let mut left: Option<String> = None;
    let mut right: Option<String> = None;

    for line in message.lines() {
        let trimmed = line.trim();
        if let Some(value) = trimmed.strip_prefix("left:") {
            left = Some(value.trim().to_string());
        }
        if let Some(value) = trimmed.strip_prefix("right:") {
            right = Some(value.trim().to_string());
        }
    }

    if let (Some(actual), Some(expected)) = (left, right) {
        return Some((expected, actual));
    }

    let expected_marker = "Expected '";
    let got_marker = "', got '";
    if let Some(expected_start) = message.find(expected_marker) {
        let expected_value_start = expected_start + expected_marker.len();
        if let Some(got_start_rel) = message[expected_value_start..].find(got_marker) {
            let got_start = expected_value_start + got_start_rel;
            let expected = message[expected_value_start..got_start].to_string();
            let actual_start = got_start + got_marker.len();
            if let Some(actual_end_rel) = message[actual_start..].find('"') {
                let actual = message[actual_start..actual_start + actual_end_rel].to_string();
                return Some((expected, actual));
            }
            if let Some(actual_end_rel) = message[actual_start..].find('\'') {
                let actual = message[actual_start..actual_start + actual_end_rel].to_string();
                return Some((expected, actual));
            }
        }
    }

    None
}

fn failure_from_panic(phase: &str, message: String) -> FailureDetail {
    let (expected, actual) = parse_expected_actual_from_message(&message).unwrap_or_else(|| {
        (
            "assertion condition is satisfied".to_string(),
            message
                .lines()
                .next()
                .unwrap_or_default()
                .trim()
                .to_string(),
        )
    });

    FailureDetail {
        phase: phase.to_string(),
        expected,
        actual,
        message,
    }
}

fn failure_from_cleanup_error(error: String) -> FailureDetail {
    FailureDetail {
        phase: "cleanup".to_string(),
        expected: "scenario cleanup succeeds".to_string(),
        actual: error.clone(),
        message: error,
    }
}

/// Directory where a scenario's file-backed mock LLM responses live.
pub(crate) fn file_backed_llm_response_dir(ctx: &E2ECtx) -> PathBuf {
    ctx.workspace_dir.join("mock-llm-responses")
}

/// Write scripted LLM replies for a file-backed mock LLM scenario. The outer
/// test prepares these files before `agent run` so the backend never talks to a
/// real provider.  A shared directory is reused across scenarios; the marker
/// file tells the backend's FileBackedChatModel to reset its sequence counter.
pub(crate) fn write_file_backed_llm_responses(
    ctx: &E2ECtx,
    scenario_name: &str,
    responses: &[&str],
) -> PathBuf {
    let dir = file_backed_llm_response_dir(ctx);
    if dir.exists() {
        fs::remove_dir_all(&dir).expect("clear previous mock LLM responses");
    }
    fs::create_dir_all(&dir).expect("create mock LLM response directory");
    fs::write(dir.join("scenario.txt"), scenario_name).expect("write mock LLM scenario marker");
    for (index, response) in responses.iter().enumerate() {
        let file = dir.join(format!("{index:03}.json"));
        fs::write(&file, response).expect("write mock LLM response file");
    }
    dir
}

/// Apply per-scenario environment for the file-backed mock LLM before the
/// Browser4 backend starts, so the backend JVM inherits it on launch.
fn apply_scenario_server_env(name: &str, ctx: &mut E2ECtx) {
    // Clear any stale test-LLM configuration first. Empty values are treated as
    // disabled by TestChatModelFactory, so non-mock scenarios stay on the real
    // provider path.
    ctx.set_env("BROWSER4_TEST_LLM_RESPONSE_FILE", "");
    ctx.set_env("BROWSER4_TEST_LLM_RESPONSE_DIR", "");

    // The file-backed model is a fixed script consumed one file per chat call.
    // The task title (`browser4.agent.title.enabled`, default on) is a second,
    // ASYNC consumer of the same model: it races the loop for the next file, so
    // a scripted conversation cannot be deterministic while it is enabled — the
    // loop then gets a response meant for the titler (or exhausts the script,
    // which is what "consumed 3 of 3 file(s)" reported). The title is decoration
    // (unit-covered by `task title: ...`), so mock-LLM scenarios turn it off and
    // every other scenario restores the normal setting.
    const TITLE_OFF: &str = " -Dbrowser4.agent.title.enabled=false";
    if let Some((_, opts)) = ctx
        .extra_env
        .iter_mut()
        .find(|(key, _)| key == "BROWSER4_SERVER_OPTS")
    {
        if let Some(restored) = opts.strip_suffix(TITLE_OFF) {
            *opts = restored.to_string();
        }
        if name.starts_with("test_e2e_agent_run_mock_llm_") {
            opts.push_str(TITLE_OFF);
        }
    }

    if name.starts_with("test_e2e_agent_run_mock_llm_") {
        let dir = file_backed_llm_response_dir(ctx);
        fs::create_dir_all(&dir).expect("create mock LLM response directory");
        let dir_str = dir.to_string_lossy().into_owned();
        ctx.set_env("BROWSER4_TEST_LLM_RESPONSE_DIR", &dir_str);
    }
}

/// Why the file-backed mock-LLM scenarios are skipped: the backend build has no
/// file-backed chat model, so scripted replies could never be served.
const MOCK_LLM_SKIP_REASON: &str = "backend does not support file-backed mock LLM responses";

/// Skip a scenario whose declared host requirement this service cannot meet —
/// BEFORE any setup runs, so nothing is started for a test that cannot pass.
///
/// Returns the already-reported outcome when the scenario is skipped, or `None`
/// when it should run.  A skip is never silent: `SKIPPED` is printed with the
/// reason, the run is annotated under GitHub Actions, and the summary lists the
/// reason — a green run must not be mistaken for coverage
/// (see [scenarios::SAME_HOST_ONLY_SCENARIOS]).
fn skip_before_setup(
    resources: &E2ETestResources,
    scenario: &scenarios::ScenarioDef,
    display_name: &str,
) -> Option<ScenarioOutcome> {
    let reason = scenario.same_host_only_reason()?;
    if resources.ctx.service_on_same_host {
        return None;
    }
    println!(
        "{} SKIPPED ({}) - needs the Browser4 service on this host: {reason}",
        Local::now(),
        display_name
    );
    if std::env::var("GITHUB_ACTIONS").is_ok() {
        println!(
            "::notice title=Skipped e2e scenario::{display_name} skipped: needs the Browser4 \
             service on this host (external service configured), not a test failure"
        );
    }
    let report = TimingReport::new(display_name, Duration::ZERO, Vec::new());
    Some(ScenarioOutcome::skipped(reason, report))
}

fn run_named_scenario(
    name: &str,
    resources: &mut E2ETestResources,
    requires_browser4: bool,
    restart_browser4: bool,
    cleanup_mode: ScenarioCleanupMode,
    fail_fast: bool,
    test_fn: fn(&mut E2ECtx),
) -> ScenarioOutcome {
    println!("{} testing {name} ... ", Local::now());

    std::io::stdout().flush().expect("stdout flush failed");
    resources.ctx.clear_step_timings();
    apply_scenario_server_env(name, &mut resources.ctx);
    let is_mock_llm_scenario = name.starts_with("test_e2e_agent_run_mock_llm_");
    let force_mock_llm_restart =
        is_mock_llm_scenario && !resources.file_backed_llm_backend_ready;
    // Save and restore browser4_base_url so that mock-server scenarios which
    // temporarily point it at a MockBrowser4Server don't leak a stale URL into
    // subsequent real-backend scenarios that consult external_service + base_url.
    let saved_browser4_base_url = resources.ctx.browser4_base_url.clone();
    let total_started_at = Instant::now();
    let mut harness_steps = Vec::new();
    if fail_fast {
        if requires_browser4 {
            let pending_steps = resources
                .join_pending_cleanup_if_any()
                .unwrap_or_else(|error| panic!("{error}"));
            harness_steps.extend(pending_steps);

            let setup_steps = if restart_browser4 || force_mock_llm_restart {
                println!("restarting browser4 ...");
                resources.restart_browser4()
            } else {
                resources.ensure_browser4()
            };
            harness_steps.extend(setup_steps);
            if is_mock_llm_scenario {
                resources.file_backed_llm_backend_ready = true;
            }
        }
        if is_mock_llm_scenario
            && !backend_supports_file_backed_mock_llm(&resources.ctx.browser4_base_url)
        {
            println!("SKIPPED ({}) - {MOCK_LLM_SKIP_REASON}", name);
            resources.ctx.browser4_base_url = saved_browser4_base_url;
            let report = TimingReport::new(name, total_started_at.elapsed(), harness_steps);
            return ScenarioOutcome::skipped(MOCK_LLM_SKIP_REASON, report);
        }
        test_fn(&mut resources.ctx);
        let mut steps = harness_steps;
        steps.extend(resources.ctx.take_step_timings());
        let cleanup_steps =
            cleanup_after_scenario(resources, name, requires_browser4, cleanup_mode)
                .unwrap_or_else(|error| panic!("{error}"));
        steps.extend(cleanup_steps);
        let report = TimingReport::new(name, total_started_at.elapsed(), steps);
        println!("ok ({})", format_duration(report.total));
        resources.ctx.browser4_base_url = saved_browser4_base_url;
        return ScenarioOutcome::ran(report, Vec::new());
    }

    // Wrap the test in catch_unwind so that Browser4 and Chrome are always
    // force-stopped even when the test panics, preventing leaked processes
    // from contaminating later scenarios.
    let mut mock_llm_unsupported = false;
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        if requires_browser4 {
            let pending_steps = resources
                .join_pending_cleanup_if_any()
                .unwrap_or_else(|error| panic!("{error}"));
            harness_steps.extend(pending_steps);

            let setup_steps = if restart_browser4 || force_mock_llm_restart {
                println!("restarting browser4 ...");
                resources.restart_browser4()
            } else {
                resources.ensure_browser4()
            };
            harness_steps.extend(setup_steps);
            if is_mock_llm_scenario {
                resources.file_backed_llm_backend_ready = true;
            }
        }
        if is_mock_llm_scenario
            && !backend_supports_file_backed_mock_llm(&resources.ctx.browser4_base_url)
        {
            mock_llm_unsupported = true;
            return;
        }
        test_fn(&mut resources.ctx);
    }));

    if mock_llm_unsupported {
        println!("SKIPPED ({}) - {MOCK_LLM_SKIP_REASON}", name);
        resources.ctx.browser4_base_url = saved_browser4_base_url;
        let report = TimingReport::new(name, total_started_at.elapsed(), harness_steps);
        return ScenarioOutcome::skipped(MOCK_LLM_SKIP_REASON, report);
    }

    let cleanup_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        cleanup_after_scenario(resources, name, requires_browser4, cleanup_mode)
    }));

    let mut steps = harness_steps;
    steps.extend(resources.ctx.take_step_timings());

    let cleanup_error = match cleanup_result {
        Ok(Ok(cleanup_steps)) => {
            steps.extend(cleanup_steps);
            None
        }
        Ok(Err(error)) => Some(error),
        Err(payload) => Some(panic_payload_to_string(payload.as_ref())),
    };
    let report = TimingReport::new(name, total_started_at.elapsed(), steps);
    let mut failures = Vec::new();

    // Restore the original browser4_base_url so that mock-server scenarios
    // which temporarily pointed it at a MockBrowser4Server don't leak a
    // stale URL into subsequent real-backend scenarios.
    resources.ctx.browser4_base_url = saved_browser4_base_url;

    match result {
        Ok(()) => {
            if let Some(error) = cleanup_error {
                println!("FAILED ({}) - {}", format_duration(report.total), error);
                print_timing_steps(&report.steps);
                failures.push(failure_from_cleanup_error(error));
                return ScenarioOutcome::ran(report, failures);
            }
            println!("ok ({})", format_duration(report.total));
            ScenarioOutcome::ran(report, failures)
        }
        Err(payload) => {
            let msg = panic_payload_to_string(payload.as_ref());
            println!("FAILED ({}) - {}", format_duration(report.total), msg);
            if let Some(error) = cleanup_error {
                println!("cleanup FAILED - {error}");
                failures.push(failure_from_cleanup_error(error));
            }
            print_timing_steps(&report.steps);
            failures.push(failure_from_panic("scenario", msg));
            ScenarioOutcome::ran(report, failures)
        }
    }
}

#[derive(Debug)]
enum ScenarioFilter {
    Scenario(String),
    From(String),
    Failed,
}

#[derive(Debug)]
struct RunOptions {
    scenario_filter: Option<ScenarioFilter>,
    scenario_limit: Option<usize>,
    has_positional_filter: bool,
    fail_fast: bool,
    list_only: bool,
    list_groups: bool,
    batch_only: bool,
    /// Include scenarios that are excluded by default (batch, install, etc.).
    /// Replaces the old --enable-batch-scenario / --enable-install-scenario flags.
    enable_all: bool,
    /// Include the stealth scenarios, which drive real bot-detection services over the
    /// public internet (`--enable-stealth-scenario`).
    enable_stealth_scenario: bool,
    force_remote_bundle: bool,
    /// Rebuild the local runtime bundle before running scenarios instead of reusing the one on
    /// disk (`--force-rebuild-bundle`).  Without it a scenario can silently exercise stale backend
    /// code: the CLI daemon reuses an assembled bundle, and neither the harness nor the daemon
    /// compares the bundle against the checked-out sources.
    force_rebuild_bundle: bool,
    /// When non-empty, only scenarios matching at least one of these group
    /// names are selected.  An empty Vec means no group filter is applied.
    groups: Vec<String>,
    /// Maximum scenario level to run.  Defaults to `Basic` so the suite
    /// finishes faster.  Pass `--level=EXTENDED` (or `--level=all`) to
    /// include longer-running / edge-case tests.  Pass `--level=SMOKE`
    /// for a sub-15-second critical-path gate.
    max_level: scenarios::ScenarioLevel,
    /// Suppress per-test timing output; only show pass/fail summary.
    quiet: bool,
    /// Stream CLI child-process output to the terminal for debugging.
    verbose: bool,
    /// Number of failing scenarios tolerated before the run fails
    /// (`--max-failures=<count>`, default [`MAX_ALLOWED_FAILED_SCENARIOS`]).
    /// `0` means "every failure fails the run".
    max_allowed_failures: usize,
}

fn parse_scenario_limit(raw: &str) -> usize {
    let normalized = raw.trim();
    assert!(
        !normalized.is_empty(),
        "Missing value for --scenario-limit. Use --scenario-limit=<count>"
    );

    let limit = normalized.parse::<usize>().unwrap_or_else(|_| {
        panic!(
            "Invalid --scenario-limit '{}'. Expected a positive integer.",
            normalized
        )
    });
    assert!(
        limit >= 1,
        "Invalid --scenario-limit '{}'. Value must be >= 1.",
        normalized
    );

    limit
}

/// Parse the `--max-failures=<count>` value.  `0` is valid and means "fail on
/// the first failing scenario".
fn parse_max_failures(raw: &str) -> usize {
    let normalized = raw.trim();
    assert!(
        !normalized.is_empty(),
        "Missing value for --max-failures. Use --max-failures=<count>"
    );

    normalized.parse::<usize>().unwrap_or_else(|_| {
        panic!(
            "Invalid --max-failures '{}'. Expected a non-negative integer (0 = no tolerance).",
            normalized
        )
    })
}

fn apply_scenario_limit_filter(
    selected_scenarios: Vec<scenarios::ScenarioDef>,
    scenario_limit: Option<usize>,
) -> Vec<scenarios::ScenarioDef> {
    let Some(limit) = scenario_limit else {
        return selected_scenarios;
    };

    selected_scenarios.into_iter().take(limit).collect()
}

/// Parse a value from `--flag=value` or `--flag value` syntax.
/// Returns `Some(parsed_value)` if the current arg matches the flag,
/// or `None` if it doesn't.
fn parse_value_flag<T>(
    arg: &str,
    flag: &str,
    args: &mut impl Iterator<Item = String>,
    parse: impl FnOnce(String) -> T,
) -> Option<T> {
    if let Some(value) = arg.strip_prefix(&format!("--{flag}=")) {
        return Some(parse(value.to_string()));
    }
    if arg == format!("--{flag}") {
        let value = args.next().unwrap_or_else(|| {
            panic!("Missing value for --{flag}. Use --{flag}=<value> or --{flag} <value>")
        });
        return Some(parse(value));
    }
    None
}

/// Check if `arg` is one of libtest's own flags, which `cargo test` forwards to this harness
/// (`--nocapture`, `--test-threads=4`, `--show-output`, …).  They are not the harness's to
/// validate, and reporting them as unrecognized drowns out the flags that really are.
fn is_libtest_flag(arg: &str) -> bool {
    const LIBTEST_FLAGS: &[&str] = &[
        "--nocapture",
        "--test-threads",
        "--exact",
        "--ignored",
        "--include-ignored",
        "--show-output",
        "--format",
        "--logfile",
        "--skip",
        "--bench",
    ];
    let name = arg.split('=').next().unwrap_or(arg);
    LIBTEST_FLAGS.contains(&name)
}

/// Check if `arg` matches a boolean flag `--name` or its short alias `-X`.
fn match_bool_flag(arg: &str, long: &str, short: &str) -> bool {
    arg == format!("--{long}") || arg == short
}

/// Check if `arg` starts a value flag (either `--name=...` or `--name` or `-X`).
/// Returns the value if the next-arg form (`--name value` or `-X value`) is used,
/// otherwise returns the =value or short-alias next-arg.
fn match_value_flag_start(arg: &str, long: &str, short: &str) -> Option<String> {
    if let Some(value) = arg.strip_prefix(&format!("--{long}=")) {
        return Some(value.to_string());
    }
    // Support short-flag-with-equals form: -L=ALL, -s=pattern, etc.
    if let Some(value) = arg.strip_prefix(&format!("{short}=")) {
        return Some(value.to_string());
    }
    if arg == format!("--{long}") || arg == short {
        return Some(String::new()); // caller reads next arg
    }
    None
}

fn parse_run_options() -> RunOptions {
    let mut args = std::env::args().skip(1);
    let mut scenario = None;
    let mut scenario_from = None;
    let mut scenario_limit = None;
    let mut rerun_failed = false;
    let mut fail_fast = false;
    let mut has_positional_filter = false;
    let mut list_only = false;
    let mut list_groups = false;
    let mut batch_only = false;
    let mut enable_all = false;
    let mut enable_stealth_scenario = false;
    let mut force_remote_bundle = false;
    let mut force_rebuild_bundle = false;
    let mut quiet = false;
    let mut verbose = false;
    let mut max_allowed_failures = MAX_ALLOWED_FAILED_SCENARIOS;
    let mut groups: Vec<String> = Vec::new();
    let mut max_level = scenarios::ScenarioLevel::Basic;

    while let Some(arg) = args.next() {
        // --help / -h
        if match_bool_flag(&arg, "help", "-h") {
            print!("{HELP_TEXT}");
            std::process::exit(0);
        }

        // --list / -l
        if match_bool_flag(&arg, "list", "-l") {
            list_only = true;
            continue;
        }

        // --list-groups / -G
        if match_bool_flag(&arg, "list-groups", "-G") {
            list_groups = true;
            continue;
        }

        // --fail-fast / -F
        if match_bool_flag(&arg, "fail-fast", "-F") {
            fail_fast = true;
            continue;
        }

        // --failed
        if arg == "--failed" {
            rerun_failed = true;
            continue;
        }

        // --batch-only
        if arg == "--batch-only" {
            batch_only = true;
            continue;
        }

        // --enable-all / -a
        if match_bool_flag(&arg, "enable-all", "-a") {
            enable_all = true;
            continue;
        }

        // --enable-stealth-scenario / -t
        if match_bool_flag(&arg, "enable-stealth-scenario", "-t") {
            enable_stealth_scenario = true;
            continue;
        }

        // --force-remote-bundle / -R
        if match_bool_flag(&arg, "force-remote-bundle", "-R") {
            force_remote_bundle = true;
            continue;
        }

        // --force-rebuild-bundle
        if arg == "--force-rebuild-bundle" {
            force_rebuild_bundle = true;
            continue;
        }

        // --quiet / -q
        if match_bool_flag(&arg, "quiet", "-q") {
            quiet = true;
            continue;
        }

        // --verbose / -v
        if match_bool_flag(&arg, "verbose", "-v") {
            verbose = true;
            continue;
        }

        // --level / -L
        if let Some(value) = match_value_flag_start(&arg, "level", "-L") {
            let val = if value.is_empty() {
                args.next().unwrap_or_else(|| {
                panic!("Missing value for --level. Use --level=<SMOKE|BASIC|EXTENDED|ALL> or --level <SMOKE|BASIC|EXTENDED|all>")
            })
            } else {
                value
            };
            max_level = scenarios::ScenarioLevel::from_arg(&val).unwrap_or_else(|error| {
                panic!("{error}");
            });
            continue;
        }

        // --scenario / -s
        if let Some(value) = match_value_flag_start(&arg, "scenario", "-s") {
            let val = if value.is_empty() {
                args.next().unwrap_or_else(|| {
                panic!("Missing value for --scenario. Use --scenario=<name|pattern> or --scenario <name|pattern>")
            })
            } else {
                value
            };
            scenario = Some(val);
            continue;
        }

        // --scenario-from / -f
        if let Some(value) = match_value_flag_start(&arg, "scenario-from", "-f") {
            let val = if value.is_empty() {
                args.next().unwrap_or_else(|| {
                panic!("Missing value for --scenario-from. Use --scenario-from=<name> or --scenario-from <name>")
            })
            } else {
                value
            };
            scenario_from = Some(val);
            continue;
        }

        // --scenario-limit / -n
        if let Some(value) = match_value_flag_start(&arg, "scenario-limit", "-n") {
            let val = if value.is_empty() {
                args.next().unwrap_or_else(|| {
                panic!("Missing value for --scenario-limit. Use --scenario-limit=<count> or --scenario-limit <count>")
            })
            } else {
                value
            };
            scenario_limit = Some(parse_scenario_limit(&val));
            continue;
        }

        // --group / -g
        if let Some(value) = match_value_flag_start(&arg, "group", "-g") {
            let val = if value.is_empty() {
                args.next().unwrap_or_else(|| {
                    panic!("Missing value for --group. Use --group=<name> or --group <name>")
                })
            } else {
                value
            };
            groups.push(val);
            continue;
        }

        // --max-failures=<count>
        if let Some(value) = parse_value_flag(&arg, "max-failures", &mut args, |raw| {
            parse_max_failures(&raw)
        }) {
            max_allowed_failures = value;
            continue;
        }

        // --scenario-range (deprecated)
        if arg == "--scenario-range" || arg.starts_with("--scenario-range=") {
            eprintln!(
                "--scenario-range has been removed. Use --scenario-limit=<count> together with \
                 existing selectors (for example --scenario-from=... --scenario-limit=5)."
            );
            std::process::exit(1);
        }

        // Warn about unrecognized --flags, but stay quiet about libtest's own flags (`cargo test`
        // passes `--nocapture`, `--test-threads=N`, … straight through): warning about those buries
        // the one line that matters when a mistyped harness flag is ignored.
        if arg.starts_with("--") {
            if !is_libtest_flag(&arg) {
                eprintln!("[e2e] warning: unrecognized flag '{}', ignoring", arg);
            }
            continue;
        }

        if !arg.starts_with('-') {
            has_positional_filter = true;
        }
    }

    if rerun_failed && (scenario.is_some() || scenario_from.is_some()) {
        panic!("--failed cannot be used together with --scenario or --scenario-from");
    }

    let scenario_filter = match (scenario, scenario_from, rerun_failed) {
        (Some(_), Some(_), _) => {
            panic!("--scenario and --scenario-from cannot be used together")
        }
        (Some(value), None, false) => Some(ScenarioFilter::Scenario(value)),
        (None, Some(value), false) => Some(ScenarioFilter::From(value)),
        (None, None, true) => Some(ScenarioFilter::Failed),
        (None, None, false) => None,
        _ => unreachable!("unexpected scenario filter argument combination"),
    };

    if !quiet {
        println!("[e2e] max scenario level: {}", max_level);
        println!("[e2e] tolerated failing scenarios: {}", max_allowed_failures);
    }

    RunOptions {
        scenario_filter,
        scenario_limit,
        has_positional_filter,
        fail_fast,
        list_only,
        list_groups,
        batch_only,
        enable_all,
        enable_stealth_scenario,
        force_remote_bundle,
        force_rebuild_bundle,
        groups,
        max_level,
        quiet,
        verbose,
        max_allowed_failures,
    }
}

/// Filter scenarios that are excluded by default (batch, install, etc.).
fn select_excluded_by_default(
    selected_scenarios: Vec<scenarios::ScenarioDef>,
) -> Vec<scenarios::ScenarioDef> {
    selected_scenarios
        .into_iter()
        .filter(|scenario| scenario.exclude_by_default)
        .collect()
}

/// Remove scenarios that are excluded by default from the selected set.
fn exclude_by_default_scenarios(
    selected_scenarios: Vec<scenarios::ScenarioDef>,
) -> Vec<scenarios::ScenarioDef> {
    selected_scenarios
        .into_iter()
        .filter(|scenario| !scenario.exclude_by_default)
        .collect()
}

fn exclude_stealth_scenarios(
    selected_scenarios: Vec<scenarios::ScenarioDef>,
) -> Vec<scenarios::ScenarioDef> {
    selected_scenarios
        .into_iter()
        .filter(|scenario| !scenario.is_stealth_scenario())
        .collect()
}

fn resolve_scenario(name: &str) -> Option<scenarios::ScenarioDef> {
    scenarios::all_scenarios()
        .iter()
        .copied()
        .find(|scenario| scenario.name == name || scenario.short_name == name)
}

fn resolve_scenario_index(name: &str) -> Option<usize> {
    scenarios::all_scenarios()
        .iter()
        .position(|scenario| scenario.name == name || scenario.short_name == name)
}

fn scenario_filter_uses_pattern(filter: &str) -> bool {
    filter.contains('*') || filter.contains('?')
}

fn compile_scenario_pattern(filter: &str) -> regex::Regex {
    let mut pattern = String::from("^");
    for ch in filter.chars() {
        match ch {
            '*' => pattern.push_str(".*"),
            '?' => pattern.push('.'),
            _ => pattern.push_str(&regex::escape(&ch.to_string())),
        }
    }
    pattern.push('$');

    regex::Regex::new(&pattern)
        .unwrap_or_else(|error| panic!("Invalid scenario pattern '{filter}': {error}"))
}

fn resolve_scenarios_by_filter(filter: &str) -> Vec<scenarios::ScenarioDef> {
    if !scenario_filter_uses_pattern(filter) {
        return resolve_scenario(filter).into_iter().collect();
    }

    let pattern = compile_scenario_pattern(filter);

    scenarios::all_scenarios()
        .iter()
        .copied()
        .filter(|scenario| pattern.is_match(scenario.name) || pattern.is_match(scenario.short_name))
        .collect()
}

#[derive(Clone, Copy)]
struct PlannedScenarioRun {
    scenario: scenarios::ScenarioDef,
    run_index: usize,
    test_count: usize,
}

impl PlannedScenarioRun {
    fn display_name(&self) -> String {
        if self.test_count == 1 {
            self.scenario.name.to_string()
        } else {
            format!(
                "{} [{}/{}]",
                self.scenario.name,
                self.run_index + 1,
                self.test_count
            )
        }
    }
}

fn total_declared_e2e_tests() -> usize {
    scenarios::all_scenarios()
        .iter()
        .map(|scenario| scenario.effective_test_count())
        .sum::<usize>()
        + 1
}

fn main() {
    let suite_started_at = Instant::now();
    let run_options = parse_run_options();
    // Fail before running anything when a capability table names a scenario that
    // no longer exists: a rename would otherwise silently re-enable a skip.
    scenarios::validate_same_host_only_scenarios();
    let has_explicit_scenario_filter = run_options.scenario_filter.is_some();
    let all_scenarios = scenarios::all_scenarios();
    let available_names = all_scenarios
        .iter()
        .map(|s| format!("{} ({})", s.name, s.short_name))
        .collect::<Vec<_>>()
        .join(", ");

    if run_options.list_groups {
        let mut group_set: std::collections::BTreeMap<&str, usize> =
            std::collections::BTreeMap::new();
        for scenario in all_scenarios {
            let key = scenario.group.unwrap_or("<none>");
            *group_set.entry(key).or_insert(0) += 1;
        }
        println!("Available groups (scenario count):");
        for (group, count) in &group_set {
            println!("  {}: {}", group, count);
        }
        println!("Use --group=<name> to filter by group (repeatable).");
        return;
    }

    let mut selected_scenarios: Vec<scenarios::ScenarioDef> = match run_options.scenario_filter {
        Some(ScenarioFilter::Scenario(filter)) => {
            let selected = resolve_scenarios_by_filter(&filter);
            assert!(
                !selected.is_empty(),
                "Unknown scenario or pattern '{filter}'. Available scenarios: {available_names}"
            );
            println!(
                "selected {} scenario(s) via --scenario={}: {}",
                selected.len(),
                filter,
                selected
                    .iter()
                    .map(|scenario| scenario.name)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            selected
        }
        Some(ScenarioFilter::From(filter)) => {
            let start_index = resolve_scenario_index(&filter).unwrap_or_else(|| {
                panic!("Unknown scenario '{filter}'. Available scenarios: {available_names}");
            });
            all_scenarios[start_index..].to_vec()
        }
        Some(ScenarioFilter::Failed) => {
            let failed = load_last_failed_scenarios();
            assert!(
                !failed.is_empty(),
                "No failed scenarios were recorded in the previous run (file: {}).",
                last_failed_scenarios_file_path().display()
            );

            let failed_set: HashSet<&str> = failed.iter().map(String::as_str).collect();
            let selected = all_scenarios
                .iter()
                .copied()
                .filter(|scenario| failed_set.contains(scenario.name))
                .collect::<Vec<_>>();

            let missing = failed
                .iter()
                .filter(|name| resolve_scenario(name).is_none())
                .cloned()
                .collect::<Vec<_>>();
            assert!(
                missing.is_empty(),
                "Recorded failed scenarios are no longer available: {:?}. Available scenarios: {}",
                missing,
                available_names
            );
            assert!(
                !selected.is_empty(),
                "No selectable scenarios were resolved from the previous failed list: {:?}",
                failed
            );

            println!(
                "rerunning {} scenario(s) from previous failures: {}",
                selected.len(),
                selected
                    .iter()
                    .map(|scenario| scenario.name)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            selected
        }
        None => all_scenarios.to_vec(),
    };

    if run_options.batch_only {
        selected_scenarios = select_excluded_by_default(selected_scenarios);
        assert!(
            !selected_scenarios.is_empty(),
            "No excluded-by-default scenarios are registered. Available scenarios: {available_names}"
        );
        println!(
            "selected {} excluded-by-default scenario(s) via --batch-only: {}",
            selected_scenarios.len(),
            selected_scenarios
                .iter()
                .map(|scenario| scenario.name)
                .collect::<Vec<_>>()
                .join(", ")
        );
    } else if !has_explicit_scenario_filter
        && run_options.groups.is_empty()
        && !run_options.enable_all
    {
        let excluded = selected_scenarios
            .iter()
            .copied()
            .filter(|scenario| scenario.exclude_by_default)
            .collect::<Vec<_>>();
        selected_scenarios = exclude_by_default_scenarios(selected_scenarios);

        if !excluded.is_empty() {
            println!(
                "default e2e run skips {} scenario(s) excluded by default; pass --enable-all to include them",
                excluded.len()
            );
        }
    }

    // Stealth scenarios drive real bot-detection services over the public internet
    // (and take minutes).  Use --enable-stealth-scenario to include them.
    if !has_explicit_scenario_filter
        && run_options.groups.is_empty()
        && !run_options.enable_stealth_scenario
    {
        let stealth_scenarios = selected_scenarios
            .iter()
            .copied()
            .filter(|scenario| scenario.is_stealth_scenario())
            .collect::<Vec<_>>();
        selected_scenarios = exclude_stealth_scenarios(selected_scenarios);

        if !stealth_scenarios.is_empty() {
            println!(
                "default e2e run skips {} stealth scenario(s); pass --enable-stealth-scenario or --group=stealth to include them",
                stealth_scenarios.len()
            );
        }
    }

    // --group filtering: when one or more groups are specified, keep only
    // scenarios that belong to at least one of the requested groups.
    if !run_options.groups.is_empty() {
        let group_set: std::collections::HashSet<&str> =
            run_options.groups.iter().map(String::as_str).collect();
        let before = selected_scenarios.len();
        selected_scenarios
            .retain(|scenario| scenario.group.map_or(false, |g| group_set.contains(g)));
        println!(
            "selected {} scenario(s) via --group={}: {} (filtered out {})",
            selected_scenarios.len(),
            run_options.groups.join(","),
            selected_scenarios
                .iter()
                .map(|s| s.name)
                .collect::<Vec<_>>()
                .join(", "),
            before.saturating_sub(selected_scenarios.len()),
        );
        assert!(
            !selected_scenarios.is_empty(),
            "No scenarios match the requested group(s) '{}'. Use --list-groups to see available groups.",
            run_options.groups.join(",")
        );
    }

    // --level filtering: by default only scenarios at or below Basic level
    // are run.  Pass --level=EXTENDED to include edge-case / longer-running
    // tests.
    {
        let before = selected_scenarios.len();
        let max_level = run_options.max_level;
        selected_scenarios.retain(|scenario| scenario.at_or_below_level(max_level));
        let filtered_out = before.saturating_sub(selected_scenarios.len());
        if filtered_out > 0 {
            println!(
                "level filter (--level={}): excluded {} scenario(s) above {} level",
                max_level, filtered_out, max_level
            );
        }
    }

    let run_coverage =
        !has_explicit_scenario_filter && run_options.groups.is_empty() && !run_options.batch_only;

    let selected_scenarios =
        apply_scenario_limit_filter(selected_scenarios, run_options.scenario_limit);

    if let Some(limit) = run_options.scenario_limit {
        println!(
            "applied scenario limit: first {} selected scenario(s)",
            limit
        );
    }

    let planned_runs: Vec<PlannedScenarioRun> = selected_scenarios
        .iter()
        .copied()
        .flat_map(|scenario| {
            let test_count = scenario.effective_test_count();
            (0..test_count).map(move |run_index| PlannedScenarioRun {
                scenario,
                run_index,
                test_count,
            })
        })
        .collect();

    let filtered_out = if run_options.has_positional_filter && !has_explicit_scenario_filter {
        total_declared_e2e_tests()
    } else {
        0
    };

    if run_options.list_only {
        if run_coverage {
            println!("{COVERAGE_TEST_NAME}: test");
        }
        for planned_run in &planned_runs {
            println!("{}: test", planned_run.display_name());
        }
        println!(
            "\n{} tests, 0 benchmarks",
            planned_runs.len() + usize::from(run_coverage)
        );
        return;
    }

    let scenario_runs = planned_runs.len();
    let total_tests = scenario_runs + usize::from(run_coverage);

    if filtered_out > 0 {
        println!("running 0 tests");
        println!(
            "test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; {filtered_out} filtered out"
        );
        return;
    }

    println!("running {total_tests} tests");

    // Validate internal HTTP helpers before any scenario touches the mock
    // server.  Panics early so regressions are obvious.
    verify_internal_http_helpers();

    // When --force-remote-bundle is passed, set the env var before
    // create_e2e_test_resources() reads it.
    if run_options.force_remote_bundle {
        std::env::set_var(FORCE_REMOTE_BUNDLE_ENV, "1");
    }

    // --force-rebuild-bundle: the CLI daemon reads this env var and rebuilds the local runtime
    // bundle (Maven install + jlink) before serving any scenario; the harness pre-build below runs
    // the same two steps up front so the rebuild is visible in the test output instead of hiding
    // inside the first CLI command's timeout.
    // --force-rebuild-bundle: rebuild the local runtime bundle up front, through the same steps the
    // CLI daemon would run (Maven package + build-runtime-bundle.ps1).  The daemon's
    // BROWSER4_CLI_FORCE_REBUILD_BUNDLE is deliberately NOT exported to the CLI: the harness has
    // just rebuilt both artifacts, and a daemon-side rebuild would run a second time inside the
    // first command's timeout — which makes the startup probe fail instead of rebuilding anything.
    if run_options.force_rebuild_bundle {
        // Guard against drift: the help text and the daemon name the same variable, and a rename on
        // either side would turn the documented lever into a silent no-op (which is how a stale
        // bundle cost a full misdiagnosis once).
        assert_eq!(
            FORCE_REBUILD_BUNDLE_CLI_ENV,
            browser4_cli::daemon::FORCE_REBUILD_BUNDLE_ENV,
            "the harness and the CLI daemon must agree on the force-rebuild env var"
        );
        eprintln!("[e2e] --force-rebuild-bundle: rebuilding the local runtime bundle.");
    }

    // Pre-build the Browser4 runtime bundle if it is missing so the first
    // CLI command doesn't time out while the daemon runs Maven + jlink.
    ensure_browser4_runtime_bundle_prebuilt(run_options.force_rebuild_bundle);

    let mut resources = create_e2e_test_resources();

    // Sweep orphaned Browser4 processes from previous runs before starting.
    // This is a safety net: even if the final cleanup of a prior run was
    // skipped (e.g. Ctrl+C), the next run starts from a clean slate.
    //
    // Ownership-scoped on purpose (issue #640): the previous global sweep killed
    // every Browser4 backend on the machine, which force-stopped a neighbouring
    // checkout's backend in the middle of an agent task.  This sweep only
    // touches backends launched from *this* checkout; set
    // BROWSER4_SWEEP_ALL_WORKSPACES=1 to get the old machine-wide behaviour.
    let pre_sweep_started_at = Instant::now();
    let pre_sweep_result = stop_owned_browser4_servers_forcibly();
    if pre_sweep_result.shutdown.stopped_pids.is_empty()
        && pre_sweep_result.browser_kill.killed_pids.is_empty()
    {
        // nothing to clean up — don't add a timing entry
    } else {
        eprintln!(
            "[pre-sweep] cleaned up {} server(s) and {} browser(s) of this checkout ({:.2}s)",
            pre_sweep_result.shutdown.stopped_pids.len(),
            pre_sweep_result.browser_kill.killed_pids.len(),
            pre_sweep_started_at.elapsed().as_secs_f64()
        );
    }

    let run_result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut timings: Vec<TimingReport> = Vec::with_capacity(total_tests);
        let mut scenario_failures: Vec<(String, FailureDetail)> = Vec::new();
        let mut failed_scenario_names: HashSet<String> = HashSet::new();
        let mut skipped_scenarios: Vec<(String, &'static str)> = Vec::new();

        if run_coverage {
            let report = run_named_test(COVERAGE_TEST_NAME, || {
                verify_e2e_command_coverage(run_options.enable_all)
            });
            timings.push(report);
        }

        let mut scenario_progress = 0usize;
        for (_, planned_run) in planned_runs.iter().enumerate() {
            scenario_progress += 1;
            let display_name = planned_run.display_name();
            let scenario_started_at = Local::now();
            let scenario_started_instant = Instant::now();

            let cleanup_mode = if planned_run.scenario.requires_browser4 {
                ScenarioCleanupMode::Synchronous
            } else {
                ScenarioCleanupMode::None
            };

            if run_options.verbose {
                if let Some(group) = planned_run.scenario.group {
                    println!(
                        "  [verbose] running scenario: {} (group: {})",
                        planned_run.scenario.name, group
                    );
                } else {
                    println!(
                        "  [verbose] running scenario: {}",
                        planned_run.scenario.name
                    );
                }
            }
            let outcome =
                match skip_before_setup(&resources, &planned_run.scenario, &display_name) {
                    Some(outcome) => outcome,
                    None => run_named_scenario(
                        &display_name,
                        &mut resources,
                        planned_run.scenario.requires_browser4,
                        planned_run.scenario.restart_browser4,
                        cleanup_mode,
                        run_options.fail_fast,
                        planned_run.scenario.test_fn,
                    ),
                };
            let scenario_finished_at = Local::now();
            let scenario_elapsed = scenario_started_instant.elapsed();
            let status = match outcome.skipped {
                Some(_) => "SKIPPED",
                None if outcome.passed() => "ok",
                None => "FAILED",
            };
            let progress_bar = render_progress_bar(scenario_progress, scenario_runs, 24);
            let progress_percent = render_progress_percent(scenario_progress, scenario_runs);
            println!(
                "{} progress [{}] {}/{} ({}%) {} => {} | start={} | end={} | elapsed={}",
                scenario_finished_at,
                progress_bar,
                scenario_progress,
                scenario_runs,
                progress_percent,
                display_name,
                status,
                scenario_started_at.format("%H:%M:%S"),
                scenario_finished_at.format("%H:%M:%S"),
                format_duration_human(scenario_elapsed)
            );
            if !outcome.passed() {
                failed_scenario_names.insert(planned_run.scenario.name.to_string());
            }
            if let Some(reason) = outcome.skipped {
                skipped_scenarios.push((display_name.clone(), reason));
            }
            for failure in &outcome.failures {
                scenario_failures.push((display_name.clone(), failure.clone()));
            }
            save_last_failed_scenarios(failed_scenario_names.iter().cloned());
            timings.push(outcome.report);
        }

        let suite_elapsed = suite_started_at.elapsed();
        println!(
            "All scenarios complete at {}! total elapsed={} ({})",
            Local::now(),
            format_duration_human(suite_elapsed),
            format_duration(suite_elapsed)
        );
        (timings, scenario_failures, skipped_scenarios)
    }));

    let pending_cleanup_result = resources.join_pending_cleanup_if_any();
    let final_cleanup_result = run_final_cleanup();

    match (run_result, pending_cleanup_result, final_cleanup_result) {
        (
            Ok((timings, scenario_failures, skipped_scenarios)),
            pending_cleanup_result,
            final_cleanup_result,
        ) => {
            let mut final_cleanup_steps = pending_cleanup_result.unwrap_or_else(|error| {
                panic!("{error}");
            });
            final_cleanup_steps.extend(final_cleanup_result.unwrap_or_else(|error| {
                panic!("{error}");
            }));
            let mut failed_scenarios: Vec<String> = Vec::new();
            for (scenario_name, _) in &scenario_failures {
                if !failed_scenarios.iter().any(|name| name == scenario_name) {
                    failed_scenarios.push(scenario_name.clone());
                }
            }
            let failed_scenario_count = failed_scenarios.len();
            let skipped_count = skipped_scenarios.len();
            // A skipped scenario is neither a pass nor a failure: it must never
            // inflate the pass count (see scenarios::SAME_HOST_ONLY_SCENARIOS).
            let passed = total_tests.saturating_sub(failed_scenario_count + skipped_count);
            let skipped_field = if skipped_count == 0 {
                String::new()
            } else {
                format!("{skipped_count} skipped; ")
            };

            save_test_report(
                &timings,
                &scenario_failures,
                failed_scenarios.iter().cloned().collect::<HashSet<_>>(),
                &skipped_scenarios,
                passed,
                failed_scenario_count,
                filtered_out,
                total_tests,
            );

            let tolerated = run_options.max_allowed_failures;
            let pass_rate = if total_tests == 0 {
                100.0
            } else {
                let denominator = total_tests.saturating_sub(skipped_count);
                if denominator == 0 {
                    100.0
                } else {
                    (passed as f64) * 100.0 / (denominator as f64)
                }
            };

            if failed_scenario_count == 0 {
                println!(
                    "test result: ok. {} passed; 0 failed; {}0 ignored; 0 measured; {} filtered out",
                    passed, skipped_field, filtered_out
                );
            } else if failed_scenario_count <= tolerated {
                println!(
                    "test result: ok (tolerated). {} passed; {} failed; {}0 ignored; 0 measured; {} filtered out ({} failure entries; tolerated <= {}; pass rate {:.2}%)",
                    passed,
                    failed_scenario_count,
                    skipped_field,
                    filtered_out,
                    scenario_failures.len(),
                    tolerated,
                    pass_rate
                );
                // A tolerated failure must never be silent: list what was
                // allowed to pass, and annotate it under GitHub Actions so the
                // damage is visible in the PR/run UI instead of only in a log
                // that nobody greps.
                let github_actions = std::env::var("GITHUB_ACTIONS").is_ok();
                eprintln!(
                    "⚠️  tolerated damage: {} of {} scenario(s) failed (pass rate {:.2}%, tolerance {}):",
                    failed_scenario_count, total_tests, pass_rate, tolerated
                );
                for scenario_name in &failed_scenarios {
                    eprintln!("   - {}", scenario_name);
                    if github_actions {
                        println!(
                            "::warning title=Tolerated e2e failure::{} failed but the run still \
                             passed (tolerance {}). Pass --max-failures=0 to make it fatal.",
                            scenario_name, tolerated
                        );
                    }
                }
            } else {
                println!(
                    "test result: FAILED. {} passed; {} failed; {}0 ignored; 0 measured; {} filtered out ({} failure entries; allowed <= {}; pass rate {:.2}%)",
                    passed,
                    failed_scenario_count,
                    skipped_field,
                    filtered_out,
                    scenario_failures.len(),
                    tolerated,
                    pass_rate
                );
            }
            // A skip is not a pass and must never look like one: list every
            // skipped scenario with the reason it could not run, in every
            // outcome branch (a green run included).
            if !skipped_scenarios.is_empty() {
                eprintln!(
                    "⚠️  {} of {} scenario(s) did NOT run (skipped, not passed):",
                    skipped_scenarios.len(),
                    total_tests
                );
                for (scenario_name, reason) in &skipped_scenarios {
                    eprintln!("   - {scenario_name}: {reason}");
                }
            }
            if !run_options.quiet {
                println!("per-test timing:");
                for report in &timings {
                    println!("  {}: {}", report.name, format_duration(report.total));
                    print_timing_steps(&report.steps);
                }
            }
            // Tier-duration check: warn when a Smoke or Basic scenario exceeds
            // its author-declared estimate by more than 2×.  This catches
            // mis-tiered tests before they silently slow down every CI run.
            if !run_options.quiet {
                let mut tier_warnings: Vec<String> = Vec::new();
                for planned_run in &planned_runs {
                    let scenario = planned_run.scenario;
                    let Some(estimate_ms) = scenario.estimated_duration_ms else {
                        continue;
                    };
                    // Only check Smoke and Basic — Extended is explicitly for
                    // longer-running tests.
                    if scenario.level > scenarios::ScenarioLevel::Basic {
                        continue;
                    }
                    let report = timings
                        .iter()
                        .find(|t| t.name == planned_run.display_name());
                    let Some(report) = report else { continue };
                    let actual_ms = report.total.as_millis() as u64;
                    let threshold_ms = estimate_ms.saturating_mul(2);
                    if actual_ms > threshold_ms {
                        tier_warnings.push(format!(
                            "  {} ({}): declared {} ms, actual {} ms — exceeds 2× threshold ({} ms). Consider promoting to {}.",
                            scenario.name,
                            scenario.level,
                            estimate_ms,
                            actual_ms,
                            threshold_ms,
                            if scenario.level == scenarios::ScenarioLevel::Smoke { "BASIC" } else { "EXTENDED" }
                        ));
                    }
                }
                if !tier_warnings.is_empty() {
                    eprintln!(
                        "\n⚠ tier-duration check: {} scenario(s) exceeded their declared estimate by >2×:",
                        tier_warnings.len()
                    );
                    for warning in &tier_warnings {
                        eprintln!("{warning}");
                    }
                    eprintln!("");
                }
            }

            if !scenario_failures.is_empty() {
                println!("failure summary (grouped by scenario):");
                let mut global_index = 0usize;
                for scenario_name in failed_scenarios {
                    let grouped_failures: Vec<&FailureDetail> = scenario_failures
                        .iter()
                        .filter_map(|(name, failure)| (name == &scenario_name).then_some(failure))
                        .collect();
                    println!(
                        "  scenario={} failures={}",
                        scenario_name,
                        grouped_failures.len()
                    );
                    for failure in grouped_failures {
                        global_index += 1;
                        println!("    {}. phase={}", global_index, failure.phase);
                        println!("       expected: {}", failure.expected);
                        println!("       actual:   {}", failure.actual);
                        println!("       message:  {}", failure.message);
                    }
                }
            }
            if !run_options.quiet {
                println!("final cleanup:");
                print_timing_steps(&final_cleanup_steps);
            }
            if failed_scenario_count > run_options.max_allowed_failures {
                panic!(
                    "{} failed scenario(s) exceeded allowed tolerance (<= {}). See failure summary above.",
                    failed_scenario_count, run_options.max_allowed_failures
                );
            }
        }
        (Err(payload), pending_cleanup_result, final_cleanup_result) => {
            match pending_cleanup_result {
                Ok(pending_steps) if !pending_steps.is_empty() => {
                    eprintln!("pending async cleanup:");
                    print_timing_steps(&pending_steps);
                }
                Ok(_) => {}
                Err(error) => eprintln!("pending async cleanup FAILED - {error}"),
            }
            match final_cleanup_result {
                Ok(final_cleanup_steps) => {
                    eprintln!("final cleanup:");
                    print_timing_steps(&final_cleanup_steps);
                }
                Err(error) => eprintln!("final cleanup FAILED - {error}"),
            }
            std::panic::resume_unwind(payload);
        }
    }
}
