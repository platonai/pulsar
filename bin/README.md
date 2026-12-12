# Scripts

This directory contains scripts for building, running, testing, and maintaining Browser4.

## Root Scripts

### `build.ps1`, `build.sh`

Build the project using Maven and Cargo.
- Runs `./mvnw install` (Maven) + `cargo build --release` (CLI).
- Defaults to `-DskipTests`.
- Options:
    - `-clean`: Run `mvn clean` before building.
    - `-test`: Enable tests (skipped by default).
- Accepts standard Maven arguments (e.g., `-pl`, `-am`).

### `test.ps1`, `test.sh`

Comprehensive test runner for the current Maven reactors plus the Browser4 CLI package.
`test.sh` is a bash wrapper that auto-installs `pwsh` if missing, then delegates to `test.ps1`.

**Usage:**
```bash
./bin/test.sh [test-types...] [additional-args...]
```

**Test Types:**
- `fast`: Run fast unit tests (default)
- `it`: Run integration tests
- `e2e`: Run end-to-end tests
- `rest`: Run REST module tests
- `skills`: Run skills module tests
- `mcp`: Run MCP module tests
- `mcp-contract`: Contract gate — tool matrix, docs, lint and validators (agentic + rest)
- `verify`: Run the `code devtask` plan-quality evaluation (`bin/eval-devtask.ps1`) — plan shape, signal binding, CLI argument contract, `--verify` semantics, determinism and the read-only guarantee. Needs a live dev backend, so it runs alone; forwards `-Fast` (default), `-Strict`, `-NoBuild`, `-Json`, `-Probe=<id,...>`
- `ps`: Run all PowerShell `*.tests.ps1` files in the project
- `main`: Run all Browser4 main tests (`fast`, `rest`, `it`, `e2e`)
- `cli` / `browser4-cli`: Run Rust Browser4 CLI tests from `cli/browser4-cli`
- `server`: Launch the standalone mock site server from `browser4-tests/browser4-rest-tests` via `spring-boot:run` (`mock-site` and `mocksiteboot` are accepted as legacy aliases)
- `rws`: Run real-world-scenario unit tests (`common.tests.ps1`). With `--scenarios`, run all agent-scenario tasks via `run-tests.ps1`. With `--task <file>`, run a single task via `run-task.ps1`.
- `session`: Inspect persisted test sessions (`list`, `view`, `prune`)
- `resume`: Resume from the last failed module (`-rf`)

**RWS flags** (accepted after `rws`):
- `--scenarios [names...]`: Run agent-scenario tasks (requires `claude`)
- `--task <file>`: Run a single task file directly
- `--production`: Use installed `browser4-cli` instead of `cargo run`
- `--fail-fast`: Stop after the first failing scenario
- `--list`: List discovered scenarios, don't run
- `--silent`: Suppress agent output
- `--skip-version-check`: Skip browser4-cli version check

**Examples:**
```bash
./bin/test.sh fast                       # Run unit tests
./bin/test.sh it                         # Run integration tests
./bin/test.sh main                       # Run all main tests
./bin/test.sh cli                        # Run Browser4 CLI tests
./bin/test.sh cli -- --nocapture         # Pass extra cargo test args
./bin/test.sh server -Dmock.site.port=18080
./bin/test.sh skills                     # Run skills-focused agentic tests
./bin/test.sh verify                     # code devtask plan-quality eval (fast)
./bin/test.sh verify -Strict             # treat every gate as a hard failure
./bin/test.sh rws                        # Run real-world-scenario unit tests
./bin/test.sh rws --scenarios            # Run all agent-scenario tasks
./bin/test.sh rws --scenarios amazon     # Run a specific scenario task
./bin/test.sh rws --scenarios --list     # List discovered scenario tasks
./bin/test.sh rws --task tasks/real-world/generic/amazon.md # Run a single task file
./bin/test.sh resume                     # Resume from last failed module
```

### `test-production.ps1`

Acceptance test for the latest production release of `browser4-cli`.

Downloads, installs, exercises, uninstalls, and re-installs the global `browser4-cli`
from the public distribution channel. Prints a generated help page when called with
no arguments or `-Help` (safe default — nothing is installed, uninstalled, or
started). The multi-scenario stress suite is opt-in via `-Stress`.

