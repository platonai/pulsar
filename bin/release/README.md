# Release Browser4

Scripts for managing the Browser4 release lifecycle — version maintenance,
checking publish status, triggering CI workflows, and downloading release assets.

PowerShell scripts require `pwsh` unless noted otherwise.

## Prerequisites

- **Node.js 18+** — required for `version.mjs` (the unified version tool).
- **PowerShell 7+** (`pwsh`) — required for all `.ps1` scripts.
- **GitHub CLI** (`gh`) — required for `check-publish-status.ps1`, `trigger-release.ps1`, `monitor-release.ps1`, and `download-release-assets.ps1`.
- **Git** — all scripts operate from the repository root.

## Scripts

### `version.mjs`

**Unified version maintenance tool** (located at `bin/version.mjs`). Single entry
point for all version operations — replaces the previous mix of bash, PowerShell,
and Node.js scripts.

Browser4 has two independent version tracks:

```
# Backend version (VERSION file → pom.xml, READMEs)
node bin/version.mjs show              # Print backend version
node bin/version.mjs show -v           # Print version + git hash, branch, date
node bin/version.mjs release           # Strip -SNAPSHOT for release deployment
node bin/version.mjs bump <part>       # Bump major/minor/patch
node bin/version.mjs bump <part> --dry-run    # Show what would change
node bin/version.mjs bump <part> --skip-precheck  # Skip publish-status check
node bin/version.mjs auto              # Auto-bump backend + CLI if changed
node bin/version.mjs auto --dry-run    # Preview bump plan with release info
node bin/version.mjs auto --commit     # Apply bump and commit+push

# CLI version (VERSION → package.json, Cargo.toml)
node bin/version.mjs cli show          # Print CLI version
node bin/version.mjs cli sync          # Sync to dependent files
node bin/version.mjs cli sync --check  # Check-only mode (CI lint)
node bin/version.mjs cli auto          # Auto-bump CLI if cli/ changed
node bin/version.mjs cli auto --dry-run  # Preview CLI bump

# Cross-cutting
node bin/version.mjs check             # Full version consistency check
```

**Locked plugin versions.** A plugin under `browser4-plugins/` that declares its
own `<version>` owns that version: it only moves when the plugin code changes.
`sync`, `bump`, `auto` and `release` snapshot those versions (and every pin that
points at such a plugin — root `dependencyManagement`, the PDK BOM, test pins)
and restore them after the global rewrite; `check` accepts a plugin version that
differs from `VERSION`, but requires a pin on a plugin to match the plugin's own
version.

`release` only keeps versions that are already **final**: a plugin still on
`X.Y.Z-SNAPSHOT` is finalized with everything else (`X.Y.Z`). Restoring the
snapshot would leave `X.Y.Z-SNAPSHOT` plugin jars in an `X.Y.Z` reactor, which
the Maven release build no longer resolves; `release` now also fails loudly when
any reactor pom still carries `-SNAPSHOT` after the rewrite.

**Why the lock exists, and what it has cost.** The lock is deliberate: a repo
version bump used to move every plugin artifact, including unchanged ones, and
the runtime bundle then refused to ship the older JARs (`539d0859de`). It has
two recorded failure modes, both fixed in favour of the design rather than by
reverting it:

- **v4.17.5 → v4.17.6:** `mvn versions:set -DprocessAllModules` renamed **all 17
  plugins** although none had changed; fixed by snapshotting and restoring the
  locked plugin versions and every pin that points at them (`342ba04496`).
- **v4.17.6 release:** restoring locked `X.Y.Z-SNAPSHOT` plugin versions into a
  final `X.Y.Z` reactor left SNAPSHOT jars in a release build and broke Maven
  resolution; fixed by finalizing SNAPSHOT plugins during `release` and failing
  when any `-SNAPSHOT` remains (`48be8b407a`).

Rules for new release tooling:

- Any script that rewrites poms globally (`versions:set`, `sed`-style edits)
  must snapshot and restore the `browser4-plugins/` versions **and the literal
  pins on them**. Do not "fix" a lagging plugin by bumping it — a plugin version
  only moves when the plugin code changes.
- `release` must only lock already-final plugin versions; a plugin still on
  `-SNAPSHOT` is finalized with the reactor, never restored.
- `check` accepts a plugin version that differs from `VERSION` (by design) but
  requires a pin to match the plugin's own version. Host/plugin compatibility is
  enforced separately by the plugin `sdkVersion` check, not by this lock.

