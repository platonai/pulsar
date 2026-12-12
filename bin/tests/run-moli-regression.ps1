#!/usr/bin/env pwsh

# ═══════════════════════════════════════════════════════════════════
# CROSS-PLATFORM: This script must run on Linux, macOS, and Windows.
# - Use $IsWindows / $IsLinux / $IsMacOS for platform detection.
# - Use "($IsWindows -or $env:OS -eq 'Windows_NT')" for PS 5.1 compat.
# ═══════════════════════════════════════════════════════════════════
<#
.SYNOPSIS
    Run the moli minimal regression set (the non-Chromium channel).

.DESCRIPTION
    Runs the four tests selected in
    docs-dev/copilot/moli-browser-test-matrix-2026-12-10.md §5:

      1. NonChromiumBrowserSmokeTest  (browser4-browser-moli) — launch + close
      2. CrawlXSqlE2ETest             (browser4-rest-tests) — crawl + X-SQL
      3. CommandXSqlTest              (browser4-rest-tests) — single-page X-SQL
      4. CrawlLinkDiscoveryTest       (browser4-rest-tests) — depth discovery

    SwarmCrawlFixtureTest is not in the default set because the swarm stage adds
    minutes to a serial-engine run. Its raw-url submit path (which wraps the url
    as `select dom_base_uri(dom) ... from load_and_select(...)`) used to end with
    status 417 / an empty row; that was the url-only bug in
    ScrapeAPIUtils.hasExtractedData, fixed on 2026-12-10 and covered by
    SwarmCrawlFixtureTest (3/3) and SwarmControllerE2ETest (5/5) on Chrome. Run
    it explicitly with `-Only SwarmCrawlFixtureTest`.

    moli is a serial engine (maxConcurrentPages = 1) and always headless, so the
    REST stage is slow: budget minutes, not seconds.

    The channel is passed as `-Dbrowser.channel=moli`, and MockSite is served on
    127.0.0.1 — moli blocks private networks by default, so the run also passes
    `-Dmoli.block-private-networks=false`. Maven surefire forwards CLI -D
    properties to the forked test JVM, which is where the Spring test server
    reads them.

    NOTE: NonChromiumBrowserSmokeTest discovers its resolvers through
    ServiceLoader, so it runs in the moli plugin module (whose resolver jar is on
    its own test classpath) rather than in browser4-protocol — the plugins depend
    on the protocol, so hosting it there would be a Maven cycle and every case
    would abort as a green skip. The moli module also declares the lightpanda and
    obscura plugins as test dependencies, so all three engines run when their
    binaries are installed. The REST stage additionally exercises moli end to end.

.PARAMETER Only
    Restrict the REST stage to the given Surefire class patterns, e.g.
    -Only CommandXSqlTest.

.EXAMPLE
    ./run-moli-regression.ps1

.EXAMPLE
    ./run-moli-regression.ps1 -Only CommandXSqlTest
#>
[CmdletBinding()]
param(
    [string[]] $Only = @()
)

$ErrorActionPreference = 'Stop'
$RepoRoot = git rev-parse --show-toplevel
Push-Location $RepoRoot

try {
    $mvnCmd = if ($IsWindows -or $env:OS -eq 'Windows_NT') { '.\mvnw.cmd' } else { './mvnw' }

    $moli = Get-Command moli -ErrorAction SilentlyContinue
    if (-not $moli) {
        throw "moli binary not found on PATH. Install moli or set 'moli.path' before running this suite."
    }
    Write-Host "Using moli: $($moli.Source)"

    # A stale PULSAR_CHROME holds the profile lock and makes a crawl under a moli
    # session fall back to Chrome, which then fails to launch (defect M-2).
    $stale = Get-CimInstance Win32_Process -Filter "Name='chrome.exe'" -ErrorAction SilentlyContinue |
        Where-Object { $_.CommandLine -match '\.browser4|PULSAR' }
    if ($stale) {
        Write-Warning "Found $($stale.Count) leftover Browser4 automation Chrome process(es); they can trigger M-2. Stop them first."
    }

    $surefireArgs = @(
        '-Dsurefire.failIfNoSpecifiedTests=false',
        '-Dsurefire.excludedGroups=ManualOnly',
        '-Djacoco.check.skip=true'
    )
    $moliArgs = @(
        '-Dbrowser.channel=moli',
        '-Dmoli.block-private-networks=false'
    )

    # --- Stage 1: plugin smoke (launch + close) ----------------------------
    Write-Host '== Stage 1: NonChromiumBrowserSmokeTest =='
    & $mvnCmd -B -pl browser4-plugins/browser4-browser-moli -am test `
        '-Dtest=NonChromiumBrowserSmokeTest' @surefireArgs @moliArgs
    if ($LASTEXITCODE -ne 0) { throw "NonChromiumBrowserSmokeTest failed (exit $LASTEXITCODE)" }

    # --- Stage 2: REST regression on the moli channel -----------------------
    $restTests = @('CrawlXSqlE2ETest', 'CommandXSqlTest', 'CrawlLinkDiscoveryTest')
    if ($Only.Count -gt 0) { $restTests = $Only }

    Write-Host "== Stage 2: $($restTests -join ', ') =="
    & $mvnCmd -B -DrunRestTests=true -pl browser4-tests/browser4-rest-tests -am test `
        "-Dtest=$($restTests -join ',')" @surefireArgs @moliArgs
    if ($LASTEXITCODE -ne 0) { throw "moli REST regression failed (exit $LASTEXITCODE)" }

    Write-Host 'moli minimal regression passed.'
}
finally {
    Pop-Location
}