Tests the full lifecycle: install → smoke-test → uninstall → re-install → (with `-Stress`) multi-scenario stress.

| Parameter | Description |
|---|---|
| `-Run` | Run with all defaults (latest stable, random temp working dir, no stress suite) |
| `-Stress` | Enable the multi-scenario stress suite (opt-in) |
| `-MultiScenariosIterations N` | Number of stress iterations (default: 1, only with `-Stress`) |
| `-Version <tag>` | Test a specific release, including prereleases (default: latest stable) |
| `-RemoveWorkingDir` | Delete the working directory on exit (default: kept for review) |
| `-WorkingDir <path>` | Override the working directory |
| `-Help` | Print the help page (options, examples, exit codes) and exit 0 |
| `-Examples` | Print only the copy-paste-ready examples and exit 0 |

The help page is generated from the comment-based help block at the end of the
script, so it tracks the parameter list. It also reports parameters without a
`.PARAMETER` description or an `.EXAMPLE`, and `test-production-helpers.ps1` fails
while that coverage is incomplete.

### `eval-devtask.ps1`, `eval-devtask.sh`

Black-box evaluation of `browser4-cli code devtask` — the Browser4
self-development planner reached as `./b4w.ps1 cli code devtask "<task>"`.

Runs a fixed matrix of natural-language dev tasks through the real
wrapper → CLI → MCP → `coding_devTask` chain and grades the rendered plan:
step shape, signal binding (module / file / test class / new plugin module),
determinism, read-only planning, the CLI argument contract, `--verify`
semantics, and latency. Purely plan-mode: it never passes `--execute`, and the
`G-READONLY` gate proves the working tree is untouched.

The task definition, gate catalogue, and known-gap register (K1–K8 at the
4.14.2 baseline) live in
[`docs-dev/copilot/eval-code-devtask.md`](../docs-dev/copilot/eval-code-devtask.md).

```powershell
.\bin\eval-devtask.ps1                                # full eval, ~2 min
.\bin\eval-devtask.ps1 -Fast -NoBuild                 # plan-only, reuse the built binary
.\bin\eval-devtask.ps1 -Probe existing-plugin -Json   # one probe, JSON report
.\bin\eval-devtask.ps1 -Strict                        # known gaps become failures
```

```bash
# Linux / macOS / Git Bash — same arguments, forwarded to pwsh
./bin/eval-devtask.sh -Fast
```

| Parameter | Description |
|---|---|
| `-Fast` | Skip `--verify` and the determinism re-run |
| `-Strict` | Treat registered known gaps as failures |
| `-Json` | Print the report as JSON only |
| `-JsonPath <path>` | Also write the JSON report (write it outside the repo — it would otherwise trip the read-only gate) |
| `-Probe <id,...>` | Run only the named probes |
| `-TimeoutSec <n>` | Per-invocation timeout (default 300; raise it for `--verify` + Maven) |
| `-NoBuild` | Forward `-NoBuild` to `b4w.ps1` (reuse the built CLI binary) |

Exit codes: `0` every required gate passes, `1` a required gate failed (or any
known gap under `-Strict`), `2` harness/environment problem.

### `verify-plugin.ps1`, `verify-plugin.sh`

Validate that a built plugin JAR has the correct structure for deployment.

Checks that the JAR contains:
- `META-INF/browser4-plugin.json` — plugin manifest
- `META-INF/spring/…AutoConfiguration.imports` — Spring auto-configuration entry
- Compiled `.class` files
- No embedded dependency JARs (thin-JAR requirement)
- A manifest `version` that matches the artifact version (`plugin list` renders
  the manifest value, so a hand-maintained literal makes the loaded build
  unidentifiable). Reported as a warning; `-Strict` / `--strict` makes it a
  failure.

```powershell
.\bin\verify-plugin.ps1 path\to\plugin.jar
.\bin\verify-plugin.ps1 path\to\plugin.jar -Strict
```

### `start-runtime.ps1`