### `bump-version.ps1` → `version.mjs bump`

**Deprecated.** Use `node bin/version.mjs bump <part>` instead.

Bumps the project version by the specified part (major, minor, or patch).

- Reads the current version from the `VERSION` file at the repo root.
- Increments the specified part.
- Runs `check-publish-status.ps1` as a precheck (verifies the current version is
  the latest GitHub release and that the `pulsar-bom` artifact is on Maven Central).
- Updates `pom.xml`, `VERSION`, and commits the changes to Git.
- Also rewrites `<browser4.pdk.bom.version>` in `browser4-pdk/pom.xml`:
  `mvn versions:set` only touches `<version>` elements, so this property used to
  keep the previous SNAPSHOT and the release's Docker build then failed with
  `Non-resolvable import POM: browser4-pdk-bom:pom:<old>-SNAPSHOT` (v4.17.1,
  v4.17.2 and v4.17.3). `node bin/version.mjs check` now fails on the same
  drift, so it cannot reach a tag unnoticed.
- `node bin/version.mjs sync` repairs the same property in place (before Maven
  runs — a stale pin makes the whole reactor unresolvable).
- Materializes the next release's winget manifest
  (`cli/browser4-launcher/installer/winget/Browser4/<version>/`) from the
  previous version through `bin/release/new-winget-manifest.ps1`, so the tag
  gate never depends on a hand-written copy. An rc bump skips it — prereleases
  ship no installer.

```
node bin/version.mjs bump patch         # patch bump
node bin/version.mjs bump minor         # minor bump
node bin/version.mjs bump major         # major bump
node bin/version.mjs bump patch --dry-run   # dry-run
```

### `bump-version-patch.ps1` → `version.mjs bump patch`

**Deprecated.** Use `node bin/version.mjs bump patch` instead.

### `check-publish-status.ps1`

Checks whether the current project version and `browser4-cli` version have been
fully published.

- Compares the local version against the latest GitHub release.
- Shows status: `[OK]` already published, `[GO]` ready to publish (next in sequence), `[XX]` behind latest release.
- Also reports `browser4-cli` versions from `VERSION`, latest `-cli` tag on GitHub, and npm (`browser4-cli` package).
- Provides detailed release info: publish date, author, release URL, asset list.
- Exits 0 if published or naturally next; non-zero otherwise.

```
.\check-publish-status.ps1
```

### `trigger-release.ps1`

Triggers the main Browser4 release workflow (`release.yml`) on GitHub Actions.

**Dry-run by default** — running it without `-Apply` only performs the read-only
checks and previews the tag and release notes; it never creates or pushes anything.

- **Prerelease checks**: Delegates to `version.mjs prerelease-check` to verify
  version consistency across all files (VERSION, pom.xml, Cargo.toml, package.json)
  and confirm the current version is the next patch after the last GitHub release.
  Warns (and, in `-Apply` mode, asks for confirmation) if issues are found.
- **Main-branch guard (every release syncs main)**: main is the single release
  source. Before creating the tag the script fetches `origin/main`; when HEAD is
  ahead of it the script **fast-forwards main to HEAD and pushes it** (no branch
  switch, so a dirty tree is fine — `git push <remote> HEAD:main` is rejected by
  git unless it is a fast-forward). When `origin/main` has commits that are not
  in HEAD the release **aborts**: merge `origin/main` into the release branch,
  push, and re-run. `release.yml` independently hard-fails any tag that points
  at neither the latest main nor the tip of the matching maintenance branch —
  the workflow never force-resyncs main to a tag.