Launch the Browser4 runtime bundle server using the bundled Java runtime and application JARs.
Resolves paths relative to the project root automatically.

```powershell
.\bin\start-runtime.ps1
.\bin\start-runtime.ps1 --debug
```

Requires the runtime bundle to be built first: `.\bin\build.ps1 runtimeBundle`

### `version.mjs`

Unified version maintenance tool — single entry point for all version operations.
Browser4 uses a single VERSION file as the source of truth across all modules.

**Version queries** (source: `VERSION` file):
- `node bin/version.mjs show`: Print project version.
- `node bin/version.mjs show -v`: Print version + git hash, branch, date.

**Version changes:**
- `node bin/version.mjs release`: Strip `-SNAPSHOT` / `-rc.N` to finalize a release.
- `node bin/version.mjs bump <part>`: Bump version (major/minor/patch) with precheck.
- `node bin/version.mjs bump rc`: Create or increment an `-rc.N` candidate (`-rc.1`, `-rc.2`, ...). Skips the publish-status precheck (an rc candidate precedes release).
- `node bin/version.mjs auto`: Bump to next patch if changes detected. Shows release info, change summary, and asks for confirmation.
- `node bin/version.mjs auto --dry-run`: Preview the bump plan without applying.
- `node bin/version.mjs auto --commit`: Apply and commit+push.

**CLI version** (source: `VERSION` → package.json, Cargo.toml):
- `node bin/version.mjs cli show`: Print CLI version.
- `node bin/version.mjs cli sync`: Sync to dependent files.
- `node bin/version.mjs cli sync --check`: Check-only mode (CI lint).

**Cross-cutting:**
- `node bin/version.mjs check`: Full consistency check across all version files.
  Also walks the Maven reactor (`<modules>` from the root pom, since template and
  generated poms outside it carry unrelated versions) and compares both the project
  `<version>` and every in-repo `<parent><version>` with `VERSION`. A module whose
  parent version drifted builds under the old version and breaks any sibling that
  depends on `${project.version}` — as the 2026-11-08 nightly did after a
  maintenance-branch merge. Runs in `ci.yml` and `nightly.yml` before the build.

**Locked plugin versions:**

A plugin under `browser4-plugins/` that declares its own `<version>` owns that
version — it only moves when the plugin code changes. The version-changing
commands (`sync`, `bump`, `auto`, `release`) snapshot those values and every pin
that points at such a plugin (root `dependencyManagement`, the PDK BOM, test
pins) and restore them after the global rewrite, so a repo bump no longer
renames all 17 plugins. `check` accepts a plugin version that differs from
`VERSION`, but a pin on a plugin must match the plugin's own version.

`release` only restores versions that are already **final**. A plugin still on
`X.Y.Z-SNAPSHOT` is finalized with the rest of the reactor (`X.Y.Z`): a release
must not ship SNAPSHOT-named artifacts or mix them with final ones, and
`release` fails loudly if any reactor pom still carries `-SNAPSHOT` afterwards.
Only the already-released plugin versions (`4.14.3`, …) stay pinned.

Replaces the previous `version.sh`, `version.ps1`, `bump-version.ps1`,
`bump-version-patch.ps1`, `update-versions.sh`, and `sync-version.js` scripts.

### `env-manage.ps1`, `env-manage.sh`

Environment variable manager for all Browser4 configuration variables.
Both scripts share the same interface; use the `.ps1` version on Windows (PowerShell)
and the `.sh` version on Linux/macOS/Git Bash.

**Usage:**
```bash
./bin/env-manage.sh show              # Show all vars (secrets masked)
./bin/env-manage.sh show --reveal     # Show with secrets UNMASKED
./bin/env-manage.sh show --detailed   # Show with descriptions and defaults
./bin/env-manage.sh show BROWSER4_CLI # Show vars matching a prefix
./bin/env-manage.sh get <VAR>         # Print raw value of a single var
./bin/env-manage.sh set <VAR> <VALUE> # Set an env var in this shell
./bin/env-manage.sh unset <VAR>       # Unset an env var in this shell
./bin/env-manage.sh export            # Print export commands (safe — secrets masked)
./bin/env-manage.sh list              # List all known Browser4 env var names
```

Covers categories: CLI (runtime, download, build, timeouts), backend (CDP, Chrome, proxy, auto-attach), observability (OpenTelemetry), LLM, CAPTCHA, test, example, proxy, and generic settings.

### `seeds.txt`

A text file containing seed URLs for testing or crawling.

---

## Subdirectories

### `build/`

Build scripts with extended functionality.

- **`build.ps1`**: Full build pipeline — Maven + Spring Boot fat JAR + Cargo. Builds the entire project including the CLI, then copies `Browser4.jar` to `target/`.
- **`spring-boot.ps1`**: Build then launch Browser4 via `mvnw spring-boot:run`. Convenient for development hot-reload workflows.
- **`build.tests.ps1`**: Unit tests for `build.ps1` (Pester-based).

### `ci/`

CI/CD helper scripts for triggering and managing CI workflows.

- **`trigger-ci.ps1`**: Create and push a CI pre-release tag (`vX.Y.Z-ci.N`) to trigger the CI workflow. Auto-increments the pre-release number. Branch-aware — creates tags from the current branch context, and hard-fails when the VERSION file's major.minor does not match the branch (the tag base version must always equal the VERSION file).
- **`ci-tags-rm.ps1`**: Remove CI release tags.
- **`monitor-ci.ps1`**: Monitor CI workflow runs with a 5-stage diagnostic pipeline. Tracks run status, extracts errors, and reports failures. On failure it prints error diagnostics; by default it does NOT call an AI agent — pass `-Agent auto` (or a backend name) to dispatch a coworker fix task.
- **`tests/monitor-ci.tests.ps1`**: Unit tests for `monitor-ci.ps1`.

### `common/`

Shared PowerShell utility modules imported by other scripts.

- **`Util.ps1`**: Common utilities including `Fix-Encoding-UTF8` — sets the console code page and output encoding to UTF-8 to prevent mojibake in Windows PowerShell.
- **`agent-utils.psm1`**: AI agent utilities — resolve and invoke AI assistants (`claude`, `copilot`, etc.) on PATH. Provides `Get-AiAnalyzer`, `Test-AiAvailable`, and `Invoke-AiAnalysis` for AI-powered log analysis in test runners.
- **`test-session.psm1`**: Cross-run persistable test-session state module. Every test run owns one subdirectory, `.test-sessions/<run-id>/`, holding `test-session.json` (last result, log paths, aggregate pass/fail counts, rolling history per test type) alongside that run's scratch files. `Publish-TestSessionRunDir` resolves the directory and exports `BROWSER4_TEST_SESSION_DIR` so spawned scenario runners, coworker workers and agents all write into the same per-run directory instead of the shared `.test-sessions/` root; `New-TestSessionRunDir` additionally creates it. Creation is lazy — a runner that only prints usage or lists directories leaves nothing behind, and the directory materialises on the first session write or the first child that needs it. Imported by test runners; soft dependency — tests still run if the module is absent.

### `git/`

Git maintenance and housekeeping scripts.

- **`cleanup-orphan-tags.ps1`**: Clean up orphaned git tags that no longer exist on the remote.
- **`cleanup-tags.ps1`**, **`cleanup-tags.sh`**: Remove local tags that no longer exist on the remote.
- **`delete-copilot-branches.ps1`**: Delete local and remote branches matching the GitHub Copilot naming pattern (`copilot/*`).
- **`git-config.ps1`**: Quick-set git HTTP/HTTPS proxy configuration.
- **`remove-tags-before.ps1`**: Remove stable-version git tags older than a specified threshold (default: before `v4.0.0`). Supports remote deletion.

### `maintenance/`

Config-driven, cross-platform maintenance system that periodically verifies code quality,
document correctness, and SKILL documentation AI-friendliness. See also [maintenance/README.md](maintenance/README.md).

**Core:**
- **`orchestrator.ps1`**: Master scheduler/orchestrator. Continuously cycles through configured checks, skipping tasks that ran recently (state tracked in `state/maintenance-state.json`). Supports `-Once` (single pass), `-Force` (ignore last-run state), and CI mode (`$env:MAINTENANCE_MODE=ci`).
- **`config.psd1`**: Scheduler task configuration — which checks run and at what intervals.