- **Winget manifest gate**: a stable release ships the Windows installer, and
  `release.yml`'s `Stamp winget installer hash` step throws when
  `cli/browser4-launcher/installer/winget/Browser4/<version>/` is missing, or
  when its `PackageVersion`/`InstallerUrl` still name the previous version.
  Both failures land about 30 minutes into the run, after the tag is pushed and
  `browser4-cli` is already on npm — v4.17.1, v4.17.2, v4.17.3 and v4.17.4 each
  needed a second run because of it. `trigger-release.ps1` therefore checks the
  winget manifest before tagging: dry-run warns, `-Apply` aborts. The manifest
  is no longer hand-written: `node bin/version.mjs bump` (and
  `monitor-release.ps1`'s post-release bump) derives it from the previous
  version via `bin/release/new-winget-manifest.ps1` — the four files are copied,
  `PackageVersion` is rewritten in all of them, `InstallerUrl` is rebuilt, and
  `InstallerSha256` is reset to zeros (the workflow stamps the real hash).
  Prereleases (`-rc.N`) skip the installer job and are not gated.
- Creates and pushes a `v{version}` tag (e.g. `v4.13.0`), which triggers
  the release workflow via the `on.push.tags` trigger.
- Shows changes since the previous release tag for release notes.
- **AI release notes (opt-in)**: by default the script does NOT call an AI
  agent — release notes are built from the commit list into categorized
  sections (Features, Fixes, Performance, ...; chore/ci/style/revert/build and
  version-bump commits are skipped). Pass `-Agent auto` to opt in: the AI
  agent then generates ONLY the "What's New" highlights section on top of
  those sections (backend auto-resolved: dsh/claude/kimi/codex/gh copilot,
  dsh preferred), or `-Agent <name>` to pin a specific backend (dsh, claude,
  kimi, codex, copilot). The What's New is user-facing (English, 3-5 bullets, release scale
  stats) and the combined notes are used as the annotated tag message (unless
  `-message` is given). Falls back to commit-derived sections only if no agent
  is available. The tag message (What's New + curated sections) is also
  prepended into the GitHub Release body by `release.yml`.
- **Annotated tag message**: the notes are written with
  `git tag -a --cleanup=whitespace`, so the `### Features` / `### Fixes` /
  `### Documentation` headings reach the release body. Git's default
  `--cleanup=strip` reads every line starting with `#` as a comment and drops
  it — v4.16.10 published as one unlabelled bullet list that way.
- Supports `-remote`, `-message`, `-Apply`, `-DryRun`, and `-Agent`.
- **Non-interactive hosts (CI/automation)**: set `BROWSER4_RELEASE_YES=1`
  to auto-confirm every interactive prompt (Read-Host throws in
  NonInteractive PowerShell). Pairs with `monitor-release.ps1 -NoWatch`,
  which triggers this script in-process — so the same variable covers the
  whole release run. The release-message prompt auto-skips, producing a
  lightweight tag unless `-message` is given. The pre-rename name
  `BROWSER4_RELEASE_ASSUME_YES` is still honoured as a legacy alias (with a
  migration warning); `BROWSER4_RELEASE_YES` wins when both are set.

```
.\bin\release\trigger-release.ps1                             # dry run (preview)
.\bin\release\trigger-release.ps1 -Apply                      # actually create + push
.\bin\release\trigger-release.ps1 -Apply -message "Hotfix for login crash"
.\bin\release\trigger-release.ps1 -Agent auto                 # dry run, AI notes (auto backend)
.\bin\release\trigger-release.ps1 -Agent dsh                  # dry run, AI notes via dsh
```

### `monitor-release.ps1`

Triggers a release and monitors the workflow until completion.

**Dry-run by default** — running it without `-Apply` calls `trigger-release.ps1`
in dry-run mode (preview only) and exits without monitoring. Pass `-Apply` to
actually trigger and monitor.

- Calls `trigger-release.ps1` to create and push the release tag (in `-Apply` mode
  you will be prompted for confirmations, just as with `trigger-release.ps1 -Apply` directly).
- Captures the tag name and locates the triggered Release workflow run. The run is
  identified as **the one this push created**: the workflow's existing run ids are
  recorded before the tag is pushed, so older runs that share the tag (a re-pushed
  or moved tag, a re-release) can never be mistaken for the new one — otherwise a
  stale, already-completed run's conclusion would be reported as the result of the
  new release, the post-release bump would be skipped, and a duplicate coworker
  task would be filed.
- Streams the workflow logs in real time.
- Reports the final conclusion (success/failure) and exits with the same code.
- On **success**, automatically bumps the version to the next patch
  (`X.Y.Z-SNAPSHOT` → `X.Y.(Z+1)-SNAPSHOT`) across `VERSION`, all `pom.xml`,
  `cli/package.json`, `cli/browser4-cli/Cargo.toml` and `Cargo.lock`, and also
  materializes the next release's winget manifest (same generator the `bump`
  command uses), then commits and pushes it as
  `Auto-bump version to X.Y.(Z+1)-SNAPSHOT` — so the next release starts from
  the next patch. Plugins under `browser4-plugins/` keep their own
  `pom.xml` `<version>` (only the `<parent>` reference follows the repo), and
  pins pointing at such a plugin keep the plugin version: a plugin version only
  moves when the plugin code changes. It then fast-forwards `main` to the new
  tip and pushes it, so main carries the release **and** the bump commit instead
  of drifting behind. Pass `-SkipVersionBump` to disable the bump (main is still
  left at the release commit by `trigger-release.ps1`).
  (Pure PowerShell — no `node`/`mvn` dependency, works in restricted sandboxes.)
- On workflow **failure**, auto-extracts diagnostic information (failing tests,
  error blocks) and dispatches a coworker fix task.
- Supports `-NoWatch` for non-interactive terminals (polls via `gh run list`/`gh run view`).
  The poll loop retries transient `gh` failures (10 attempts) and can be bounded with
  `-MaxMonitorMinutes` (default 0 = unlimited) so a stuck workflow run can't hang forever.
  On a non-interactive host, also set `BROWSER4_RELEASE_YES=1`: this script
  invokes `trigger-release.ps1` in-process, and that variable is what makes the
  trigger's confirmations auto-answer (see the trigger-release section above).
- Supports `-Apply`, `-DryRun`, `-Agent`, `-SkipVersionBump`, and `-MaxMonitorMinutes`.

```
.\bin\release\monitor-release.ps1                             # dry run (preview)
.\bin\release\monitor-release.ps1 -Apply                      # actually trigger + monitor
.\bin\release\monitor-release.ps1 -Apply -message "Hotfix for login crash"
.\bin\release\monitor-release.ps1 -Apply -NoWatch -PollIntervalSeconds 10
.\bin\release\monitor-release.ps1 -Apply -SkipVersionBump     # release, no auto-bump
.\bin\release\monitor-release.ps1 -Apply -NoWatch -MaxMonitorMinutes 90
```

### npm dist-tags

`latest` tracks stable releases; `next` is the prerelease channel
(`npm publish --tag next`). The invariant is:

> `next` points at the newest published version, prerelease or stable.

Without that rule `next` goes stale: prereleases move it, stable releases used to
ignore it, and v4.15.1 shipped with `next` still on `4.14.0-rc.9` — so
`npm install -g browser4-cli@next` installed an rc older than `latest`.

- `release.yml` and `release-cli.yml` run
  `cli/scripts/sync-npm-dist-tag.sh` after each published release, moving `next`
  forward for a stable version. The step is **advisory** (`continue-on-error`):
  a dist-tag pointer must never fail a release and skip the GitHub release.
- The script only moves the tag **forward**: a 4.15.x maintenance patch leaves a
  newer `4.16.0-rc.1` in place, and it refuses to tag a version that is not on
  npm.
- Publish credentials do not cover tags. This repo publishes with **npm trusted
  publishing (OIDC)** and has no valid long-lived `NPM_TOKEN`, so a tag write
  needs `id-token: write` plus **"Allow npm dist-tag"** enabled on the package's
  trusted-publishing configuration (off by default since the token-free dist-tag
  support landed on 2026-09-30; npm CLI 11.21+ / 12.2+ required).
- For a tag that drifted without a new publish, run the **npm Dist-Tag** workflow
  (`.github/workflows/npm-dist-tag.yml`). It needs its own trusted-publishing
  configuration, matching that workflow filename:

  ```bash
  gh workflow run npm-dist-tag.yml -f version=4.15.1 -f dry_run=true   # preview
  gh workflow run npm-dist-tag.yml -f version=4.15.1                   # apply
  ```

  If the npm trust settings cannot be changed, refresh the `NPM_TOKEN` secret
  with a granular read/write token and add `-f use_token=true`; the workflow
  then writes that token to `~/.npmrc` instead of using OIDC.

  With an interactive npm session the same move is
  `npm dist-tag add browser4-cli@4.15.1 next`.
- Tests: `bash cli/scripts/tests/sync-npm-dist-tag.tests.sh` (runs in `ci.yml`).

### `download-release-assets.ps1`

Downloads all assets from a GitHub release for `platonai/Browser4`.

- Defaults to the latest release (including prereleases).
- Supports a specific `-Tag`, custom `-OutputDir`, and `GITHUB_TOKEN` for authenticated requests.

```
.\download-release-assets.ps1
.\download-release-assets.ps1 -Tag v4.13.0 -OutputDir ./downloads
```

### `update-versions.sh` → `version.mjs release`

**Deprecated.** Use `node bin/version.mjs release` instead.