**Checks** (`checks/` — 30 scripts across 10 categories):

| Category | Scope | Example Scripts |
|---|---|---|
| Code Quality | CI + Nightly + Weekly | `check-compilation.ps1`, `check-dead-code.ps1`, `check-deprecated-apis.ps1`, `check-qodana.ps1`, `check-rust-cli.ps1` |
| Test Health | CI + Nightly + Weekly | `check-fast-tests.ps1`, `check-e2e-tests.ps1`, `check-integration-tests.ps1`, `check-test-tags.ps1` |
| Documentation | CI + Nightly + Hourly | `check-doc-links-internal.ps1`, `check-doc-links-external.ps1`, `check-bilingual-readme.ps1`, `check-readme-staleness.ps1` |
| SKILL Docs | CI + Nightly + Weekly | `check-skill-structure.ps1`, `check-skill-frontmatter.ps1`, `check-skill-ai-quality.ps1` |
| Version & Release | CI + Nightly + Release | `check-version-consistency.ps1`, `check-changelog-staleness.ps1`, `check-release-assets.ps1` |
| Dependencies | Nightly + Weekly | `check-dependency-vulns.ps1`, `check-maven-deps.ps1`, `check-cargo-audit.ps1`, `check-license-compliance.ps1` |
| Infrastructure | CI + Nightly | `check-dockerfile.ps1`, `check-ps1-syntax.ps1`, `check-ci-workflows.ps1` |
| Operational | Nightly + Weekly | `check-log-sizes.ps1`, `check-coverage.ps1` |
| Cleanup | On-demand | `clean-build-artifacts.ps1`, `clean-temp-files.ps1` |

**CI entry points** (`ci/`):
- **`invoke-ci-checks.ps1`**: Per-commit CI checks (fast, strict — fails on first issue).
- **`invoke-nightly-checks.ps1`**: Nightly full suite (relaxed — collects all failures, reports at end).

**Tests** (`tests/`):
- **`maintenance.tests.ps1`**: Pester unit tests for the maintenance system itself — covers CI checks, nightly checks, helper functions, and the maintenance state module.

**Reporters** (`reporters/`): `report-console.ps1` (colorized terminal), `report-json.ps1`, `report-github-annotations.ps1`, `report-summary.ps1` (markdown).

**Shared modules** (`common/`): `MaintenanceUtil.ps1` (logging, results, thresholds), `MaintenanceState.ps1` (persistent state I/O with file locking), `Util.ps1` (encoding pin).

**Console encoding**: dot-sourcing `common/Util.ps1` pins the process to UTF-8 (`Set-Utf8ConsoleEncoding`), because every consumer of these scripts reads UTF-8 — the relay in `bin/test.ps1`, the per-run logs, CI and the capture used for issue tracking. A redirected stream otherwise starts on the Windows OEM code page, where this tree's decoration degrades into line noise: `·` / `—` become `??` and `═` becomes `?T` (CP936 `A8 54`, whose `0x54` is a literal `T`). New entry points should dot-source `common/Util.ps1` — or the module that already does, such as `maintenance/common/MaintenanceUtil.ps1`. `bin/tests/console-encoding.tests.ps1` asserts the behavior end-to-end, from raw child bytes.

**Configuration**: `thresholds/thresholds.psd1` (all numeric thresholds, overridable via env vars), `state/maintenance-state.json` (team-shared run history in git).

**Quick Start:**
```powershell
pwsh bin/maintenance/checks/check-ps1-syntax.ps1    # Run a single check
pwsh bin/maintenance/ci/invoke-ci-checks.ps1          # All CI-level checks
pwsh bin/maintenance/ci/invoke-nightly-checks.ps1     # All nightly checks
pwsh bin/maintenance/orchestrator.ps1 -Once           # One full pass
pwsh bin/maintenance/orchestrator.ps1 -Force -Once    # Force all tasks
$env:MAINTENANCE_MODE = "ci"
pwsh bin/maintenance/orchestrator.ps1 -Once           # CI strict mode
```

### `quality/`

Code quality check scripts.

- **`fix-links.py`**: Automatically fix broken documentation links.

### `release/`

Release management scripts. See also [release/README.md](release/README.md) for the full release workflow.

- **`trigger-release.ps1`**: Interactive script to create and push a release tag (`vX.Y.Z`). Validates the version in `VERSION`, shows changelog since the previous tag, and pushes to the specified remote. Releases must be tagged from the latest `main` — the script warns when HEAD is off `origin/main`, and `release.yml` hard-fails any tag that does not point at the latest main.
- **`check-publish-status.ps1`**: Check whether the current project version and CLI version have been fully published to GitHub and npm.
- **`download-release-assets.ps1`**: Download all assets from a GitHub release (defaults to latest, supports specific tags via `-Tag`).
- **`monitor-release.ps1`**: Monitor release workflow runs with diagnostic pipeline for release-specific failures. On success, auto-bumps the version to the next patch (unless `-SkipVersionBump`).
- **`tests/monitor-release.tests.ps1`**: Unit tests for `monitor-release.ps1`.

> **Note:** Version bumping is handled by the root-level [`version.mjs`](#versionmjs). Deprecated scripts (`bump-version.ps1`, `bump-version-patch.ps1`, `update-versions.sh`) have been consolidated into `version.mjs`.

### `tests/`

Test infrastructure and Docker verification scripts.

- **`test-create-runtime-bundle.ps1`**: Build the `browser4-bundle` Maven module with `-Passet-bundle` to create a runtime distribution bundle.
- **`test-docker-local.ps1`**: Build and smoke-test the Browser4 Docker image locally, mirroring the CI `build-core-and-docker` job. Runs Maven build, Docker build, health check, and JAR inspection.
- **`test.ps1.tests.ps1`**: Unit tests for the root `test.ps1` test runner (Pester-based).
- **`b4w.tests.ps1`**: Unit tests for the `b4w.ps1` launcher script (Pester-based).

### `browser4-tests/tests-production/`

Production acceptance and stress tests for the globally-installed `browser4-cli`.
All tests use the globally-installed CLI by default (override with `$env:BROWSER4_CLI_BIN`).
These scripts are self-contained and portable — they never depend on git, the repo root, or local build outputs. See also [tests-production/README.md](../browser4-tests/tests-production/README.md).

**Test Runner:**
- **`run-tests.ps1`**, **`run-tests.sh`**: Discover and run test scripts. Supports categories (`smoke`, `agent`, `swarm`, `stress`, `all`) or individual tests. `run-tests.sh` is a bash wrapper that auto-detects locale and invokes `run-tests.ps1` via `pwsh`. On failure, attempts AI-powered log analysis via `claude` or `copilot` if available.

**Acceptance Tests:**
- **`cli-basics.ps1`**: Smoke test — verifies `--version`, `--help`, and basic session operations (open, list, close).
- **`agent-run-page-visit.ps1`**: Agent page-visit task lifecycle test.
- **`agent-run-page-visit-interact.ps1`**: Agent page-visit with interaction task test.
- **`agent-run-free-command.ps1`**: Agent free-command task lifecycle test (goto → extract).
- **`swarm-agents.ps1`**, **`swarm-agents.sh`**: Swarm create / submit / status lifecycle test.

**Stress Tests:**
- **`multi-scenarios.ps1`**: Multi-scenario stress-test orchestrator. Runs the scenario suite in a loop with isolated sub-processes.
- **`stress-install.ps1`**: Stress-test the install/uninstall lifecycle.
- **`stress-session.ps1`**: Stress-test session open/close lifecycle.
- **`stress-swarm-agents.ps1`**: Stress-test swarm agent operations at scale.

**Performance:**
- **`bundle-download-speed.ps1`**: Measure runtime bundle download speed from each available source (GitHub Releases, Alibaba Cloud OSS, proxy on/off). Downloads the first 10 MB via HTTP Range request to keep probes small.

**Test & Fix:**
- **`test-and-fix.ps1`**: Two-phase workflow: (1) run the full acceptance test suite via `test-production.ps1`, then (2) collect AI analysis files from failing tests and invoke the best available AI CLI to produce a fix plan. Optionally applies fixes automatically. Designed for CI and local "test → fix → retest" loops.

**Unit Tests (for test infrastructure):**
- **`test-production-helpers.ps1`**: Unit tests for helper functions defined in `test-production.ps1` (assertions, result writing, path resolution). Extracts functions via AST parser and tests in isolation.
- **`test-utils-helpers.ps1`**: Unit tests for `ConvertTo-WindowsCmdArg` in `test-utils.psm1`. Validates Windows command-line argument escaping against the MSDN CommandLineToArgvW specification.

**Support Files:**
- **`test-utils.psm1`**: Shared PowerShell module providing CLI invocation tracking, logging, failure reporting, and AI analysis. The analysis body is kept out of the console by default (only a one-line pointer to `ai-analysis.txt`); opt in with `-ShowAnalysis` or `BROWSER4_SHOW_AI_ANALYSIS=1`.
- **`seeds.txt`**, **`seeds-stress.txt`**: Seed URL lists for test scenarios.
- **`logs/`**: Per-run log directories with full command output.

### `tools/`

Utility scripts for development and system maintenance.

**Process Management:**
- **`browser4-process-common.ps1`**: Shared module for detecting Browser4 Java and Chrome processes. Used by other process-management scripts.
- **`kill-browsers.ps1` / `kill-browsers.sh`**: Kill browser processes (Chrome, Chromium, Edge) that were launched by Browser4.
- **`kill-browsers-short.ps1`**: Minimal version — kills Chrome processes with `PULSAR_CHROME` in the command line.
- **`kill-browser4-processes.ps1`**: Kill Browser4 Java server processes. Supports `-ListOnly` for inspection without termination.
- **`list-browser4-processes.ps1`**: List all running Browser4 Java processes.
- **`list-browsers.ps1`**: List all browser processes launched by Browser4.
- **`watch-logs.ps1`**: Live log dashboard for monitoring Browser4 server and browser output in real time.

**Dependencies & Setup:**
- **`install-depends.ps1` / `install-depends.sh`**: Install system dependencies (Chrome, Maven Wrapper, etc.).
- **`install-powershell.sh`**: Install PowerShell (`pwsh`) via the official install script if not already present.
- **`check-dependencies.ps1` / `check-dependencies.sh`**: Check for dependency updates or issues.
- **`fix-kotlin-daemon.ps1`**: Diagnose and fix stale Kotlin daemon processes. Kills orphaned daemon JVMs, cleans lock files in `%LOCALAPPDATA%\kotlin\daemon`, and optionally runs a Maven install check to verify the fix.

**Housekeeping:**
- **`clear-temp-dir.ps1`**: Targeted cleanup of temporary build artifacts (tomcat, chrome, test, `.jar`, koltin, playwright, VS installer residue). Supports `-MinAgeHours` (default 24h) and `-WhatIf` for preview.
- **`remove-global-browser4-cli.ps1`**: Uninstall globally installed `browser4-cli` packages from npm, pnpm, Yarn, and cargo. Supports `-DryRun` and `-FailIfRemaining` for CI validation.
- **`dos2unix.sh`**: Convert Windows line endings to Unix.

**Proxy:**
- **`proxy.sh`**: Set/unset/status HTTP(S) and SOCKS5 proxy environment variables, git config, and VS Code settings. Must be `source`d for environment variables to persist:
  ```bash
  source bin/tools/proxy.sh on
  source bin/tools/proxy.sh off
  source bin/tools/proxy.sh status
  ```

**Code Metrics:**
- **`cloc.ps1`**: Count Kotlin, Java, PowerShell, Bash, JavaScript (Node.js), and Rust lines of code for a given git ref (defaults to HEAD).

**Maven Configuration:**
- **`maven/cn/settings.xml`**: Pre-configured Maven settings with Huawei Cloud mirror for faster builds in China.
- **`maven/maven-settings.md`**: Instructions for using the Chinese Maven mirror.

**Cron:**
- **`cron/update_and_build.sh`**: Cron-compatible script for periodic git-pull + rebuild. Intended to be scheduled via crontab.