Strips the `-SNAPSHOT` qualifier from the version for release deployment.
Replaces `X.Y.Z-SNAPSHOT` with `X.Y.Z` in `pom.xml`, `README.md`,
`README.zh.md`, and `llm-config.md` files, then syncs CLI version metadata.

```bash
node bin/version.mjs release
```

## Tests

The `tests/` subdirectory contains PowerShell test scripts runnable with Pester:

- `monitor-release.tests.ps1` — Unit tests for `monitor-release.ps1` helper functions
  (`ConvertTo-LogLines`, `Parse-GitHubLogLine`, `Extract-MinimalErrors`,
  `New-CoworkerFailureTask`, `Invoke-PostReleaseVersionBump`).

Run with:

```powershell
Invoke-Pester .\bin\release\tests\monitor-release.tests.ps1
```

## Typical Release Workflow

1. Ensure all tests pass and your changes are merged into `main`.
2. Run `check-publish-status.ps1` to verify the current version is published.
3. Run `node bin/version.mjs bump <major|minor|patch>` to bump the version and commit.
   The bump also materializes the winget manifest for the new version
   (`cli/browser4-launcher/installer/winget/Browser4/<version>/`, derived from the
   previous release by `bin/release/new-winget-manifest.ps1`), so no hand-written
   copy is needed. `trigger-release.ps1` still refuses to tag when it is missing
   (see the winget gate above).
4. On `main` (or the matching `X.Y.x` maintenance branch for patch releases),
   run `.\bin\release\trigger-release.ps1 -Apply` to push the tag and start the CI release build.
   **The script syncs `main` for you**: when HEAD is ahead of `origin/main` it
   fast-forwards and pushes main first, and it aborts when `origin/main` has
   commits the branch lacks (merge them in, then re-run). `release.yml` also
   refuses any tag that is off both the latest main and the matching release branch.
5. Wait for CI to build and publish to GitHub Releases.
6. Run `.\bin\release\monitor-release.ps1 -Apply` (or `node bin/version.mjs bump patch`)
   to bump the version for the next bug-fix cycle. `monitor-release.ps1` also
   fast-forwards and pushes `main` after the bump, so main never drifts behind
   the release branch; if you bump directly, follow it with
   `git push origin HEAD:main`.

## Release Testing Division (no duplicated smoke tests)

The multi-platform runtime smoke test lives in **exactly one place** —
`release.yml`'s `smoke-test-runtime-bundle` job (Windows x64 / Linux x64 /
macOS ARM64), which downloads the release's runtime-bundle artifacts and
runs `cli/scripts/smoke-test-runtime-bundle.sh` against them. It is a
mandatory gate for `publish-github-release`.

- The former `cross-platform-smoke.yml` was an exact duplicate of that job
  (same script, same matrix) and has been removed — do not re-add it.
- **Windows uses a pinned Chrome for Testing build, and verifies it.** The
  `win25` runner image changed its preinstalled Chrome mid-release once
  (v4.14.3: `155.0.8059.40` → `156.0.8078.48`, first navigation failed only on
  Windows), so the job downloads a pinned build instead of trusting the image.
  A pin ages badly, though: `155.0.8059.40` later stopped starting on
  `windows-latest` at all — `--version` never exits, its sandbox reports
  "Cannot access executable … Access is denied", its network service
  crash-loops — and because the runtime bundle retries five 60-second launches
  per navigation, the smoke gate ran into its job timeout and **cancelled the
  whole release run**. That is how v4.17.1–v4.17.4 shipped with a red Windows
  gate (v4.17.4 needed three attempts to publish). The step therefore starts
  the pinned build once (`--version`, 60 s deadline) and falls back to the
  runner image's Chrome, with a warning, when the download fails *or* the
  build does not answer. Measured 2026-12-05: pinned `158.0.8127.89` and the
  runner's `158.0.8127.89` both pass the full 11-step harness against the
  published v4.17.4 artifacts.
- The smoke script itself bails out after the navigation gates when `open` /
  `goto` failed: the remaining interaction steps cannot assert anything on a
  page that never loaded, and on Windows x64 walking them one by one pushed
  the job past its timeout. `close` / `kill-all` still run.
- Additional coverage in the release path: full CLI E2E suite (Linux, inside
  `build-core-and-docker`) and install-script tests (Linux + Windows).
- `release-cli.yml` (the `v*-cli` tag flow) keeps its own native
  Linux/macOS/Windows E2E matrix for CLI-only releases.
